// Three versions of a text made one, line by line: what either side changed since `base` is in
// the result, and where both changed the same lines (or lines that touch) both versions are kept
// as a clash, for the user to choose from.
use similar::{Algorithm, DiffOp, capture_diff_slices_deadline};
use std::borrow::Cow;
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// How long the comparison may look for the smallest difference. After that it takes a coarser
/// one, which is as safe and shows bigger clashes.
const PATIENCE: Duration = Duration::from_millis(200);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Piece {
    Settled(String),
    Clash(Clash),
}

/// Lines changed on both sides. Any of the three may be empty: that side has no such lines.
#[derive(Clone, Debug)]
pub struct Clash {
    /// The line of my text it starts at, from 0.
    pub line: usize,
    pub base: String,
    pub mine: String,
    pub theirs: String,
}

/// Where it stands in the file doesn’t matter: a clash is the same one after lines were added
/// above it.
impl PartialEq for Clash {
    fn eq(&self, o: &Self) -> bool {
        (&self.base, &self.mine, &self.theirs) == (&o.base, &o.mine, &o.theirs)
    }
}
impl Eq for Clash {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Mine,
    Theirs,
    /// Mine, then theirs.
    Both,
}

/// What became of `base` in `mine` and `theirs`, in order.
pub fn merge(base: &str, mine: &str, theirs: &str) -> Vec<Piece> {
    let (base, mine, theirs) = same_line_ends(base, mine, theirs);
    let (b, m, t) = (lines(&base), lines(&mine), lines(&theirs));
    let (in_mine, in_theirs) = (kept(&b, &m), kept(&b, &t));
    let mut out = Pieces::default();
    let (mut i, mut j, mut k) = (0, 0, 0);
    loop {
        // up to the next line both sides kept
        let next = (i..b.len()).find_map(|n| Some((n, in_mine[n]?, in_theirs[n]?)));
        let (n, x, y) = next.unwrap_or((b.len(), m.len(), t.len()));
        out.changed(&b[i..n], &m[j..x], &t[k..y], j);
        if next.is_none() {
            return out.0;
        }
        out.settled(&b[n..n + 1]);
        (i, j, k) = (n + 1, x + 1, y + 1);
    }
}

/// The text the pieces make with a choice for each clash, in order; none when there are not as
/// many choices as clashes.
pub fn build(pieces: &[Piece], choices: &[Choice]) -> Option<String> {
    let mut choices = choices.iter();
    let mut out = String::new();
    for p in pieces {
        match p {
            Piece::Settled(s) => out += s,
            Piece::Clash(c) => match choices.next()? {
                Choice::Mine => out += &c.mine,
                Choice::Theirs => out += &c.theirs,
                Choice::Both => {
                    out += &c.mine;
                    // the last line of a file may have no line end
                    if !c.mine.is_empty() && !c.mine.ends_with('\n') && !c.theirs.is_empty() {
                        let crlf = c.mine.contains("\r\n") || c.theirs.contains("\r\n");
                        out += if crlf { "\r\n" } else { "\n" };
                    }
                    out += &c.theirs;
                }
            },
        }
    }
    choices.next().is_none().then_some(out)
}

#[derive(Default)]
struct Pieces(Vec<Piece>);

impl Pieces {
    fn settled(&mut self, lines: &[&str]) {
        if lines.is_empty() {
            return;
        }
        if !matches!(self.0.last(), Some(Piece::Settled(_))) {
            self.0.push(Piece::Settled(String::new()));
        }
        if let Some(Piece::Settled(s)) = self.0.last_mut() {
            s.extend(lines.iter().copied());
        }
    }

    /// Lines at least one side changed; `at` is the line of mine they start at.
    fn changed(&mut self, base: &[&str], mine: &[&str], theirs: &[&str], at: usize) {
        if mine == theirs || theirs == base {
            return self.settled(mine);
        }
        if mine == base {
            return self.settled(theirs);
        }
        // What both did alike at the start and the end is settled. Blank lines beside the clash
        // stay in it: with both versions kept, they are what separates the two paragraphs.
        let blank = |l: &&str| l.trim().is_empty();
        let alike = mine.iter().zip(theirs).take_while(|(x, y)| x == y).count();
        let head = alike - mine[..alike].iter().rev().take_while(|l| blank(l)).count();
        let (m, t) = (&mine[head..], &theirs[head..]);
        let alike = m
            .iter()
            .rev()
            .zip(t.iter().rev())
            .take_while(|(x, y)| x == y)
            .count();
        let tail = alike - m[m.len() - alike..].iter().take_while(|l| blank(l)).count();
        self.settled(&mine[..head]);
        self.0.push(Piece::Clash(Clash {
            line: at + head,
            base: base.concat(),
            mine: m[..m.len() - tail].concat(),
            theirs: t[..t.len() - tail].concat(),
        }));
        self.settled(&m[m.len() - tail..]);
    }
}

fn lines(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

/// For each line of `a`, the line of `b` it became, if it was kept.
pub fn kept<'a>(a: &[&'a str], b: &[&'a str]) -> Vec<Option<usize>> {
    // a number for each different line: compared faster than its text
    let mut numbers = HashMap::new();
    let mut number = |l: &&'a str| {
        let n = numbers.len();
        *numbers.entry(*l).or_insert(n)
    };
    let a: Vec<usize> = a.iter().map(&mut number).collect();
    let b: Vec<usize> = b.iter().map(&mut number).collect();
    let until = Some(Instant::now() + PATIENCE);
    let mut out = vec![None; a.len()];
    for op in capture_diff_slices_deadline(Algorithm::Patience, &a, &b, until) {
        if let DiffOp::Equal {
            old_index,
            new_index,
            len,
        } = op
        {
            for n in 0..len {
                out[old_index + n] = Some(new_index + n);
            }
        }
    }
    out
}

/// The three with the same line ends, when one side changed them all (Overleaf may turn CRLF into
/// LF): otherwise every line would look changed. A text that mixes them is left as it is.
fn same_line_ends<'a>(
    base: &'a str,
    mine: &'a str,
    theirs: &'a str,
) -> (Cow<'a, str>, Cow<'a, str>, Cow<'a, str>) {
    let crlf = |s: &str| {
        let n = s.matches("\r\n").count();
        (n == 0 || n == s.matches('\n').count()).then_some(n > 0)
    };
    let as_is = (base.into(), mine.into(), theirs.into());
    let (Some(b), Some(m), Some(t)) = (crlf(base), crlf(mine), crlf(theirs)) else {
        return as_is;
    };
    if b == m && m == t {
        return as_is;
    }
    let want = if m == b { t } else { m };
    let to = |s: &'a str, has: bool| -> Cow<'a, str> {
        match (has, want) {
            (true, false) => s.replace("\r\n", "\n").into(),
            (false, true) => s.replace('\n', "\r\n").into(),
            _ => s.into(),
        }
    };
    (to(base, b), to(mine, m), to(theirs, t))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// Numbers from a seed (xorshift), the same on every run.
    pub struct Random(pub u64);

    impl Random {
        pub fn below(&mut self, n: usize) -> usize {
            let mut x = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            self.0 = x;
            x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            (x ^ (x >> 31)) as usize % n
        }
    }

    /// A text with many lines that are alike, as LaTeX has them.
    pub fn text(r: &mut Random) -> String {
        let n = 1 + r.below(40);
        (0..n)
            .map(|i| match r.below(4) {
                0 => "\n".to_string(),
                1 => "\\end{equation}\n".to_string(),
                _ => format!("b{i} b{i}x\n"),
            })
            .collect()
    }

    /// `base` with lines taken away, moved and written twice, and new words (`side` and a number)
    /// in random places; also the words that are there.
    pub fn edited(base: &str, side: &str, r: &mut Random) -> (String, Vec<String>) {
        let mut lines: Vec<String> = base.split_inclusive('\n').map(String::from).collect();
        let mut words = vec![];
        for n in 0..1 + r.below(8) {
            let at = r.below(lines.len() + 1);
            let word = format!("{side}{n}");
            match r.below(6) {
                0 if at < lines.len() => {
                    lines.remove(at);
                }
                1 if at < lines.len() => {
                    let l = lines.remove(at);
                    lines.insert(r.below(lines.len() + 1), l);
                }
                2 if at < lines.len() => lines.insert(at, lines[at].clone()),
                3 | 4 if at < lines.len() => {
                    lines[at].insert_str(0, &format!("{word} "));
                    words.push(word);
                }
                _ => {
                    lines.insert(at, format!("{word}\n"));
                    words.push(word);
                }
            }
        }
        let text = lines.concat();
        words.retain(|w| text.split_whitespace().any(|x| x == w));
        (text, words)
    }

    fn settled(base: &str, mine: &str, theirs: &str) -> String {
        build(&merge(base, mine, theirs), &[]).expect("no clash")
    }

    fn clashes(pieces: &[Piece]) -> Vec<&Clash> {
        let c = pieces.iter().filter_map(|p| match p {
            Piece::Clash(c) => Some(c),
            Piece::Settled(_) => None,
        });
        c.collect()
    }

    #[test]
    fn lines_apart_merge() {
        assert_eq!(settled("a\nb\nc\n", "A\nb\nc\n", "a\nb\nC\n"), "A\nb\nC\n");
        assert_eq!(settled("a\nb\nc\n", "a\nX\nc\n", "a\nX\nc\n"), "a\nX\nc\n");
        assert_eq!(settled("", "a", ""), "a");
        assert_eq!(settled("a\n", "", "a\n"), "");
    }

    #[test]
    fn ends_stay() {
        assert_eq!(
            settled("a\r\nb\r\nc", "A\r\nb\r\nc", "a\r\nb\r\nC"),
            "A\r\nb\r\nC"
        );
        // no line end at the end, and a line added after it
        assert_eq!(settled("a\nb\nc", "A\nb\nc", "a\nb\nc\nd"), "A\nb\nc\nd");
        // one side changed all line ends
        assert_eq!(
            settled("a\r\nb\r\nc\r\n", "A\r\nb\r\nc\r\n", "a\nb\nC\n"),
            "A\nb\nC\n"
        );
        assert_eq!(
            settled("a\nb\nc\n", "A\r\nb\r\nc\r\n", "a\nb\nC\n"),
            "A\r\nb\r\nC\r\n"
        );
        // mixed ends are nobody’s business
        assert_eq!(
            settled("a\r\nb\nc\n", "a\r\nb\nC\n", "a\r\nb\nc\n"),
            "a\r\nb\nC\n"
        );
    }

    #[test]
    fn both_kept_apart() {
        let p = merge("a\n", "a\n\nmine", "a\n\ntheirs");
        assert_eq!(build(&p, &[Choice::Both]).unwrap(), "a\n\nmine\n\ntheirs");
        assert_eq!(build(&p, &[]), None);
        assert_eq!(build(&p, &[Choice::Mine; 2]), None);
        // the lines both wrote alike are asked about neither
        let p = merge("x\n", "new\nmine\nend\n", "new\ntheirs\nend\n");
        assert_eq!((&*clashes(&p)[0].mine, clashes(&p)[0].line), ("mine\n", 1));
    }

    #[test]
    fn no_word_is_lost() {
        for seed in 0..20_000 {
            let mut r = Random(seed);
            let mut base = text(&mut r);
            if r.below(3) == 0 {
                base.pop();
            }
            let (mut mine, my_words) = edited(&base, "m", &mut r);
            let (theirs, their_words) = edited(&base, "t", &mut r);
            if r.below(4) == 0 {
                mine = mine.replace('\n', "\r\n");
            }
            let p = merge(&base, &mine, &theirs);
            let n = clashes(&p).len();
            let has = |t: &str, w: &str| t.split_whitespace().any(|x| x == w);
            // a word is settled, or in its side of a clash
            let made = |c| build(&p, &vec![c; n]).unwrap();
            let (m, t, both) = (made(Choice::Mine), made(Choice::Theirs), made(Choice::Both));
            assert!(
                my_words.iter().all(|w| has(&m, w) && has(&both, w)),
                "seed {seed}"
            );
            assert!(
                their_words.iter().all(|w| has(&t, w) && has(&both, w)),
                "seed {seed}"
            );
            // and so is a word of the base (each is there once) that neither side took away; one
            // may have moved it into a clash
            let mut left = base
                .split_whitespace()
                .filter(|w| w.starts_with('b') && has(&mine, w) && has(&theirs, w));
            assert!(left.all(|w| has(&both, w)), "seed {seed}");
            // a side that changed nothing has no say
            assert_eq!(settled(&base, &mine, &base), mine, "seed {seed}");
            assert_eq!(settled(&base, &base, &theirs), theirs, "seed {seed}");
        }
    }

    /// Any text at all, also pieces of line ends and letters of several bytes.
    #[test]
    fn never_panics() {
        for seed in 0..20_000 {
            let mut r = Random(seed);
            let mut any = || -> String {
                let n = r.below(30);
                let bits = ["\n", "\r", "\r\n", "a", "ö", " ", "\0", "a\n", "𝛼"];
                (0..n).map(|_| bits[r.below(bits.len())]).collect()
            };
            let (b, m, t) = (any(), any(), any());
            let p = merge(&b, &m, &t);
            let _ = build(&p, &vec![Choice::Both; clashes(&p).len()]).unwrap();
        }
    }

    #[test]
    fn fast_on_a_large_file() {
        let mut r = Random(1);
        let line = |r: &mut Random| format!("{} some words of a paper, and more\n", r.below(9000));
        let base: Vec<String> = (0..25_000).map(|_| line(&mut r)).collect();
        assert!(base.concat().len() > 900_000);
        let mut side = || {
            let mut s = base.clone();
            for _ in 0..200 {
                let at = r.below(s.len());
                s[at] = line(&mut r);
            }
            s.concat()
        };
        let (mine, theirs) = (side(), side());
        let other: String = (0..25_000).map(|_| line(&mut r)).collect();
        for theirs in [theirs, other] {
            let start = Instant::now();
            merge(&base.concat(), &mine, &theirs);
            eprintln!("1 MB merged in {:?}", start.elapsed());
            // two comparisons, each with its time limit, and a slow machine
            assert!(start.elapsed() < PATIENCE * 10);
        }
    }
}
