// A document in several files: typing in one that the main file \input's, and one that changes
// while the main file is open.
use super::{calm, open, scratch};
use crate::document::glyphmap;
use crate::ui::editor::Doc;
use gpui_kit::{Entity, TestAppContext, VisualTestContext};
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
fn shown(cx: &mut VisualTestContext, doc: &Entity<Doc>, word: &str) {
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
