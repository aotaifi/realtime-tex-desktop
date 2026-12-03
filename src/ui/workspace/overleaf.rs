// A project shared through Overleaf, kept in step with it (crate::sync) while its window is open:
// when to sync, what the status bar says, and the notice that asks when a co-author changed the
// same lines.
use super::*;
use crate::sync::{self, Choice, Git, Question, Round, State, What};
use crate::ui::clip;
use gpui_kit::component::WindowExt;
use gpui_kit::component::dialog::DialogFooter;
use std::time::{Duration, Instant};

/// Typing pauses this long before what was typed is sent.
const PAUSE: Duration = Duration::from_secs(10);
/// Overleaf asks programs not to look often: at most this often by itself while one types, and
/// this often while nothing happens here (a co-author may write).
const TYPING: Duration = Duration::from_secs(30);
const IDLE: Duration = Duration::from_secs(180);
/// The first wait after Overleaf asked for fewer syncs, doubled each time up to the longest.
const FEWER: Duration = Duration::from_secs(60);
const FEWEST: Duration = Duration::from_secs(1800);

pub(super) struct Overleaf {
    git: Arc<Git>,
    /// What the last sync found; none before the first.
    state: Option<State>,
    /// One is under way, and when the last began.
    pub(super) busy: bool,
    began: Option<Instant>,
    /// Asked for (⌘S, a click): not waited for.
    asked: bool,
    fewer: Duration,
    /// The user's choices so far, until a sync has nothing more to ask.
    answers: Vec<(Question, Choice)>,
    /// New files that are not sent (no paper needs such a file, or it may be private).
    held: Vec<String>,
}

/// Whether to sync now: `since` the last began (none yet), `pending` when something here was edited
/// since, and how long ago the last edit was.
fn due(
    state: Option<&State>,
    since: Option<Duration>,
    pending: Option<Duration>,
    fewer: Duration,
) -> bool {
    let Some(since) = since else { return true };
    match state {
        // it waits for the user
        Some(State::Clash(_) | State::NoToken | State::TokenRefused(_)) => false,
        Some(State::TooManyRequests) => since >= fewer,
        Some(State::Later(_)) => since >= PAUSE,
        Some(State::Offline) => since >= TYPING,
        _ => since >= IDLE || (since >= TYPING && pending.is_some_and(|p| p >= PAUSE)),
    }
}

/// What the status bar says, and its tooltip.
fn words(state: Option<&State>, busy: bool) -> (&'static str, String) {
    let sync_now = "Click to sync now".to_string();
    match state {
        Some(State::Clash(_)) => (
            "Overleaf: your choice needed",
            "You and a co-author changed the same lines".into(),
        ),
        Some(State::NoToken) => (
            "Overleaf: token needed",
            "Click to enter your Overleaf token".into(),
        ),
        Some(State::TokenRefused(why)) => (
            "Overleaf: token refused",
            format!("{why}. Click to enter a new one"),
        ),
        _ if busy => (
            "Overleaf: syncing…",
            "Sending your edits and getting your co-authors’".into(),
        ),
        None => ("Overleaf", sync_now),
        Some(State::Synced) => ("Overleaf: synced", sync_now),
        Some(State::Offline) => (
            "Overleaf: offline",
            "Your edits are saved here and go to Overleaf once you are online".into(),
        ),
        Some(State::TooManyRequests) => (
            "Overleaf: waiting",
            "Overleaf asked for a pause. Your edits are saved here".into(),
        ),
        Some(State::Later(why)) => ("Overleaf: waiting", why.clone()),
        Some(State::Failed(why)) => ("Overleaf: not synced", format!("{why}. Click to try again")),
    }
}

impl Workspace {
    /// Sync this project from now on, if it is one of Overleaf's.
    pub(super) fn start_overleaf(&mut self, cx: &mut Context<Self>) {
        if !self.root.join(".git").is_dir() {
            return;
        }
        let root = self.root.clone();
        let found = cx.background_executor().spawn(async move {
            let git = Git::find();
            match git {
                Ok(g) => sync::is_project(&g, &root).then(|| Arc::new(g)).ok_or(None),
                Err(why) => Err(Some(why).filter(|_| mentions_overleaf(&root))),
            }
        });
        self._overleaf = cx.spawn(async move |this, cx| {
            match found.await {
                Ok(git) => {
                    let begun = this.update(cx, |this, cx| {
                        this.overleaf = Some(Overleaf::new(git));
                        for d in &this.tabs {
                            d.update(cx, |d, _| d.shared = true);
                        }
                    });
                    if begun.is_err() {
                        return;
                    }
                }
                Err(Some(why)) => {
                    let _ = this.update(cx, |this, cx| {
                        this.status = why;
                        cx.notify();
                    });
                    return;
                }
                Err(None) => return,
            }
            loop {
                if this.update(cx, |this, cx| this.overleaf_tick(cx)).is_err() {
                    return;
                }
                cx.background_executor().timer(Duration::from_secs(1)).await;
            }
        });
    }

    fn overleaf_tick(&mut self, cx: &mut Context<Self>) {
        let Some(o) = self.overleaf.as_ref().filter(|o| !o.busy) else {
            return;
        };
        let pending = self
            .last_edit(cx)
            .filter(|at| o.began.is_none_or(|b| *at > b))
            .map(|at| at.elapsed());
        let since = o.began.map(|b| b.elapsed());
        if o.asked || due(o.state.as_ref(), since, pending, o.fewer) {
            self.overleaf_sync(cx);
        }
    }

    fn last_edit(&self, cx: &App) -> Option<Instant> {
        self.tabs.iter().map(|d| d.read(cx).edited_at).max()
    }

    /// Sync as soon as no sync is under way.
    pub(super) fn overleaf_now(&mut self, cx: &mut Context<Self>) {
        if let Some(o) = self.overleaf.as_mut() {
            o.asked = true;
            if !o.busy {
                self.overleaf_sync(cx);
            }
        }
    }

    fn overleaf_sync(&mut self, cx: &mut Context<Self>) {
        self.save_all(cx);
        let root = self.root.clone();
        let Some(o) = self.overleaf.as_mut() else {
            return;
        };
        (o.busy, o.asked, o.began) = (true, false, Some(Instant::now()));
        let (git, answers) = (o.git.clone(), o.answers.clone());
        let (tx, rx) = futures::channel::oneshot::channel();
        // a thread of its own: it may wait for the network for minutes, and goes on when the
        // window closes
        std::thread::spawn(move || {
            let _ = tx.send(sync::sync(&git, &root, &answers));
        });
        cx.spawn(async move |this, cx| {
            let round = rx.await;
            let _ = this.update(cx, |this, cx| {
                this.overleaf_done(
                    round.unwrap_or(Round {
                        received: vec![],
                        held: vec![],
                        sent: false,
                        state: State::Failed("The sync stopped unexpectedly".into()),
                    }),
                    cx,
                )
            });
        })
        .detach();
        cx.notify();
    }

    fn overleaf_done(&mut self, round: Round, cx: &mut Context<Self>) {
        let Some(o) = self.overleaf.as_mut() else {
            return;
        };
        o.busy = false;
        o.fewer = match (&round.state, &o.state) {
            (State::TooManyRequests, Some(State::TooManyRequests)) => (o.fewer * 2).min(FEWEST),
            _ => FEWER,
        };
        match &round.state {
            State::Synced => o.answers.clear(),
            State::Clash(questions) if questions.is_empty() => o.answers.clear(),
            _ => {}
        }
        o.state = Some(round.state);
        o.held = round.held;
        // an open file takes its own change in; the pages made from any other need a full run
        let open: Vec<String> = self.tabs.iter().map(|d| d.read(cx).path.clone()).collect();
        if round.received.iter().any(|f| !open.contains(f)) {
            self.resources.lock().unwrap().forget_images();
            for d in &self.tabs {
                d.update(cx, |d, cx| d.relayout(cx));
            }
        }
        cx.notify();
    }

    /// The window is closing or the app quitting: what was not sent yet goes now. Whether there is
    /// something to wait for.
    pub fn finish_overleaf(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(o) = &self.overleaf else {
            return false;
        };
        let unsent = self
            .last_edit(cx)
            .is_some_and(|at| o.began.is_none_or(|b| at > b));
        if !o.busy && unsent && matches!(o.state, Some(State::Synced) | None) {
            self.overleaf_sync(cx);
        }
        self.overleaf.as_ref().is_some_and(|o| o.busy)
    }

    /// How the project stands with Overleaf, in the status bar.
    pub(super) fn overleaf_button(&self, cx: &mut Context<Self>) -> Option<Button> {
        let o = self.overleaf.as_ref()?;
        let (mut label, mut tip) = words(o.state.as_ref(), o.busy);
        if !o.held.is_empty() {
            tip += &clip(&format!(". Not sent: {}", o.held.join(", ")), 300);
        }
        if self.tabs.iter().any(|d| d.read(cx).conflict.is_some()) {
            label = "Overleaf: your choice needed";
        }
        Some(
            Button::new("overleaf")
                .debug_selector(|| "overleaf".into())
                .label(label)
                .ghost()
                .xsmall()
                .tooltip(tip)
                .on_click(cx.listener(|this, _, window, cx| {
                    let state = this.overleaf.as_ref().and_then(|o| o.state.clone());
                    match state {
                        Some(State::NoToken | State::TokenRefused(_)) => {
                            this.overleaf_token(window, cx)
                        }
                        _ => this.overleaf_now(cx),
                    }
                })),
        )
    }

    /// Ask for the access token.
    fn overleaf_token(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(git) = self.overleaf.as_ref().map(|o| o.git.clone()) else {
            return;
        };
        let token = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("olp_…")
        });
        let field = token.clone();
        let ws = cx.entity().downgrade();
        let ok: Rc<dyn Fn(&mut Window, &mut App)> = Rc::new(move |window, cx| {
            let typed = field.read(cx).value().to_string();
            match git.store_token(&typed) {
                Ok(()) => {
                    window.close_dialog(cx);
                    let _ = ws.update(cx, |this, cx| this.overleaf_now(cx));
                }
                Err(why) => {
                    drop(window.prompt(PromptLevel::Warning, &why, None, &["OK"], cx));
                }
            }
        });
        let enter = ok.clone();
        self._dialog_subs =
            vec![
                cx.subscribe_in(&token, window, move |_, _, ev: &InputEvent, window, cx| {
                    if matches!(ev, InputEvent::PressEnter { .. }) {
                        enter(window, cx);
                    }
                }),
            ];
        let first = std::cell::Cell::new(true);
        window.open_dialog(cx, move |dialog, window, cx| {
            if first.replace(false) {
                token.focus_handle(cx).focus(window, cx);
            }
            let ok = ok.clone();
            dialog
                .title("Overleaf access token")
                .w(px(420.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(div().text_sm().child(crate::ui::overleaf::TOKEN_HELP))
                        .child(Input::new(&token)),
                )
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("token-cancel")
                                .label("Cancel")
                                .outline()
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("token-ok")
                                .label("Save")
                                .primary()
                                .on_click(move |_, window, cx| ok(window, cx)),
                        ),
                )
        });
    }

    /// The first question the user has not answered.
    fn overleaf_question(&self) -> Option<(Question, usize)> {
        let o = self.overleaf.as_ref().filter(|o| !o.busy)?;
        let Some(State::Clash(all)) = &o.state else {
            return None;
        };
        let open: Vec<&Question> = all
            .iter()
            .filter(|q| !o.answers.iter().any(|(a, _)| a == *q))
            .collect();
        Some(((*open.first()?).clone(), open.len()))
    }

    fn overleaf_answer(&mut self, q: Question, choice: Choice, cx: &mut Context<Self>) {
        if let Some(o) = self.overleaf.as_mut() {
            o.answers.push((q, choice));
        }
        if self.overleaf_question().is_none() {
            self.overleaf_now(cx);
        }
        cx.notify();
    }

    /// A notice over the pages when a co-author changed what was changed here too: both versions,
    /// and a button for each.
    pub(super) fn render_overleaf(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (q, left) = self.overleaf_question()?;
        let theme = cx.theme().clone();
        let (what, mine, theirs) = match &q.what {
            What::Lines(c) => (
                format!(
                    "You and a co-author changed the same lines of {} (line {}).",
                    q.path,
                    c.line + 1
                ),
                Some(c.mine.clone()),
                Some(c.theirs.clone()),
            ),
            What::File { mine, theirs } => (
                format!("You and a co-author both changed {}.", q.path),
                mine.as_ref().map(|b| shown(b)),
                theirs.as_ref().map(|b| shown(b)),
            ),
        };
        let both = mine.is_some() && theirs.is_some();
        let version = |id: &'static str, title: &'static str, text: Option<String>| {
            let text = match text {
                None => "(file deleted)".to_string(),
                Some(t) if t.trim().is_empty() => "(deleted)".to_string(),
                Some(t) => clip(t.trim_end(), 4000),
            };
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(title),
                )
                .child(
                    div()
                        .id(id)
                        .max_h(px(180.0))
                        .overflow_y_scroll()
                        .p_2()
                        .rounded_md()
                        .border_1()
                        .border_color(theme.border)
                        .text_sm()
                        .child(text),
                )
        };
        let button =
            |id: &'static str, label: &'static str, choice: Choice, cx: &mut Context<Self>| {
                let q = q.clone();
                Button::new(id)
                    .debug_selector(move || id.into())
                    .label(label)
                    .outline()
                    .small()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.overleaf_answer(q.clone(), choice, cx)
                    }))
            };
        let more = (left > 1).then(|| format!("{} more after this", left - 1));
        Some(
            div()
                .absolute()
                .top_2()
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .id("overleaf-clash")
                        .occlude()
                        .w(px(720.0))
                        .max_w_full()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .p_3()
                        .rounded_lg()
                        .border_1()
                        .border_color(theme.warning)
                        .bg(theme.popover)
                        .text_color(theme.popover_foreground)
                        .shadow_lg()
                        .child(div().text_sm().child(what))
                        .child(
                            div()
                                .flex()
                                .gap_3()
                                .child(version("clash-mine", "Yours", mine))
                                .child(version("clash-theirs", "Your co-author’s", theirs)),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(button("keep-mine", "Keep mine", Choice::Mine, cx))
                                .child(button("keep-theirs", "Keep theirs", Choice::Theirs, cx))
                                .when(both, |d| {
                                    d.child(button("keep-both", "Keep both", Choice::Both, cx))
                                })
                                .children(more.map(|m| {
                                    div().text_xs().text_color(theme.muted_foreground).child(m)
                                })),
                        ),
                )
                .into_any_element(),
        )
    }
}

impl Overleaf {
    fn new(git: Arc<Git>) -> Self {
        Self {
            git,
            state: None,
            busy: false,
            began: None,
            asked: false,
            fewer: FEWER,
            answers: vec![],
            held: vec![],
        }
    }
}

/// A file's content as the notice shows it.
fn shown(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(t) => t.to_string(),
        Err(_) => format!("(a file of {} kB)", bytes.len().div_ceil(1024)),
    }
}

/// Whether the folder was cloned from Overleaf, as far as can be told without git.
fn mentions_overleaf(root: &Path) -> bool {
    std::fs::read_to_string(root.join(".git/config")).is_ok_and(|c| c.contains("git.overleaf.com"))
}

#[cfg(test)]
mod tests {
    use super::{FEWER, due};
    use crate::sync::State;
    use std::time::Duration;

    #[test]
    fn syncs_after_a_pause_and_now_and_then() {
        let s = Duration::from_secs;
        let ok = Some(&State::Synced);
        assert!(
            due(None, None, None, FEWER),
            "at once when the project opens"
        );
        assert!(!due(ok, Some(s(60)), None, FEWER), "nothing edited");
        assert!(
            due(ok, Some(s(180)), None, FEWER),
            "a co-author may have written"
        );
        assert!(!due(ok, Some(s(60)), Some(s(2)), FEWER), "still typing");
        assert!(due(ok, Some(s(60)), Some(s(11)), FEWER));
        assert!(
            !due(ok, Some(s(20)), Some(s(11)), FEWER),
            "too soon after the last"
        );
        let clash = State::Clash(vec![]);
        assert!(
            !due(Some(&clash), Some(s(9999)), Some(s(99)), FEWER),
            "the user's turn"
        );
        let fewer = Some(&State::TooManyRequests);
        assert!(!due(fewer, Some(s(200)), Some(s(11)), s(240)));
        assert!(due(fewer, Some(s(241)), None, s(240)));
    }
}

/// A window on a project whose Overleaf is a folder here, and a co-author working in another.
#[cfg(all(test, unix))]
mod e2e {
    use super::super::Workspace;
    use crate::sync::{Choice, State};
    use crate::ui::settings::AppSettings;
    use gpui_kit::{AnyWindowHandle, AppContext, Entity, TestAppContext, WindowOptions};
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::time::{Duration, Instant};

    const ID: &str = "0123456789abcdef01234567";
    const PAPER: &str = "Intro, first line.\n\nMethods, a line.\n\nResults, a line.\n\nThe end.\n";

    fn git(dir: &Path, args: &[&str]) -> String {
        let o = Command::new("git")
            .current_dir(dir)
            .args(["-c", "user.name=T", "-c", "user.email=t@example.invalid"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            o.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).into_owned()
    }

    struct Desk {
        dir: PathBuf,
        ws: Entity<Workspace>,
        window: AnyWindowHandle,
    }

    impl Desk {
        fn open(name: &str, cx: &mut TestAppContext) -> Self {
            let dir =
                std::env::temp_dir().join(format!("rtd-overleaf-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            git(&dir, &["init", "-q", "--bare", "-b", "main", "server"]);
            git(&dir, &["clone", "-q", "server", "theirs"]);
            let theirs = dir.join("theirs");
            git(&theirs, &["checkout", "-q", "-b", "main"]);
            std::fs::write(theirs.join("paper.txt"), PAPER).unwrap();
            git(&theirs, &["add", "."]);
            git(&theirs, &["commit", "-qm", "start"]);
            git(&theirs, &["push", "-q", "-u", "origin", "main"]);
            git(&dir, &["clone", "-q", "server", "mine"]);
            let mine = dir.join("mine");
            let url = format!("https://git@git.overleaf.com/{ID}");
            git(&mine, &["remote", "set-url", "origin", &url]);
            let instead = format!("url.{}.insteadOf", dir.join("server").display());
            git(&mine, &["config", &instead, &url]);
            cx.executor().allow_parking();
            cx.update(|cx| {
                gpui_kit::init(cx);
                cx.set_global(AppSettings::default());
            });
            let (window, ws) = cx
                .update(|cx| {
                    gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                        cx.new(|cx| Workspace::new(mine, Some("paper.txt".into()), window, cx))
                    })
                })
                .unwrap();
            let d = Self { dir, ws, window };
            d.until(cx, "the first sync", |ws| {
                ws.overleaf
                    .as_ref()
                    .is_some_and(|o| !o.busy && o.state.is_some())
            });
            d
        }

        fn until(&self, cx: &mut TestAppContext, what: &str, done: impl Fn(&Workspace) -> bool) {
            let end = Instant::now() + Duration::from_secs(60);
            loop {
                cx.run_until_parked();
                if cx.read(|cx| done(self.ws.read(cx))) {
                    return;
                }
                let state = cx.read(|cx| {
                    let o = self.ws.read(cx).overleaf.as_ref();
                    o.map(|o| (o.busy, o.state.clone()))
                });
                assert!(
                    Instant::now() < end,
                    "timed out waiting for {what}: {state:?}"
                );
                std::thread::sleep(Duration::from_millis(5));
                cx.executor().advance_clock(Duration::from_millis(300));
            }
        }

        fn start_sync(&self, cx: &mut TestAppContext) {
            self.ws.update(cx, |ws, cx| ws.overleaf_now(cx));
        }

        /// A sync asked for and done, and what it changed taken in by the window.
        fn sync(&self, cx: &mut TestAppContext) {
            self.start_sync(cx);
            self.until(cx, "the sync", |ws| {
                ws.overleaf.as_ref().is_some_and(|o| !o.busy && !o.asked)
            });
            for _ in 0..4 {
                cx.executor().advance_clock(Duration::from_millis(300));
                cx.run_until_parked();
            }
        }

        fn text(&self, cx: &mut TestAppContext) -> String {
            cx.read(|cx| self.ws.read(cx).tabs[0].read(cx).source.clone())
        }

        fn state(&self, cx: &mut TestAppContext) -> State {
            cx.read(|cx| {
                self.ws
                    .read(cx)
                    .overleaf
                    .as_ref()
                    .unwrap()
                    .state
                    .clone()
                    .unwrap()
            })
        }

        /// `new` typed before `at`, without saving.
        fn type_before(&self, at: &str, new: &str, cx: &mut TestAppContext) {
            let doc = cx.read(|cx| self.ws.read(cx).tabs[0].clone());
            doc.update(cx, |d, cx| d.type_before(at, new, cx));
        }

        fn undo(&self, cx: &mut TestAppContext) {
            let doc = cx.read(|cx| self.ws.read(cx).tabs[0].clone());
            cx.update_window(self.window, |_, window, cx| {
                doc.update(cx, |d, cx| d.undo(window, cx))
            })
            .unwrap();
            cx.run_until_parked();
        }

        /// The co-author gets what is new, changes `from` to `to`, and sends it.
        fn they_change(&self, from: &str, to: &str) {
            let theirs = self.dir.join("theirs");
            loop {
                git(&theirs, &["fetch", "-q"]);
                git(&theirs, &["reset", "-q", "--hard", "origin/main"]);
                let file = theirs.join("paper.txt");
                let text = std::fs::read_to_string(&file).unwrap();
                assert!(text.contains(from), "{from:?} in {text:?}");
                std::fs::write(&file, text.replacen(from, to, 1)).unwrap();
                git(&theirs, &["commit", "-qam", "theirs"]);
                // again when the window's sync was faster
                let mut push = Command::new("git");
                push.current_dir(&theirs).args(["push", "-q"]);
                if push.output().unwrap().status.success() {
                    return;
                }
            }
        }

        fn on_overleaf(&self) -> String {
            git(&self.dir.join("server"), &["show", "main:paper.txt"])
        }

        /// What the window itself asks about (typed while the co-author's text came in): both kept.
        fn settle_window(&self, cx: &mut TestAppContext) {
            let doc = cx.read(|cx| self.ws.read(cx).tabs[0].clone());
            doc.update(cx, |d, cx| d.resolve_conflict(Choice::Both, cx));
        }

        fn answer_all(&self, choice: Choice, cx: &mut TestAppContext) {
            while let Some((q, _)) = cx.read(|cx| self.ws.read(cx).overleaf_question()) {
                self.ws
                    .update(cx, |ws, cx| ws.overleaf_answer(q, choice, cx));
                self.until(cx, "the answer taken", |ws| {
                    ws.overleaf.as_ref().is_some_and(|o| !o.busy)
                });
            }
        }
    }

    impl Drop for Desk {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[gpui_kit::test]
    fn both_write_and_undo_takes_back_only_ours(cx: &mut TestAppContext) {
        let d = Desk::open("both", cx);
        d.type_before("Intro", "Mine. ", cx);
        d.they_change("Results, a line.", "Results, THEIRS.");
        d.start_sync(cx);
        // typed on while it runs
        d.type_before("The end", "Later. ", cx);
        d.sync(cx);
        d.sync(cx);
        let want =
            "Mine. Intro, first line.\n\nMethods, a line.\n\nResults, THEIRS.\n\nLater. The end.\n";
        let conflict = cx.read(|cx| d.ws.read(cx).tabs[0].read(cx).conflict.clone());
        assert_eq!(conflict, None, "{:?}", d.state(cx));
        assert_eq!(
            d.text(cx),
            want,
            "{:?}\non Overleaf: {}",
            d.state(cx),
            d.on_overleaf()
        );
        assert_eq!(d.on_overleaf(), want);
        assert_eq!(d.state(cx), State::Synced);
        d.undo(cx);
        d.undo(cx);
        let text = d.text(cx);
        assert!(
            text.contains("THEIRS") && !text.contains("Mine") && !text.contains("Later"),
            "{text}"
        );
    }

    #[gpui_kit::test]
    fn the_same_line_is_asked_about(cx: &mut TestAppContext) {
        let d = Desk::open("same", cx);
        d.type_before("Methods", "Mine. ", cx);
        d.they_change("Methods, a line.", "Methods, THEIRS.");
        d.sync(cx);
        assert!(matches!(d.state(cx), State::Clash(_)), "{:?}", d.state(cx));
        assert!(
            d.text(cx).contains("Mine. Methods, a line."),
            "ours stays on the page"
        );
        assert!(!d.on_overleaf().contains("Mine"), "nothing sent");
        // more is typed elsewhere before the answer
        d.type_before("The end", "Later. ", cx);
        d.answer_all(Choice::Both, cx);
        d.sync(cx);
        assert_eq!(d.state(cx), State::Synced);
        let text = d.text(cx);
        for w in ["Mine. Methods", "THEIRS", "Later. The end"] {
            assert!(text.contains(w), "{w} in {text}");
        }
        assert_eq!(d.on_overleaf(), text);
    }

    /// Both write in the same places at random, syncs starting and ending anywhere between: every
    /// word is in the paper at the end, here and on Overleaf.
    #[gpui_kit::test]
    fn no_word_is_lost(cx: &mut TestAppContext) {
        let rounds = std::env::var("RTD_ROUNDS").map_or(25, |n| n.parse().unwrap());
        let d = Desk::open("words", cx);
        let places = ["Intro", "Methods", "Results", "The end"];
        let mut seed = std::env::var("RTD_SEED").map_or(12345u64, |n| n.parse().unwrap());
        let mut random = |n: u64| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) % n
        };
        let mut words = vec![];
        for i in 0..rounds {
            let place = places[random(4) as usize];
            if random(3) > 0 {
                words.push(format!("mine{i}x"));
                d.type_before(place, &format!("mine{i}x "), cx);
            }
            if random(3) == 0 {
                d.start_sync(cx);
            }
            if random(3) == 0 {
                let place = places[random(4) as usize];
                words.push(format!("theirs{i}x"));
                d.they_change(place, &format!("theirs{i}x {place}"));
            }
            match random(4) {
                0 => d.sync(cx),
                1 => d.answer_all(Choice::Both, cx),
                2 => {
                    cx.executor().advance_clock(Duration::from_millis(300));
                    cx.run_until_parked();
                }
                _ => {}
            }
            d.settle_window(cx);
        }
        for _ in 0..6 {
            d.sync(cx);
            d.settle_window(cx);
            d.answer_all(Choice::Both, cx);
        }
        assert_eq!(d.state(cx), State::Synced);
        let text = d.text(cx);
        assert_eq!(d.on_overleaf(), text);
        let lost: Vec<&String> = words.iter().filter(|w| !text.contains(*w)).collect();
        assert!(lost.is_empty(), "{lost:?} of {} in {text}", words.len());
        println!("{} words", words.len());
    }
}
