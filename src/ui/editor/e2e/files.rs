// A document in several files: typing in one that the main file \input's, and one that changes
// while the main file is open.
use super::{calm, open, scratch};
use crate::document::glyphmap;
use crate::ui::editor::Doc;
use crate::ui::settings::AppSettings;
use crate::ui::workspace::Workspace;
use gpui_kit::component::Root;
use gpui_kit::{
    AppContext, Entity, Focusable, Pixels, Point, TestAppContext, VisualTestContext, point, px,
    size,
};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const PART: &str = "The first lamp in the hall is switched on at dusk.\n\nA second lamp follows ten minutes later, and both are bright.\n\nNobody remembers who chose the colour of the walls.\n";

fn two_files(name: &str) -> PathBuf {
    let main = "\\documentclass{article}\n\\begin{document}\nSome words of its own.\n\n\\section{Introduction}\n\\input{part}\n\\end{document}\n";
    let dir = scratch(name, main);
    std::fs::write(dir.join("part.tex"), PART).unwrap();
    dir
}

/// `word` on the pages within a while.
pub(super) fn shown(cx: &mut VisualTestContext, doc: &Entity<Doc>, word: &str) {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        // the clock of the watch on the disk is the test's
        cx.executor().advance_clock(Duration::from_millis(250));
        cx.run_until_parked();
        let there = cx.read(|cx| {
            let d = doc.read(cx);
            d.preview.pages.keys().any(|&n| {
                let (a, b, _) = d.preview.page_parts(n);
                let rows: Vec<_> = a.iter().chain(&b).collect();
                let text: String = glyphmap::glyph_text_of(&rows).text.iter().collect();
                text.contains(word)
            })
        });
        if there {
            return;
        }
        assert!(Instant::now() < end, "{word} is not on the pages");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[gpui_kit::test]
#[ignore]
fn keys_reach_an_included_file(cx: &mut TestAppContext) {
    let (doc, cx) = open(cx, two_files("keys"), "part.tex", 1);
    for (word, beside) in [("qaq", false), ("wbw", true), ("zcz", false)] {
        doc.update_in(cx, |d, window, cx| d.set_source_mode(beside, window, cx));
        calm(cx, &doc);
        doc.update_in(cx, |d, window, cx| {
            let off = d.source.find("lamp").unwrap();
            d.set_caret(off, cx);
            d.focus.focus(window, cx);
        });
        cx.run_until_parked();
        for c in word.chars() {
            cx.simulate_keystrokes(&c.to_string());
        }
        assert!(cx.read(|cx| doc.read(cx).source.contains(word)));
        shown(cx, &doc, word);
    }
}

/// Written by a co-author, in another tab or by another program.
#[gpui_kit::test]
#[ignore]
fn an_included_file_changes(cx: &mut TestAppContext) {
    let dir = two_files("included");
    let (doc, cx) = open(cx, dir.clone(), "main.tex", 1);
    for word in ["Qaqone", "Qaqtwo"] {
        std::fs::write(dir.join("part.tex"), PART.replacen("lamp", word, 1)).unwrap();
        shown(cx, &doc, word);
    }
}

impl Doc {
    /// Where `text`, at the start of a paragraph, is in the window.
    pub fn point_at(&self, text: &str) -> Option<Point<Pixels>> {
        let b = self
            .blocks
            .iter()
            .find(|b| self.source[b.range.clone()].starts_with(text))?;
        let r = b.rows.first()?;
        let v = self.page_bounds.take();
        self.page_bounds.set(v.clone());
        let origin = v.iter().find(|(n, _)| *n == r.page)?.1.origin;
        let at = |sp: f64| px(super::super::page_px(sp, self.zoom));
        Some(point(
            origin.x + at((r.bbox[0] + r.bbox[2]) / 2.0),
            origin.y + at((r.bbox[1] + r.bbox[3]) / 2.0),
        ))
    }
    pub fn at_rest(&self) -> bool {
        self.spans_pending == 0 && !self.compiling
    }
}

/// The whole window, a real click and keys.
#[gpui_kit::test]
#[ignore]
fn click_and_type(cx: &mut TestAppContext) {
    let dir = two_files("click");
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_global(AppSettings::default());
    });
    crate::engine::configure("", "/Library/TeX/texbin");
    let mut ws = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let w = cx.new(|cx| Workspace::new(dir.clone(), Some("part.tex".into()), window, cx));
        ws = Some(w.clone());
        Root::new(w, window, cx)
    });
    let ws = ws.unwrap();
    cx.simulate_resize(size(px(1460.0), px(1100.0)));
    let doc = cx.read(|cx| ws.read(cx).open_doc()).unwrap();
    for (word, beside) in [("qaq", false), ("wbw", true), ("zcz", false), ("xdx", true)] {
        doc.update_in(cx, |d, window, cx| d.set_source_mode(beside, window, cx));
        let end = Instant::now() + Duration::from_secs(40);
        let mut still = 0;
        while still < 20 {
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
            std::thread::sleep(Duration::from_millis(30));
            let ok = cx.read(|cx| {
                let d = doc.read(cx);
                d.at_rest() && d.point_at("Nobody").is_some()
            });
            still = if ok { still + 1 } else { 0 };
            assert!(Instant::now() < end);
        }
        let at = cx.read(|cx| doc.read(cx).point_at("Nobody")).unwrap();
        cx.simulate_click(at, Default::default());
        for _ in 0..3 {
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
        }
        let state = cx.update(|window, cx| {
            let d = doc.read(cx);
            (
                d.caret.as_ref().map(|c| c.off),
                d.focus.is_focused(window),
                d.code.focus_handle(cx).is_focused(window),
            )
        });
        for c in word.chars() {
            cx.simulate_keystrokes(&c.to_string());
        }
        let typed = cx.read(|cx| doc.read(cx).source.contains(word));
        println!("{word} beside {beside} at {at:?}: caret, page, code {state:?}, typed {typed}");
    }
}
