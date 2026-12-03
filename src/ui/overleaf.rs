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
    if cx.active_window().is_none() {
        projects::show_welcome(cx);
    }
    let Some(w) = cx.active_window().or_else(|| cx.windows().first().copied()) else {
        return;
    };
    let _ = w.update(cx, |_, window, cx| ask(window, cx));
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
        let ok = ok.clone();
        let name = |s: &'static str| div().text_xs().child(s);
        dialog
            .title("Open from Overleaf")
            .w(px(460.0))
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
