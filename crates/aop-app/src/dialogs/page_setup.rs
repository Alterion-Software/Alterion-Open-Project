//! Page Setup, before printing a view.
//!
//! Owned by the print and export work (Package 11 in `docs/MSP-PARITY.md`),
//! which is also the only work that changes the Print and Export pages.
//!
//! The dialog has Microsoft Project's six tabs: Page (scaling and the first
//! page number), Margins (each edge and the borders), Header and Footer (three
//! aligned texts each, with the codes Project inserts), Legend (where it goes,
//! its text and the width of its text box) and View (the sheet on every page,
//! notes, blank pages and fitting the timescale). Paper and orientation are
//! set on the Print page beside the preview, where their effect is seen.
//!
//! The setup is kept per view, as Project keeps it: the Gantt Chart and the
//! Resource Sheet can each have their own margins and header. It is held on
//! the interface thread rather than on `AppState`, which takes no new fields,
//! so that the plan's view settings (`views::persisted`) can save and restore
//! it without the app in hand. The Print and Export pages read the current
//! view's whenever they make a document, and watch the gpui `Global` this
//! sets on every change so the preview follows it.

use std::cell::RefCell;
use std::collections::BTreeMap;

use gpui::{App, Context, Entity, FocusHandle, Global, Window, div, prelude::*, px};

use aop_core::pdf::{Band, Borders, CODES, LegendOn, PageSetup, Scaling, Stamp, expand};

use crate::controls::{Button, Checkbox, Choice, Select, TextInput, TextInputEvent};
use crate::extra_dialogs::{frame, labelled, note, take_focus};
use crate::state::Edit;
use crate::theme::ActiveTheme;
use crate::workspace::Shared;

/// A signal set as a global on every change to a page setup, so the pages
/// watching it (the Print page's preview) are told. The setups themselves
/// are kept per view below.
pub struct PageSetupGlobal;

impl Global for PageSetupGlobal {}

thread_local! {
    /// Each view's page setup, by the view's name. A view with none here
    /// prints with Project's defaults.
    static SETUPS: RefCell<BTreeMap<String, PageSetup>> = const { RefCell::new(BTreeMap::new()) };
}

/// The name the current view's page setup is kept under.
fn current_view() -> String {
    crate::views::forms::shown_view().label().to_string()
}

/// The current view's page setup, Project's defaults until somebody changes
/// it.
pub fn current(_cx: &App) -> PageSetup {
    setup_for(&current_view())
}

/// The page setup of the view of that name.
pub fn setup_for(view: &str) -> PageSetup {
    SETUPS.with(|setups| setups.borrow().get(view).cloned()).unwrap_or_default()
}

/// Replace the current view's page setup. Anything watching the global (the
/// Print page's preview) is told.
pub fn set(setup: PageSetup, cx: &mut App) {
    set_for(&current_view(), setup);
    cx.set_global(PageSetupGlobal);
}

/// Replace one view's page setup. Project's defaults are not kept, so a
/// view put back to them saves as a view never changed.
pub fn set_for(view: &str, setup: PageSetup) {
    SETUPS.with(|setups| {
        let mut setups = setups.borrow_mut();
        if setup == PageSetup::default() {
            setups.remove(view);
        } else {
            setups.insert(view.to_string(), setup);
        }
    });
}

/// Every view's page setup that is not Project's default, by view name.
pub fn all() -> BTreeMap<String, PageSetup> {
    SETUPS.with(|setups| setups.borrow().clone())
}

/// Put every view's page setup back as a plan saved it, the rest to
/// Project's defaults.
pub fn replace_all(setups: BTreeMap<String, PageSetup>) {
    SETUPS.with(|held| *held.borrow_mut() = setups);
}

/// The tabs, in Project's order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Page,
    Margins,
    Header,
    Footer,
    Legend,
    View,
}

impl Tab {
    const ORDER: [Tab; 6] = [Tab::Page, Tab::Margins, Tab::Header, Tab::Footer, Tab::Legend, Tab::View];

    fn label(self) -> &'static str {
        match self {
            Tab::Page => "Page",
            Tab::Margins => "Margins",
            Tab::Header => "Header",
            Tab::Footer => "Footer",
            Tab::Legend => "Legend",
            Tab::View => "View",
        }
    }
}

/// Which of a band's three texts is being edited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Align {
    Left,
    Center,
    Right,
}

impl Align {
    const ORDER: [Align; 3] = [Align::Left, Align::Center, Align::Right];

    fn label(self) -> &'static str {
        match self {
            Align::Left => "Left",
            Align::Center => "Center",
            Align::Right => "Right",
        }
    }

    fn of(self, band: &mut Band) -> &mut String {
        match self {
            Align::Left => &mut band.left,
            Align::Center => &mut band.center,
            Align::Right => &mut band.right,
        }
    }
}

/// The number boxes, each read whenever it changes.
struct Numbers {
    percent: Entity<TextInput>,
    wide: Entity<TextInput>,
    tall: Entity<TextInput>,
    first_page: Entity<TextInput>,
    top: Entity<TextInput>,
    bottom: Entity<TextInput>,
    left: Entity<TextInput>,
    right: Entity<TextInput>,
    legend_width: Entity<TextInput>,
}

/// Page Setup.
pub struct PageSetupDialog {
    shared: Shared,
    focus: FocusHandle,
    tab: Tab,
    /// The setup being edited. Nothing changes until OK.
    draft: PageSetup,
    header_align: Align,
    footer_align: Align,
    header: Entity<TextInput>,
    footer: Entity<TextInput>,
    legend: Entity<TextInput>,
    numbers: Numbers,
}

/// A number box that writes what it holds into the draft while it parses.
fn number(
    text: String,
    cx: &mut Context<PageSetupDialog>,
    write: impl Fn(&mut PageSetup, &str) + 'static,
) -> Entity<TextInput> {
    let input = cx.new(|cx| {
        let mut input = TextInput::new("", cx);
        input.set_text(text, cx);
        input
    });
    cx.subscribe(&input, move |this, input, event: &TextInputEvent, cx| {
        if *event == TextInputEvent::Changed {
            let text = input.read(cx).text().trim().to_string();
            write(&mut this.draft, &text);
            cx.notify();
        }
    })
    .detach();
    input
}

/// A millimetre value from a box, kept to something a page can have.
fn millimetres(text: &str) -> Option<f32> {
    text.parse::<f32>().ok().filter(|v| v.is_finite()).map(|v| v.clamp(0.0, 100.0))
}

/// One of a band's texts, written back whenever it changes.
fn band_input(
    text: String,
    cx: &mut Context<PageSetupDialog>,
    write: impl Fn(&mut PageSetupDialog, String) + 'static,
) -> Entity<TextInput> {
    let input = cx.new(|cx| {
        let mut input = TextInput::multi_line("", cx);
        input.set_text(text, cx);
        input
    });
    cx.subscribe(&input, move |this, input, event: &TextInputEvent, cx| {
        if *event == TextInputEvent::Changed {
            let text = input.read(cx).text().to_string();
            write(this, text);
            cx.notify();
        }
    })
    .detach();
    input
}

impl PageSetupDialog {
    pub fn new(shared: &Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        take_focus(&focus, window, cx);
        let draft = current(cx);

        let (percent, wide, tall) = match draft.scaling {
            Scaling::AdjustTo(p) => (p, 1, 1),
            Scaling::FitTo { wide, tall } => (100, wide, tall),
        };
        let m = draft.margins;
        let numbers = Numbers {
            percent: number(percent.to_string(), cx, |d, t| {
                if let (Ok(p), Scaling::AdjustTo(_)) = (t.parse::<u16>(), d.scaling) {
                    d.scaling = Scaling::AdjustTo(p.clamp(10, 500));
                }
            }),
            wide: number(wide.to_string(), cx, |d, t| {
                if let (Ok(w), Scaling::FitTo { tall, .. }) = (t.parse::<u16>(), d.scaling) {
                    d.scaling = Scaling::FitTo { wide: w.max(1), tall };
                }
            }),
            tall: number(tall.to_string(), cx, |d, t| {
                if let (Ok(h), Scaling::FitTo { wide, .. }) = (t.parse::<u16>(), d.scaling) {
                    d.scaling = Scaling::FitTo { wide, tall: h.max(1) };
                }
            }),
            first_page: number(
                draft.first_page_number.map(|n| n.to_string()).unwrap_or_else(|| "Auto".to_string()),
                cx,
                |d, t| {
                    // Anything that is not a number is Project's "Auto".
                    d.first_page_number = t.parse::<u32>().ok();
                },
            ),
            top: number(m.top_mm.to_string(), cx, |d, t| {
                if let Some(v) = millimetres(t) {
                    d.margins.top_mm = v;
                }
            }),
            bottom: number(m.bottom_mm.to_string(), cx, |d, t| {
                if let Some(v) = millimetres(t) {
                    d.margins.bottom_mm = v;
                }
            }),
            left: number(m.left_mm.to_string(), cx, |d, t| {
                if let Some(v) = millimetres(t) {
                    d.margins.left_mm = v;
                }
            }),
            right: number(m.right_mm.to_string(), cx, |d, t| {
                if let Some(v) = millimetres(t) {
                    d.margins.right_mm = v;
                }
            }),
            legend_width: number(draft.legend_width_mm.to_string(), cx, |d, t| {
                if let Some(v) = millimetres(t) {
                    d.legend_width_mm = v;
                }
            }),
        };

        let header = band_input(draft.header.center.clone(), cx, |this, text| {
            *this.header_align.of(&mut this.draft.header) = text;
        });
        let footer = band_input(draft.footer.center.clone(), cx, |this, text| {
            *this.footer_align.of(&mut this.draft.footer) = text;
        });
        let legend = band_input(draft.legend_text.clone(), cx, |this, text| this.draft.legend_text = text);

        Self {
            shared: shared.clone(),
            focus,
            tab: Tab::Page,
            draft,
            header_align: Align::Center,
            footer_align: Align::Center,
            header,
            footer,
            legend,
            numbers,
        }
    }

    /// Put the draft back into every box, after it was replaced wholesale.
    fn refill(&mut self, cx: &mut Context<Self>) {
        let d = &self.draft;
        let (percent, wide, tall) = match d.scaling {
            Scaling::AdjustTo(p) => (p, 1, 1),
            Scaling::FitTo { wide, tall } => (100, wide, tall),
        };
        let first = d.first_page_number.map(|n| n.to_string()).unwrap_or_else(|| "Auto".to_string());
        let n = &self.numbers;
        let boxes = [
            (&n.percent, percent.to_string()),
            (&n.wide, wide.to_string()),
            (&n.tall, tall.to_string()),
            (&n.first_page, first),
            (&n.top, d.margins.top_mm.to_string()),
            (&n.bottom, d.margins.bottom_mm.to_string()),
            (&n.left, d.margins.left_mm.to_string()),
            (&n.right, d.margins.right_mm.to_string()),
            (&n.legend_width, d.legend_width_mm.to_string()),
            (&self.legend, d.legend_text.clone()),
        ];
        for (input, text) in boxes {
            input.update(cx, |input, cx| input.set_text(text, cx));
        }
        self.align(false, self.header_align, cx);
        self.align(true, self.footer_align, cx);
    }

    /// Show another of a band's three texts in its box.
    fn align(&mut self, footer: bool, align: Align, cx: &mut Context<Self>) {
        let (input, text) = if footer {
            self.footer_align = align;
            (self.footer.clone(), align.of(&mut self.draft.footer).clone())
        } else {
            self.header_align = align;
            (self.header.clone(), align.of(&mut self.draft.header).clone())
        };
        input.update(cx, |input, cx| input.set_text(text, cx));
        cx.notify();
    }

    /// Put a code at the end of the text being edited, as Project's
    /// General and Project Fields lists do.
    fn insert(&mut self, which: Which, code: &str, cx: &mut Context<Self>) {
        let (input, text) = match which {
            Which::Header => (self.header.clone(), self.header_align.of(&mut self.draft.header)),
            Which::Footer => (self.footer.clone(), self.footer_align.of(&mut self.draft.footer)),
            Which::Legend => (self.legend.clone(), &mut self.draft.legend_text),
        };
        text.push_str(code);
        let text = text.clone();
        input.update(cx, |input, cx| input.set_text(text, cx));
        cx.notify();
    }

    fn tabs(&self, cx: &mut Context<Self>) -> gpui::Div {
        let mut row = div().flex().gap(px(4.0)).mb(px(12.0));
        for (index, tab) in Tab::ORDER.into_iter().enumerate() {
            let this = cx.entity().downgrade();
            row = row.child(Button::new(("page-setup-tab", index), tab.label()).selected(tab == self.tab).ghost().on_click(
                move |_, _, cx| {
                    let _ = this.update(cx, |this, cx| {
                        this.tab = tab;
                        cx.notify();
                    });
                },
            ));
        }
        row
    }

    fn page_tab(&self, cx: &mut Context<Self>) -> gpui::Div {
        let fit = matches!(self.draft.scaling, Scaling::FitTo { .. });
        let this = cx.entity().downgrade();
        let wide = self.numbers.wide.clone();
        let tall = self.numbers.tall.clone();
        let percent = self.numbers.percent.clone();
        let scaling = Select::new(
            "page-setup-scaling",
            if fit { "fit" } else { "adjust" },
            vec![Choice::new("adjust", "Adjust to"), Choice::new("fit", "Fit to")],
        )
        .on_change(move |value, _, cx| {
            let fit = value == "fit";
            let read = |input: &Entity<TextInput>, cx: &App| input.read(cx).text().trim().parse::<u16>().ok();
            let (w, t, p) = (read(&wide, cx), read(&tall, cx), read(&percent, cx));
            let _ = this.update(cx, |this, cx| {
                this.draft.scaling = if fit {
                    Scaling::FitTo { wide: w.unwrap_or(1).max(1), tall: t.unwrap_or(1).max(1) }
                } else {
                    Scaling::AdjustTo(p.unwrap_or(100).clamp(10, 500))
                };
                cx.notify();
            });
        });
        let amount = if fit {
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(div().w(px(52.0)).child(self.numbers.wide.clone()))
                .child("pages wide by")
                .child(div().w(px(52.0)).child(self.numbers.tall.clone()))
                .child("tall")
        } else {
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(div().w(px(60.0)).child(self.numbers.percent.clone()))
                .child("% normal size")
        };
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(labelled("Scaling", 130.0, scaling.width(140.0), cx))
            .child(labelled("", 130.0, amount, cx))
            .child(labelled("First page number", 130.0, div().w(px(80.0)).child(self.numbers.first_page.clone()), cx))
            .child(note(
                "Fit to shrinks the view until it fits in that many pages and never enlarges it. Type Auto, or leave the box empty, to number from one. Paper and orientation are on the Print page.",
                false,
                cx,
            ))
    }

    fn margins_tab(&self, cx: &mut Context<Self>) -> gpui::Div {
        let this = cx.entity().downgrade();
        let borders = Select::new(
            "page-setup-borders",
            self.draft.borders.label(),
            Borders::ORDER.iter().map(|b| Choice::plain(b.label())).collect(),
        )
        .on_change(move |value, _, cx| {
            if let Some(borders) = Borders::ORDER.into_iter().find(|b| b.label() == value) {
                let _ = this.update(cx, |this, cx| {
                    this.draft.borders = borders;
                    cx.notify();
                });
            }
        });
        let edge = |label: &'static str, input: &Entity<TextInput>| {
            labelled(label, 130.0, div().flex().items_center().gap(px(6.0)).child(div().w(px(70.0)).child(input.clone())).child("mm"), cx)
        };
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(edge("Top", &self.numbers.top))
            .child(edge("Bottom", &self.numbers.bottom))
            .child(edge("Left", &self.numbers.left))
            .child(edge("Right", &self.numbers.right))
            .child(labelled("Borders around", 130.0, borders.width(160.0), cx))
    }

    fn band_tab(&self, which: Which, cx: &mut Context<Self>) -> gpui::Div {
        let c = *cx.colours();
        let (band, align, input) = match which {
            Which::Footer => (&self.draft.footer, self.footer_align, &self.footer),
            _ => (&self.draft.header, self.header_align, &self.header),
        };
        let mut aligns = div().flex().gap(px(4.0));
        for (index, a) in Align::ORDER.into_iter().enumerate() {
            let this = cx.entity().downgrade();
            let footer = which == Which::Footer;
            aligns = aligns.child(Button::new(("page-setup-align", index), a.label()).selected(a == align).ghost().on_click(
                move |_, _, cx| {
                    let _ = this.update(cx, |this, cx| this.align(footer, a, cx));
                },
            ));
        }

        // What the band will say on the first page, so a code is seen as what
        // it becomes rather than as its spelling.
        let (project, stamp) = self.sample(cx);
        let say = |text: &str| expand(text, &project, &stamp, 1, 1).replace('\n', " / ");
        let preview = div()
            .flex()
            .justify_between()
            .gap(px(8.0))
            .px(px(8.0))
            .py(px(6.0))
            .rounded(px(4.0))
            .border_1()
            .border_color(c.line)
            .bg(c.surface_2)
            .text_size(px(11.0))
            .text_color(c.ink_soft)
            .child(div().flex_1().min_w_0().child(say(&band.left)))
            .child(div().flex_1().min_w_0().flex().justify_center().child(say(&band.center)))
            .child(div().flex_1().min_w_0().flex().justify_end().child(say(&band.right)));

        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(preview)
            .child(aligns)
            .child(div().h(px(70.0)).child(input.clone()))
            .child(self.code_picker(which, cx))
    }

    fn legend_tab(&self, cx: &mut Context<Self>) -> gpui::Div {
        let this = cx.entity().downgrade();
        let on = Select::new(
            "page-setup-legend-on",
            self.draft.legend_on.label(),
            LegendOn::ORDER.iter().map(|l| Choice::plain(l.label())).collect(),
        )
        .on_change(move |value, _, cx| {
            if let Some(on) = LegendOn::ORDER.into_iter().find(|l| l.label() == value) {
                let _ = this.update(cx, |this, cx| {
                    this.draft.legend_on = on;
                    cx.notify();
                });
            }
        });
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(labelled("Legend on", 130.0, on.width(160.0), cx))
            .child(labelled(
                "Width",
                130.0,
                div().flex().items_center().gap(px(6.0)).child(div().w(px(70.0)).child(self.numbers.legend_width.clone())).child("mm"),
                cx,
            ))
            .child(div().h(px(70.0)).child(self.legend.clone()))
            .child(self.code_picker(Which::Legend, cx))
    }

    fn view_tab(&self, cx: &mut Context<Self>) -> gpui::Div {
        type Flip = fn(&mut PageSetup);
        let rows: [(&'static str, bool, Flip); 4] = [
            ("Print the sheet on all pages", self.draft.columns_on_all_pages, |d| {
                d.columns_on_all_pages = !d.columns_on_all_pages
            }),
            ("Print notes", self.draft.notes, |d| d.notes = !d.notes),
            ("Print blank pages", self.draft.blank_pages, |d| d.blank_pages = !d.blank_pages),
            ("Fit timescale to end of page", self.draft.fit_timescale_to_page, |d| {
                d.fit_timescale_to_page = !d.fit_timescale_to_page
            }),
        ];
        let mut list = div().flex().flex_col().gap(px(8.0));
        for (index, (label, on, flip)) in rows.into_iter().enumerate() {
            let this = cx.entity().downgrade();
            list = list.child(Checkbox::new(("page-setup-view", index), on).label(label).on_toggle(move |_, _, cx| {
                let _ = this.update(cx, |this, cx| {
                    flip(&mut this.draft);
                    cx.notify();
                });
            }));
        }
        list.child(note(
            "Notes print on pages of their own after the view. A blank page is one of the timescale with no bars on it.",
            false,
            cx,
        ))
    }

    /// The list of codes to insert into a header, footer or legend.
    fn code_picker(&self, which: Which, cx: &mut Context<Self>) -> gpui::Div {
        let this = cx.entity().downgrade();
        let id = match which {
            Which::Header => "page-setup-code-header",
            Which::Footer => "page-setup-code-footer",
            Which::Legend => "page-setup-code-legend",
        };
        let picker = Select::new(id, "", CODES.iter().map(|code| Choice::plain(*code)).collect()).on_change(
            move |code, _, cx| {
                let code = code.to_string();
                let _ = this.update(cx, |this, cx| this.insert(which, &code, cx));
            },
        );
        labelled("Insert", 130.0, picker.width(200.0), cx)
    }

    /// The plan and stamp the previews expand codes against.
    fn sample(&self, cx: &App) -> (aop_core::model::Project, Stamp) {
        let s = self.shared.state.read(cx);
        let stamp = Stamp {
            file: s.file_path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
            view: s.view.label().to_string(),
            printed: Some(chrono::Local::now().naive_local()),
        };
        (s.project.clone(), stamp)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Which {
    Header,
    Footer,
    Legend,
}

impl Render for PageSetupDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match self.tab {
            Tab::Page => self.page_tab(cx),
            Tab::Margins => self.margins_tab(cx),
            Tab::Header => self.band_tab(Which::Header, cx),
            Tab::Footer => self.band_tab(Which::Footer, cx),
            Tab::Legend => self.legend_tab(cx),
            Tab::View => self.view_tab(cx),
        };

        let state = self.shared.state.clone();
        let this = cx.entity().downgrade();
        let ok = Button::new("page-setup-ok", "OK").primary().on_click(move |_, _, cx| {
            if let Some(dialog) = this.upgrade() {
                let draft = dialog.read(cx).draft.clone();
                set(draft, cx);
            }
            state.edit(cx, |s| s.dialog = None);
        });
        let closing = self.shared.state.clone();
        let cancel = Button::new("page-setup-cancel", "Cancel").on_click(move |_, _, cx| closing.edit(cx, |s| s.dialog = None));
        let this = cx.entity().downgrade();
        let defaults = Button::new("page-setup-defaults", "Defaults").ghost().on_click(move |_, _, cx| {
            let _ = this.update(cx, |this, cx| {
                this.draft = PageSetup::default();
                this.refill(cx);
            });
        });

        frame(
            "Page Setup",
            520.0,
            &self.focus,
            div().flex().flex_col().child(self.tabs(cx)).child(body),
            vec![defaults.into_any_element(), cancel.into_any_element(), ok.into_any_element()],
            &self.shared.state,
            cx,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aop_core::pdf::Margins;

    #[test]
    fn a_margin_box_takes_millimetres_within_reason() {
        assert_eq!(millimetres("12.7"), Some(12.7));
        assert_eq!(millimetres("-3"), Some(0.0));
        assert_eq!(millimetres("900"), Some(100.0));
        assert_eq!(millimetres("NaN"), None);
        assert_eq!(millimetres("wide"), None);
    }

    #[test]
    fn each_alignment_edits_its_own_text() {
        let mut band = Band::default();
        Align::Left.of(&mut band).push_str("left");
        Align::Right.of(&mut band).push_str("right");
        assert_eq!(band, Band { left: "left".into(), center: String::new(), right: "right".into() });
    }

    #[test]
    fn the_defaults_are_projects() {
        let setup = PageSetup::default();
        assert_eq!(setup.margins, Margins::all(12.7));
        assert_eq!(setup.footer.center, "Page &[Page]");
        assert_eq!(setup.legend_on, LegendOn::EveryPage);
    }
}
