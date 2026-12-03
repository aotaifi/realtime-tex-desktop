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
        let now = stamp(&self.root.join(&self.path));
        if now.is_some() && now != self.disk.stamp && self.disk.pending != now {
            self.disk.pending = now;
            return;
        }
        self.disk.pending = None;
        self.check_disk(window, cx);
    }

    /// The file looked at: a change someone else made is taken in, or asked about.
    pub fn check_disk(&mut self, _: &mut Window, cx: &mut Context<Self>) {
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
    /// on their text. A box over text that changes closes.
    fn change_to(&mut self, text: &str, cx: &mut Context<Self>) {
        self.typing = None;
        self.overlay = None;
        for (gone, new) in super::history::places(&self.source, text) {
            let mut over = false;
            if let Some(a) = self.active.as_mut() {
                if gone.end < a.range.start {
                    let by = |o: usize| o + new.len() - gone.len();
                    a.range = by(a.range.start)..by(a.range.end);
                } else {
                    over = gone.start <= a.range.end;
                }
            }
            if over {
                self.drop_box(cx);
            }
            self.replace(gone, &new, cx);
        }
    }

    /// The box or panel open on the pages closed as it is: its text is being changed elsewhere.
    pub(super) fn drop_box(&mut self, cx: &mut Context<Self>) {
        self.active = None;
        self.table = None;
        self.pointing = None;
        let (doc, window) = (cx.weak_entity(), self.window);
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| {
                let _ = doc.update(cx, |d, cx| {
                    if d.input.focus_handle(cx).is_focused(window) {
                        d.focus.focus(window, cx);
                    }
                    d.leave(window, cx)
                });
            });
        });
    }

    /// Where both changed the same lines, the unsaved edits kept (the next save writes them) or the
    /// file's text taken in their place (one undo step brings them back). What either changed
    /// elsewhere stays.
    pub fn resolve_conflict(&mut self, choice: Choice, cx: &mut Context<Self>) {
        let Some(disk) = self.conflict.take() else {
            return;
        };
        let base = self.disk.base.take().unwrap_or_default();
        let pieces = merge(&base, &self.source, &disk);
        // what is new elsewhere comes in either way, and undo leaves it
        let mine = settle(&pieces, Choice::Mine);
        self.arrivals.add(&self.source, &mine);
        self.change_to(&mine, cx);
        if choice != Choice::Mine {
            self.checkpoint();
            self.change_to(&settle(&pieces, choice), cx);
        }
        self.dirty = self.source != self.disk.text;
        self.status = match choice {
            Choice::Mine => format!("Keeping your version of those lines of {}", self.path),
            Choice::Theirs => format!("{}: those lines loaded from disk", self.path),
            Choice::Both => format!("Keeping both versions of those lines of {}", self.path),
        };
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
            if self.conflict.is_none() {
                return;
            }
        }
        let side = self.root.join(format!("{}.mine", self.path));
        if let Err(e) = std::fs::write(&side, &self.source) {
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
