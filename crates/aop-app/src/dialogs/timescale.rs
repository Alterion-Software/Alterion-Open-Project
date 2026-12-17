//! The Timescale dialog: up to three tiers, their units, labels, counts and
//! alignment, the size of the scale, and how nonworking time is shaded.
//!
//! Owned by the Gantt formatting work (Package 3 in `docs/MSP-PARITY.md`).
//! The settings are kept on the plan (`aop_core::barstyle::Timescale`) and
//! hold while the chart stays at the zoom they were set at; zooming in or out
//! brings that zoom's own scale back, as it does in Project.

use gpui::{AnyElement, Context, FocusHandle, Window, div, prelude::*, px};

use aop_core::barstyle::{COLOURS, NonworkingDraw, Tier, TierAlign, TimeUnit, Timescale};

use crate::controls::{Button, Checkbox, Choice, Select};
use crate::extra_dialogs::{frame, labelled, note, take_focus};
use crate::state::Edit;
use crate::workspace::Shared;

/// Which page of the dialog is up.
#[derive(Clone, Copy, PartialEq)]
enum Page {
    Top,
    Middle,
    Bottom,
    Nonworking,
}

/// The tier a page edits.
fn tier_of(scale: &mut Timescale, page: Page) -> &mut Tier {
    match page {
        Page::Top => &mut scale.top,
        Page::Bottom => &mut scale.bottom,
        _ => &mut scale.middle,
    }
}

/// Timescale.
pub struct TimescaleDialog {
    shared: Shared,
    focus: FocusHandle,
    draft: Timescale,
    page: Page,
}

impl TimescaleDialog {
    pub fn new(shared: &Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        take_focus(&focus, window, cx);
        let draft = crate::gantt::timescale_of(shared.state.read(cx));
        Self { shared: shared.clone(), focus, draft, page: Page::Middle }
    }

    /// A list whose choice is written into the draft by `set`.
    fn pick(&self, id: &'static str, value: String, choices: Vec<Choice>, set: impl Fn(&mut Timescale, &str) + 'static, cx: &mut Context<Self>) -> Select {
        let this = cx.entity().downgrade();
        Select::new(id, value, choices).on_change(move |picked, _, cx| {
            let _ = this.update(cx, |d, cx| {
                set(&mut d.draft, picked);
                cx.notify();
            });
        })
    }

    fn check(&self, id: &'static str, label: &'static str, on: bool, set: fn(&mut Timescale, bool), cx: &mut Context<Self>) -> Checkbox {
        let this = cx.entity().downgrade();
        Checkbox::new(id, on).label(label).on_toggle(move |on, _, cx| {
            let _ = this.update(cx, |d, cx| {
                set(&mut d.draft, on);
                cx.notify();
            });
        })
    }

    /// The page for one tier.
    fn tier_page(&self, page: Page, cx: &mut Context<Self>) -> AnyElement {
        let tier = match page {
            Page::Top => &self.draft.top,
            Page::Bottom => &self.draft.bottom,
            _ => &self.draft.middle,
        }
        .clone();
        let units = TimeUnit::ALL.iter().map(|u| Choice::new(format!("{u:?}"), u.label())).collect();
        let labels = tier.unit.formats().iter().map(|f| Choice::new(format!("{f:?}"), f.example())).collect();
        let counts = [1u16, 2, 3, 4, 5, 6, 7, 10, 12, 15, 20, 30].iter().map(|n| Choice::plain(n.to_string())).collect();
        let aligns = ["Left", "Center", "Right"].iter().map(|a| Choice::plain(*a)).collect();
        let align = match tier.align {
            TierAlign::Left => "Left",
            TierAlign::Center => "Center",
            TierAlign::Right => "Right",
        };
        let this = cx.entity().downgrade();
        let lines = Checkbox::new("ts-lines", tier.tick_lines).label("Tick lines").on_toggle({
            let this = this.clone();
            move |on, _, cx| {
                let _ = this.update(cx, |d, cx| {
                    tier_of(&mut d.draft, page).tick_lines = on;
                    cx.notify();
                });
            }
        });
        let fiscal = Checkbox::new("ts-fiscal", tier.fiscal).label("Use fiscal year").on_toggle(move |on, _, cx| {
            let _ = this.update(cx, |d, cx| {
                tier_of(&mut d.draft, page).fiscal = on;
                cx.notify();
            });
        });
        div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(labelled(
                "Units:",
                90.0,
                self.pick("ts-unit", format!("{:?}", tier.unit), units, move |scale, picked| {
                    if let Some(unit) = TimeUnit::ALL.iter().copied().find(|u| format!("{u:?}") == picked) {
                        let tier = tier_of(scale, page);
                        tier.unit = unit;
                        // A label written for another unit says the wrong
                        // thing, so the new unit's own is taken.
                        if !unit.formats().contains(&tier.label) {
                            tier.label = unit.formats()[0];
                        }
                    }
                }, cx),
                cx,
            ))
            .child(labelled(
                "Label:",
                90.0,
                self.pick("ts-label", format!("{:?}", tier.label), labels, move |scale, picked| {
                    let tier = tier_of(scale, page);
                    if let Some(format) = tier.unit.formats().iter().copied().find(|f| format!("{f:?}") == picked) {
                        tier.label = format;
                    }
                }, cx),
                cx,
            ))
            .child(labelled(
                "Count:",
                90.0,
                self.pick("ts-count", tier.count.to_string(), counts, move |scale, picked| {
                    tier_of(scale, page).count = picked.parse().unwrap_or(1);
                }, cx),
                cx,
            ))
            .child(labelled(
                "Align:",
                90.0,
                self.pick("ts-align", align.to_string(), aligns, move |scale, picked| {
                    tier_of(scale, page).align = match picked {
                        "Left" => TierAlign::Left,
                        "Right" => TierAlign::Right,
                        _ => TierAlign::Center,
                    };
                }, cx),
                cx,
            ))
            .child(lines)
            .child(fiscal)
            .into_any_element()
    }

    fn nonworking_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let draws = NonworkingDraw::ALL.iter().map(|d| Choice::plain(d.label())).collect();
        let colours = COLOURS.iter().map(|(name, value)| Choice::new(*value, *name)).collect();
        let calendars: Vec<Choice> = std::iter::once(Choice::new("", "Plan calendar"))
            .chain(self.shared.state.read(cx).project.calendars.iter().map(|c| Choice::plain(c.name.clone())))
            .collect();
        div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(labelled(
                "Draw:",
                90.0,
                self.pick("ts-nw-draw", self.draft.nonworking.label().to_string(), draws, |scale, picked| {
                    if let Some(draw) = NonworkingDraw::ALL.iter().copied().find(|d| d.label() == picked) {
                        scale.nonworking = draw;
                    }
                }, cx),
                cx,
            ))
            .child(labelled(
                "Colour:",
                90.0,
                self.pick("ts-nw-colour", self.draft.nonworking_colour.clone(), colours, |scale, picked| {
                    scale.nonworking_colour = picked.to_string();
                }, cx),
                cx,
            ))
            .child(labelled(
                "Calendar:",
                90.0,
                self.pick("ts-nw-calendar", self.draft.calendar.clone(), calendars, |scale, picked| {
                    scale.calendar = picked.to_string();
                }, cx),
                cx,
            ))
            .child(note("Nonworking days are shaded once a day is wide enough to see.", false, cx))
            .into_any_element()
    }
}

impl Render for TimescaleDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *crate::theme::ActiveTheme::colours(&**cx);
        let tabs = [(Page::Top, "Top Tier"), (Page::Middle, "Middle Tier"), (Page::Bottom, "Bottom Tier"), (Page::Nonworking, "Non-working Time")];
        let tab_row = div().flex().gap(px(4.0)).mb(px(10.0)).children(tabs.iter().enumerate().map(|(n, (page, label))| {
            let page = *page;
            Button::new(("ts-tab", n), *label).selected(self.page == page).on_click(cx.listener(move |d, _, _, cx| {
                d.page = page;
                cx.notify();
            }))
        }));
        let shown = ["One tier (Middle)", "Two tiers (Middle, Bottom)", "Three tiers (Top, Middle, Bottom)"];
        let show = self.pick(
            "ts-show",
            shown[(self.draft.tiers.clamp(1, 3) - 1) as usize].to_string(),
            shown.iter().map(|s| Choice::plain(*s)).collect(),
            move |scale, picked| scale.tiers = shown.iter().position(|s| *s == picked).map_or(2, |n| n as u8 + 1),
            cx,
        );
        let sizes = [25u16, 50, 75, 100, 125, 150, 200, 300, 400, 500, 1000];
        let size = self.pick(
            "ts-size",
            self.draft.size.to_string(),
            sizes.iter().map(|n| Choice::new(n.to_string(), format!("{n}%"))).collect(),
            |scale, picked| scale.size = picked.parse().unwrap_or(100),
            cx,
        );
        let page = match self.page {
            Page::Nonworking => self.nonworking_page(cx),
            tier => self.tier_page(tier, cx),
        };
        // Which of the tiers are drawn, so a page for one that is hidden
        // says so rather than seeming to do nothing.
        let hidden = match (self.page, self.draft.tiers) {
            (Page::Top, 0..=2) => Some("The top tier is shown only with three tiers."),
            (Page::Bottom, 0 | 1) => Some("The bottom tier is shown only with two or three tiers."),
            _ => None,
        };
        let preview = div()
            .mt(px(10.0))
            .p(px(6.0))
            .border_1()
            .border_color(c.line)
            .rounded(px(3.0))
            .text_size(px(11.0))
            .text_color(c.ink_soft)
            .child(
                self.draft
                    .shown()
                    .iter()
                    .map(|t| format!("{} x{}: {}", t.unit.label(), t.count, t.label.example()))
                    .collect::<Vec<_>>()
                    .join("  |  "),
            );
        let body = div()
            .flex()
            .flex_col()
            .child(tab_row)
            .child(page)
            .children(hidden.map(|h| note(h, false, cx)))
            .child(div().h(px(10.0)))
            .child(labelled("Show:", 90.0, show, cx))
            .child(labelled("Size:", 90.0, size, cx))
            .child(self.check("ts-separator", "Scale separator", self.draft.separator, |scale, on| scale.separator = on, cx))
            .child(preview);
        let state = self.shared.state.clone();
        let foot = vec![
            Button::new("ts-reset", "Zoom's own")
                .tooltip("Go back to the scale the zoom level draws")
                .on_click(cx.listener(|d, _, _, cx| {
                    d.shared.state.edit(cx, |s| {
                        s.format_chart(|f| f.timescale = None);
                        s.dialog = None;
                    });
                }))
                .into_any_element(),
            div().flex_1().into_any_element(),
            Button::new("ts-ok", "OK")
                .primary()
                .on_click(cx.listener(|d, _, _, cx| {
                    let mut scale = d.draft.clone();
                    d.shared.state.edit(cx, |s| {
                        // Kept for the zoom it was set at; zooming brings that
                        // zoom's own scale back without losing this one.
                        scale.zoom = s.zoom.label().to_string();
                        s.format_chart(|f| f.timescale = Some(scale));
                        s.dialog = None;
                    });
                }))
                .into_any_element(),
            Button::new("ts-cancel", "Cancel")
                .on_click(cx.listener(|d, _, _, cx| d.shared.state.edit(cx, |s| s.dialog = None)))
                .into_any_element(),
        ];
        frame("Timescale", 520.0, &self.focus, body, foot, &state, cx)
    }
}
