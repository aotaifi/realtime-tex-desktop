// Opening a project from Overleaf: its link and the access token asked for, the project put in a
// folder the user picks, and its window opened (which keeps the two in step, ui/workspace/overleaf).
use crate::sync::{self, Git, State};
use crate::ui::{projects, welcome};
use gpui_kit::component::WindowExt;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::*;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// Where the token comes from and goes.
pub const TOKEN_HELP: &str = "Overleaf makes it in Account Settings › Git Integration. It is kept in your Keychain and used for nothing else.";

/// Ask for the project's link, in the window in front.
pub fn open_from(cx: &mut App) {
    // the window in front is still handling the menu’s command
    cx.defer(|cx| {
        if cx.active_window().is_none() {
            projects::show_welcome(cx);
        }
        let Some(w) = cx.active_window().or_else(|| cx.windows().first().copied()) else {
            return;
        };
        let _ = w.update(cx, |_, window, cx| ask(window, cx));
    });
}

pub fn ask(window: &mut Window, cx: &mut App) {
    let link =
        cx.new(|cx| InputState::new(window, cx).placeholder("https://www.overleaf.com/project/…"));
    let token = cx.new(|cx| {
        InputState::new(window, cx)
            .masked(true)
            .placeholder("Leave empty if you entered it before")
    });
    let ok: Rc<dyn Fn(&mut Window, &mut App)> = {
        let (link, token) = (link.clone(), token.clone());
        Rc::new(move |window, cx| {
            let pasted = link.read(cx).value().to_string();
            let token = token.read(cx).value().trim().to_string();
            let link = pasted.clone();
            // checked before anything is asked of Overleaf: the dialog stays, to correct it
            aside(
                move || {
                    sync::link(&link)?;
                    let git = Git::find()?;
                    if !token.is_empty() {
                        git.store_token(&token)?;
                    }
                    Ok(git)
                },
                move |git, window, cx| {
                    window.close_dialog(cx);
                    choose_folder(git, pasted, window, cx);
                },
                window,
                cx,
            );
        })
    };
    let first = std::cell::Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if first.replace(false) {
            link.focus_handle(cx).focus(window, cx);
        }
        let (ok, enter) = (ok.clone(), ok.clone());
        let name = |s: &'static str| div().text_xs().child(s);
        dialog
            .title("Open from Overleaf")
            .w(px(460.0))
            // Enter: the dialog closes itself when there is a folder to choose
            .on_ok(move |_, window, cx| {
                enter(window, cx);
                false
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(name("Project link"))
                    .child(Input::new(&link))
                    .child(name("Access token"))
                    .child(Input::new(&token))
                    .child(name(TOKEN_HELP)),
            )
            .footer(
                DialogFooter::new()
                    .child(
                        Button::new("overleaf-cancel")
                            .label("Cancel")
                            .outline()
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("overleaf-ok")
                            .label("Choose Folder…")
                            .primary()
                            .on_click(move |_, window, cx| ok(window, cx)),
                    ),
            )
    });
}

/// `work` done away from the window, which git can keep waiting; then `done`, or why not.
pub fn aside<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
    done: impl FnOnce(T, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let (tx, rx) = futures::channel::oneshot::channel();
    std::thread::spawn(move || {
        let _ = tx.send(work());
    });
    let window = window.window_handle();
    cx.spawn(async move |cx| {
        let Ok(got) = rx.await else { return };
        let _ = window.update(cx, |_, window, cx| match got {
            Ok(v) => done(v, window, cx),
            Err(why) => drop(window.prompt(PromptLevel::Warning, &why, None, &["OK"], cx)),
        });
    })
    .detach();
}

fn choose_folder(git: Git, pasted: String, window: &mut Window, cx: &mut App) {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    let documents = home.join("Documents");
    let start: &Path = if documents.is_dir() {
        &documents
    } else {
        &home
    };
    let rx = cx.prompt_for_new_path(start, Some("My paper"));
    let window = window.window_handle();
    cx.spawn(async move |cx| {
        let Ok(Ok(Some(folder))) = rx.await else {
            return;
        };
        let _ = window.update(cx, |_, window, cx| {
            window.push_notification(Notification::info("Getting the project from Overleaf…"), cx)
        });
        let (tx, done) = futures::channel::oneshot::channel();
        let to = folder.clone();
        // a thread of its own: a large project takes minutes
        std::thread::spawn(move || {
            let _ = tx.send(sync::clone(&git, &pasted, &to));
        });
        let got = done
            .await
            .unwrap_or_else(|_| Err(State::Failed("The download stopped unexpectedly".into())));
        cx.update(|cx| match got {
            Ok(()) => projects::open(&folder, cx),
            Err(state) => welcome::report(why_not(state), cx),
        });
    })
    .detach();
}

fn why_not(state: State) -> String {
    let why = match state {
        State::Offline => "there is no connection to Overleaf".into(),
        State::NoToken => "Overleaf needs your access token".into(),
        State::TokenRefused(why) => format!("Overleaf refused the access token ({why})"),
        State::TooManyRequests => "Overleaf asks to wait a few minutes".into(),
        State::Later(why) | State::Failed(why) => why,
        State::Synced | State::Clash(_) => "something unexpected happened".into(),
    };
    format!("Couldn’t open the project: {why}")
}

#[cfg(test)]
mod tests {
    use crate::ui::projects::OpenFromOverleaf;
    use gpui_kit::component::WindowExt;
    use gpui_kit::{
        AppContext, Context, IntoElement, Render, Styled, TestAppContext, VisualTestContext,
        Window, WindowOptions, div,
    };

    use std::time::{Duration, Instant};

    struct Empty;
    impl Render for Empty {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full()
        }
    }

    /// The menu’s command reaches the app while the window in front handles it. Enter does what
    /// the button does.
    #[gpui_kit::test]
    fn the_menu_asks_for_the_link(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        cx.update(gpui_kit::init);
        cx.update(|cx| {
            cx.on_action(|_: &OpenFromOverleaf, cx| super::open_from(cx));
        });
        let (window, _) = cx
            .update(|cx| {
                gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| cx.new(|_| Empty))
            })
            .unwrap();
        let _ = window.update(cx, |_, window, _| window.activate_window());
        let cx = &mut VisualTestContext::from_window(window, cx);
        let asks = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            cx.update(|window, cx| window.has_active_dialog(cx))
        };
        let until = |cx: &mut VisualTestContext, done: fn(&VisualTestContext) -> bool| {
            let end = Instant::now() + Duration::from_secs(20);
            while !done(cx) {
                assert!(Instant::now() < end);
                std::thread::sleep(Duration::from_millis(10));
                cx.run_until_parked();
            }
        };
        assert!(!asks(cx));
        cx.cx.update(|cx| cx.dispatch_action(&OpenFromOverleaf));
        assert!(asks(cx));
        cx.simulate_input("hello");
        cx.simulate_keystrokes("enter");
        until(cx, |cx| cx.has_pending_prompt());
        cx.simulate_prompt_answer("OK");
        assert!(asks(cx), "gone with what was typed");
        cx.simulate_keystrokes("secondary-a");
        cx.simulate_input("https://www.overleaf.com/project/0123456789abcdef01234567");
        cx.simulate_keystrokes("enter");
        until(cx, |cx| cx.did_prompt_for_new_path());
        assert!(!asks(cx));
    }
}
