//! Popup cell editors: a dependency picker and a resource picker, opened from
//! the grid instead of making the user type raw cell syntax.
//!
//! The dependency picker serves both ends of a link. Predecessors and
//! successors are the same rows of `Project.links` read from opposite sides,
//! so they are picked by one component pointed either way.
//!
//! `LinkPicker` and `ResourcePicker` are views of their own so that Task
//! Information can show the very same lists in its tabs: one component each,
//! so the popup and the dialog cannot drift apart. `CellPopups` is only the
//! floating panel the grid's popup cells open them in.
//!
//! PORT: from dioxus-ref/src/popups.rs. Two deliberate differences. The link
//! list is virtualised (`viewport::virtual_rows`), because it lists every task
//! in the plan and a plan can have a hundred and fifty thousand; a virtual
//! list needs rows of one height, so a ticked row carries its type and lag on
//! the same line rather than on a second one under it. And the link type is
//! four small buttons rather than a dropdown: a dropdown's menu floats outside
//! this panel, and a click outside the panel is what closes it.

use std::collections::HashMap;
use std::rc::Rc;

use aop_core::model::ResourceId;
use aop_core::{LagFormat, LinkType, TaskId};
use gpui::{
    App, Context, Entity, FontWeight, SharedString, Subscription, UniformListScrollHandle, Window, div,
    point, prelude::*, px,
};

use crate::controls::{Button, TextInput, TextInputEvent, Tooltip};
use crate::state::{AppState, Column, Edit};
use crate::taskfields::LinkSide;
use aop_core::duration::{format_lag_with, parse_lag_with, DurationUnits};
use crate::theme::{ActiveTheme, Colours, text};
use crate::workspace::Shared;

/// Which end of a link a picker is being pointed at.
///
/// The picker is one component rather than two because a successor is not a
/// second kind of relationship: it is the same `Link` read from the other end.
/// Two components would be two chances to disagree about what a link is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkEnd {
    /// The listed tasks come before the task being edited.
    Predecessors,
    /// The listed tasks wait on the task being edited.
    Successors,
}

impl LinkEnd {
    pub fn heading(self, task: &str) -> String {
        match self {
            LinkEnd::Predecessors => format!("Predecessors of {task}"),
            LinkEnd::Successors => format!("Successors of {task}"),
        }
    }

    pub fn empty_hint(self) -> &'static str {
        match self {
            LinkEnd::Predecessors => "There is no other task to depend on yet.",
            LinkEnd::Successors => "There is no other task to wait on this one yet.",
        }
    }

    pub fn explanation(self) -> &'static str {
        match self {
            LinkEnd::Predecessors => {
                "Tick a task to depend on it. The type sets which ends are tied together, and lag \
                 delays the successor: 2d waits, -1d overlaps, 2ed counts nights and weekends, and 50% waits half the \
                 predecessor."
            }
            LinkEnd::Successors => {
                "Tick a task to make it wait on this one. The type sets which ends are tied \
                 together, and lag delays the successor: 2d waits, -1d overlaps, 2ed counts nights and weekends, and 50% waits half the \
                 predecessor."
            }
        }
    }

    pub fn tally(self, chosen: usize) -> String {
        match (self, chosen) {
            (LinkEnd::Predecessors, 1) => "1 predecessor".to_string(),
            (LinkEnd::Predecessors, n) => format!("{n} predecessors"),
            (LinkEnd::Successors, 1) => "1 successor".to_string(),
            (LinkEnd::Successors, n) => format!("{n} successors"),
        }
    }
}

/// A lag and how it is measured: working time, elapsed time, or a share of
/// the predecessor.
type Lag = (i64, LagFormat);

/// Read a lag box, which accepts `2d`, `-1d`, `2ed` and `50%`. A half typed
/// lag is what it has so far rather than an error, so the box can commit as
/// it is typed.
pub fn read_lag(text: &str, units: DurationUnits) -> Lag {
    parse_lag_with(text, units).unwrap_or((0, LagFormat::Working))
}

/// The small uppercase heading over a picker, `.ctxheader` in the old sheet.
fn picker_heading(text: &str, c: Colours) -> gpui::Div {
    div()
        .px(px(9.0))
        .pt(px(5.0))
        .pb(px(6.0))
        .text_size(px(10.5))
        .text_color(c.ink_faint)
        .whitespace_nowrap()
        .overflow_hidden()
        .text_ellipsis()
        .child(text.to_uppercase())
}

fn hint(text: impl Into<SharedString>, c: Colours) -> gpui::Div {
    div()
        .mt(px(10.0))
        .text_size(px(text::SMALL))
        .line_height(px(16.5))
        .text_color(c.ink_soft)
        .child(text.into())
}

/// A tick box, `.rcheck .box` in the old sheet.
fn tick_box(on: bool, c: Colours) -> gpui::Div {
    div()
        .flex_none()
        .size(px(12.0))
        .rounded(px(2.0))
        .border_1()
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(9.0))
        .map(|tick| {
            if on {
                tick.bg(c.accent).border_color(c.accent).text_color(c.on_accent).child("\u{2713}")
            } else {
                tick.border_color(c.ink_faint)
            }
        })
}

// ------------------------------------------------------------- dependencies

/// How tall one line of the dependency list is. One height for every line, so
/// the list can be virtualised.
const LINK_ROW_H: f32 = 28.0;

/// The most of the dependency list shown before it scrolls.
const LINK_LIST_MAX_H: f32 = 320.0;

/// Add, change or remove the link between the task on `row` and `other`,
/// written whichever way round `end` says. Which way round it is written is
/// the only thing that differs between the two ends.
fn write_link(
    state: &Entity<AppState>,
    row: usize,
    end: LinkEnd,
    other: TaskId,
    link: Option<(LinkType, i64, LagFormat)>,
    cx: &mut App,
) {
    state.edit(cx, |w| {
        match (end, link) {
            (LinkEnd::Predecessors, Some((kind, lag, format))) => {
                w.set_link(row, other, kind, lag);
                w.set_lag_format(row, other, LinkSide::Predecessors, format);
            }
            (LinkEnd::Successors, Some((kind, lag, format))) => {
                w.set_successor_link(row, other, kind, lag);
                w.set_lag_format(row, other, LinkSide::Successors, format);
            }
            (LinkEnd::Predecessors, None) => w.remove_link(row, other),
            (LinkEnd::Successors, None) => w.remove_successor_link(row, other),
        }
        w.refresh_cell_draft();
    });
}

/// The links already on `row`, from the end `end` looks from, by the task at
/// the other end.
fn existing_links(s: &AppState, row: usize, end: LinkEnd) -> HashMap<TaskId, (LinkType, i64, LagFormat)> {
    let Some(task) = s.project.tasks.get(row) else {
        return HashMap::new();
    };
    // The very same links either way round, only read from the end this
    // picker is pointed at.
    match end {
        LinkEnd::Predecessors => s
            .project
            .predecessors_of(task.id)
            .into_iter()
            .map(|l| (l.predecessor, (l.kind, l.lag_minutes, l.lag_format)))
            .collect(),
        LinkEnd::Successors => s
            .project
            .successors_of(task.id)
            .into_iter()
            .map(|l| (l.successor, (l.kind, l.lag_minutes, l.lag_format)))
            .collect(),
    }
}

/// The dependency picker itself: every task that could be on the other end of a
/// link, shown at its outline level with a tick box, with the type and lag of
/// each one that is ticked.
pub struct LinkPicker {
    shared: Shared,
    row: usize,
    end: LinkEnd,
    /// One lag field per ticked task, made when it is ticked and kept while
    /// it stays ticked, so what is half typed in one survives the plan
    /// changing under it.
    lags: HashMap<TaskId, (Entity<TextInput>, Subscription)>,
    list: UniformListScrollHandle,
}

impl LinkPicker {
    pub fn new(shared: &Shared, row: usize, end: LinkEnd, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe(&shared.state, |_, _, cx| cx.notify()).detach();
        Self {
            shared: shared.clone(),
            row,
            end,
            lags: HashMap::new(),
            list: UniformListScrollHandle::new(),
        }
    }

    /// A lag field for every ticked task, and none for any other.
    fn keep_lag_fields(&mut self, existing: &HashMap<TaskId, (LinkType, i64, LagFormat)>, cx: &mut Context<Self>) {
        self.lags.retain(|id, _| existing.contains_key(id));
        // Lags in the plan's own day and week lengths, both ways.
        let units = self.shared.state.read(cx).project.duration_units();
        for (&id, &(_, lag, format)) in existing {
            if self.lags.contains_key(&id) {
                continue;
            }
            let input = cx.new(|cx| {
                let mut input = TextInput::new("0 days", cx);
                input.set_text(format_lag_with(lag, format, units), cx);
                input
            });
            let (state, row, end) = (self.shared.state.clone(), self.row, self.end);
            // Committed per keystroke. A lag is a few characters, and
            // `read_lag` reads a half typed one as the number it has so far
            // rather than as an error.
            let subscription = cx.subscribe(&input, move |_, input, event, cx| {
                if *event != TextInputEvent::Changed {
                    return;
                }
                let (lag, format) = read_lag(input.read(cx).text(), units);
                let kind = existing_links(state.read(cx), row, end).get(&id).map(|(kind, ..)| *kind);
                if let Some(kind) = kind {
                    write_link(&state, row, end, id, Some((kind, lag, format)), cx);
                }
            });
            self.lags.insert(id, (input, subscription));
        }
    }
}

impl Render for LinkPicker {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *cx.colours();
        let (row, end) = (self.row, self.end);
        let state = self.shared.state.clone();
        let (task_name, existing, total, after) = {
            let s = state.read(cx);
            let Some(task) = s.project.tasks.get(row) else {
                return div();
            };
            (
                task.name.clone(),
                existing_links(s, row, end),
                s.project.tasks.len(),
                s.project.descendants(row).end.max(row + 1),
            )
        };
        self.keep_lag_fields(&existing, cx);

        // Everything that could be on the other end: the whole outline except
        // this task and the rows nested underneath it, which cannot be tied to
        // it in either direction. A summary already spans its children, so a
        // link between the two would be a task waiting on itself. They are one
        // contiguous run, so the list is the rows before it and the rows after
        // it, and the k-th line is found by arithmetic rather than by building
        // a list as long as the plan.
        let skipped = after - row;
        let count = total.saturating_sub(skipped);
        let candidate = move |k: usize| if k < row { k } else { k + skipped };
        let chosen = existing.len();
        let existing = Rc::new(existing);
        let lags: Rc<HashMap<TaskId, Entity<TextInput>>> =
            Rc::new(self.lags.iter().map(|(id, (input, _))| (*id, input.clone())).collect());

        let list = (count > 0).then(|| {
            let height = (count as f32 * LINK_ROW_H).min(LINK_LIST_MAX_H);
            let state = state.clone();
            div()
                .mt(px(6.0))
                .mb(px(4.0))
                .border_1()
                .border_color(c.line)
                .rounded(px(5.0))
                .overflow_hidden()
                .child(
                    crate::viewport::virtual_rows("link-picker-rows", count, move |k, _window, cx| {
                        link_line(&state, row, end, candidate(k), &existing, &lags, cx)
                    })
                    .track_scroll(&self.list)
                    .h(px(height)),
                )
        });

        div()
            .flex()
            .flex_col()
            .child(picker_heading(&end.heading(&task_name), c))
            .when(count == 0, |picker| picker.child(hint(end.empty_hint(), c)))
            .children(list)
            .child(hint(end.explanation(), c))
            .child(
                div()
                    .mt(px(10.0))
                    .text_size(px(text::SMALL))
                    .text_color(c.ink_faint)
                    .child(end.tally(chosen)),
            )
    }
}

/// One line of the dependency list.
fn link_line(
    state: &Entity<AppState>,
    row: usize,
    end: LinkEnd,
    index: usize,
    existing: &HashMap<TaskId, (LinkType, i64, LagFormat)>,
    lags: &HashMap<TaskId, Entity<TextInput>>,
    cx: &App,
) -> gpui::AnyElement {
    let c = *cx.colours();
    let s = state.read(cx);
    let Some(candidate) = s.project.tasks.get(index) else {
        return div().h(px(LINK_ROW_H)).into_any_element();
    };
    let id = candidate.id;
    let linked = existing.get(&id).copied();
    let checked = linked.is_some();
    let name: SharedString = if candidate.name.trim().is_empty() {
        "(unnamed task)".into()
    } else {
        candidate.name.clone().into()
    };
    let summary = s.project.is_summary(index);
    let indent = 6.0 + candidate.outline_level as f32 * 15.0;

    let toggle_state = state.clone();
    // The whole line toggles, like Project's list.
    let pick = div()
        .id(("link-pick", id))
        .flex_1()
        .min_w_0()
        .h_full()
        .flex()
        .items_center()
        .gap(px(9.0))
        .pl(px(indent))
        .on_click(move |_, _, cx| {
            let link = if checked { None } else { Some((LinkType::FS, 0, LagFormat::Working)) };
            write_link(&toggle_state, row, end, id, link, cx);
        })
        .child(tick_box(checked, c))
        .child(
            div()
                .flex_none()
                .min_w(px(22.0))
                .flex()
                .justify_end()
                .text_size(px(text::SMALL))
                .text_color(c.ink_faint)
                .child(SharedString::from(format!("{}", index + 1))),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(px(text::BODY))
                .when(summary, |name| name.font_weight(FontWeight::SEMIBOLD))
                .when(checked, |name| name.text_color(c.accent_bright))
                .child(name),
        );

    // Type and lag only matter once it is picked.
    //
    // The type is offered here rather than only in the typed form. It was
    // briefly taken out on the grounds that finish to start covers most
    // dependencies; a planner put it straight back, because the other three
    // are how overlapping work is expressed and hunting for the syntax is not
    // a substitute for a control.
    //
    // Both belong to the link rather than to either task, so changing one
    // here changes exactly the same link the other end is showing.
    let detail = linked.map(|(kind, lag, format)| {
        let types = LinkType::ALL.iter().map(|&choice| {
            let state = state.clone();
            let on = choice == kind;
            div()
                .id(SharedString::from(format!("link-type-{id}-{}", choice.code())))
                .w(px(26.0))
                .h(px(20.0))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(10.5))
                .border_1()
                .border_color(if on { c.accent } else { c.line })
                .bg(if on { c.accent } else { c.surface_3 })
                .text_color(if on { c.on_accent } else { c.ink_soft })
                .hover(move |button| if on { button } else { button.bg(c.hover).text_color(c.ink) })
                .tooltip(Tooltip::text(choice.label()))
                .on_click(move |_, _, cx| write_link(&state, row, end, id, Some((choice, lag, format)), cx))
                .child(choice.code())
        });
        let remove_state = state.clone();
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(7.0))
            .child(div().flex().rounded(px(3.0)).overflow_hidden().children(types))
            .children(lags.get(&id).map(|input| {
                div()
                    .id(("link-lag", id))
                    .w(px(92.0))
                    .tooltip(Tooltip::text("Lag: 2d waits, -1d overlaps, 2ed is elapsed time, 50% is half the predecessor"))
                    .child(input.clone())
            }))
            .child(
                div()
                    .id(("link-remove", id))
                    .size(px(22.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(3.0))
                    .hover(move |button| button.bg(c.danger_bg))
                    .tooltip(Tooltip::text("Remove this link"))
                    .on_click(move |_, _, cx| write_link(&remove_state, row, end, id, None, cx))
                    .child(crate::icons::icon("clear", 13.0, cx).text_color(c.danger)),
            )
    });

    div()
        .id(("link-line", id))
        .h(px(LINK_ROW_H))
        .flex()
        .items_center()
        .gap(px(7.0))
        .pr(px(10.0))
        .border_b_1()
        .border_color(c.line_soft)
        .when(checked, |line| line.bg(c.accent_dim))
        .when(!checked, |line| line.hover(move |line| line.bg(c.hover)))
        .child(pick)
        .children(detail)
        .into_any_element()
}

// --------------------------------------------------------------- resources

/// The resource picker itself: every resource with a tick box and its units,
/// plus the typed form Project accepts in the Resource Names cell.
pub struct ResourcePicker {
    shared: Shared,
    row: usize,
    new_name: Entity<TextInput>,
    typed: Entity<TextInput>,
    /// One units field per assigned resource, kept while it stays assigned.
    units: HashMap<ResourceId, (Entity<TextInput>, Subscription)>,
    _subscriptions: Vec<Subscription>,
}

impl ResourcePicker {
    pub fn new(shared: &Shared, row: usize, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe(&shared.state, |_, _, cx| cx.notify()).detach();
        let new_name = cx.new(|cx| TextInput::new("New resource name", cx));
        // Seeded with what the cell already says, so typing edits rather than
        // starts from nothing.
        let seeded = {
            let s = shared.state.read(cx);
            s.project.tasks.get(row).map(|task| s.project.resource_text(task)).unwrap_or_default()
        };
        let typed = cx.new(|cx| {
            let mut input = TextInput::new("Alice[50%], Bob", cx);
            input.set_text(seeded, cx);
            input
        });
        let subscriptions = vec![
            cx.subscribe(&new_name, |this, _, event, cx| {
                if *event == TextInputEvent::Submit {
                    this.add_resource(cx);
                }
            }),
            cx.subscribe(&typed, |this, _, event, cx| {
                if *event == TextInputEvent::Submit {
                    this.commit_typed(cx);
                }
            }),
        ];
        Self {
            shared: shared.clone(),
            row,
            new_name,
            typed,
            units: HashMap::new(),
            _subscriptions: subscriptions,
        }
    }

    fn add_resource(&mut self, cx: &mut Context<Self>) {
        let name = self.new_name.read(cx).text().trim().to_string();
        if name.is_empty() {
            return;
        }
        self.shared.state.edit(cx, |s| s.add_resource(&name));
        self.new_name.update(cx, |input, cx| input.set_text("", cx));
    }

    fn commit_typed(&mut self, cx: &mut Context<Self>) {
        let text = self.typed.read(cx).text().to_string();
        let row = self.row;
        self.shared.state.edit(cx, |s| s.commit_resources(row, &text));
    }

    /// A units field for every assigned resource, and none for any other.
    fn keep_unit_fields(&mut self, assigned: &[(ResourceId, f64)], cx: &mut Context<Self>) {
        self.units.retain(|id, _| assigned.iter().any(|(a, _)| a == id));
        let options = self.shared.state.read(cx).project.options.clone();
        for &(id, units) in assigned {
            if self.units.contains_key(&id) {
                continue;
            }
            let shown = options.units_text(units);
            let input = cx.new(|cx| {
                let mut input = TextInput::new("100%", cx);
                input.set_text(shown, cx);
                input
            });
            let (state, row) = (self.shared.state.clone(), self.row);
            // A half typed percentage simply does not parse, and nothing is
            // written until it does.
            let subscription = cx.subscribe(&input, move |_, input, event, cx| {
                if *event != TextInputEvent::Changed {
                    return;
                }
                let typed = input.read(cx).text().to_string();
                let parsed = state.read(cx).project.options.parse_units(&typed);
                if let Some(units) = parsed {
                    state.edit(cx, |w| {
                        w.assign_resource(row, id, Some(units));
                        w.refresh_cell_draft();
                    });
                }
            });
            self.units.insert(id, (input, subscription));
        }
    }
}

impl Render for ResourcePicker {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *cx.colours();
        let row = self.row;
        let state = self.shared.state.clone();
        struct Line {
            id: ResourceId,
            label: String,
            rate: String,
            units: Option<f64>,
        }
        let (task_name, lines) = {
            let s = state.read(cx);
            let Some(task) = s.project.tasks.get(row) else {
                return div();
            };
            let lines: Vec<Line> = s
                .project
                .resources
                .iter()
                .map(|r| Line {
                    id: r.id,
                    label: if r.group.is_empty() { r.name.clone() } else { format!("{}  \u{00b7}  {}", r.name, r.group) },
                    rate: r.rate_label(&s.project.currency_symbol),
                    units: task.assignments.iter().find(|a| a.resource == r.id).map(|a| a.units),
                })
                .collect();
            (task.name.clone(), lines)
        };
        let assigned: Vec<(ResourceId, f64)> =
            lines.iter().filter_map(|line| line.units.map(|units| (line.id, units))).collect();
        self.keep_unit_fields(&assigned, cx);

        let cell = |width: Option<f32>| {
            div()
                .px(px(7.0))
                .py(px(4.0))
                .flex()
                .items_center()
                .overflow_hidden()
                .whitespace_nowrap()
                .border_r_1()
                .border_color(c.grid_line)
                .map(|cell| match width {
                    Some(width) => cell.flex_none().w(px(width)),
                    None => cell.flex_1().min_w_0(),
                })
        };

        let table = (!lines.is_empty()).then(|| {
            let head = div()
                .flex()
                .bg(c.grid_header)
                .text_color(c.ink_soft)
                .font_weight(FontWeight::MEDIUM)
                .border_b_1()
                .border_color(c.grid_line)
                .child(cell(Some(30.0)))
                .child(cell(None).child("Resource"))
                .child(cell(Some(96.0)).child("Std. Rate"))
                .child(cell(Some(78.0)).child("Units"));
            let rows = lines.into_iter().map(|line| {
                let assigned = line.units.is_some();
                let id = line.id;
                let toggle = {
                    let state = state.clone();
                    move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                        state.edit(cx, |w| {
                            w.assign_resource(row, id, if assigned { None } else { Some(1.0) });
                            w.refresh_cell_draft();
                        });
                    }
                };
                let toggle = Rc::new(toggle);
                let (first, second) = (toggle.clone(), toggle);
                div()
                    .id(("resource-line", id))
                    .flex()
                    .h(px(30.0))
                    .border_b_1()
                    .border_color(c.grid_line)
                    .when(assigned, |line| line.bg(c.selection))
                    .when(!assigned, |line| line.hover(move |line| line.bg(c.hover)))
                    .child(
                        cell(Some(30.0))
                            .id(("resource-tick", id))
                            .justify_center()
                            .on_click(move |event, window, cx| first(event, window, cx))
                            .child(tick_box(assigned, c)),
                    )
                    .child(
                        cell(None)
                            .id(("resource-name", id))
                            .on_click(move |event, window, cx| second(event, window, cx))
                            .child(line.label),
                    )
                    .child(cell(Some(96.0)).child(line.rate))
                    .child(cell(Some(78.0)).px(px(3.0)).children(
                        self.units.get(&id).filter(|_| assigned).map(|(input, _)| input.clone()),
                    ))
            });
            div()
                .mb(px(10.0))
                .border_l_1()
                .border_t_1()
                .border_color(c.grid_line)
                .text_size(px(text::BODY))
                .child(head)
                .child(div().id("resource-rows").max_h(px(260.0)).overflow_y_scroll().children(rows))
        });

        let picker = cx.entity().downgrade();
        let setter = cx.entity().downgrade();
        div()
            .flex()
            .flex_col()
            .child(picker_heading(&format!("Resources for {task_name}"), c))
            .when(table.is_none(), |picker| {
                picker.child(
                    div()
                        .mt(px(4.0))
                        .mb(px(10.0))
                        .text_size(px(text::SMALL))
                        .text_color(c.ink_soft)
                        .child("No resources defined yet. Add one below."),
                )
            })
            .children(table)
            .child(
                div()
                    .flex()
                    .gap(px(6.0))
                    .items_center()
                    .child(div().flex_1().child(self.new_name.clone()))
                    .child(Button::new("resource-add", "Add").primary().on_click(move |_, _, cx| {
                        let _ = picker.update(cx, |this, cx| this.add_resource(cx));
                    })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .pt(px(8.0))
                    .px(px(10.0))
                    .child(div().flex_none().text_size(px(text::SMALL)).text_color(c.ink_soft).child("Or type it"))
                    .child(div().flex_1().min_w_0().child(self.typed.clone()))
                    .child(Button::new("resource-set", "Set").on_click(move |_, _, cx| {
                        let _ = setter.update(cx, |this, cx| this.commit_typed(cx));
                    })),
            )
            .child(hint(
                "Units are the share of a person's time. 50% on a 5 day task books 20 hours of work.",
                c,
            ))
    }
}

// ------------------------------------------------------------------ the popup

/// Which picker the popup is showing.
enum Picker {
    Links(Entity<LinkPicker>),
    Resources(Entity<ResourcePicker>),
}

/// The popup editor for whichever cell is being edited, if it has one.
///
/// Mounted by the workspace whenever a cell is being edited, so for a cell
/// that has no popup (a name, a date) it draws nothing.
pub struct CellPopups {
    shared: Shared,
    open: Option<((usize, Column), Picker)>,
}

impl CellPopups {
    pub fn new(shared: &Shared, _window: &mut Window, _cx: &mut Context<Self>) -> Self {
        Self { shared: shared.clone(), open: None }
    }
}

impl Render for CellPopups {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *cx.colours();
        let (editing, (x, y)) = {
            let s = self.shared.state.read(cx);
            (s.editing, s.popup_at)
        };
        let Some((row, column)) = editing.filter(|(_, column)| {
            matches!(column, Column::Predecessors | Column::Successors | Column::Resources)
        }) else {
            self.open = None;
            return div().into_any_element();
        };
        if self.open.as_ref().is_none_or(|(target, _)| *target != (row, column)) {
            let shared = self.shared.clone();
            let picker = match column {
                Column::Resources => Picker::Resources(cx.new(|cx| ResourcePicker::new(&shared, row, window, cx))),
                Column::Successors => {
                    Picker::Links(cx.new(|cx| LinkPicker::new(&shared, row, LinkEnd::Successors, window, cx)))
                }
                _ => Picker::Links(cx.new(|cx| LinkPicker::new(&shared, row, LinkEnd::Predecessors, window, cx))),
            };
            self.open = Some(((row, column), picker));
        }
        let (width, body) = match &self.open {
            Some((_, Picker::Links(picker))) => (560.0, picker.clone().into_any_element()),
            Some((_, Picker::Resources(picker))) => (460.0, picker.clone().into_any_element()),
            None => return div().into_any_element(),
        };

        let done_state = self.shared.state.clone();
        let content = div()
            .w(px(width))
            .p(px(10.0))
            .bg(c.surface_4)
            .rounded(px(5.0))
            .text_color(c.ink)
            .text_size(px(text::BODY))
            .child(body)
            .child(
                div().flex().justify_end().mt(px(10.0)).child(
                    // Closes the picker. The grid keeps whatever was typed in
                    // the cell, as it does whenever the editing ends.
                    Button::new("popup-done", "Done")
                        .on_click(move |_, _, cx| done_state.edit(cx, |s| s.editing = None)),
                ),
            );

        let state = self.shared.state.clone();
        crate::floating::popover(
            point(px(x as f32), px(y as f32)),
            content,
            move |window, cx| {
                // The cell's own text box is outside the panel, and typing in
                // it and ticking here are one edit, so a click into it is not
                // a click away.
                if crate::grid::editor_cell_contains(window.mouse_position()) {
                    return;
                }
                state.edit(cx, |s| s.editing = None);
            },
            cx,
        )
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lag_box_keeps_the_format_it_was_typed_in() {
        assert_eq!(read_lag(&format_lag_with(2 * aop_core::MINUTES_PER_DAY, LagFormat::Working, DurationUnits::DEFAULT), DurationUnits::DEFAULT), (2 * aop_core::MINUTES_PER_DAY, LagFormat::Working));
        assert_eq!(read_lag("50%", DurationUnits::DEFAULT), (50, LagFormat::PercentOfPredecessor));
        assert_eq!(read_lag("-1ed", DurationUnits::DEFAULT), (-24 * 60, LagFormat::Elapsed));
    }

    #[test]
    fn a_half_typed_lag_is_what_it_has_so_far_rather_than_an_error() {
        assert_eq!(read_lag("-", DurationUnits::DEFAULT), (0, LagFormat::Working));
        assert_eq!(read_lag("+", DurationUnits::DEFAULT), (0, LagFormat::Working));
    }

    #[test]
    fn both_ends_count_their_own_noun() {
        assert_eq!(LinkEnd::Predecessors.tally(1), "1 predecessor");
        assert_eq!(LinkEnd::Successors.tally(3), "3 successors");
    }
}
