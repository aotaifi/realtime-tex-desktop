// The window around the documents: the title bar (the project's name, the tabs, the view switches
// and Export), the status bar.
use super::*;
use crate::ui::Tip;

/// The title bar's left inset, clear of the traffic lights (gpui-component's own padding).
const TRAFFIC_LIGHTS: f32 = if cfg!(target_os = "macos") {
    80.0
} else {
    12.0
};

impl Workspace {
    /// One row: the project's name over the project panel, the tabs, then the tools.
    pub(super) fn render_title_bar(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme().clone();
        let project = self
            .root
            .file_name()
            .map_or(String::new(), |n| n.to_string_lossy().to_string());
        let can_export = self.doc().is_some_and(|d| d.read(cx).tex);
        // the name's right edge on the project panel's, so the divider carries on its border
        let title_w = if self.fit.left {
            self.fit.left_w.get().max(TRAFFIC_LIGHTS)
        } else {
            TRAFFIC_LIGHTS
        };
        let title = div()
            .flex()
            .flex_none()
            .w(px(title_w))
            .h_full()
            .items_center()
            .gap_1p5()
            .pl(px(TRAFFIC_LIGHTS))
            .overflow_hidden()
            .text_sm()
            .font_weight(FontWeight::SEMIBOLD)
            // the tabs' hairline carries on under the name
            .border_b_1()
            .border_color(theme.border)
            // over the project panel, its glass: one pane of it from the traffic lights down
            .bg(crate::ui::palette::glass(&theme)
                .filter(|_| self.fit.left)
                .unwrap_or(theme.title_bar))
            .when(self.fit.left, |d| {
                d.pr_2()
                    .child(Icon::default().path("icons/folder-open.svg").small())
                    .child(div().min_w_0().truncate().child(project))
            });
        let divider = self.fit.left.then(|| {
            div()
                .flex_none()
                .w(px(1.0))
                .h_full()
                .bg(theme.border)
                .debug_selector(|| "title-divider".into())
        });
        let tex = self.doc().filter(|d| d.read(cx).tex);
        let tools = div()
            .flex()
            .flex_none()
            .h_full()
            .items_center()
            .gap_2()
            .pr_2()
            .debug_selector(|| "title-tools".into())
            // a press on a tool is the tool's: it neither moves the window nor keeps the box open
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.with_doc(cx, |d, cx| d.leave(window, cx));
                }),
            )
            .when_some(tex, |d, doc| {
                let source = doc.read(cx).source_mode;
                d.child(
                    div()
                        .relative()
                        .child(
                            Button::new("recompile")
                                .icon(Icon::default().path("icons/refresh-cw.svg"))
                                .xsmall()
                                .ghost()
                                .tip("Recompile: run the full LaTeX compile now (⌘⇧R)")
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.recompile(window, cx)),
                                ),
                        )
                        .children(self.tour_mark("recompile")),
                )
                .child(self.render_mode_switch(source, cx))
            })
            .child(
                div()
                    .relative()
                    .child(
                        Button::new("export")
                            .icon(Icon::default().path("icons/file-output.svg"))
                            .label("Export PDF")
                            .small()
                            .primary()
                            .disabled(!can_export)
                            .tooltip(crate::ui::keys_in(
                                "Typeset the whole document to a PDF (⌘⌥E)",
                            ))
                            .on_click(cx.listener(|this, _, _, cx| this.export(cx))),
                    )
                    .children(self.tour_mark("export")),
            );
        TitleBar::new()
            .h(px(TITLE_BAR_H))
            // the row draws its own padding and hairline: the tabs' line, open under the active tab
            .pl_0()
            .border_b_0()
            // the title paints its own part, the tabs theirs: nothing opaque lies under the
            // title's glass
            .bg(transparent_black())
            .child(
                // the bar's empty part moves the window: AppKit's drag starts from the press
                // itself (the title bar's own start-on-move did not drag here), and a
                // double-click zooms as in any Mac title bar; tabs and tools keep their presses
                div()
                    .id("title-drag")
                    .debug_selector(|| "title-drag".into())
                    .flex()
                    .flex_1()
                    .h_full()
                    // full screen, the kit's bar pads its left: the row still starts at the edge
                    .when(window.is_fullscreen(), |d| d.ml(px(-12.0)))
                    .on_mouse_down(MouseButton::Left, |ev, window, cx| {
                        cx.stop_propagation();
                        if ev.click_count == 2 {
                            window.titlebar_double_click();
                        } else {
                            window.start_window_move();
                        }
                    })
                    .child(title)
                    .children(divider)
                    // the tabs' bar paints where the layout puts it, never at last frame's width
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .bg(theme.title_bar)
                            .debug_selector(|| "title-tabs".into())
                            .child(
                                self.render_tabs(cx)
                                    .flex_1()
                                    .h_full()
                                    .items_end()
                                    .bg(transparent_black())
                                    // past the tabs, room to grab the window however many are open
                                    .suffix(
                                        div()
                                            .flex()
                                            .h_full()
                                            .child(div().flex_none().w(px(40.0)))
                                            .child(tools),
                                    ),
                            ),
                    ),
            )
    }

    fn render_tabs(&self, cx: &mut Context<Self>) -> TabBar {
        let weak = cx.entity().downgrade();
        // Zed's tabs: an unsaved file shows a dot before its name; the close button stays at the end
        let accent = cx.theme().blue;
        let tabs: Vec<Tab> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(ix, d)| {
                let d = d.read(cx);
                let close = Button::new(("close", ix))
                    .icon(Icon::default().path("icons/x.svg"))
                    .ghost()
                    .xsmall()
                    .tip("Close Tab (⌘W)")
                    .debug_selector(move || format!("tab-close-{ix}"))
                    .on_click(cx.listener(move |this, _, window, cx| this.close(ix, window, cx)));
                let lead = if d.dirty {
                    div()
                        .size(px(6.0))
                        .rounded_full()
                        .bg(accent)
                        .into_any_element()
                } else {
                    Icon::default()
                        .path(if d.tex {
                            "icons/file-text.svg"
                        } else {
                            "icons/file.svg"
                        })
                        .xsmall()
                        .into_any_element()
                };
                Tab::new()
                    .label(d.name().to_string())
                    .prefix(div().pl_2().flex().items_center().w(px(20.0)).child(lead))
                    // as far from the tab's right edge as from its top and bottom
                    .suffix(div().pr_1p5().child(close))
                    .debug_selector(move || format!("tab-{ix}"))
                    // its left border (drawn while active) on the project panel's divider, so the
                    // two make one line, not a 2 px one
                    .when(ix == 0 && self.fit.left, |t| t.ml(px(-1.0)))
                    // a press on a tab is the tab's: it neither moves nor zooms the window
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            })
            .collect();
        TabBar::new("tabs")
            .selected_index(self.active)
            .on_click(move |ix, window, cx| {
                let _ = weak.update(cx, |this, cx| {
                    this.with_doc(cx, |d, cx| d.leave(window, cx));
                    this.activate(*ix, cx)
                });
            })
            .children(tabs)
    }

    /// Visual (the typeset pages, edited in place) or Source (the file in a code editor).
    pub(super) fn render_mode_switch(
        &self,
        source: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme().clone();
        let option = |id: &'static str, icon: &'static str, on: bool, to: bool| {
            Button::new(id)
                .icon(Icon::default().path(icon))
                .label(if to { "Source" } else { "Visual" })
                .xsmall()
                .ghost()
                .selected(on)
                .debug_selector(move || id.into())
                .tooltip(crate::ui::keys_in(if to {
                    "Source: the LaTeX file beside its pages (⌘⇧E)"
                } else {
                    "Visual: edit on the typeset pages (⌘⇧E)"
                }))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.with_doc(cx, |d, cx| d.set_source_mode(to, window, cx))
                }))
        };
        div()
            .flex()
            .items_center()
            .p_1()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .debug_selector(|| "mode-switch".into())
            .child(option("mode-visual", "icons/eye.svg", !source, false))
            .child(option("mode-source", "icons/code.svg", source, true))
    }

    pub(super) fn render_zoom(&self, zoom: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let weak = cx.entity().downgrade();
        div()
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .child(
                Button::new("zoom-out")
                    .debug_selector(|| "zoom-out".into())
                    .icon(Icon::default().path("icons/zoom-out.svg"))
                    .ghost()
                    .xsmall()
                    .tip("Zoom Out (⌘-)")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.with_doc(cx, |d, cx| d.zoom_step(-1, window, cx))
                    })),
            )
            .child(
                Button::new("zoom")
                    .debug_selector(|| "zoom".into())
                    .label(format!("{}%", (zoom * 100.0).round()))
                    .ghost()
                    .xsmall()
                    .dropdown_caret(true)
                    // in the status bar: opens upward, its right edge on the button
                    .dropdown_menu_with_anchor(Anchor::BottomRight, move |mut menu, _, _| {
                        // the page as wide as the column, whatever the window
                        let fit = weak.clone();
                        menu = menu
                            .item(
                                PopupMenuItem::new("Fit Width").on_click(move |_, window, cx| {
                                    let _ = fit.update(cx, |this, cx| {
                                        this.with_doc(cx, |d, cx| d.fit_width(window, cx))
                                    });
                                }),
                            )
                            .separator();
                        for z in ZOOMS {
                            let weak = weak.clone();
                            menu = menu.item(
                                PopupMenuItem::new(format!("{}%", (z * 100.0).round()))
                                    .checked((z - zoom).abs() < 0.001)
                                    .on_click(move |_, window, cx| {
                                        let _ = weak.update(cx, |this, cx| {
                                            this.with_doc(cx, |d, cx| {
                                                d.set_zoom(z, None, window, cx)
                                            })
                                        });
                                    }),
                            );
                        }
                        menu
                    }),
            )
            .child(
                Button::new("zoom-in")
                    .debug_selector(|| "zoom-in".into())
                    .icon(Icon::default().path("icons/zoom-in.svg"))
                    .ghost()
                    .xsmall()
                    .tip("Zoom In (⌘=)")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.with_doc(cx, |d, cx| d.zoom_step(1, window, cx))
                    })),
            )
    }

    pub(super) fn render_status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let zoom = self
            .doc()
            .map(|d| d.read(cx))
            .filter(|d| d.view.is_some() || d.tex)
            .map(|d| d.zoom);
        let (status, pages) = match self.doc() {
            Some(d) => {
                let d = d.read(cx);
                let status = if !self.status.is_empty() {
                    self.status.clone()
                } else if d.status.is_empty() && d.compiling {
                    "Compiling… (this part is not live: the page updates after the full LaTeX run)"
                        .to_string()
                } else {
                    d.status.clone()
                };
                let (page, total) = d.page_position();
                (
                    status,
                    (d.tex && total > 0).then(|| format!("Page {page} of {total}")),
                )
            }
            None => (self.status.clone(), None),
        };
        let status = crate::ui::keys_in(&status);
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .h(px(STATUS_BAR_H))
            .p_1()
            .gap_2()
            .text_xs()
            .bg(theme.status_bar)
            .border_t_1()
            .border_color(theme.status_bar_border)
            .debug_selector(|| "status-bar".into())
            .text_color(theme.muted_foreground)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(
                        div()
                            .relative()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .relative()
                                    .child(
                                        Button::new("toggle-sidebar")
                                            .debug_selector(|| "toggle-sidebar".into())
                                            .icon(Icon::default().path("icons/panel-left.svg"))
                                            .ghost()
                                            .xsmall()
                                            .selected(self.fit.left)
                                            .tip("Show or Hide Project Panel (⌘\\)")
                                            .on_click(
                                                cx.listener(|this, _, _, cx| this.toggle_left(cx)),
                                            ),
                                    )
                                    .children(self.tour_mark("panel-toggle")),
                            )
                            .children(pages.map(|p| div().flex_none().child(p))),
                    )
                    .child(
                        div()
                            .relative()
                            .child(self.problems_button(cx))
                            .children(self.tour_mark("problems")),
                    )
                    .children(self.text_elsewhere(cx))
                    // a long message (a LaTeX error) cut short, whole in its tooltip
                    .child({
                        let text = if status.is_empty() {
                            "Ready".to_string()
                        } else {
                            status
                        };
                        let tip = text.clone();
                        div()
                            .id("status")
                            .truncate()
                            .tooltip(move |window, cx| {
                                gpui_kit::component::tooltip::Tooltip::new(tip.clone())
                                    .build(window, cx)
                            })
                            .child(text)
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_none()
                    .gap_2()
                    .pr_1()
                    // the pages' zoom (a PDF's or a picture's too), not the source editor's
                    .children(zoom.map(|z| self.render_zoom(z, cx)))
                    .child(
                        Button::new("toggle-terminal")
                            .debug_selector(|| "toggle-terminal".into())
                            .icon(Icon::default().path("icons/terminal.svg"))
                            .ghost()
                            .xsmall()
                            .selected(self.bottom == Some(Bottom::Terminal))
                            .tip("Show or Hide the Terminal (⌃`)")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.toggle_terminal(window, cx)),
                            ),
                    )
                    .child(
                        div()
                            .relative()
                            .child(
                                Button::new("toggle-logs")
                                    .debug_selector(|| "toggle-logs".into())
                                    .icon(Icon::default().path("icons/logs.svg"))
                                    .ghost()
                                    .xsmall()
                                    .selected(self.bottom == Some(Bottom::Logs))
                                    .tip("Show or Hide the rtex Log")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_bottom(Bottom::Logs, cx)
                                    })),
                            )
                            .children(self.tour_mark("logs")),
                    )
                    .child(
                        div()
                            .relative()
                            .child(
                                Button::new("settings")
                                    .debug_selector(|| "settings".into())
                                    .icon(Icon::default().path("icons/settings.svg"))
                                    .ghost()
                                    .xsmall()
                                    .tip("Settings (⌘,)")
                                    .on_click(|_, _, cx| open_settings(cx)),
                            )
                            .children(self.tour_mark("settings")),
                    )
                    .child(
                        Button::new("toggle-inspector")
                            .debug_selector(|| "toggle-inspector".into())
                            .icon(Icon::default().path("icons/panel-right.svg"))
                            .ghost()
                            .xsmall()
                            .selected(self.fit.right)
                            .tip("Show or Hide Sidebar (⌥⌘\\)")
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_right(cx))),
                    ),
            )
    }

    /// For a main file that only \input's others: they are named, each a link that opens it,
    /// since its own pages have nothing to edit.
    fn text_elsewhere(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let files = self.doc()?.read(cx).text_elsewhere();
        (!files.is_empty()).then(|| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_1()
                .child("To edit, open")
                .children(files.into_iter().enumerate().map(|(i, f)| {
                    Button::new(("text-elsewhere", i))
                        .label(f.clone())
                        .link()
                        .xsmall()
                        .on_click(
                            cx.listener(move |this, _, window, cx| {
                                this.open(f.clone(), window, cx)
                            }),
                        )
                }))
        })
    }

    /// A notice over the pages when the open file changed on disk while it has unsaved edits
    /// here: the user keeps their version or takes the file's.
    pub(super) fn render_conflict(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let doc = self.doc()?.clone();
        let msg = doc.read(cx).conflict_summary()?;
        let theme = cx.theme().clone();
        let (mine, disk) = (doc.clone(), doc);
        Some(
            div()
                .absolute()
                .top_2()
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .id("disk-conflict")
                        .flex()
                        .items_center()
                        .gap_3()
                        .px_3()
                        .py_2()
                        .max_w(px(760.0))
                        .rounded_lg()
                        .border_1()
                        .border_color(theme.warning)
                        .bg(theme.popover)
                        .text_color(theme.popover_foreground)
                        .shadow_lg()
                        .child(
                            Icon::default()
                                .path("icons/triangle-alert.svg")
                                .text_color(theme.warning),
                        )
                        .child(
                            div().text_sm().child(format!(
                                "{msg} Keep your version, or load the one on disk (undo brings yours back)."
                            )),
                        )
                        .child(
                            Button::new("conflict-mine")
                                .label("Keep mine")
                                .outline()
                                .small()
                                .on_click(cx.listener(move |_, _, window, cx| {
                                    mine.update(cx, |d, cx| d.resolve_conflict(true, window, cx))
                                })),
                        )
                        .child(
                            Button::new("conflict-disk")
                                .label("Load from disk")
                                .primary()
                                .small()
                                .on_click(cx.listener(move |_, _, window, cx| {
                                    disk.update(cx, |d, cx| d.resolve_conflict(false, window, cx))
                                })),
                        ),
                )
                .into_any_element(),
        )
    }

    /// The terminal under the pages, started in the project's folder the first time; a second
    /// toggle hides it (the shell keeps running).
    pub(super) fn toggle_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.bottom == Some(Bottom::Terminal) {
            self.bottom = None;
            cx.notify();
            return;
        }
        if self.terminal.is_none() {
            let root = self.root.clone();
            self.terminal = Some(cx.new(|cx| crate::ui::terminal::Terminal::new(root, window, cx)));
        }
        self.bottom = Some(Bottom::Terminal);
        if let Some(t) = &self.terminal {
            let focus = t.read(cx).focus.clone();
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    /// The problems or the log under the pages, or neither: a second click closes it.
    fn toggle_bottom(&mut self, b: Bottom, cx: &mut Context<Self>) {
        self.bottom = (self.bottom != Some(b)).then_some(b);
        cx.notify();
    }

    /// The count of the open file's errors and warnings, in red while there are errors; a click
    /// lists them under the pages.
    fn problems_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let problems = self
            .doc()
            .map(|d| d.read(cx).problems.clone())
            .unwrap_or_default();
        let errors = problems.iter().filter(|p| p.severity == "error").count();
        let warnings = problems.len() - errors;
        let plural = |n: usize, w: &str| format!("{n} {w}{}", if n == 1 { "" } else { "s" });
        let (icon, color) = if errors > 0 {
            ("icons/circle-x.svg", theme.danger)
        } else if warnings > 0 {
            ("icons/triangle-alert.svg", theme.warning)
        } else {
            ("icons/circle-check.svg", theme.muted_foreground)
        };
        Button::new("toggle-problems")
            .debug_selector(|| "toggle-problems".into())
            .icon(Icon::default().path(icon).text_color(color))
            .label(problems.len().to_string())
            .ghost()
            .xsmall()
            .selected(self.bottom == Some(Bottom::Problems))
            .tip(format!(
                "Problems: {}, {}",
                plural(errors, "error"),
                plural(warnings, "warning")
            ))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_bottom(Bottom::Problems, cx)))
    }

    /// The open file's errors and warnings from its last full run; a click on one in this file
    /// brings its line into view.
    pub(super) fn render_problems(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let (problems, offsets) = match self.doc() {
            Some(d) => {
                let d = d.read(cx);
                let offs: Vec<_> = d.problems.iter().map(|p| d.problem_offset(p)).collect();
                (d.problems.clone(), offs)
            }
            None => (vec![], vec![]),
        };
        let rows = problems
            .into_iter()
            .zip(offsets)
            .enumerate()
            .map(|(i, (p, off))| {
                let (icon, color) = if p.severity == "error" {
                    ("icons/circle-x.svg", theme.danger)
                } else {
                    ("icons/triangle-alert.svg", theme.warning)
                };
                let place = match (&p.file, p.line) {
                    (Some(f), Some(l)) => format!("{}:{l}", f.trim_start_matches("./")),
                    (None, Some(l)) => format!("line {l}"),
                    (Some(f), None) => f.trim_start_matches("./").to_string(),
                    (None, None) => String::new(),
                };
                div()
                    .id(("problem", i))
                    .flex()
                    .items_start()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .when(off.is_some(), |d| {
                        d.cursor_pointer()
                            .hover(|s| s.bg(theme.list_hover))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(off) = off {
                                    this.with_doc(cx, |d, cx| d.jump_to(off, cx));
                                }
                            }))
                    })
                    .child(
                        Icon::default()
                            .path(icon)
                            .text_color(color)
                            .xsmall()
                            .mt(px(2.0)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(
                                div()
                                    .flex()
                                    .gap_2()
                                    .child(div().text_color(theme.foreground).child(p.message))
                                    .child(div().text_color(theme.muted_foreground).child(place)),
                            )
                            .children(p.context.filter(|c| !c.is_empty()).map(|c| {
                                div()
                                    .font_family(crate::ui::editor::MONO)
                                    .text_color(theme.muted_foreground)
                                    .truncate()
                                    .child(c)
                            })),
                    )
            });
        let rows: Vec<_> = rows.collect();
        div()
            .id("problems")
            .size_full()
            .overflow_y_scroll()
            .p_1()
            .bg(crate::ui::palette::panel(&theme))
            .border_t_1()
            .border_color(theme.border)
            .text_xs()
            .when(rows.is_empty(), |d| {
                d.p_2()
                    .text_color(theme.muted_foreground)
                    .child("No problems in the last LaTeX run")
            })
            .children(rows)
    }

    /// The open file's rtex log (its events and stderr), kept scrolled to its end as lines come in.
    pub(super) fn render_logs(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let log = self
            .doc()
            .map(|d| d.read(cx).log.clone())
            .unwrap_or_default();
        if log.len() != self.log_seen {
            self.log_seen = log.len();
            self.log_scroll.scroll_to_bottom();
        }
        div()
            .id("rtex-log")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.log_scroll)
            .p_2()
            .bg(crate::ui::palette::panel(&theme))
            .border_t_1()
            .border_color(theme.border)
            .font_family(crate::ui::editor::MONO)
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(if log.is_empty() {
                "rtex has written nothing yet".to_string()
            } else {
                log
            })
    }
}

/// What the panel under the pages shows.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Bottom {
    Problems,
    Logs,
    Terminal,
}

#[cfg(test)]
mod e2e {
    use super::super::Workspace;
    use super::TRAFFIC_LIGHTS;
    use crate::engine;
    use crate::ui::settings::AppSettings;
    use gpui_kit::test::{ElementSnapshot, TestEventExt, TestQueryExt, TestWindowExt};
    use gpui_kit::{
        Bounds, ElementId, MouseButton, Pixels, Role, TestAppContext, VisualTestContext, Window,
        px, size,
    };
    use std::time::{Duration, Instant};

    /// One row on top: the open files' tabs in the title bar, the first on the project
    /// panel's border (or past the traffic lights with the panel hidden), Export after the view
    /// switch, which reads Visual and Source; a click on a tab closes the source box of the file
    /// it leaves.
    /// `cargo test --release tabs_sit_in_the_title_bar -- --ignored --nocapture` (opens a
    /// document with rtex).
    #[gpui_kit::test]
    #[ignore]
    fn tabs_sit_in_the_title_bar(cx: &mut TestAppContext) {
        let dir = std::env::temp_dir().join(format!("rtd-title-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let tex = "\\documentclass{article}\n\\begin{document}\nSome text.\n\\end{document}\n";
        std::fs::write(dir.join("main.tex"), tex).unwrap();
        std::fs::write(dir.join("notes.txt"), "notes").unwrap();
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(AppSettings::default());
        });
        engine::configure("", "/Library/TeX/texbin");
        let (ws, cx) = cx.add_window_view(|window: &mut Window, cx| {
            Workspace::new(dir.clone(), Some("main.tex".into()), window, cx)
        });
        cx.simulate_resize(size(px(1460.0), px(900.0)));
        let frames = |cx: &mut VisualTestContext| {
            // the title measures the project panel on one frame and spans it on the next
            for _ in 0..3 {
                cx.run_until_parked();
            }
        };
        frames(cx);
        let tab = |window: &Window, name: &str| -> Bounds<Pixels> {
            let tabs: Vec<ElementSnapshot> = window
                .find_all_by_label(name)
                .into_iter()
                .filter(|e| e.role() == Some(Role::Tab))
                .collect();
            assert_eq!(tabs.len(), 1, "one tab for {name}");
            tabs[0].bounds()
        };
        cx.update(|window, _| {
            let bar = window.find("title-bar").bounds();
            let main = tab(window, "main.tex");
            assert!(
                main.top() >= bar.top() && main.bottom() <= bar.bottom(),
                "the tab {main:?} in the title bar {bar:?}"
            );
            assert_eq!(
                main.bottom(),
                bar.bottom(),
                "the active tab reaches the ribbon"
            );
            let switch = window.find("mode-source").bounds();
            for name in ["Visual", "Source"] {
                let label = window.find_all_by_label(name);
                assert_eq!(label.len(), 1, "the view switch reads {name}");
                let b = label[0].bounds();
                assert!(
                    b.top() >= bar.top() && b.bottom() <= bar.bottom(),
                    "{name} {b:?} in the title bar"
                );
            }
            let export = window.find("export").bounds();
            assert!(
                export.left() >= switch.right(),
                "Export after the view switch"
            );
            assert!(export.bottom() <= bar.bottom());
            // the project panel's border: the handle that starts under the title bar
            let border = window
                .find_all(ElementId::NamedInteger("resizable-handle".into(), 0))
                .into_iter()
                .map(|h| h.bounds())
                .find(|h| h.top() == bar.bottom())
                .expect("the project panel's border")
                .center()
                .x;
            // the active tab's left border is the divider, on the panel's border
            assert!(
                (main.left() - border).abs() <= px(0.5),
                "the first tab {main:?} on the project panel's border at {border:?}"
            );
        });

        // typeset, a source box open on the pages; a click on the other tab closes it
        let doc = cx.read(|cx| ws.read(cx).tabs[0].clone());
        let until = Instant::now() + Duration::from_secs(60);
        while cx.read(|cx| doc.read(cx).page_position().1 == 0) {
            assert!(Instant::now() < until, "timed out waiting for the pages");
            std::thread::sleep(Duration::from_millis(20));
            cx.run_until_parked();
        }
        ws.update_in(cx, |ws, window, cx| ws.open("notes.txt".into(), window, cx));
        ws.update(cx, |ws, cx| ws.activate(0, cx));
        frames(cx);
        doc.update_in(cx, |d, window, cx| {
            let at = d.source.find("Some text").unwrap();
            d.edit_at(at, window, cx)
        });
        frames(cx);
        assert!(cx.read(|cx| doc.read(cx).box_open()), "the box open");
        cx.update(|window, cx| {
            let at = tab(window, "notes.txt").center();
            window.pointer_move(at, None, cx);
            window.pointer_down(at, MouseButton::Left, cx);
            window.pointer_up(at, MouseButton::Left, cx);
        });
        frames(cx);
        assert_eq!(cx.read(|cx| ws.read(cx).active), 1, "the clicked tab shown");
        assert!(!cx.read(|cx| doc.read(cx).box_open()), "the box closed");

        // the project panel hidden: no name, the tabs from the traffic lights on
        ws.update(cx, |ws, cx| ws.toggle_left(cx));
        frames(cx);
        cx.update(|window, _| {
            assert_eq!(tab(window, "main.tex").left(), px(TRAFFIC_LIGHTS));
        });
        let _ = std::fs::remove_dir_all(&dir);
    }
}
