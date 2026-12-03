// Switching to Source mode opens the code editor where the pages were being edited: `cargo test
// --release source_mode_opens_where_you_were -- --ignored --nocapture`.
use super::{calm, open, scratch};
use gpui_kit::{TestAppContext, point, px};

#[gpui_kit::test]
#[ignore]
fn source_mode_opens_where_you_were(cx: &mut TestAppContext) {
    let mut tex = String::from("\\documentclass{article}\n\\begin{document}\n");
    for i in 0..60 {
        tex.push_str(&format!(
            "Paragraph {i}: the quick brown fox jumps over the lazy dog.\n\n"
        ));
    }
    tex.push_str("\\end{document}\n");
    let (doc, cx) = open(cx, scratch("source-mode", &tex), "main.tex", 50);
    let code_at = |cx: &mut gpui_kit::VisualTestContext| {
        cx.read(|cx| {
            let d = doc.read(cx);
            let (r, scroll) = d
                .code
                .read_with(cx, |s, _| (s.selected_range(), s.scroll_offset().y));
            (r.start, scroll)
        })
    };
    let settle = |cx: &mut gpui_kit::VisualTestContext| {
        for _ in 0..5 {
            cx.run_until_parked();
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
    };

    // a block being edited: the code editor's caret is where the box's was, and is in view
    let start = cx.read(|cx| doc.read(cx).blocks[45].range.start);
    doc.update_in(cx, |d, window, cx| d.activate(45, 7, window, cx));
    doc.update_in(cx, |d, window, cx| d.set_source_mode(true, window, cx));
    settle(cx);
    let (at, scroll) = code_at(cx);
    assert_eq!(at, start + 7);
    assert!(scroll < px(0.0), "the editor scrolled to it ({scroll:?})");

    // back on the pages, scrolled with nothing being edited: the first block in view
    doc.update_in(cx, |d, window, cx| d.set_source_mode(false, window, cx));
    settle(cx);
    let pages_focused = doc.update_in(cx, |d, window, _| d.focus.is_focused(window));
    assert!(
        pages_focused,
        "the pages take focus back, so ⌘S and the other keys reach them"
    );
    doc.update_in(cx, |d, _, cx| {
        d.caret = None;
        d.scroll.set_offset(point(px(0.0), px(-4000.0)));
        cx.notify();
    });
    settle(cx);
    doc.update_in(cx, |d, window, cx| d.set_source_mode(true, window, cx));
    settle(cx);
    let (at, scroll) = code_at(cx);
    let first = cx.read(|cx| {
        let d = doc.read(cx);
        d.blocks.iter().position(|b| b.range.start == at)
    });
    assert!(
        first.is_some_and(|b| b > 5),
        "a block far down, not the top: {at}"
    );
    assert!(scroll < px(0.0), "the editor scrolled to it ({scroll:?})");
}

// Source mode shows the pages beside the source: the caret on them follows the code editor's
// cursor, and a click on them puts that cursor on the text clicked: `cargo test --release
// source_mode_previews_beside_the_source -- --ignored --nocapture`.
#[gpui_kit::test]
#[ignore]
fn source_mode_previews_beside_the_source(cx: &mut TestAppContext) {
    let mut tex = String::from("\\documentclass{article}\n\\begin{document}\n");
    for i in 0..60 {
        tex.push_str(&format!(
            "Paragraph {i}: the quick brown fox jumps over the lazy dog.\n\n"
        ));
    }
    tex.push_str("\\end{document}\n");
    let (doc, cx) = open(cx, scratch("source-preview", &tex), "main.tex", 50);
    let settle = |cx: &mut gpui_kit::VisualTestContext| {
        for _ in 0..5 {
            cx.run_until_parked();
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
    };
    let cursor = |cx: &mut gpui_kit::VisualTestContext| {
        cx.read(|cx| doc.read(cx).code.read_with(cx, |s, _| s.cursor()))
    };
    doc.update_in(cx, |d, window, cx| d.set_source_mode(true, window, cx));
    settle(cx);

    // the pages are drawn, right of the editor
    let first = cx.read(|cx| {
        let cell = &doc.read(cx).page_bounds;
        let v = cell.take();
        cell.set(v.clone());
        v
    });
    let width = cx.update(|window, _| window.viewport_size().width);
    assert!(
        first
            .iter()
            .any(|(_, b)| b.origin.x > width / 2.0 - px(40.0)),
        "pages in the right half: {first:?}"
    );

    // a click on a word of paragraph 3 puts the code cursor in it
    let (page, bbox, range) = cx.read(|cx| {
        let d = doc.read(cx);
        let b = d
            .blocks
            .iter()
            .find(|b| d.source[b.range.clone()].starts_with("Paragraph 3:"))
            .unwrap();
        (b.rows[0].page, b.rows[0].bbox, b.range.clone())
    });
    let origin = first.iter().find(|(n, _)| *n == page).unwrap().1.origin;
    let zoom = cx.read(|cx| doc.read(cx).zoom);
    let at = |sp: f64| px(super::super::page_px(sp, zoom));
    let x = origin.x + at((bbox[0] + bbox[2]) / 2.0);
    let y = origin.y + at((bbox[1] + bbox[3]) / 2.0);
    cx.simulate_click(point(x, y), Default::default());
    settle(cx);
    let c = cursor(cx);
    assert!(
        range.start < c && c < range.end,
        "cursor {c} in paragraph 3 ({range:?})"
    );
    assert_eq!(
        cx.read(|cx| doc.read(cx).caret.as_ref().map(|c| c.off)),
        Some(c)
    );

    // the cursor moved far down in the editor: the caret follows and the pages scroll to it
    let far = cx.read(|cx| {
        let d = doc.read(cx);
        d.source.find("Paragraph 55:").unwrap() + 4
    });
    doc.update_in(cx, |d, _, cx| {
        d.code
            .update(cx, |s, cx| s.set_selected_range(far..far, cx))
    });
    settle(cx);
    let (off, scroll) = cx.read(|cx| {
        let d = doc.read(cx);
        (d.caret.as_ref().map(|c| c.off), d.scroll.offset().y)
    });
    assert_eq!(off, Some(far));
    let (top, view) = cx.read(|cx| {
        let d = doc.read(cx);
        let b = d.blocks.iter().find(|b| b.range.contains(&far)).unwrap();
        let r = &b.rows[0];
        (
            d.page_y(r.page) + super::super::page_px(r.bbox[3], d.zoom),
            d.scroll.bounds().size.height,
        )
    });
    assert!(
        px(top) + scroll <= view && px(top) + scroll > px(0.0),
        "the pages scrolled to it: line at {top:?}, scroll {scroll:?}, view {view:?}"
    );
    assert!(
        cx.read(|cx| doc.read(cx).caret_bounds.get()).is_some(),
        "the caret is drawn"
    );
}

/// What `doc`'s code editor holds.
fn code(
    cx: &mut gpui_kit::VisualTestContext,
    doc: &gpui_kit::Entity<crate::ui::editor::Doc>,
) -> String {
    cx.read(|cx| doc.read(cx).code.read(cx).value().to_string())
}

// Source mode is edited on both sides: what is typed on the pages goes into the code editor and
// back, only the text typed differs, and ⌘Z takes all of it back in order: `cargo test --release
// source_mode_edits_on_both_sides -- --ignored --nocapture`.
#[gpui_kit::test]
#[ignore]
fn source_mode_edits_on_both_sides(cx: &mut TestAppContext) {
    use gpui_kit::EntityInputHandler;
    let mut tex = String::from("\\documentclass{article}\n\\begin{document}\n");
    for i in 0..60 {
        tex.push_str(&format!(
            "Paragraph {i}: the quick brown fox\njumps over the lazy dog.\n\n"
        ));
    }
    tex.push_str("\\end{document}\n");
    let (doc, cx) = open(cx, scratch("both-sides", &tex), "main.tex", 50);
    let source = |cx: &mut gpui_kit::VisualTestContext| cx.read(|cx| doc.read(cx).source.clone());
    doc.update_in(cx, |d, window, cx| d.set_source_mode(true, window, cx));
    calm(cx, &doc);

    // the pages: 200 characters in paragraph 50's second line, with a bracket the editor must
    // not close by itself
    let at = tex.find("Paragraph 50:").unwrap();
    let at = at + tex[at..].find("lazy").unwrap();
    doc.update_in(cx, |d, window, cx| {
        d.set_caret(at, cx);
        d.focus.focus(window, cx);
    });
    calm(cx, &doc);
    let scroll = cx.read(|cx| doc.read(cx).code.read(cx).scroll_offset().y);
    assert!(
        scroll < px(0.0),
        "the code scrolled to the caret on the pages"
    );
    let typed: String = "very (old and ".chars().cycle().take(200).collect();
    for ch in typed.chars() {
        doc.update_in(cx, |d, window, cx| {
            d.replace_text_in_range(None, &ch.to_string(), window, cx)
        });
        assert_eq!(code(cx, &doc), source(cx), "the code has each key as typed");
    }
    let want = format!("{}{typed}{}", &tex[..at], &tex[at..]);
    assert_eq!(source(cx), want, "only the text typed differs");
    let (cursor, caret) = cx.read(|cx| {
        let d = doc.read(cx);
        (d.code.read(cx).cursor(), d.caret.as_ref().unwrap().off)
    });
    assert_eq!((cursor, caret), (at + 200, at + 200));
    calm(cx, &doc);

    // the code editor: 200 characters in paragraph 3, through its own keys
    let at3 = want.find("Paragraph 3:").unwrap() + 4;
    doc.update_in(cx, |d, window, cx| {
        d.code.update(cx, |s, cx| {
            s.focus(window, cx);
            s.set_selected_range(at3..at3, cx);
        })
    });
    calm(cx, &doc);
    let typed3: String = "abc def ".chars().cycle().take(200).collect();
    cx.simulate_input(&typed3);
    calm(cx, &doc);
    let both = format!("{}{typed3}{}", &want[..at3], &want[at3..]);
    assert_eq!(code(cx, &doc), both);
    assert_eq!(source(cx), both, "the code typed is in the source");
    assert_eq!(
        cx.read(|cx| doc.read(cx).caret.as_ref().map(|c| c.off)),
        Some(at3 + 200),
        "the caret on the pages followed"
    );

    // ⌘Z in the code editor: first the code's typing, then what was typed on the pages
    let undo = |cx: &mut gpui_kit::VisualTestContext| {
        cx.update(|window, cx| {
            window.dispatch_action(Box::new(gpui_kit::component::input::Undo), cx)
        });
        cx.run_until_parked();
    };
    let mut seen = vec![];
    for _ in 0..400 {
        undo(cx);
        seen.push(source(cx));
        assert_eq!(code(cx, &doc), source(cx), "both sides after an undo");
        if seen.last() == Some(&tex) {
            break;
        }
    }
    assert!(seen.contains(&want), "the code's typing undone first");
    assert_eq!(source(cx), tex, "the file as it was, byte for byte");
    calm(cx, &doc);

    // a change on disk (git, another editor) leaves the code where it is scrolled to
    let before = cx.read(|cx| doc.read(cx).code.read(cx).scroll_offset().y);
    let dir = cx.read(|cx| doc.read(cx).root.clone());
    doc.update(cx, |d, cx| {
        d.dirty = true;
        d.save(cx);
    });
    let other = tex.replace("Paragraph 7:", "Paragraph seven:");
    std::fs::write(dir.join("main.tex"), &other).unwrap();
    doc.update_in(cx, |d, window, cx| d.check_disk(window, cx));
    calm(cx, &doc);
    assert_eq!(code(cx, &doc), other);
    let after = cx.read(|cx| doc.read(cx).code.read(cx).scroll_offset().y);
    assert_eq!(before, after, "the code stayed where it was");
    let _ = std::fs::remove_dir_all(&dir);
}

const MIXED: &str = "\\documentclass{article}\n\\begin{document}\nPara one: the quick brown fox\njumps over the lazy dog.\n\n\\begin{tabular}{|l|l|}\n\\hline\na & b \\\\\n\\hline\nc & d \\\\\n\\hline\n\\end{tabular}\n\nPara three ends it.\n\\end{document}\n";

/// `cargo test --release source_mode_keeps_text_whole -- --ignored --nocapture`.
#[gpui_kit::test]
#[ignore]
fn source_mode_keeps_text_whole(cx: &mut TestAppContext) {
    use crate::ui::editor::FormatOp;
    use gpui_kit::EntityInputHandler;
    let dir = scratch("whole", MIXED);
    let file = dir.join("main.tex");
    let (doc, cx) = open(cx, dir.clone(), "main.tex", 2);
    let source = |cx: &mut gpui_kit::VisualTestContext| cx.read(|cx| doc.read(cx).source.clone());
    let focus_code = |cx: &mut gpui_kit::VisualTestContext, r: std::ops::Range<usize>| {
        doc.update_in(cx, |d, window, cx| {
            d.code.update(cx, |s, cx| {
                s.focus(window, cx);
                s.set_selected_range(r, cx);
            })
        });
        cx.run_until_parked();
    };
    doc.update_in(cx, |d, window, cx| d.set_source_mode(true, window, cx));
    calm(cx, &doc);

    // an input method composing in the code while git changes the file: both, and once
    let at = MIXED.find("ends it").unwrap();
    focus_code(cx, at..at);
    doc.update_in(cx, |d, window, cx| {
        d.code.update(cx, |s, cx| {
            s.replace_and_mark_text_in_range(None, "ni", None, window, cx)
        })
    });
    let other = MIXED.replace("Para one:", "Para uno (git):");
    std::fs::write(&file, &other).unwrap();
    doc.update_in(cx, |d, window, cx| d.check_disk(window, cx));
    cx.run_until_parked();
    doc.update_in(cx, |d, window, cx| {
        d.code
            .update(cx, |s, cx| s.replace_text_in_range(None, "你", window, cx))
    });
    cx.run_until_parked();
    let want = other.replace("ends it", "你ends it");
    assert_eq!(source(cx), want);
    assert_eq!(code(cx, &doc), want);

    // what it left there unfinished is text too, also when the pages are edited next
    doc.update_in(cx, |d, window, cx| {
        d.code.update(cx, |s, cx| {
            s.replace_and_mark_text_in_range(None, "kanji", None, window, cx);
            s.unmark_text(window, cx);
        });
        d.type_before("quick", "Q", cx);
    });
    cx.run_until_parked();
    let want = want.replace("你", "你kanji").replace("quick", "Qquick");
    assert_eq!(source(cx), want);
    assert_eq!(code(cx, &doc), want);

    // a table panel open while its cell is edited in the code: the panel closes, the text stays
    calm(cx, &doc);
    doc.update_in(cx, |d, window, cx| {
        let ix = (0..d.blocks.len())
            .find(|&i| d.source[d.blocks[i].range.clone()].contains("tabular"))
            .unwrap();
        assert!(d.open_table(ix, window, cx));
    });
    let cell = source(cx).find("c & d").unwrap();
    focus_code(cx, cell + 1..cell + 1);
    cx.simulate_input("entral value");
    cx.run_until_parked();
    assert!(source(cx).contains("central value & d"), "{}", source(cx));
    assert!(cx.read(|cx| doc.read(cx).table.is_none()));

    // text selected in the code is what Bold makes bold
    calm(cx, &doc);
    let at = source(cx).find("brown fox").unwrap();
    focus_code(cx, at..at + 9);
    doc.update_in(cx, |d, window, cx| {
        d.format(FormatOp::Inline("textbf"), window, cx)
    });
    cx.run_until_parked();
    assert!(source(cx).contains("\\textbf{brown fox}"), "{}", source(cx));
    assert_eq!(code(cx, &doc), source(cx));

    // the file rewritten with other line ends
    doc.update(cx, |d, cx| d.save(cx));
    for text in [source(cx).replace('\n', "\r\n"), source(cx)] {
        std::fs::write(&file, &text).unwrap();
        doc.update_in(cx, |d, window, cx| d.check_disk(window, cx));
        cx.run_until_parked();
        assert_eq!(source(cx), text);
        assert_eq!(code(cx, &doc), text);
        assert!(!cx.read(|cx| doc.read(cx).dirty));
    }
    let _ = std::fs::remove_dir_all(&dir);
}
