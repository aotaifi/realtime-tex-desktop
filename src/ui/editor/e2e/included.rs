// Text of the files a main file brings in, clicked on its pages.
use super::*;
use crate::document::glyphmap;
use crate::ui::workspace::Workspace;
use gpui_kit::{Modifiers, MouseButton, Pixels, Point, point, px, size};

/// A main file with a sentence of its own that brings in three files; the first two run together
/// (no blank line between them), the third stands apart.
const MAIN: &str = "\\documentclass{article}\n\\begin{document}\n\\tableofcontents\n\nThe main file has a sentence of its own.\n\n\\input{one}\n\\input{two}\n\n\\input{parts/three}\n\\end{document}\n";
const ONE: &str = "The first file tells of zebras on a wide plain.\n";
const TWO: &str = "The second file tells of \\emph{giraffes} and their long necks, in a paragraph that goes on for more than a line of the page, so it wraps.\n";
const THREE: &str = "\\section{Fishes of the deep sea}\n\nThe third file tells of fish\\footnote{A note on their bright fins.} and of\n\\[ a + b = c \\]\n\nThe same words stand here twice.\n\nThe same words stand here twice.\n";

fn project(name: &str) -> PathBuf {
    let dir = scratch(name, MAIN);
    std::fs::create_dir_all(dir.join("parts")).unwrap();
    for (f, text) in [("one", ONE), ("two", TWO), ("parts/three", THREE)] {
        std::fs::write(dir.join(format!("{f}.tex")), text).unwrap();
    }
    dir
}

type Ws = Entity<Workspace>;

fn open_ws(cx: &mut TestAppContext, dir: PathBuf, source: bool) -> (Ws, &mut VisualTestContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_global(AppSettings::default());
    });
    engine::configure("", "/Library/TeX/texbin");
    let (ws, cx) = cx.add_window_view(|window: &mut Window, cx| {
        Workspace::new(dir, Some("main.tex".into()), window, cx)
    });
    cx.simulate_resize(size(px(1800.0), px(1400.0)));
    let doc = shown(cx, &ws);
    doc.update_in(cx, |d, window, cx| d.set_source_mode(source, window, cx));
    drawn(cx, &doc);
    (ws, cx)
}

fn shown(cx: &mut VisualTestContext, ws: &Ws) -> Entity<Doc> {
    cx.read(|cx| ws.read(cx).open_doc().unwrap())
}

/// Typeset, its units known and its pages on screen.
fn drawn(cx: &mut VisualTestContext, doc: &Entity<Doc>) {
    wait(cx, doc, "the pages", |d| {
        let v = d.page_bounds.take();
        d.page_bounds.set(v.clone());
        !v.is_empty() && !d.units.is_empty()
    });
    calm(cx, doc);
    wait(cx, doc, "the units", |d| !d.units.is_empty());
}

/// Where the first `word` after `before` is on screen.
fn spot(cx: &mut VisualTestContext, doc: &Entity<Doc>, before: &str, word: &str) -> Point<Pixels> {
    cx.read(|cx| {
        let d = doc.read(cx);
        let bounds = d.page_bounds.take();
        d.page_bounds.set(bounds.clone());
        for (&page, dl) in &d.preview.pages {
            let rows: Vec<_> = (0..dl.lines.len())
                .map(|line| crate::render::Row {
                    dl: dl.clone(),
                    line,
                    dx: 0.0,
                    dy: 0.0,
                })
                .collect();
            let gt = glyphmap::glyph_text_of(&rows.iter().collect::<Vec<_>>());
            let text: String = gt.text.iter().collect();
            let Some(at) = text.find(before) else {
                continue;
            };
            let at = at + text[at..].find(word).unwrap() + word.len() / 2;
            let i = text[..at].chars().count();
            let [x, y, w, h] = glyphmap::char_boxes(&gt)[i].unwrap();
            let origin = bounds.iter().find(|b| b.0 == page).unwrap().1.origin;
            let at = |sp: f64| px(super::super::page_px(sp, d.zoom));
            return origin + point(at(x + w / 4.0), at(y - h / 4.0));
        }
        panic!("{before:?} is not on the pages")
    })
}

fn click(cx: &mut VisualTestContext, at: Point<Pixels>) {
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
}

/// What is on either side of the caret.
fn at_caret(cx: &mut VisualTestContext, doc: &Entity<Doc>) -> (String, String) {
    cx.read(|cx| {
        let d = doc.read(cx);
        let off = d.caret.as_ref().expect("a caret").off;
        let (a, b) = d.source.split_at(off);
        let a: Vec<char> = a.chars().rev().take(4).collect();
        (a.iter().rev().collect(), b.chars().take(4).collect())
    })
}

/// A click on text from an included file opens that file with the caret at the clicked word, and
/// typing changes only it, in Visual and in Source mode; text of the open file, the table of
/// contents and a page number open nothing.
/// `cargo test --release a_click_opens_the_file -- --ignored --nocapture`.
#[gpui_kit::test]
#[ignore]
fn a_click_opens_the_file_the_text_is_from(cx: &mut TestAppContext) {
    opens_and_types(cx, false);
}

#[gpui_kit::test]
#[ignore]
fn a_click_opens_the_file_beside_its_source(cx: &mut TestAppContext) {
    opens_and_types(cx, true);
}

fn opens_and_types(cx: &mut TestAppContext, source: bool) {
    let dir = project(if source {
        "included-source"
    } else {
        "included"
    });
    let (ws, cx) = open_ws(cx, dir.clone(), source);
    let main = shown(cx, &ws);
    for (before, word) in [
        ("The main file", "sentence"),
        ("Contents 1", "deep"),
        ("deep sea 1", "1"),
    ] {
        let at = spot(cx, &main, before, word);
        click(cx, at);
        let file = cx.read(|cx| ws.read(cx).shown_file(cx));
        assert_eq!(file.as_deref(), Some("main.tex"), "a click on {word}");
    }
    // somewhere down the pages, at a zoom of their own
    main.update_in(cx, |d, window, cx| {
        d.set_zoom(1.5, None, window, cx);
        d.scroll.set_offset(point(px(0.0), px(-150.0)));
        cx.notify();
    });
    cx.run_until_parked();
    let clicked = spot(cx, &main, "The second file", "necks");
    click(cx, clicked);
    let two = shown(cx, &ws);
    assert_eq!(cx.read(|cx| two.read(cx).path.clone()), "two.tex");
    assert_eq!(at_caret(cx, &two), ("g ne".into(), "cks,".into()));
    drawn(cx, &two);
    assert_eq!(at_caret(cx, &two), ("g ne".into(), "cks,".into()));
    // the pages as they were, the caret drawn at the word
    let word = spot(cx, &two, "The second file", "necks");
    assert!(
        (word.x - clicked.x).abs() < px(2.0) && (word.y - clicked.y).abs() < px(2.0),
        "clicked at {clicked:?}, now at {word:?}"
    );
    let caret = cx.read(|cx| {
        let d = two.read(cx);
        let b = d.caret_bounds.take();
        d.caret_bounds.set(b);
        b.expect("the caret drawn")
    });
    assert!(
        (caret.origin.x - word.x).abs() < px(8.0) && (caret.center().y - word.y).abs() < px(8.0),
        "the caret at {caret:?}, the word at {word:?}"
    );
    cx.simulate_input("xy");
    calm(cx, &two);
    cx.read(|cx| {
        assert!(two.read(cx).source.contains("long nexycks"));
        assert_eq!(main.read(cx).source, MAIN);
        assert_eq!(two.read(cx).source_mode, source);
    });
    // and shows on the pages
    spot(cx, &two, "The second file", "nexycks");
    two.update(cx, |d, cx| d.save(cx));
    for (f, text) in [("main", MAIN), ("one", ONE), ("parts/three", THREE)] {
        let now = std::fs::read_to_string(dir.join(format!("{f}.tex"))).unwrap();
        assert_eq!(now, text, "{f}.tex");
    }
    // the main file's pages have it too, and a click there still finds its word
    ws.update_in(cx, |ws, window, cx| ws.open("main.tex".into(), window, cx));
    files::shown(cx, &main, "nexycks");
    drawn(cx, &main);
    let at = spot(cx, &main, "The second file", "wraps");
    click(cx, at);
    assert_eq!(cx.read(|cx| ws.read(cx).shown_file(cx)).unwrap(), "two.tex");
    assert_eq!(at_caret(cx, &two), ("t wr".into(), "aps.".into()));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The caret does not go back to the clicked word when it was moved before the pages came in.
/// `cargo test --release a_click_meanwhile_stays -- --ignored --nocapture`.
#[gpui_kit::test]
#[ignore]
fn a_click_meanwhile_stays(cx: &mut TestAppContext) {
    let dir = project("included-moved");
    let (ws, cx) = open_ws(cx, dir.clone(), true);
    let main = shown(cx, &ws);
    let at = spot(cx, &main, "The third file", "fish");
    click(cx, at);
    let three = shown(cx, &ws);
    // the code editor beside the pages, clicked at its start
    three.update(cx, |d, cx| {
        assert!(d.preview.pages.is_empty(), "not typeset yet");
        assert!(d.arriving.is_some(), "waiting for the pages");
        d.code.update(cx, |s, cx| s.set_selected_range(3..3, cx));
    });
    cx.run_until_parked();
    assert!(cx.read(|cx| three.read(cx).arriving.is_none()));
    drawn(cx, &three);
    cx.read(|cx| assert_eq!(three.read(cx).caret.as_ref().map(|c| c.off), Some(3)));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Every kind of text leads to its own place: a paragraph that goes on into the next file, a
/// footnote, a formula (selected, as by a click on it), the second of two equal sentences; from
/// an included file, the main file's text too.
/// `cargo test --release every_text_leads_to_its_file -- --ignored --nocapture`.
#[gpui_kit::test]
#[ignore]
fn every_text_leads_to_its_file(cx: &mut TestAppContext) {
    let dir = project("included-all");
    let (ws, cx) = open_ws(cx, dir.clone(), false);
    let main = shown(cx, &ws);
    let second = THREE.rfind("same").unwrap() + 2;
    for (before, word, file, at) in [
        ("The first file", "zebras", "one.tex", ONE.find("ras on")),
        ("A note on", "bright", "parts/three.tex", THREE.find("ght")),
        (
            "wraps. 1 Fishes",
            "deep",
            "parts/three.tex",
            THREE.find("ep sea"),
        ),
        ("twice. The same", "same", "parts/three.tex", Some(second)),
    ] {
        ws.update_in(cx, |ws, window, cx| ws.open("main.tex".into(), window, cx));
        cx.run_until_parked();
        let p = spot(cx, &main, before, word);
        click(cx, p);
        let doc = shown(cx, &ws);
        cx.read(|cx| {
            let d = doc.read(cx);
            assert_eq!(d.path, file, "{word}");
            assert_eq!(d.caret.as_ref().map(|c| c.off), at, "{word}");
        });
    }
    ws.update_in(cx, |ws, window, cx| ws.open("main.tex".into(), window, cx));
    let p = spot(cx, &main, "a + b", "b");
    click(cx, p);
    let three = shown(cx, &ws);
    drawn(cx, &three);
    cx.read(|cx| {
        let d = three.read(cx);
        let start = d.selected.expect("the formula selected").0;
        assert!(d.source[start..].starts_with("\\["), "{start}");
        assert!(d.caret.is_none());
    });
    // from there, text of another included file, and of the main one
    let p = spot(cx, &three, "The second file", "wraps");
    click(cx, p);
    let two = shown(cx, &ws);
    assert_eq!(cx.read(|cx| two.read(cx).path.clone()), "two.tex");
    assert_eq!(at_caret(cx, &two), ("t wr".into(), "aps.".into()));
    drawn(cx, &two);
    let p = spot(cx, &two, "The main file", "sentence");
    click(cx, p);
    assert_eq!(at_caret(cx, &main), ("sent".into(), "ence".into()));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A file that another one brings in opens with its own text at the top of the view, in Visual and
/// in Source mode; one the reader has scrolled stays there.
/// `cargo test --release an_included_file_opens_at_its_text -- --ignored --nocapture`.
#[gpui_kit::test]
#[ignore]
fn an_included_file_opens_at_its_text(cx: &mut TestAppContext) {
    let dir = project("included-start");
    let long = MAIN.replace("\\input{one}", "\\newpage\n\\input{one}");
    std::fs::write(
        dir.join("main.tex"),
        long.replace("\\input{parts", "\\newpage\n\\input{parts"),
    )
    .unwrap();
    // pages after it, or the last one could not be scrolled up
    std::fs::write(
        dir.join("parts/three.tex"),
        format!("{THREE}\n\\newpage\nEnd.\n"),
    )
    .unwrap();
    let (ws, cx) = open_ws(cx, dir.clone(), false);
    let main = shown(cx, &ws);
    let top = |cx: &mut VisualTestContext, d: &Entity<Doc>| {
        cx.read(|cx| d.read(cx).scroll.bounds().origin.y)
    };
    for (source, file, before) in [
        (false, "parts/three.tex", "The third file"),
        (true, "two.tex", "The second file"),
    ] {
        ws.update_in(cx, |ws, window, cx| ws.open(file.into(), window, cx));
        let doc = shown(cx, &ws);
        doc.update_in(cx, |d, window, cx| d.set_source_mode(source, window, cx));
        drawn(cx, &doc);
        let y = spot(cx, &doc, before, "file").y - top(cx, &doc);
        assert!(y > px(0.0) && y < px(150.0), "{file}: its text at {y:?}");
        // scrolled by the reader, it stays through the next layout
        doc.update_in(cx, |d, window, cx| {
            d.scroll.set_offset(point(px(0.0), px(-7.0)));
            d.recompile(window, cx);
        });
        calm(cx, &doc);
        drawn(cx, &doc);
        let off = cx.read(|cx| doc.read(cx).scroll.offset().y);
        assert_eq!(off, px(-7.0), "{file}");
    }
    let off = cx.read(|cx| main.read(cx).scroll.offset().y);
    assert_eq!(off, px(0.0), "the main file begins at its first page");
    let _ = std::fs::remove_dir_all(&dir);
}
