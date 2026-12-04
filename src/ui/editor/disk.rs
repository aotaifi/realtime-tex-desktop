// The file on disk and the file here. Something else (an agent in the terminal, git, another
// editor) may write the file while it is open: when nothing here is unsaved, what it wrote
// appears on the pages at once (and rtex typesets it as an edit); with unsaved edits here, the two
// are merged line by line. Only where both changed the same lines are they kept apart, and the
// user decides which stays. Saving never overwrites a change that has not been seen.
use super::history::settle;
use super::*;
use crate::sync::{Choice, build, merge};
use std::time::SystemTime;

/// How often the file is looked at: a stat is all it costs while nothing changed.
const POLL: Duration = Duration::from_millis(250);

/// When it was written, its length, and which file it is: one written in its place in the same
/// moment may be as long.
pub(super) type Stamp = (Option<SystemTime>, u64, u64);

/// What the file on disk was when last read or written here.
#[derive(Default)]
pub(super) struct Disk {
    /// Its text.
    pub(super) text: String,
    /// While the user has not chosen between two versions: the text both came from.
    base: Option<String>,
    stamp: Option<Stamp>,
    /// A change seen once: taken in when the next look finds it as it was, so a write still going
    /// on (a file emptied and filled again) is not taken half done.
    pending: Option<Stamp>,
}

impl Disk {
    pub(super) fn of(text: &str, root: &Path, path: &str) -> Self {
        Self {
            text: text.to_string(),
            base: None,
            stamp: stamp(&root.join(path)),
            pending: None,
        }
    }
}

/// How often the other files of the document are looked at.
const POLL_OTHERS: Duration = Duration::from_millis(500);

/// Another file of the document (the main one, or one it \\input's), as rtex has it.
#[derive(Default)]
pub(super) struct Other {
    text: String,
    stamp: Option<Stamp>,
    /// As in `Disk`.
    pending: Option<Stamp>,
}

fn stamp(path: &Path) -> Option<Stamp> {
    let m = std::fs::metadata(path).ok()?;
    #[cfg(unix)]
    let id = std::os::unix::fs::MetadataExt::ino(&m);
    #[cfg(not(unix))]
    let id = 0;
    Some((m.modified().ok(), m.len(), id))
}

/// `text` written to `path` in one go: what reads the file meanwhile (git, sending it to Overleaf)
/// finds the old text or the new one, never half of it.
/// The new file's stamp comes back, taken before anyone else can change it.
pub(super) fn write(path: &Path, text: &str) -> std::io::Result<Option<Stamp>> {
    // through a link, to the file it stands for
    let path = path.canonicalize().unwrap_or(path.to_path_buf());
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let part = path.with_file_name(format!(".{name}.{}.part", std::process::id()));
    let whole = std::fs::write(&part, text)
        .and_then(|()| match std::fs::metadata(&path) {
            // a file that may not be written is not replaced either
            Ok(m) if m.permissions().readonly() => Err(std::io::ErrorKind::PermissionDenied.into()),
            Ok(m) => std::fs::set_permissions(&part, m.permissions()),
            Err(_) => Ok(()),
        })
        .and_then(|()| {
            let stamp = stamp(&part);
            std::fs::rename(&part, &path).map(|()| stamp)
        });
    if whole.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    whole
}

/// How many lines differ between two texts, ignoring what they share at the start and the end.
fn lines_apart(a: &str, b: &str) -> usize {
    let (a, b): (Vec<&str>, Vec<&str>) = (a.lines().collect(), b.lines().collect());
    let head = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let tail = a[head..]
        .iter()
        .rev()
        .zip(b[head..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    (a.len() - head - tail).max(b.len() - head - tail)
}

impl Doc {
    /// The task that looks at the file now and then.
    pub(super) fn watch_disk(window: &mut Window, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                if this
                    .update_in(cx, |this, window, cx| this.poll_disk(window, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
    }

    /// A look for the watch: a change is let settle for one look first.
    fn poll_disk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.others_at.elapsed() >= POLL_OTHERS {
            self.poll_others();
        }
        let now = stamp(&self.root.join(&self.path));
        if now.is_some() && now != self.disk.stamp && self.disk.pending != now {
            self.disk.pending = now;
            return;
        }
        self.disk.pending = None;
        self.check_disk(window, cx);
    }

    /// The text of another file of the document, as rtex has it.
    pub(super) fn other(&self, file: &str) -> Option<&String> {
        self.others.get(file).map(|o| &o.text)
    }

    /// The document’s other files looked at: what another tab, a co-author or another program wrote
    /// there goes to rtex, which reads each only when it first meets it.
    pub(super) fn poll_others(&mut self) {
        self.others_at = Instant::now();
        let Some(r) = self.rtex.as_mut() else { return };
        // LaTeX looks in the main file's folder first
        let dir = r.main.rfind('/').map_or("", |i| &r.main[..=i]).to_string();
        let root = self.root.clone();
        let named = |text: &str| -> Vec<String> {
            let files = engine::inputs(text).into_iter().map(|i| i.1);
            files
                .map(|f| {
                    Some(format!("{dir}{f}"))
                        .filter(|b| root.join(b).is_file())
                        .unwrap_or(f)
                })
                .collect()
        };
        let mut seen = HashSet::new();
        let mut todo = vec![r.main.clone()];
        while let Some(f) = todo.pop() {
            if seen.len() > 256 || !seen.insert(f.clone()) {
                continue;
            }
            if f == self.path {
                todo.extend(named(&self.source));
                continue;
            }
            let file = self.root.join(&f);
            let now = stamp(&file);
            let new = !self.others.contains_key(&f);
            let o = self.others.entry(f.clone()).or_default();
            if now.is_some() && now != o.stamp {
                if !new && o.pending != now {
                    o.pending = now;
                } else if let Ok(text) = std::fs::read_to_string(&file) {
                    if !new && text != o.text {
                        r.set_document(&f, &text);
                        self.edits_sent += 1;
                    }
                    (o.text, o.stamp) = (text, now);
                }
            }
            todo.extend(named(&o.text));
        }
    }

    /// The file looked at: a change someone else made is taken in, or asked about.
    pub fn check_disk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // text being composed in an open box is the input method's: after it
        let composing = |s: &mut EditorState, cx: &mut Context<EditorState>| {
            s.marked_text_range(window, cx).is_some()
        };
        if self.active.is_some() && self.input.update(cx, composing) {
            return;
        }
        let path = self.root.join(&self.path);
        let now = stamp(&path);
        if now.is_none() || now == self.disk.stamp {
            return;
        }
        // gone or half written: the next look sees it whole
        let Ok(text) = std::fs::read_to_string(&path) else {
            return;
        };
        self.disk.stamp = now;
        if text == self.disk.text {
            return;
        }
        // what is typed in an open box is part of what is here
        self.sync_box(true, cx);
        if text == self.source {
            self.disk.text = text;
            self.disk.base = None;
            self.dirty = false;
            self.conflict = None;
            cx.notify();
            return;
        }
        if !self.dirty {
            self.disk.text = text.clone();
            self.take_disk(text, cx);
            self.status = format!("{} updated from disk", self.path);
        } else if self.merge_disk(text, cx) {
            self.status = format!("{} updated from disk, with your edits kept", self.path);
        }
        cx.notify();
    }

    /// The file now reads `text`, and there are unsaved edits here: both made one, or, where they
    /// changed the same lines, a conflict for the user to settle (false).
    fn merge_disk(&mut self, text: String, cx: &mut Context<Self>) -> bool {
        let before = std::mem::replace(&mut self.disk.text, text.clone());
        let base = self.disk.base.take().unwrap_or(before);
        match build(&merge(&base, &self.source, &text), &[]) {
            Some(both) => {
                self.take_disk(both, cx);
                true
            }
            None => {
                self.disk.base = Some(base);
                self.conflict = Some(text);
                self.status = format!(
                    "{} changed on disk; see the notice above the pages",
                    self.path
                );
                false
            }
        }
    }

    /// The pages made to show `text`: one undo step takes the old text back, unless what is new in
    /// it is a co-author's.
    fn take_disk(&mut self, text: String, cx: &mut Context<Self>) {
        if self.shared {
            self.arrivals.add(&self.source, &text);
        } else {
            self.checkpoint();
        }
        let redo = std::mem::take(&mut self.redo);
        self.change_to(&text, cx);
        if self.shared {
            self.redo = redo;
        }
        self.dirty = self.source != self.disk.text;
        self.conflict = None;
        cx.notify();
    }

    /// The source made to read `text`, place by place: the caret, and a box open on the pages, stay
    /// on their text, also where it changes. A box it changes the ends of closes.
    fn change_to(&mut self, text: &str, cx: &mut Context<Self>) {
        self.typing = None;
        self.overlay = None;
        let mut in_box = vec![];
        for (gone, new) in super::history::places(&self.source, text) {
            let Some(a) = self.active.as_mut() else {
                self.put(gone, &new);
                continue;
            };
            let r = a.range.clone();
            let by = |o: usize| o + new.len() - gone.len();
            if gone.end <= r.start {
                a.range = by(r.start)..by(r.end);
            } else if gone.start < r.end {
                let text = self.input.read(cx).value();
                let whole = in_box.is_empty() && self.source.get(r.clone()) == Some(text.as_ref());
                let inside = r.start <= gone.start && gone.end <= r.end;
                if inside && a.panel != Some(Panel::Table) && (whole || !in_box.is_empty()) {
                    in_box.push((gone.start - r.start..gone.end - r.start, new.clone()));
                    a.range.end = by(r.end);
                } else {
                    in_box.clear();
                    self.drop_box(cx);
                }
            }
            self.put(gone, &new);
        }
        self.after_edit(cx);
        if in_box.is_empty() {
            return;
        }
        let (doc, window) = (cx.weak_entity(), self.window);
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| {
                let _ = doc.update(cx, |d, cx| {
                    d.input.update(cx, |s, cx| {
                        // (a save does not wait for an input method: what it has is text now)
                        s.unmark_text(window, cx);
                        let sel = s.selected_range();
                        for (gone, new) in &in_box {
                            s.set_selected_range(gone.clone(), cx);
                            s.replace(new.clone(), window, cx);
                        }
                        let at = |o| super::editing::moved(&in_box, o);
                        s.set_selected_range(at(sel.start)..at(sel.end), cx);
                    })
                });
            });
        });
    }

    /// The box or panel open on the pages closed as it is: its text is being changed elsewhere. The
    /// caret takes its place, so what is typed next is not lost.
    pub(super) fn drop_box(&mut self, cx: &mut Context<Self>) {
        if let Some(a) = self.active.take() {
            let off = match a.panel {
                None => a.range.start + self.input.read(cx).cursor(),
                // after the formula, the table
                Some(_) => crate::document::math::formula_at(&self.source, a.range.start)
                    .map_or(a.range.end, |whole| whole.end),
            };
            self.set_caret(off.min(a.range.end.max(off)), cx);
        }
        self.table = None;
        self.pointing = None;
        let (doc, window) = (cx.weak_entity(), self.window);
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| {
                let _ = doc.update(cx, |d, cx| {
                    if !d.code.focus_handle(cx).is_focused(window) {
                        d.focus.focus(window, cx);
                    }
                    d.leave(window, cx)
                });
            });
        });
    }

    /// Where both changed the same lines: the unsaved edits kept, the file's text, or both. What
    /// either changed elsewhere stays. Undo never takes out what the file had: after “theirs” it
    /// brings the edits back beside it.
    pub fn resolve_conflict(&mut self, choice: Choice, cx: &mut Context<Self>) {
        let Some(disk) = self.conflict.take() else {
            return;
        };
        let base = self.disk.base.take().unwrap_or_default();
        self.sync_box(true, cx);
        let pieces = merge(&base, &self.source, &disk);
        let first = match choice {
            Choice::Mine => Choice::Mine,
            Choice::Theirs | Choice::Both => Choice::Both,
        };
        let text = settle(&pieces, first);
        self.arrivals.add(&self.source, &text);
        self.change_to(&text, cx);
        if choice == Choice::Theirs {
            self.checkpoint();
            self.change_to(&settle(&pieces, choice), cx);
        }
        self.dirty = self.source != self.disk.text;
        if let Some(aside) = self.aside.take() {
            let _ = std::fs::remove_file(aside);
        }
        self.status = match choice {
            Choice::Mine => format!("Keeping your version of those lines of {}", self.path),
            Choice::Theirs => format!("Keeping the other version of those lines of {}", self.path),
            Choice::Both => format!("Keeping both versions of those lines of {}", self.path),
        };
        cx.notify();
    }

    /// Where edits are put that cannot be saved: a file of their own, never one kept before.
    fn aside(&mut self) -> PathBuf {
        let free = || {
            let name = |n: usize| match n {
                1 => format!("{}.mine", self.path),
                n => format!("{}.{n}.mine", self.path),
            };
            let mut all = (1..).map(|n| self.root.join(name(n)));
            all.find(|p| !p.exists()).unwrap_or_default()
        };
        let aside = self.aside.clone().unwrap_or_else(free);
        self.aside = Some(aside.clone());
        aside
    }

    /// Saved, or with a conflict not decided yet, put in `<file>.mine`.
    pub fn keep_safe(&mut self, cx: &mut Context<Self>) {
        if self.dirty && self.conflict.is_none() {
            self.save(cx);
        }
        if self.dirty && self.conflict.is_some() {
            let _ = write(&self.aside(), &self.source);
        }
    }

    /// The file is not there any more (a co-author deleted or renamed it).
    pub fn gone(&self) -> bool {
        !self.disk.text.is_empty() && !self.root.join(&self.path).exists()
    }

    /// How much of its text the file at `path` has (0 to 1).
    pub fn alike(&self, path: &Path) -> f64 {
        let Ok(text) = std::fs::read_to_string(path) else {
            return 0.0;
        };
        let there: HashSet<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
        let mine = || self.disk.text.lines().filter(|l| !l.trim().is_empty());
        mine().filter(|l| there.contains(l)).count() as f64 / mine().count().max(1) as f64
    }

    /// Its file has another name now.
    pub fn moved_to(&mut self, path: String, cx: &mut Context<Self>) {
        self.path = path;
        self.disk.stamp = None;
        let (doc, window) = (cx.weak_entity(), self.window);
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| {
                let _ = doc.update(cx, |d, cx| {
                    d.check_disk(window, cx);
                    d.restart_engine(window, cx);
                });
            });
        });
        cx.notify();
    }

    /// What the conflict is about, for the notice: how many lines the two versions differ by.
    pub fn conflict_summary(&self) -> Option<String> {
        let disk = self.conflict.as_ref()?;
        let n = lines_apart(&self.source, disk);
        Some(format!(
            "You and someone else changed the same lines of {} ({n} line{} differ).",
            self.path,
            if n == 1 { "" } else { "s" }
        ))
    }

    /// Right before a save: a change on disk the poll has not taken in yet (it lets one settle) is
    /// merged with what is here instead of being written over. True when that takes the user.
    pub(super) fn disk_moved_on(&mut self, cx: &mut Context<Self>) -> bool {
        let path = self.root.join(&self.path);
        let now = stamp(&path);
        if now.is_none() || now == self.disk.stamp {
            return false;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            return false;
        };
        self.disk.stamp = now;
        // what is typed in an open box is part of what is here
        self.sync_box(true, cx);
        // only touched, or already what is here: nothing to lose
        if text == self.disk.text || text == self.source {
            self.disk.text = text;
            return false;
        }
        !self.merge_disk(text, cx)
    }

    /// The tab, window or app closing: saved, or with a conflict not decided, the edits put in
    /// `<file>.mine` beside it (the file keeps what was written there): nothing is lost unasked.
    pub fn save_closing(&mut self, cx: &mut Context<Self>) {
        if !self.dirty {
            return;
        }
        if self.conflict.is_none() {
            self.save(cx);
            if !self.dirty {
                return;
            }
        }
        if let Err(e) = std::fs::write(self.aside(), &self.source) {
            self.status = format!("Couldn’t keep your edits of {}: {e}", self.path);
        }
    }

    /// The text just written is what the disk has.
    pub(super) fn written(&mut self, stamp: Option<Stamp>) {
        self.disk = Disk {
            text: self.source.clone(),
            stamp,
            ..Disk::default()
        };
    }
}

#[cfg(test)]
mod tests {
    use super::lines_apart;

    #[test]
    fn lines_apart_counts_the_middle() {
        assert_eq!(lines_apart("a\nb\nc", "a\nb\nc"), 0);
        assert_eq!(lines_apart("a\nb\nc", "a\nX\nc"), 1);
        assert_eq!(lines_apart("a\nb\nc", "a\nX\nY\nZ\nc"), 3);
        assert_eq!(lines_apart("a", "a\nb"), 1);
    }
}
