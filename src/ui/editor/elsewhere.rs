// Text of another file on this one's pages: a click on it opens that file, on the same pages, with
// the caret at the clicked word.
use super::navigation::MARGIN;
use super::*;
use document::origin::{Place, Whole};

/// Where a click on another file's text leads.
pub struct Elsewhere {
    place: Place,
    view: View,
}

impl Elsewhere {
    pub fn file(&self) -> &str {
        &self.place.file
    }
}

/// How the pages are shown: the file opened by a click shows them the same way.
#[derive(Clone, Copy)]
pub(super) struct View {
    source_mode: bool,
    zoom: f32,
    scroll: Point<Pixels>,
}

impl Doc {
    /// The document as LaTeX last read it: rtex keeps those files in its build folder.
    pub(super) fn whole(&self) -> Whole {
        let src = engine::build_dir(&self.root, &self.path).join("src");
        let main = self.rtex.as_ref().map_or("", |r| &r.main);
        Whole::new(main, &|f| std::fs::read_to_string(src.join(f)).ok())
    }

    /// After a click: if it was on text of another file, that is where to go.
    pub(super) fn click_elsewhere(&mut self, cx: &mut Context<Self>) {
        let Some((page, x, y, bi)) = self.first_click else {
            return;
        };
        let Some(place) = self.place_elsewhere(page, x, y, bi) else {
            return;
        };
        self.elsewhere = Some(Elsewhere {
            place,
            view: View {
                source_mode: self.source_mode,
                zoom: self.zoom,
                scroll: self.scroll.offset(),
            },
        });
        cx.notify();
    }

    /// The text of another file at (`x`, `y`) sp on `page`, where the click took block `bi`.
    fn place_elsewhere(&self, page: u32, x: f64, y: f64, bi: Option<usize>) -> Option<Place> {
        let line = self.preview.line_at(page, x, y)?;
        let unit = line.row.dl.lines[line.row.line].unit;
        // a paragraph of this file has another one's text only where that is brought in, or goes
        // on after this file's end
        let runs_on = bi.is_some_and(|i| {
            let text = &self.source[self.blocks[i].range.clone()];
            let end = !self.source.contains("\\end{document}");
            text.contains("\\input")
                || text.contains("\\subfile")
                || end && i + 1 == self.blocks.len()
        });
        if !runs_on && self.own_units().any(|u| Some(u) == unit) {
            return None;
        }
        let lines = match unit {
            Some(u) => self.preview.lines_of(u),
            None => vec![line],
        };
        let rows: Vec<_> = lines
            .iter()
            .filter(|r| r.page == page)
            .map(|r| &r.row)
            .collect();
        let gt = glyphmap::glyph_text_of(&rows);
        let at = glyphmap::char_at(&gt, x, y)?;
        let whole = self.whole();
        let place = match unit {
            Some(u) => whole.find(&self.units, u, &gt, at),
            None => {
                let dl = self.preview.pages.get(&page)?;
                let here = dl.lines.iter().filter_map(|l| l.unit).collect();
                whole.find_note(&self.units, &here, &gt, at)
            }
        }?;
        // (a .bbl is LaTeX's)
        (place.file != self.path && place.file.ends_with(".tex")).then_some(place)
    }

    /// The units of this file's text.
    fn own_units(&self) -> impl Iterator<Item = i64> + '_ {
        let own = |f: &str| f.trim_start_matches("./") == self.path;
        self.units
            .iter()
            .filter(move |u| u.file.as_deref().is_some_and(own))
            .map(|u| u.uid)
    }

    /// The pages of a file that another one brings in, at its own text: they begin with other
    /// files'. Until it has been clicked or scrolled (a later layout can move that text).
    pub(super) fn show_own_text(&mut self, cx: &mut Context<Self>) {
        let here = self.scroll.offset();
        let untouched = here == self.began_at
            && self.arriving.is_none()
            && self.active.is_none()
            && self.selected.is_none()
            // (Source mode puts it at the start)
            && self.caret.as_ref().is_none_or(|c| c.off == 0);
        if !untouched {
            return;
        }
        let first = self.preview.run_on.into_iter().chain(self.own_units());
        let line = first.flat_map(|u| self.preview.lines_of(u)).next();
        let Some(line) = line else { return };
        let top = self.page_y(line.page) + page_px(line.bbox[1], self.zoom) - MARGIN;
        self.began_at = point(here.x, px(-top.max(0.0)));
        self.scroll.set_offset(self.began_at);
        cx.notify();
    }

    /// Come here from a click on this file's text on another one's pages.
    pub fn arrive(&mut self, from: Elsewhere, window: &mut Window, cx: &mut Context<Self>) {
        let Elsewhere { place, view } = from;
        self.leave(window, cx);
        self.set_source_mode(view.source_mode, window, cx);
        // the file may have changed since it was typeset there
        let places = super::history::places(&place.text, &self.source);
        let off = super::editing::moved(&places, place.at);
        self.set_caret(off, cx);
        if let Some(c) = self.caret.as_ref().filter(|_| self.source_mode) {
            // the code editor starts there too, or the caret would follow its cursor to the top
            let off = c.off;
            self.code
                .update(cx, |s, cx| s.set_selected_range(off..off, cx));
            self.code_at = Some(off);
        }
        self.focus.focus(window, cx);
        self.arriving = Some(view);
        self.arrived(window, cx);
    }

    /// Once the text at the caret is typeset (rtex starts on a file as it opens): the pages as
    /// they were where it was clicked, and it in view. A click meanwhile keeps the view.
    pub(super) fn arrived(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((view, off)) = self.arriving.zip(self.caret.as_ref().map(|c| c.off)) else {
            return;
        };
        let Some(bi) = self
            .block_of(off)
            .filter(|&b| !self.blocks[b].rows.is_empty())
        else {
            return;
        };
        self.arriving = None;
        self.set_zoom(view.zoom, None, window, cx);
        self.scroll.set_offset(view.scroll);
        self.scroll_to(off, true, cx);
        // a formula or a picture takes no caret: selected, as by a click on it
        if !self.is_text_block(bi) {
            let start = self.blocks[bi].range.start;
            (self.caret, self.selected) = (None, Some((start, start)));
        }
        cx.notify();
    }
}
