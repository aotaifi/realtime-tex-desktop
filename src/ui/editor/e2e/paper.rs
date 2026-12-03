// Writing in a real paper, page and code side by side: `RTD_TYPE=/abs/copy/main.tex cargo test
// --release write_in_a_paper -- --ignored --nocapture` (use a copy).
use super::{calm, open, rtd_type, wait};
use crate::document::{caret, glyphmap};
use gpui_kit::{EntityInputHandler, TestAppContext};
use std::time::Instant;

#[gpui_kit::test]
#[ignore]
fn write_in_a_paper(cx: &mut TestAppContext) {
    let (root, main) = rtd_type();
    let file = root.join(&main);
    let before = std::fs::read_to_string(&file).unwrap();
    let (doc, cx) = open(cx, root, &main, 3);
    doc.update_in(cx, |d, window, cx| d.set_source_mode(true, window, cx));
    calm(cx, &doc);
    // every paragraph of running text: a word typed on the page before its second word
    let paragraphs: Vec<String> = cx.read(|cx| {
        let d = doc.read(cx);
        (0..d.blocks.len())
            .filter(|&b| d.is_text_block(b))
            .map(|b| d.source[d.blocks[b].range.clone()].to_string())
            .filter(|t| {
                caret::is_prose(t)
                    && !t.starts_with('\\')
                    && t.split(' ')
                        .take(3)
                        .all(|w| w.len() > 1 && w.chars().all(char::is_alphabetic))
            })
            .collect()
    });
    assert!(paragraphs.len() > 5, "{} paragraphs", paragraphs.len());
    let (mut live, mut full, mut times) = (0, 0, vec![]);
    for (n, p) in paragraphs.iter().enumerate() {
        // a full run after the last one is not this one's
        calm(cx, &doc);
        let word = format!("typed{n}x");
        let off =
            cx.read(|cx| doc.read(cx).source.find(p.as_str())).unwrap() + p.find(' ').unwrap() + 1;
        doc.update_in(cx, |d, window, cx| {
            d.set_caret(off, cx);
            d.focus.focus(window, cx);
            for ch in format!("{word} ").chars() {
                d.replace_text_in_range(None, &ch.to_string(), window, cx);
            }
        });
        let t = Instant::now();
        let slow = std::cell::Cell::new(false);
        wait(cx, &doc, &format!("{word} on the pages"), |d| {
            slow.set(slow.get() || d.compiling);
            d.spans_pending == 0
                && d.blocks.iter().any(|b| {
                    let rows: Vec<_> = b.rows.iter().map(|r| &r.row).collect();
                    let text: String = glyphmap::glyph_text_of(&rows).text.iter().collect();
                    text.contains(&word)
                })
        });
        if slow.get() {
            full += 1;
        } else {
            live += 1;
            times.push(t.elapsed());
        }
        let (source, code) = cx.read(|cx| {
            let d = doc.read(cx);
            (d.source.clone(), d.code.read(cx).value().to_string())
        });
        assert_eq!(source, code);
    }
    times.sort();
    println!(
        "{} paragraphs: {live} shown live (median {:?}), {full} after a full run",
        paragraphs.len(),
        times.get(times.len() / 2)
    );
    calm(cx, &doc);
    let status = cx.read(|cx| doc.read(cx).status.clone());
    assert!(!status.contains("LaTeX"), "{status}");
    // only the lines typed in changed, and only by what was typed
    doc.update(cx, |d, cx| d.save(cx));
    let after = std::fs::read_to_string(&file).unwrap();
    let mut changed = 0;
    let mut typed = 0;
    assert_eq!(before.lines().count(), after.lines().count());
    for (a, b) in before.lines().zip(after.lines()) {
        if a != b {
            changed += 1;
            let rest: Vec<&str> = b
                .split_inclusive(' ')
                .filter(|w| !(w.starts_with("typed") && w.ends_with("x ")))
                .collect();
            typed += b.matches("typed").count();
            assert_eq!(rest.concat(), a);
        }
    }
    println!(
        "{changed} of {} lines changed, {typed} words typed",
        before.lines().count()
    );
    assert_eq!(typed, paragraphs.len());
    // and all of it undone
    for _ in 0..10 * paragraphs.len() {
        doc.update_in(cx, |d, window, cx| d.undo(window, cx));
    }
    assert!(
        cx.read(|cx| doc.read(cx).source == before),
        "undone to the first byte"
    );
}
