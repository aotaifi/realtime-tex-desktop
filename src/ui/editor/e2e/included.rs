// Text of the files a main file brings in, clicked on its pages.
use super::*;
use crate::document::glyphmap;
use crate::ui::workspace::Workspace;
use gpui_kit::{
    Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Pixels, Point, point, px, size,
};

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
    open_main(cx, dir, "main.tex", source)
}

fn open_main<'a>(
    cx: &'a mut TestAppContext,
    dir: PathBuf,
    main: &str,
    source: bool,
) -> (Ws, &'a mut VisualTestContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_global(AppSettings::default());
    });
    engine::configure("", "/Library/TeX/texbin");
    let (ws, cx) = cx.add_window_view(|window: &mut Window, cx| {
        Workspace::new(dir, Some(main.into()), window, cx)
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
        for &page in d.preview.pages.keys() {
            let (mut rows, live, _) = d.preview.page_parts(page);
            rows.extend(live);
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
    // it comes with the pages
    wait(cx, doc, "the caret", |d| d.caret.is_some());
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
    // (LaTeX's first run has no table of contents yet)
    files::shown(cx, &main, "Contents 1");
    drawn(cx, &main);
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

fn to_main(cx: &mut VisualTestContext, ws: &Ws) {
    ws.update_in(cx, |ws, window, cx| ws.open("main.tex".into(), window, cx));
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

/// A double-click on another file's text: its second release comes to that file's tab, which had
/// been clicked elsewhere. What is typed goes in at the word, and replaces nothing.
/// `cargo test --release a_double_click_replaces_nothing -- --ignored --nocapture`.
#[gpui_kit::test]
#[ignore]
fn a_double_click_replaces_nothing(cx: &mut TestAppContext) {
    let dir = project("included-double");
    let (ws, cx) = open_ws(cx, dir.clone(), false);
    let main = shown(cx, &ws);
    let at = spot(cx, &main, "The second file", "necks");
    click(cx, at);
    let two = shown(cx, &ws);
    drawn(cx, &two);
    let at = spot(cx, &two, "The second file", "giraffes");
    click(cx, at);
    to_main(cx, &ws);
    let position = spot(cx, &main, "The second file", "wraps");
    for click_count in 1..=2 {
        cx.simulate_event(MouseDownEvent {
            button: MouseButton::Left,
            position,
            modifiers: Modifiers::default(),
            click_count,
            first_mouse: false,
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.simulate_event(MouseUpEvent {
            button: MouseButton::Left,
            position,
            modifiers: Modifiers::default(),
            click_count,
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
    }
    assert_eq!(shown(cx, &ws), two);
    cx.simulate_input("XX");
    let now = cx.read(|cx| two.read(cx).source.clone());
    assert_eq!(now, TWO.replace("wraps", "wrXXaps"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The clicked file has edits the pages do not show: the caret is at the same word all the same,
/// and nowhere when that is gone.
/// `cargo test --release unsaved_edits_keep_the_word -- --ignored --nocapture`.
#[gpui_kit::test]
#[ignore]
fn unsaved_edits_keep_the_word(cx: &mut TestAppContext) {
    let dir = project("included-edited");
    let (ws, cx) = open_ws(cx, dir.clone(), false);
    let main = shown(cx, &ws);
    let at = spot(cx, &main, "The second file", "necks");
    click(cx, at);
    let two = shown(cx, &ws);
    drawn(cx, &two);
    for (before, new) in [
        ("The second", "Hére. "),
        ("wraps", "nicely "),
        ("paragraph", "long "),
    ] {
        two.update(cx, |d, cx| d.type_before(before, new, cx));
        for (word, caret) in [
            ("second", (" sec", "ond ")),
            ("giraffes", ("gira", "ffes")),
            ("necks", ("g ne", "cks,")),
            ("wraps", ("y wr", "aps.")),
        ] {
            to_main(cx, &ws);
            let at = spot(cx, &main, "The second file", word);
            click(cx, at);
            let (a, b) = at_caret(cx, &two);
            assert_eq!((&a[a.len() - 2..], &*b), (&caret.0[2..], caret.1), "{word}");
        }
    }
    two.update(cx, |d, cx| {
        let at = d.source.find("necks").unwrap();
        d.replace(at..at + 5, "legs", cx);
    });
    to_main(cx, &ws);
    let at = spot(cx, &main, "The second file", "necks");
    click(cx, at);
    cx.read(|cx| assert!(two.read(cx).caret.is_none(), "the word is gone"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// What is typed before the file a click opened has its pages goes nowhere: there is no caret yet.
/// `cargo test --release no_caret_before_the_pages -- --ignored --nocapture`.
#[gpui_kit::test]
#[ignore]
fn no_caret_before_the_pages(cx: &mut TestAppContext) {
    type_early(cx, false);
}

#[gpui_kit::test]
#[ignore]
fn no_caret_before_the_pages_beside_the_code(cx: &mut TestAppContext) {
    type_early(cx, true);
}

fn type_early(cx: &mut TestAppContext, beside: bool) {
    let dir = project(&format!("included-early-{beside}"));
    let (ws, cx) = open_ws(cx, dir.clone(), beside);
    cx.update(|_, cx| crate::ui::editor::bind_keys(cx));
    let main = shown(cx, &ws);
    let at = spot(cx, &main, "The second file", "necks");
    click(cx, at);
    let two = shown(cx, &ws);
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.simulate_input("a $b$ \\alpha");
    cx.simulate_keystrokes("backspace left delete enter");
    cx.read(|cx| {
        let d = two.read(cx);
        assert!(d.preview.pages.is_empty(), "no pages yet");
        assert_eq!(d.source, TWO);
    });
    drawn(cx, &two);
    let (before, after) = at_caret(cx, &two);
    assert!((before + &after).contains("necks"));
    cx.simulate_input("z");
    let now = cx.read(|cx| two.read(cx).source.clone());
    assert_eq!(now.replacen('z', "", 1), TWO);
    assert_ne!(now, TWO);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A figure of the main file that brings in its picture keeps its own words, and the label LaTeX
/// prints; the picture's words lead to its file.
/// `cargo test --release a_figure_keeps_its_caption -- --ignored --nocapture`.
#[gpui_kit::test]
#[ignore]
fn a_figure_keeps_its_caption(cx: &mut TestAppContext) {
    let main = "\\documentclass{article}\n\\begin{document}\nText.\n\n\\begin{figure}[h]\n\\centering\n\\input{fig}\n\\caption{Energy against the size.}\n\\end{figure}\n\\end{document}\n";
    let dir = scratch("included-figure", main);
    std::fs::write(dir.join("fig.tex"), "\\fbox{Energy of some zebras}\n").unwrap();
    let (ws, cx) = open_ws(cx, dir.clone(), false);
    let doc = shown(cx, &ws);
    for (word, file) in [
        ("Figure", "main.tex"),
        ("1:", "main.tex"),
        ("against", "main.tex"),
        ("zebras", "fig.tex"),
    ] {
        to_main(cx, &ws);
        let at = spot(cx, &doc, word, word);
        click(cx, at);
        let now = cx.read(|cx| ws.read(cx).shown_file(cx));
        assert_eq!(now.as_deref(), Some(file), "{word}");
    }
    let fig = shown(cx, &ws);
    drawn(cx, &fig);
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
        // (the caret does not stand in a footnote's lines)
        ("A note on", "bright", "parts/three.tex", None),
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
        drawn(cx, &doc);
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
    opens_at_its_text(cx, crate::ui::settings::Zoom::Percent(100.0));
}

#[gpui_kit::test]
#[ignore]
fn an_included_file_opens_at_its_text_fit_to_width(cx: &mut TestAppContext) {
    opens_at_its_text(cx, crate::ui::settings::Zoom::FitWidth);
}

fn opens_at_its_text(cx: &mut TestAppContext, zoom: crate::ui::settings::Zoom) {
    let fit = zoom == crate::ui::settings::Zoom::FitWidth;
    let dir = project(&format!("included-start-{fit}"));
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
    cx.update(|_, cx| AppSettings::set(cx, |s| s.default_zoom = zoom));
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

/// A section of a paper, with what papers have in them.
const PHYS: &str = r#"\section{Model and method}\label{sec:model}

We study the spin-$1/2$ Heisenberg model on the square lattice with
nearest-neighbour coupling $J_1$ and next-nearest coupling $J_2$,
\begin{equation}
  H = J_1 \sum_{\langle ij\rangle} \mathbf{S}_i\cdot\mathbf{S}_j + J_2 \sum_{\langle\langle ij\rangle\rangle} \mathbf{S}_i\cdot\mathbf{S}_j ,
  \label{eq:H}
\end{equation}
where the sums run over bonds $\langle ij\rangle$. For $J_2/J_1 \approx 0.5$ the ground state is debated~\cite{smith,jones}.

The order parameter is $m^2 = \frac{1}{N^2}\sum_{ij} \langle \mathbf{S}_i\cdot\mathbf{S}_j\rangle$.

As shown in Eq.~\eqref{eq:H}, the symmetry is $\mathrm{SU}(2)$.

\begin{itemize}
  \item The first phase has magnetic order.
  \item The second phase has dimer order, see Sec.~\ref{sec:model}.
\end{itemize}

\begin{figure}[ht]
  \centering
  \rule{4cm}{2cm}
  \caption{Energy per site $E/N$ as a function of $1/L$ for several couplings.}
  \label{fig:e}
\end{figure}

\begin{table}[ht]
\centering
\begin{tabular}{lcc}
System & Energy & Error \\
Small & 0.6694 & 0.0001 \\
Large & 0.6701 & 0.0003 \\
\end{tabular}
\caption{Results of the runs for each size.}
\end{table}

\begin{theorem}
Every gapped state has short correlations.
\end{theorem}

\begin{abstract}
We summarise the findings.
\end{abstract}

\begin{align}
  a &= b + c \\
  d &= e
\end{align}

\paragraph{Summary} The results at \emph{large} sizes agree with \textbf{earlier work} by K\"{u}ller and na\"{i}ve estimates; caf\'e.

Short one.
"#;

/// Every word and sign of an included file, clicked on the main file's pages, leads to where a
/// click on it in its own file puts the caret (or to the formula that one selects).
/// `cargo test --release a_click_leads_where_its_own_file -- --ignored --nocapture`.
#[gpui_kit::test]
#[ignore]
fn a_click_leads_where_its_own_file_has_it(cx: &mut TestAppContext) {
    let main = "\\documentclass{article}\n\\usepackage{amsmath}\\newtheorem{theorem}{Theorem}\n\\begin{document}\nOwn words here of the main file.\n\n\\input{phys}\n\n\\section{After}\nMore of the main file.\n\\begin{thebibliography}{9}\\bibitem{smith} Smith. \\bibitem{jones} Jones.\\end{thebibliography}\n\\end{document}\n";
    let dir = scratch("included-words", main);
    std::fs::write(dir.join("phys.tex"), PHYS).unwrap();
    let (ws, cx) = open_ws(cx, dir.clone(), false);
    let main = shown(cx, &ws);
    ws.update_in(cx, |ws, window, cx| ws.open("phys.tex".into(), window, cx));
    let phys = shown(cx, &ws);
    drawn(cx, &phys);
    let mut wrong = vec![];
    cx.read(|cx| {
        let (m, d) = (main.read(cx), phys.read(cx));
        for (&page, dl) in &m.preview.pages {
            let rows: Vec<_> = m.preview.page_parts(page).0;
            let gt = glyphmap::glyph_text_of(&rows.iter().collect::<Vec<_>>());
            assert_eq!(dl.lines.len(), d.preview.pages[&page].lines.len());
            for (i, b) in glyphmap::char_boxes(&gt).into_iter().enumerate() {
                let Some([x, y, w, h]) = b else { continue };
                let (x, y) = (x + w / 4.0, y - h / 4.0);
                let here = m.place_elsewhere(page, x, y, None);
                let here = here.map(|p| (p.caret, p.at));
                // the block a click there takes
                let off = |b: &crate::document::Block| {
                    let rows = b.rows.iter().filter(|r| r.page == page);
                    rows.map(|r| (r.bbox[1] - y).max(y - r.bbox[3]).max(0.0))
                        .fold(f64::MAX, f64::min)
                };
                let own = (0..d.blocks.len())
                    .min_by(|a, b| off(&d.blocks[*a]).total_cmp(&off(&d.blocks[*b])))
                    .filter(|b| off(&d.blocks[*b]) < 4.0 * 65536.0)
                    .map(|b| {
                        let map = d.map_of(b, page).filter(|_| d.is_text_block(b));
                        let stop = map.and_then(|m| Some(m.stops[m.stop_near(x, y)?].off));
                        (stop.is_some(), stop.unwrap_or(d.blocks[b].range.start))
                    });
                // never into a display formula's TeX
                let display = |o: usize| {
                    crate::document::split_display_math(PHYS, 0..PHYS.len())
                        .into_iter()
                        .find(|(r, math)| *math && r.contains(&o))
                        .map(|(r, _)| (false, r.start))
                };
                let own = own.map(|o| display(o.1).unwrap_or(o));
                if here != own {
                    let near: String = gt.text[i.saturating_sub(8)..i].iter().collect();
                    let at = |o: Option<(bool, usize)>| {
                        o.map(|o| (o.0, PHYS[o.1..].chars().take(12).collect::<String>()))
                    };
                    wrong.push(format!(
                        "{near}|{}: {:?}, in its own file {:?}",
                        gt.text[i],
                        at(here),
                        at(own)
                    ));
                }
            }
        }
    });
    assert!(wrong.is_empty(), "{}:\n{}", wrong.len(), wrong.join("\n"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A main file in a folder of the project: its pages follow the files it brings in, and a click
/// opens them, where typing shows on the pages as well.
/// `cargo test --release a_main_file_in_a_folder -- --ignored --nocapture`.
#[gpui_kit::test]
#[ignore]
fn a_main_file_in_a_folder_follows_its_files(cx: &mut TestAppContext) {
    let dir = scratch("included-folder", "");
    std::fs::remove_file(dir.join("main.tex")).unwrap();
    std::fs::create_dir_all(dir.join("paper/parts")).unwrap();
    std::fs::write(
        dir.join("paper/main.tex"),
        "\\documentclass{article}\n\\begin{document}\nOwn words here.\n\n\\input{parts/one}\n\nMore words.\n\\end{document}\n",
    )
    .unwrap();
    let one = dir.join("paper/parts/one.tex");
    std::fs::write(&one, "The lamp is on in the hall tonight.\n").unwrap();
    let (ws, cx) = open_main(cx, dir.clone(), "paper/main.tex", false);
    let main = shown(cx, &ws);
    // (of two lengths: some disks keep whole seconds only)
    for word in ["Qaqone", "Qaqthree"] {
        std::fs::write(&one, format!("The {word} is on in the hall tonight.\n")).unwrap();
        files::shown(cx, &main, word);
    }
    calm(cx, &main);
    drawn(cx, &main);
    let at = spot(cx, &main, "Qaqthree", "hall");
    click(cx, at);
    let doc = shown(cx, &ws);
    assert_eq!(
        cx.read(|cx| doc.read(cx).path.clone()),
        "paper/parts/one.tex"
    );
    assert_eq!(at_caret(cx, &doc), ("e ha".into(), "ll t".into()));
    drawn(cx, &doc);
    cx.simulate_input("xyx");
    files::shown(cx, &doc, "haxyxll");
    let _ = std::fs::remove_dir_all(&dir);
}
