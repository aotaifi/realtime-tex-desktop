// What undo and redo go back to. In a project shared through Overleaf they take back only what was
// done here: what co-authors wrote meanwhile is put into each older text as it is gone back to.
use crate::sync::{Choice, Piece, build, merge};
use similar::{Algorithm, DiffOp, capture_diff_slices};
use std::collections::VecDeque;
use std::ops::Range;

/// Co-authors' changes kept; a text older than all of them is not gone back to any more.
const KEPT: usize = 100;

/// A text to go back to, and how many co-authors' changes it has.
pub(super) struct Step {
    pub(super) text: String,
    seen: usize,
}

/// Co-authors' changes: the text before and after each.
#[derive(Default)]
pub(super) struct Arrivals {
    kept: VecDeque<(String, String)>,
    dropped: usize,
}

impl Arrivals {
    /// `text` as it is now, to go back to later.
    pub(super) fn step(&self, text: &str) -> Step {
        Step {
            text: text.to_string(),
            seen: self.dropped + self.kept.len(),
        }
    }

    pub(super) fn add(&mut self, before: &str, after: &str) {
        self.kept.push_back((before.into(), after.into()));
        if self.kept.len() > KEPT {
            self.kept.pop_front();
            self.dropped += 1;
        }
    }

    /// `step`'s text with what co-authors changed since; none when that is no longer known.
    pub(super) fn now(&self, step: Step) -> Option<String> {
        let from = step.seen.checked_sub(self.dropped)?;
        Some(
            self.kept
                .iter()
                .skip(from)
                .fold(step.text, |text, (before, after)| {
                    settle(&merge(before, &text, after), Choice::Theirs)
                }),
        )
    }
}

/// Each place where `old` became `new`, from the last to the first: its bytes in `old` and what they
/// read now. Between them nothing changed, so a caret there stays on its text.
pub(super) fn places(old: &str, new: &str) -> Vec<(Range<usize>, String)> {
    let (gone, put) = super::editing::changed(old, new);
    // whole lines: they are compared as lines
    let from = old[..gone.start].rfind('\n').map_or(0, |i| i + 1);
    let rest = old[gone.end..]
        .find('\n')
        .map_or(old.len() - gone.end, |i| i + 1);
    let (gone, put) = (from..gone.end + rest, from..put.end + rest);
    let (a, b): (Vec<&str>, Vec<&str>) = (
        old[gone.clone()].split_inclusive('\n').collect(),
        new[put.clone()].split_inclusive('\n').collect(),
    );
    // typing: one place, and nothing to look for
    if a.len() < 3 || b.len() < 3 {
        let (gone, put) = super::editing::changed(old, new);
        return if gone.is_empty() && put.is_empty() {
            vec![]
        } else {
            vec![(gone, new[put].to_string())]
        };
    }
    let len = |v: &[&str]| v.iter().map(|l| l.len()).sum::<usize>();
    let mut out: Vec<_> = capture_diff_slices(Algorithm::Myers, &a, &b)
        .into_iter()
        .filter(|op| !matches!(op, DiffOp::Equal { .. }))
        .map(|op| {
            let (x, y) = (op.old_range(), op.new_range());
            let from = gone.start + len(&a[..x.start]);
            let was = &old[from..from + len(&a[x])];
            let now: String = b[y].concat();
            let (g, p) = super::editing::changed(was, &now);
            (from + g.start..from + g.end, now[p].to_string())
        })
        .collect();
    out.reverse();
    out
}

/// The text `pieces` make with the same choice for every clash.
pub(super) fn settle(pieces: &[Piece], choice: Choice) -> String {
    let n = pieces
        .iter()
        .filter(|p| matches!(p, Piece::Clash(_)))
        .count();
    build(pieces, &vec![choice; n]).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn going_back_keeps_what_co_authors_wrote() {
        let mut a = Arrivals::default();
        let first = a.step("one\n\ntwo\n\nthree\n");
        // typed here, then a co-author's change to another line, then one to the line typed in
        a.add("ONE\n\ntwo\n\nthree\n", "ONE\n\ntwo\n\nthree, theirs\n");
        let second = a.step("ONE\n\ntwo\n\nthree, theirs\n");
        assert_eq!(a.now(first).unwrap(), "one\n\ntwo\n\nthree, theirs\n");
        assert_eq!(a.now(second).unwrap(), "ONE\n\ntwo\n\nthree, theirs\n");
        let third = a.step("one\n\ntwo\n\nthree, theirs\n");
        a.add(
            "ONE\n\ntwo\n\nthree, theirs\n",
            "ONE, theirs\n\ntwo\n\nthree, theirs\n",
        );
        assert_eq!(
            a.now(third).unwrap(),
            "ONE, theirs\n\ntwo\n\nthree, theirs\n"
        );
    }

    #[test]
    fn places_make_the_new_text_and_leave_the_rest() {
        let old = "a\nb\nc\nd é\ne\nf\n";
        let new = "a1\nb\nc\nd è\ne\nnew\nf\n";
        let places = places(old, new);
        assert_eq!(places.len(), 3, "{places:?}");
        let mut text = old.to_string();
        for (r, t) in places {
            text.replace_range(r, &t);
        }
        assert_eq!(text, new);
        assert!(super::places(old, old).is_empty());
    }

    #[test]
    fn too_old_is_not_gone_back_to() {
        let mut a = Arrivals::default();
        let old = a.step("a\n");
        for _ in 0..=KEPT {
            a.add("a\n", "a\n");
        }
        assert!(a.now(old).is_none());
        let new = a.step("a\n");
        assert_eq!(a.now(new).as_deref(), Some("a\n"));
    }
}
