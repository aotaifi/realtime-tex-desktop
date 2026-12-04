// Whose text a typeset line is. The pages show the whole document, and rtex says in which file and
// line each unit (a paragraph, a heading, an environment) began. A paragraph can run on from one
// file into the next (no blank line between them), so its words are looked up in the document as
// LaTeX read it: the main file with the others in place of their \input's.
use super::blocks;
use super::caret::{self, CharMap};
use super::glyphmap::{self, GlyphText};
use super::preview::PlacedRow;
use crate::engine::{self, Unit};
use crate::sync::kept;
use std::collections::{HashMap, HashSet};
use std::ops::Range;

/// A place in one of the document's files.
#[derive(Debug, PartialEq)]
pub struct Place {
    pub file: String,
    pub at: usize,
    /// The caret goes there; else (a formula, a macro's text at a file's end) it is only the
    /// paragraph that is known.
    pub caret: bool,
    /// The file's text as typeset: `at` is an offset in it.
    pub text: String,
}

/// The document as LaTeX read it.
#[derive(Default)]
pub struct Whole {
    text: String,
    /// Where each stretch of `text` is from: its start there, the file (in `files`), its bytes.
    parts: Vec<(usize, usize, Range<usize>)>,
    files: Vec<(String, String)>,
    /// Where each line of a file, as it was typeset, is in its text now.
    lines: HashMap<String, Vec<usize>>,
}

/// A file as LaTeX names it (`./a.tex`), relative to the project.
fn rel(file: &str) -> &str {
    file.trim_start_matches("./")
}

impl Whole {
    /// The document as rtex has it now, when its units are those of the texts `typeset`.
    pub fn since(typeset: &HashMap<String, String>, mut now: Self) -> Self {
        for (file, text) in &now.files {
            let was = typeset.get(file).unwrap_or(text);
            now.lines.insert(file.clone(), lines(was, text));
        }
        now
    }

    pub fn texts(self) -> HashMap<String, String> {
        self.files.into_iter().collect()
    }

    /// `main` and what it brings in; `read` gives a file's text.
    pub fn new(main: &str, read: &dyn Fn(&str) -> Option<String>) -> Self {
        let mut w = Self::default();
        if let Some(text) = read(main) {
            let dir = main.rfind('/').map_or("", |i| &main[..=i]);
            w.add(main, text, dir, read, 0);
        }
        w
    }

    fn add(
        &mut self,
        file: &str,
        text: String,
        dir: &str,
        read: &dyn Fn(&str) -> Option<String>,
        depth: usize,
    ) {
        let ix = self.files.len();
        self.files.push((file.to_string(), text.clone()));
        let mut from = 0;
        for (cmd, name) in engine::inputs(&text) {
            // LaTeX looks in the main file's folder; files that bring in each other end somewhere
            let beside = format!("{dir}{name}");
            let found = [beside, name]
                .into_iter()
                .find_map(|f| Some((read(&f)?, f)))
                .filter(|_| depth < 8 && self.files.len() < 256);
            let Some((inner, name)) = found else {
                continue;
            };
            self.part(ix, from..cmd.start, &text);
            self.add(&name, inner, dir, read, depth + 1);
            from = cmd.end;
        }
        self.part(ix, from..text.len(), &text);
    }

    fn part(&mut self, ix: usize, r: Range<usize>, text: &str) {
        self.parts.push((self.text.len(), ix, r.clone()));
        self.text.push_str(&text[r]);
        // so that no offset is both one part's end and the next one's start
        self.text.push('\n');
    }

    /// Where byte `at` of `file` is in the whole.
    fn offset(&self, file: &str, at: usize) -> Option<usize> {
        self.parts
            .iter()
            .find(|(_, ix, r)| self.files[*ix].0 == file && r.start <= at && at <= r.end)
            .map(|(start, _, r)| start + at - r.start)
    }

    /// Where the line `u` began on is in the whole.
    fn start(&self, u: &Unit) -> Option<usize> {
        let file = rel(u.file.as_deref()?);
        let line = u.first_line.max(1) - 1;
        self.offset(file, *self.lines.get(file)?.get(line)?)
    }

    /// The source of unit `i` with `word` in it: from the line it began on to the one the next
    /// began on, which can have the end of this one too.
    fn source(&self, units: &[Unit], i: usize, word: &str) -> Option<Range<usize>> {
        let start = self.start(&units[i])?;
        let next = units[i + 1..]
            .iter()
            .filter_map(|u| self.start(u))
            .find(|&o| o > start);
        let Some(next) = next else {
            return Some(start..self.text.len());
        };
        let line = next + self.text[next..].find('\n').unwrap_or(0);
        let has = |end: usize| visible(&self.text[start..end]).contains(word);
        Some(start..if !has(next) && has(line) { line } else { next })
    }

    fn place(&self, o: usize) -> Option<Place> {
        let (start, ix, r) = self
            .parts
            .iter()
            .find(|(start, _, r)| *start <= o && o <= start + r.len())?;
        let (file, text) = self.files[*ix].clone();
        Some(Place {
            file,
            at: r.start + o - start,
            caret: false,
            text,
        })
    }

    /// Where a click at (`x`, `y`) sp on `page` leads from `own` (the open file): `lines` are those
    /// of `unit`. The caret goes where a click in that text's own file puts it. None for this
    /// file's text, and for what LaTeX or a macro made (a table of contents, `\lipsum`).
    pub fn find(
        &self,
        units: &[Unit],
        unit: i64,
        lines: &[PlacedRow],
        (page, x, y): (u32, f64, f64),
        own: &str,
    ) -> Option<Place> {
        let text_of = |lines: &[PlacedRow]| {
            let here = lines.iter().filter(|r| r.page == page);
            glyphmap::glyph_text_of(&here.map(|r| &r.row).collect::<Vec<_>>())
        };
        let gt = text_of(lines);
        let (index, _) = glyphmap::char_at(&gt, x, y)?;
        let i = units.iter().position(|u| u.uid == unit)?;
        let word = word_at(&gt.text, index);
        let r = self.source(units, i, &gt.text[word.clone()].iter().collect::<String>())?;
        let src = &self.text[r.clone()];
        let printed: String = gt.text.iter().collect();
        if !mostly(&printed, &visible(src)) {
            return None;
        }
        let map = caret::char_map(&gt, src, r.start);
        let file = if units[i].file.as_deref().map(rel) == Some(own) {
            // only what is surely another's: this file can have the same words beside it
            self.borrowed(&gt.text, &word, r.clone(), own)?
        } else {
            self.nearest(&gt.text, &map, index)
                .or_else(|| self.file_at(r.start))?
        };
        if file == own {
            return None;
        }
        let whole = blocks::trim(&self.text, r);
        let body = units[i].kind == "par";
        let (piece, lines) = blocks::pieces(&self.text, whole, body, lines.to_vec())
            .into_iter()
            .min_by(|a, b| {
                let off = |rows: &[PlacedRow]| {
                    let here = rows.iter().filter(|r| r.page == page);
                    here.map(|r| (r.bbox[1] - y).max(y - r.bbox[3]).max(0.0))
                        .fold(f64::MAX, f64::min)
                };
                off(&a.1).total_cmp(&off(&b.1))
            })?;
        let src = &self.text[piece.clone()];
        let map = caret::char_map(&text_of(&lines), src, piece.start);
        let stop = map
            .stop_near(x, y)
            .filter(|_| !blocks::is_display_math(src));
        let at = stop.and_then(|i| self.place(map.stops[i].off));
        match at.filter(|p| p.file == file) {
            Some(p) => Some(Place { caret: true, ..p }),
            // the formula, or that file's part of the paragraph
            None => {
                let inside = |o: &usize| self.file_at(*o) == Some(file);
                self.place((piece.start..piece.end).find(inside).unwrap_or(piece.start))
            }
        }
    }

    fn file_at(&self, o: usize) -> Option<&str> {
        let (_, ix, _) = self
            .parts
            .iter()
            .find(|(start, _, r)| *start <= o && o <= start + r.len())?;
        Some(&self.files[*ix].0)
    }

    /// The file of the word nearest char `index` that is in the source as printed.
    fn nearest(&self, text: &[char], map: &CharMap, index: usize) -> Option<&str> {
        let file = |k: usize| {
            let w = word_at(text, k);
            let srcs: Option<Vec<_>> = map
                .chars
                .get(w.clone())?
                .iter()
                .map(|c| c.src.clone())
                .collect();
            let srcs = srcs.filter(|s| s.len() > 2)?;
            let whole = srcs.windows(2).all(|s| s[0].end == s[1].start);
            whole.then(|| self.file_at(srcs[0].start)).flatten()
        };
        let near = |k: usize| (0..text.len()).filter(move |i| i.abs_diff(index) == k);
        (0..text.len()).flat_map(near).find_map(file)
    }

    /// The file that the word `w` is from, when a paragraph of `own` (the source `r`) brings in
    /// others: one of them has it with the words beside it, or alone, and `own` has not.
    fn borrowed(
        &self,
        text: &[char],
        w: &Range<usize>,
        r: Range<usize>,
        own: &str,
    ) -> Option<&str> {
        let mut theirs: Vec<(&str, String)> = vec![];
        let mut ours = String::new();
        for (start, ix, part) in &self.parts {
            let (a, b) = (r.start.max(*start), r.end.min(start + part.len()));
            if a >= b {
                continue;
            }
            let (file, seen) = (self.files[*ix].0.as_str(), visible(&self.text[a..b]));
            match file == own {
                true => ours = format!("{ours} {seen}"),
                false => theirs.push((file, seen)),
            }
        }
        let before = (w.start > 0).then(|| word_at(text, w.start - 1).start);
        let after = text.get(w.end + 1).map(|_| word_at(text, w.end + 1).end);
        let with = [
            before.zip(after).map(|(a, b)| a..b),
            before.map(|a| a..w.end),
            after.map(|b| w.start..b),
            Some(w.clone()),
        ];
        with.into_iter().flatten().find_map(|s| {
            let s: String = text[s].iter().collect();
            let has = |t: &str| t.contains(s.trim());
            let found = theirs.iter().find(|t| has(&t.1))?;
            (!has(&ours)).then_some(found.0)
        })
    }

    /// Where char `index` of `gt` is from, for a line of no unit (a footnote's): its word and the
    /// ones beside it, in the source of just one place among the units `on_page`. (The caret does
    /// not stand in a footnote's lines.)
    pub fn find_note(
        &self,
        units: &[Unit],
        on_page: &HashSet<i64>,
        gt: &GlyphText,
        (index, after): (usize, bool),
    ) -> Option<Place> {
        let (phrase, at) = phrase(&gt.text, index)?;
        let words: String = phrase.iter().collect();
        let mut found = HashSet::new();
        for i in (0..units.len()).filter(|&i| on_page.contains(&units[i].uid)) {
            let Some(r) = self.source(units, i, &words) else {
                continue;
            };
            let vis = glyphmap::visible_chars(&self.text[r.clone()]);
            for k in 0..(vis.len() + 1).saturating_sub(phrase.len()) {
                if vis[k..k + phrase.len()]
                    .iter()
                    .zip(&phrase)
                    .all(|(v, p)| v.0 == *p)
                {
                    let c = &vis[k + at].1;
                    found.insert(r.start + if after { c.end } else { c.start });
                }
            }
        }
        // the same words twice: no telling which
        match found.len() {
            1 => self.place(found.into_iter().next()?),
            _ => None,
        }
    }

    /// The unit of another file that `file`'s first text runs on in, if any.
    pub fn run_on(&self, units: &[Unit], file: &str) -> Option<i64> {
        let text = &self.files.iter().find(|f| f.0 == file)?.1;
        let first = glyphmap::visible_chars(text)
            .into_iter()
            .find(|c| c.0 != ' ')?;
        let at = self.offset(file, first.1.start)?;
        let (_, u) = units
            .iter()
            .filter_map(|u| Some((self.start(u)?, u)))
            .filter(|(o, _)| *o <= at)
            .max_by_key(|(o, u)| (*o, u.uid))?;
        (u.file.as_deref().map(rel) != Some(file)).then_some(u.uid)
    }
}

/// Where each line of `old` starts in `new`; a changed line, where what it became does.
fn lines(old: &str, new: &str) -> Vec<usize> {
    let split = |s| str::split_inclusive(s, '\n').collect::<Vec<_>>();
    let (a, b) = (split(old), split(new));
    let mut starts = vec![0];
    for l in &b {
        starts.push(starts[starts.len() - 1] + l.len());
    }
    let same: Vec<_> = if old == new {
        (0..a.len()).map(Some).collect()
    } else {
        kept(&a, &b)
    };
    let mut next = 0;
    let lines = same.into_iter().map(|j| {
        let j = j.unwrap_or(next).min(b.len());
        next = j + 1;
        starts[j]
    });
    lines.collect()
}

fn visible(src: &str) -> String {
    glyphmap::visible_chars(src)
        .into_iter()
        .map(|c| c.0)
        .collect()
}

/// Whether at least half of the words in `a` are in `b`. (Short ones are in any text, and may be a
/// formula's.)
pub fn mostly(a: &str, b: &str) -> bool {
    fn words(s: &str) -> HashSet<&str> {
        s.split(|c: char| !c.is_alphanumeric())
            .filter(|w| w.chars().count() > 2)
            .collect()
    }
    let (a, b) = (words(a), words(b));
    a.intersection(&b).count() * 2 >= a.len()
}

/// The word at char `index` of `text`.
fn word_at(text: &[char], index: usize) -> Range<usize> {
    let before = text[..index]
        .iter()
        .rev()
        .take_while(|c| **c != ' ')
        .count();
    let after = text[index..].iter().take_while(|c| **c != ' ').count();
    index - before..index + after
}

/// The byte of `new` that byte `at` of `old` became: that word, kept with one beside it. None when
/// it was changed.
pub fn carried(old: &str, new: &str, at: usize) -> Option<usize> {
    if old == new {
        return Some(at);
    }
    // words, and every other char by itself
    fn parts(s: &str) -> Vec<&str> {
        let mut out = vec![];
        let mut from = 0;
        let mut last = ' ';
        for (i, c) in s.char_indices() {
            if i > from && !(c.is_alphanumeric() && last.is_alphanumeric()) {
                out.push(&s[from..i]);
                from = i;
            }
            last = c;
        }
        out.push(&s[from..]);
        out
    }
    let (a, b) = (parts(old), parts(new));
    let kept = kept(&a, &b);
    // where part `i` is in `new`
    let now = |i: usize| {
        let j = kept[i]?;
        let beside = |d: usize| {
            let before = i.checked_sub(d).zip(j.checked_sub(d));
            before.is_some_and(|(i, j)| kept[i] == Some(j))
                || kept.get(i + d).is_some_and(|k| *k == Some(j + d))
        };
        (beside(1) && beside(2)).then(|| b[..j].iter().map(|p| p.len()).sum::<usize>())
    };
    let mut start = 0;
    let mut found: Option<(usize, bool)> = None;
    for (i, p) in a.iter().enumerate() {
        // between two parts, with text put in there: beside the word, not the space
        if start <= at && at <= start + p.len() {
            let word = p.contains(char::is_alphanumeric);
            if let Some(o) = now(i).filter(|_| word || found.is_none()) {
                found = Some((o + at - start, word))
                    .filter(|_| !found.is_some_and(|f| f.1))
                    .or(found);
            }
        }
        start += p.len();
    }
    found.map(|f| f.0)
}

/// The word at char `index` of `text` with the words beside it (three in all), and where in that
/// the char is.
fn phrase(text: &[char], index: usize) -> Option<(Vec<char>, usize)> {
    let mut words: Vec<Range<usize>> = vec![];
    let mut from = 0;
    for w in text.split(|c| *c == ' ') {
        words.push(from..from + w.len());
        from += w.len() + 1;
    }
    let i = words.iter().position(|w| index <= w.end)?;
    let lo = i.saturating_sub(1).min(words.len().checked_sub(3)?);
    let r = words[lo].start..words[lo + 2].end;
    (index < r.end).then(|| (text[r.clone()].to_vec(), index - r.start))
}

#[cfg(test)]
mod tests {
    use super::super::glyphmap::tests::row;
    use super::super::preview::placed;
    use super::*;

    const MAIN: &str = "\\documentclass{article}\n\\begin{document}\n\\tableofcontents\nOur own words.\n\n\\input{one}\n% \\input{two}\n\\input two\n\\include{parts/three}\n\\end{document}\n";
    const FILES: [(&str, &str); 4] = [
        ("notes/main.tex", MAIN),
        (
            "notes/one.tex",
            "The first file tells of \\emph{zebras} in caf\u{e9}s.\n",
        ),
        (
            "notes/two.tex",
            "The second file\ntells of giraffes\\footnote{A note on their long necks.} and $a_1$.\n\n\\lipsum[1]\n",
        ),
        (
            "notes/parts/three.tex",
            "Said in two places.\n\nSaid in two places.\n\n\\[\\alpha\\]\n",
        ),
    ];

    /// The place of the middle of `word` in the lines that `unit` printed.
    fn find(unit: Option<i64>, lines: &[&str], word: &str) -> Option<(String, usize)> {
        let whole = Whole::new("notes/main.tex", &|f| {
            let found = FILES.iter().find(|x| x.0 == f);
            found.map(|x| x.1.to_string())
        });
        let whole = Whole::since(&HashMap::new(), whole);
        let units: Vec<Unit> = [
            ("/build/main.toc", 1),
            ("./notes/main.tex", 4),
            ("./notes/one.tex", 1),
            ("./notes/two.tex", 4),
            ("./notes/parts/three.tex", 1),
            ("./notes/parts/three.tex", 3),
            ("./notes/parts/three.tex", 5),
        ]
        .into_iter()
        .zip(1..)
        .map(|((file, first_line), uid)| Unit {
            uid,
            kind: "par".into(),
            file: Some(file.into()),
            first_line,
        })
        .collect();
        assert_eq!(whole.run_on(&units, "notes/two.tex"), Some(3));
        assert_eq!(whole.run_on(&units, "notes/one.tex"), None);
        let rows: Vec<_> = lines
            .iter()
            .zip(1..)
            .map(|(l, i)| row(l, 12.0 * i as f64))
            .collect();
        let gt = glyphmap::glyph_text_of(&rows.iter().collect::<Vec<_>>());
        let text: String = gt.text.iter().collect();
        let at = text[..text.find(word).unwrap()].chars().count() + word.chars().count() / 2;
        let [x, y, w, h] = glyphmap::char_boxes(&gt)[at].unwrap();
        let click = (1, x + w / 4.0, y - h / 4.0);
        let lines: Vec<_> = rows.into_iter().map(|r| placed(1, r)).collect();
        let place = match unit {
            Some(u) => whole.find(&units, u, &lines, click, "other.tex"),
            None => whole.find_note(&units, &(1..8).collect(), &gt, (at, false)),
        };
        place.map(|p| {
            assert_eq!(FILES.iter().find(|f| f.0 == p.file).unwrap().1, p.text);
            (p.file, p.at)
        })
    }

    fn is_at(found: Option<(String, usize)>, file: usize, rest: &str) {
        let (name, text) = FILES[file];
        let (f, at) = found.expect("found");
        assert_eq!(f, name);
        assert!(text[at..].starts_with(rest), "{:?}", &text[at..]);
    }

    #[test]
    fn a_word_is_found_in_the_file_it_is_from() {
        // a paragraph that goes on from one file into the next, a word of it hyphenated
        let par = [
            "The first file tells of zebras in caf\u{e9}s. The se-",
            "cond file tells of giraffes 1 and a1.",
        ];
        is_at(find(Some(3), &par, "zebras"), 1, "ras}");
        is_at(find(Some(3), &par, "in caf"), 1, "caf");
        is_at(find(Some(3), &par, "cond"), 2, "nd file");
        is_at(find(Some(3), &par, "giraffes"), 2, "ffes\\foot");
        is_at(find(Some(2), &["Our own words."], "own"), 0, "wn words");
        // the same sentence twice
        let twice = ["Said in two places."];
        let (first, second) = (
            find(Some(5), &twice, "two").unwrap().1,
            find(Some(6), &twice, "two").unwrap().1,
        );
        assert_eq!((first, second), (9, 30));
        // a formula of no words
        is_at(find(Some(7), &["\u{3b1}"], "\u{3b1}"), 3, "\\[");
        // a footnote is in no unit
        is_at(
            find(None, &["1 A note on their long necks."], "long"),
            2,
            "ng necks",
        );
    }

    #[test]
    fn a_place_is_carried_to_the_same_word() {
        let old = "Of \\emph{apes} and the long necks, so it wraps.\n";
        let new = "Now. Of \\emph{apes} and the necks, so it nicely wraps.\n";
        let at = |word: &str, by: usize| carried(old, new, old.find(word).unwrap() + by);
        for word in ["apes", "necks", "wraps"] {
            for by in [0, 2, word.len()] {
                assert_eq!(
                    at(word, by),
                    Some(new.find(word).unwrap() + by),
                    "{word} {by}"
                );
            }
        }
        assert_eq!(at("long", 2), None, "the word is gone");
        assert_eq!(carried("a", "a", 1), Some(1));
    }

    #[test]
    fn a_line_is_followed_to_where_it_is_now() {
        let old = "one\n\ntwo\n\nthree\n";
        assert_eq!(lines(old, old), [0, 4, 5, 9, 10]);
        // lines put in above, and one changed
        let new = "new\n\none\n\ntwo changed\n\nthree\n";
        let at = |l: &str| new.find(l).unwrap();
        let now = lines(old, new);
        assert_eq!(
            (now[0], now[2], now[4]),
            (at("one"), at("two"), at("three"))
        );
    }

    #[test]
    fn what_latex_made_is_in_no_file() {
        // a table of contents' line (of a file LaTeX wrote), a macro's text
        assert_eq!(find(Some(1), &["1 Our own words 3"], "own"), None);
        let lipsum = ["Lorem ipsum dolor sit amet, the second elit."];
        assert_eq!(find(Some(4), &lipsum, "dolor"), None);
        // (the same footnote's words twice, and too few of them to tell)
        assert_eq!(find(None, &["Said in two places."], "two"), None);
        assert_eq!(find(None, &["long necks."], "necks"), None);
    }
}
