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

/// How the pages are shown: the file opened by a click shows them the same way, with what is at
/// this offset in view.
#[derive(Clone, Copy)]
pub(super) struct View {
    pub(super) at: usize,
    /// The caret goes there too.
    caret: bool,
    source_mode: bool,
    zoom: f32,
    scroll: Point<Pixels>,
}

impl Doc {
    /// The last layout's units are in: what they were typeset from (rtex keeps those files in its
    /// build folder until its next run), and the text of another file that this one's runs on from.
    pub(super) fn note_units(&mut self, units: Vec<engine::Unit>, cx: &mut Context<Self>) {
        self.units = units;
        let Some(r) = &self.rtex else { return };
        let src = engine::build_dir(&self.root, &self.path).join("src");
        let typeset = Whole::new(&r.main, &|f| std::fs::read_to_string(src.join(f)).ok());
        self.typeset = typeset.texts();
        // (nothing goes before the main file's text)
        if r.main != self.path {
            self.preview.run_on = self.whole().run_on(&self.units, &self.path);
            self.show_own_text(cx);
        }
    }

    /// The document as rtex has it.
    fn whole(&self) -> Whole {
        let main = self.rtex.as_ref().map_or("", |r| &r.main);
        let now = Whole::new(main, &|f| {
            if f == self.path {
                return Some(self.source.clone());
            }
            let other = self.other(f).filter(|t| !t.is_empty());
            other.or(self.typeset.get(f)).cloned()
        });
        Whole::since(&self.typeset, now)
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
                at: 0,
                caret: false,
                source_mode: self.source_mode,
                zoom: self.zoom,
                scroll: self.scroll.offset(),
            },
        });
        cx.notify();
    }

    /// The text of another file at (`x`, `y`) sp on `page`, where the click took block `bi`.
    pub(super) fn place_elsewhere(
        &self,
        page: u32,
        x: f64,
        y: f64,
        bi: Option<usize>,
    ) -> Option<Place> {
        let (unit, line) = self.preview.line_at(page, x, y)?;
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
        let whole = self.whole();
        let place = match unit {
            Some(u) => {
                let lines = self.preview.lines_of(u);
                whole.find(&self.units, u, &lines, (page, x, y), &self.path)
            }
            None => {
                let gt = glyphmap::glyph_text_of(&[&line.row]);
                let dl = self.preview.pages.get(&page)?;
                let here = dl.lines.iter().filter_map(|l| l.unit).collect();
                whole.find_note(&self.units, &here, &gt, glyphmap::char_at(&gt, x, y)?)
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
        let untouched = here.y == self.began_at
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
        self.began_at = px(-top.max(0.0));
        self.scroll.set_offset(point(here.x, self.began_at));
        cx.notify();
    }

    /// Come here from a click on this file's text on another one's pages.
    pub fn arrive(&mut self, from: Elsewhere, window: &mut Window, cx: &mut Context<Self>) {
        let Elsewhere { place, mut view } = from;
        self.leave(window, cx);
        self.set_source_mode(view.source_mode, window, cx);
        // the file may have changed since it was typeset there
        let now = document::origin::carried(&place.text, &self.source, place.at);
        let off = now.unwrap_or_else(|| {
            let places = super::history::places(&place.text, &self.source);
            super::editing::moved(&places, place.at)
        });
        self.set_caret(off, cx);
        let off = self.caret.take().map_or(off, |c| c.off);
        if self.source_mode {
            // the code editor starts there too, or the caret would follow its cursor to the top
            self.code
                .update(cx, |s, cx| s.set_selected_range(off..off, cx));
            self.code_at = Some(off);
        }
        self.focus.focus(window, cx);
        // the click's release (a double-click's second one too) comes here, and is not a click on
        // these pages: they can have other text at that spot
        (self.first_click, self.dragging, self.came) = (None, false, true);
        // no caret in a place that is not sure: what is typed there would be lost in the text
        (view.at, view.caret) = (off, place.caret && now.is_some());
        self.arriving = Some(view);
        self.arrived(window, cx);
    }

    /// Once the text there is typeset (rtex starts on a file as it opens): the caret in it, which
    /// needs the pages for its keys, the pages as they were where it was clicked, and it in view.
    /// A click meanwhile keeps the view.
    pub(super) fn arrived(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.arriving else { return };
        let off = view.at;
        let Some(bi) = self
            .block_of(off)
            .filter(|&b| !self.blocks[b].rows.is_empty())
        else {
            return;
        };
        self.arriving = None;
        if view.caret {
            self.set_caret(off, cx);
        }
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
