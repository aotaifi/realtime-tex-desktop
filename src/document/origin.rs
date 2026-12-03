// Whose text a typeset line is. The pages show the whole document, and rtex says in which file and
// line each unit (a paragraph, a heading, an environment) began. A paragraph can run on from one
// file into the next (no blank line between them), so its words are looked up in the document as
// LaTeX read it: the main file with the others in place of their \input's.
use super::glyphmap::{self, GlyphText};
use crate::engine::Unit;
use std::collections::HashSet;
use std::ops::Range;

/// A place in one of the document's files.
#[derive(Debug, PartialEq)]
pub struct Place {
    pub file: String,
    pub at: usize,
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
}

/// A file as LaTeX names it (`./a.tex`), relative to the project.
fn rel(file: &str) -> &str {
    file.trim_start_matches("./")
}

impl Whole {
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
        for (cmd, name) in inputs(&text) {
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
        let text = &self.files.iter().find(|f| f.0 == file)?.1;
        let lines = text.split_inclusive('\n').take(u.first_line.max(1) - 1);
        self.offset(file, lines.map(str::len).sum())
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
        if visible(&self.text[start..next]).contains(word) {
            return Some(start..next);
        }
        let line = self.text[next..].find('\n').unwrap_or(0);
        Some(start..next + line)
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
            text,
        })
    }

    /// Where char `index` of `gt` (or just after it) is from: `gt` is what `unit` printed on a
    /// page. None for what LaTeX or a macro made (a table of contents, `\lipsum`).
    pub fn find(
        &self,
        units: &[Unit],
        unit: i64,
        gt: &GlyphText,
        (index, after): (usize, bool),
    ) -> Option<Place> {
        let printed: String = gt.text.iter().collect();
        let word = gt.text[..index].rsplit(|c| *c == ' ').next()?.len();
        let word = gt.text[index - word..].split(|c| *c == ' ').next()?;
        let word: String = word.iter().collect();
        let i = units.iter().position(|u| u.uid == unit)?;
        let r = self.source(units, i, &word)?;
        let src = &self.text[r.clone()];
        if !mostly(&printed, &visible(src)) {
            return None;
        }
        // a formula of symbols alone: where it begins
        let at = glyphmap::source_offset(gt, index, after, src)
            .unwrap_or(src.len() - src.trim_start().len());
        self.place(r.start + at)
    }

    /// Where char `index` of `gt` is from, for a line of no unit (a footnote's): its word and the
    /// ones beside it, in the source of just one place among the units `on_page`.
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

/// The files `text` brings in: the command's bytes and the file's name.
fn inputs(text: &str) -> Vec<(Range<usize>, String)> {
    let mut out = vec![];
    for (at, _) in text.match_indices('\\') {
        let rest = &text[at + 1..];
        let Some(arg) = ["input", "include", "subfile"]
            .iter()
            .find_map(|c| rest.strip_prefix(c))
        else {
            continue;
        };
        let braced = arg.trim_start_matches(' ');
        let name = match braced.strip_prefix('{') {
            Some(a) => a.split_once('}').map(|(n, _)| (n, n.len() + 2)),
            // plain TeX's `\input file`
            None if rest.starts_with("input ") => braced
                .split([' ', '\n', '\\', '}'])
                .next()
                .map(|n| (n, n.len())),
            None => None,
        };
        let line = text[..at].rfind('\n').map_or(0, |i| i + 1);
        let comment = text[line..at].replace("\\%", "").contains('%');
        let Some((name, len)) = name.filter(|_| !comment) else {
            continue;
        };
        let end = text.len() - braced.len() + len;
        let name = rel(name.trim());
        let ext = if name.rsplit('/').next().is_some_and(|n| n.contains('.')) {
            ""
        } else {
            ".tex"
        };
        if !name.is_empty() {
            out.push((at..end, format!("{name}{ext}")));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::glyphmap::tests::row;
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
        let place = match unit {
            Some(u) => whole.find(&units, u, &gt, (at, false)),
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
