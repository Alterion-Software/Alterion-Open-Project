//! Right-click menus for task rows, the chart background, resource rows and
//! column headings.
//!
//! PORT: from dioxus-ref/src/contextmenu.rs
//!
//! Drawn on the same pieces as `floating::menu` (a deferred, anchored panel
//! at the `floating::layer::MENU` priority, kept on screen by gpui) rather
//! than through `menu` itself, because a task's menu is more than a list of
//! rows: a mini toolbar above it, a heading, and the row's flagged issues with
//! buttons in them. The toolbar and the menu are anchored together as one
//! stack. Placed apart, a menu that opened upward would grow over the toolbar
//! and leave it underneath, which is the one arrangement the toolbar must
//! never be in.
//!
//! Rows run `workspace::run_action` where an action exists, so a menu row and
//! its shortcut do the same thing, and the shortcut shown beside a row is the
//! one the keymap currently binds rather than a label written here.
//!
//! TODO(port): Escape does not close a menu (the old one did not either, but
//! here the workspace swallows every shortcut while a menu is up). Doing it
//! means the menu taking the keyboard and handing it back to the workspace
//! afterwards, and the workspace's focus handle is not on `Shared`.

use std::rc::Rc;

use gpui::{
    AnyElement, App, Context, Entity, MouseButton, SharedString, Window, anchored, deferred, div,
    point, prelude::*, px,
};

use crate::keymap::Action;
use crate::state::{AppState, ContextMenu, Dialog, Edit, ViewKind, Zoom};
use crate::theme::{ActiveTheme, Colours};
use crate::workspace::{Shared, run_action};

/// What a row does when it is chosen. Handed the plan rather than a
/// `&mut AppState` so a row can go through `run_action`, which takes the
/// entity.
type Handler = Rc<dyn Fn(&Entity<AppState>, &mut App)>;

/// What a menu row shows in front of its label: a command's glyph, or a tick
/// (or the room for one) for something that is on or off.
#[derive(Clone, Copy)]
enum Lead {
    Glyph(&'static str),
    Tick(bool),
}

/// Whichever right-click menu `state.context_menu` names.
pub struct ContextMenuHost {
    shared: Shared,
    /// The menu last drawn, and a count of openings. The scroll box's id
    /// carries the count: gpui keeps a scroll offset per id, so one id for
    /// every menu reopened the next menu scrolled to wherever the last one
    /// was left, with its title cut off under the top edge.
    last: Option<ContextMenu>,
    opened: usize,
}

impl ContextMenuHost {
    pub fn new(shared: &Shared, _window: &mut Window, _cx: &mut Context<Self>) -> Self {
        Self { shared: shared.clone(), last: None, opened: 0 }
    }
}

impl Render for ContextMenuHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.shared.state.clone();
        let Some(menu) = state.read(cx).context_menu else {
            self.last = None;
            return div().into_any_element();
        };
        if self.last != Some(menu) {
            self.last = Some(menu);
            self.opened = self.opened.wrapping_add(1);
        }
        let c = *cx.colours();
        let (x, y) = menu.position();
        let at = point(px(x as f32), px(y as f32));

        let mut rows = Rows::new(state.clone(), c);
        match menu {
            ContextMenu::Task { row, .. } => task_menu(&mut rows, row, cx),
            ContextMenu::Chart { .. } => chart_menu(&mut rows, cx),
            ContextMenu::Resource { index, .. } => resource_menu(&mut rows, index, cx),
            ContextMenu::Column { index, .. } => column_menu(&mut rows, index, cx),
        }

        // The menu scrolls inside the stack when the pair is taller than the
        // room there is, never the toolbar above it.
        let room = window.viewport_size().height * 0.8;
        let list = div()
            .id(("ctxmenu", self.opened))
            .min_w(px(226.0))
            .max_w(px(360.0))
            .max_h(room)
            .overflow_y_scroll()
            .p(px(4.0))
            .bg(c.surface_4)
            .border_1()
            .border_color(c.line)
            .rounded(px(5.0))
            .shadow(cx.theme().shadow())
            // The rows sit in their own column inside the scroller. As direct flex children of
            // a box with a max height they would shrink to fit instead of scrolling, and a
            // shrunk row (the title, with its overflow hidden) shows its text cut in half.
            .child(div().flex().flex_col().children(rows.out));

        let toolbar = match menu {
            ContextMenu::Task { row, .. } => Some(mini_toolbar(&state, row, c, cx)),
            _ => None,
        };

        let stack = div()
            .occlude()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(6.0))
            // A click inside the stack is not a click on the scrim.
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .children(toolbar)
            .child(list);

        let close = state.clone();
        let close_right = state.clone();
        // The scrim takes the click that closes the menu, so that click does
        // not also land on whatever row or bar is underneath and select it.
        div()
            .id("ctx-scrim")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                close.edit(cx, |s| s.close_menu());
            })
            .on_mouse_down(MouseButton::Right, move |_, _, cx| {
                close_right.edit(cx, |s| s.close_menu());
            })
            .child(
                deferred(anchored().position(at).snap_to_window_with_margin(px(8.0)).child(stack))
                    .with_priority(crate::floating::layer::MENU),
            )
            .into_any_element()
    }
}

/// The rows of one menu, collected in order.
struct Rows {
    state: Entity<AppState>,
    c: Colours,
    out: Vec<AnyElement>,
    next_id: usize,
}

impl Rows {
    fn new(state: Entity<AppState>, c: Colours) -> Self {
        Self { state, c, out: Vec::new(), next_id: 0 }
    }

    fn id(&mut self) -> usize {
        self.next_id += 1;
        self.next_id
    }

    /// The menu's title: what was right-clicked.
    fn header(&mut self, text: impl Into<SharedString>) {
        let c = self.c;
        self.out.push(
            div()
                .px(px(9.0))
                .pt(px(5.0))
                .pb(px(6.0))
                .text_size(px(10.5))
                .text_color(c.ink_faint)
                .whitespace_nowrap()
                .overflow_hidden()
                .text_ellipsis()
                .child(text.into().to_uppercase())
                .into_any_element(),
        );
    }

    fn separator(&mut self) {
        let c = self.c;
        self.out.push(div().h(px(1.0)).mx(px(6.0)).my(px(4.0)).bg(c.line).into_any_element());
    }

    /// A row with a glyph.
    fn item(
        &mut self,
        glyph: &'static str,
        label: impl Into<SharedString>,
        shortcut: Option<String>,
        enabled: bool,
        on: impl Fn(&Entity<AppState>, &mut App) + 'static,
        cx: &App,
    ) {
        self.row(Lead::Glyph(glyph), label.into(), shortcut, enabled, Rc::new(on), cx);
    }

    /// A row that runs an action, showing whatever key the keymap binds to
    /// it.
    fn action(
        &mut self,
        glyph: &'static str,
        label: impl Into<SharedString>,
        action: Action,
        enabled: bool,
        cx: &App,
    ) {
        let shortcut = self.state.read(cx).keys.binding(action);
        self.row(
            Lead::Glyph(glyph),
            label.into(),
            shortcut,
            enabled,
            Rc::new(move |state, cx| run_action(state, action, cx)),
            cx,
        );
    }

    /// A row with a tick rather than a glyph, for something that is on or off.
    fn toggle(
        &mut self,
        label: impl Into<SharedString>,
        checked: bool,
        enabled: bool,
        on: impl Fn(&Entity<AppState>, &mut App) + 'static,
        cx: &App,
    ) {
        self.row(Lead::Tick(checked), label.into(), None, enabled, Rc::new(on), cx);
    }

    fn row(
        &mut self,
        lead: Lead,
        label: SharedString,
        shortcut: Option<String>,
        enabled: bool,
        on: Handler,
        cx: &App,
    ) {
        let c = self.c;
        let id = self.id();
        let state = self.state.clone();
        let lead = match lead {
            Lead::Tick(true) => div()
                .w(px(16.0))
                .flex_none()
                .flex()
                .justify_center()
                .text_color(c.accent)
                .child("\u{2713}")
                .into_any_element(),
            Lead::Tick(false) => div().w(px(16.0)).flex_none().into_any_element(),
            Lead::Glyph(name) => div()
                .w(px(16.0))
                .flex_none()
                .flex()
                .justify_center()
                .child(crate::icons::icon(name, 15.0, cx).text_color(c.accent))
                .into_any_element(),
        };
        let mut row = div()
            .id(("ctx-item", id))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(9.0))
            .w_full()
            .px(px(9.0))
            .py(px(5.0))
            .rounded(px(3.0))
            .text_size(px(12.0))
            .text_color(c.ink)
            .child(lead)
            .child(div().flex_1().whitespace_nowrap().child(label))
            .children(shortcut.map(|keys| {
                div().text_size(px(10.5)).text_color(c.ink_faint).whitespace_nowrap().child(keys)
            }));
        if enabled {
            row = row
                .hover(move |s| s.bg(c.accent_dim).text_color(c.accent_bright))
                .on_click(move |_, _, cx| {
                    on(&state, cx);
                    state.edit(cx, |s| s.close_menu());
                });
        } else {
            row = row.opacity(0.34);
        }
        self.out.push(row.into_any_element());
    }

    fn push(&mut self, element: impl IntoElement) {
        self.out.push(element.into_any_element());
    }
}

// ---------------------------------------------------------------- toolbar

/// One button on the floating mini toolbar.
struct MiniBtn {
    glyph: &'static str,
    label: &'static str,
    caret: bool,
    enabled: bool,
    /// A colour to underline the glyph with, for the commands that are about
    /// one. The same bucket and bar the ribbon shows, so the two read as the
    /// same command rather than two that happen to share a name.
    swatch: Option<gpui::Hsla>,
    on: Handler,
}

/// The floating strip that appears above the menu, the way Office puts a mini
/// toolbar over its context menu: clipboard first, then the formatting bits.
fn mini_toolbar(state: &Entity<AppState>, row: usize, c: Colours, cx: &App) -> AnyElement {
    let (has_selection, multi, summary, task_colour) = {
        let s = state.read(cx);
        (
            !s.selection.is_empty(),
            s.selection.len() > 1,
            s.project.is_summary(row),
            cx.theme().palette.resolve(&s.project.bar_styles.task),
        )
    };
    let act = |action: Action| -> Handler { Rc::new(move |state, cx| run_action(state, action, cx)) };

    let groups: [Vec<MiniBtn>; 3] = [
        vec![
            MiniBtn { glyph: "paste", label: "Paste", caret: true, enabled: true, swatch: None, on: act(Action::Paste) },
            MiniBtn { glyph: "cut", label: "Cut", caret: false, enabled: has_selection, swatch: None, on: act(Action::Cut) },
            MiniBtn { glyph: "copy", label: "Copy", caret: false, enabled: has_selection, swatch: None, on: act(Action::Copy) },
        ],
        vec![
            MiniBtn {
                glyph: "fill-color",
                label: "Bar Colors",
                caret: true,
                enabled: true,
                swatch: Some(task_colour.unwrap_or(c.bar)),
                on: Rc::new(|state, cx| state.edit(cx, |s| s.dialog = Some(Dialog::BarStyles))),
            },
            MiniBtn { glyph: "link", label: "Link Tasks", caret: false, enabled: multi, swatch: None, on: act(Action::Link) },
            MiniBtn { glyph: "unlink", label: "Unlink Tasks", caret: false, enabled: has_selection, swatch: None, on: act(Action::Unlink) },
        ],
        vec![
            MiniBtn {
                glyph: "mark-on-track",
                label: "Mark 100% Complete",
                caret: false,
                enabled: !summary,
                swatch: None,
                on: Rc::new(|state, cx| state.edit(cx, |s| s.set_percent_complete(100))),
            },
            MiniBtn {
                glyph: "information",
                label: "Task Information",
                caret: false,
                enabled: true,
                swatch: None,
                on: Rc::new(move |state, cx| {
                    state.edit(cx, |s| s.dialog = Some(Dialog::TaskInformation(row)))
                }),
            },
        ],
    ];

    let mut bar = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(1.0))
        .p(px(3.0))
        .bg(c.surface_4)
        .border_1()
        .border_color(c.line)
        .rounded(px(6.0))
        .shadow(cx.theme().shadow());
    let mut id = 0usize;
    for (group_index, group) in groups.into_iter().enumerate() {
        if group_index > 0 {
            bar = bar.child(div().w(px(1.0)).h(px(18.0)).mx(px(3.0)).bg(c.line));
        }
        for button in group {
            id += 1;
            bar = bar.child(mini_button(state, id, button, c, cx));
        }
    }
    bar.into_any_element()
}

fn mini_button(state: &Entity<AppState>, id: usize, button: MiniBtn, c: Colours, cx: &App) -> AnyElement {
    let glyph_colour = if button.enabled { c.accent } else { c.ink_faint };
    let glyph = div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(1.0))
        .child(crate::icons::icon(button.glyph, 16.0, cx).text_color(glyph_colour))
        .children(button.swatch.map(|colour| {
            div().w(px(15.0)).h(px(3.0)).rounded(px(1.0)).border_1().border_color(c.line).bg(colour)
        }));
    let mut element = div()
        .id(("minibtn", id))
        .flex()
        .items_center()
        .gap(px(2.0))
        .h(px(26.0))
        .min_w(px(28.0))
        .px(px(5.0))
        .border_1()
        .border_color(gpui::transparent_black())
        .rounded(px(4.0))
        .text_color(c.ink)
        .tooltip(crate::controls::Tooltip::text(button.label))
        .child(glyph)
        .when(button.caret, |b| {
            b.child(div().opacity(0.65).child(crate::icons::icon("caret-down", 12.0, cx)))
        });
    if button.enabled {
        let state = state.clone();
        let on = button.on;
        element = element
            .hover(move |s| s.bg(c.accent_dim).border_color(c.accent_line))
            .active(move |s| s.bg(c.pressed))
            .on_click(move |_, _, cx| {
                on(&state, cx);
                state.edit(cx, |s| s.close_menu());
            });
    } else {
        element = element.opacity(0.32);
    }
    element.into_any_element()
}

// ------------------------------------------------------------------ menus

fn task_menu(rows: &mut Rows, row: usize, cx: &App) {
    let state = rows.state.clone();
    let c = rows.c;
    let (name, summary, active, multi, level, has_links, pinned, issues, dismissed) = {
        let s = state.read(cx);
        let Some(task) = s.project.tasks.get(row) else {
            rows.header("Task no longer exists");
            return;
        };
        let has_links = !s.project.predecessors_of(task.id).is_empty()
            || !s.project.successors_of(task.id).is_empty();
        (
            task.name.clone(),
            s.project.is_summary(row),
            task.active,
            s.selection.len() > 1,
            task.outline_level,
            has_links,
            s.selection_is_pinned(),
            // What the row is flagged for, and what can be done about it. This
            // is where the warning in the table becomes actionable: the marker
            // says something is up, the menu says what and offers the change.
            aop_core::issues::task_issues(&s.project, row),
            !task.ignored_issues.is_empty(),
        )
    };

    rows.header(if name.is_empty() { "(unnamed task)".to_string() } else { name });

    if !issues.is_empty() {
        for (slot, issue) in issues.into_iter().enumerate() {
            let kind = issue.kind;
            let ignored = issue.ignored;
            let button = |id: (&'static str, usize), label: SharedString, primary: bool| {
                let (bg, border, ink, hover) = if primary {
                    (c.accent, c.accent, c.on_accent, c.accent_bright)
                } else {
                    (c.surface_3, c.line, c.ink, c.hover)
                };
                div()
                    .id(id)
                    .px(px(10.0))
                    .py(px(3.0))
                    .rounded(px(4.0))
                    .text_size(px(11.0))
                    .border_1()
                    .border_color(border)
                    .bg(bg)
                    .text_color(ink)
                    .when(primary, |b| b.font_weight(gpui::FontWeight::SEMIBOLD))
                    .hover(move |s| s.bg(hover))
                    .child(label)
            };
            let fix = issue.fix.map(|fix| {
                let state = state.clone();
                button(("ctx-issue-fix", slot), fix.label().into(), true).on_click(move |_, _, cx| {
                    state.edit(cx, |s| {
                        s.fix_issue(row, fix);
                        s.close_menu();
                    })
                })
            });
            let toggle = {
                let state = state.clone();
                let label = if ignored { "Stop ignoring" } else { "Ignore" };
                button(("ctx-issue-ignore", slot), label.into(), false).on_click(move |_, _, cx| {
                    state.edit(cx, |s| {
                        if ignored {
                            s.restore_issue(row, kind);
                        } else {
                            s.ignore_issue(row, kind);
                        }
                        s.close_menu();
                    })
                })
            };
            // A dismissed issue is still listed, so the row does not silently
            // stop mentioning it, but it no longer competes for attention.
            rows.push(
                div()
                    .max_w(px(340.0))
                    .px(px(10.0))
                    .py(px(8.0))
                    .my(px(2.0))
                    .rounded(px(5.0))
                    .border_1()
                    .when(ignored, |b| b.border_color(c.line))
                    .when(!ignored, |b| b.bg(c.accent_dim).border_color(c.accent_line))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .line_height(px(11.5 * 1.45))
                            .text_color(if ignored { c.ink_faint } else { c.ink })
                            .child(issue.message),
                    )
                    .child(div().flex().gap(px(6.0)).mt(px(7.0)).children(fix).child(toggle)),
            );
        }
        rows.separator();
    }

    if dismissed {
        rows.item("warning", "Show dismissed warnings", None, true, move |state, cx| {
            state.edit(cx, |s| s.restore_issues(row))
        }, cx);
        rows.separator();
    }

    rows.item("information", "Task Information...", None, true, move |state, cx| {
        state.edit(cx, |s| s.dialog = Some(Dialog::TaskInformation(row)))
    }, cx);
    rows.action("assign-resources", "Assign Resources...", Action::AssignResources, true, cx);

    rows.separator();

    // Project's clipboard rows, then the hyperlink ones, as its task menu
    // has them.
    rows.action("cut", "Cut", Action::Cut, true, cx);
    rows.action("copy", "Copy", Action::Copy, true, cx);
    rows.action("paste", "Paste", Action::Paste, true, cx);
    rows.action("paste", "Paste Special...", Action::PasteSpecial, true, cx);
    rows.item("copy", "Copy Picture", None, true, move |state, cx| {
        crate::dialogs::clipboard_special::copy_picture(state, cx)
    }, cx);

    rows.separator();

    let link = state.read(cx).project.tasks.get(row).and_then(|t| t.hyperlink.clone());
    rows.action("link", if link.is_some() { "Edit Hyperlink..." } else { "Hyperlink..." }, Action::InsertHyperlink, true, cx);
    if let Some(link) = link {
        rows.item("globe", "Open Hyperlink", None, true, move |state, cx| {
            state.edit(cx, |s| s.follow_hyperlink(&link))
        }, cx);
        rows.item("unlink", "Remove Hyperlink", None, true, move |state, cx| {
            state.edit(cx, |s| s.set_hyperlink(None))
        }, cx);
    }

    rows.separator();

    rows.action("task-add", "Insert Task", Action::InsertTask, true, cx);
    rows.action("milestone", "Insert Milestone", Action::InsertMilestone, true, cx);
    rows.action("summary", "Insert Summary Task", Action::InsertSummary, true, cx);
    rows.action("clear", "Delete Task", Action::Delete, true, cx);

    rows.separator();

    rows.action("outline", "Indent Task", Action::Indent, row > 0, cx);
    rows.action("outline", "Outdent Task", Action::Outdent, level > 0, cx);
    rows.action("move", "Move Up", Action::MoveUp, row > 0, cx);
    rows.action("move", "Move Down", Action::MoveDown, true, cx);

    rows.separator();

    rows.action("link", "Link Tasks", Action::Link, multi, cx);
    rows.action("unlink", "Unlink Tasks", Action::Unlink, has_links, cx);

    rows.separator();

    // The selection when the row is part of it, as the clipboard rows act on
    // it; otherwise the row that was right-clicked.
    let (targets, on_timeline) = {
        let s = state.read(cx);
        let targets = if s.selection.contains(&row) { s.selection.clone() } else { vec![row] };
        let on = targets.iter().all(|&r| s.project.tasks.get(r).is_some_and(|t| t.on_timeline));
        (targets, on)
    };
    rows.item(
        "add-to-timeline",
        if on_timeline { "Remove from Timeline" } else { "Add to Timeline" },
        None,
        true,
        move |state, cx| state.edit(cx, |s| s.set_on_timeline(&targets, !on_timeline)),
        cx,
    );

    rows.separator();

    for percent in [0u8, 25, 50, 75, 100] {
        rows.item("percent", format!("Mark {percent}% Complete"), None, !summary, move |state, cx| {
            state.edit(cx, |s| s.set_percent_complete(percent))
        }, cx);
    }

    rows.separator();

    rows.action("auto-schedule", "Auto Schedule", Action::AutoSchedule, true, cx);
    rows.action("manual-schedule", "Manually Schedule", Action::ManuallySchedule, true, cx);
    rows.action("respect-links", "As Soon As Possible", Action::RespectLinks, pinned, cx);
    rows.action(
        "inactivate",
        if active { "Inactivate Task" } else { "Activate Task" },
        Action::ToggleActive,
        true,
        cx,
    );
}

fn chart_menu(rows: &mut Rows, cx: &App) {
    let (critical, slack, baseline, timeline, outline, has_baseline) = {
        let s = rows.state.read(cx);
        (
            s.show_critical,
            s.show_slack,
            s.show_baseline,
            s.show_timeline,
            s.show_outline_number,
            s.project.has_baseline(),
        )
    };

    rows.header("Gantt Chart");

    rows.action("zoom-in", "Zoom In", Action::ZoomIn, true, cx);
    rows.action("zoom-out", "Zoom Out", Action::ZoomOut, true, cx);
    rows.item("entire-project", "Zoom to Entire Project", None, true, |state, cx| {
        state.edit(cx, |s| {
            let span = (s.project.finish_date - s.project.start_date).num_days();
            s.zoom = if span > 720 {
                Zoom::Quarters
            } else if span > 200 {
                Zoom::Months
            } else if span > 60 {
                Zoom::Weeks
            } else {
                Zoom::Days
            };
        })
    }, cx);

    rows.separator();

    rows.toggle("Critical Tasks", critical, true, |state, cx| {
        run_action(state, Action::ToggleCriticalPath, cx)
    }, cx);
    rows.toggle("Slack", slack, true, |state, cx| {
        state.edit(cx, |s| s.show_slack = !s.show_slack)
    }, cx);
    rows.toggle("Baseline", baseline, has_baseline, |state, cx| {
        state.edit(cx, |s| s.show_baseline = !s.show_baseline)
    }, cx);
    rows.toggle("Timeline", timeline, true, |state, cx| {
        run_action(state, Action::ToggleTimeline, cx)
    }, cx);
    rows.toggle("Outline Number", outline, true, |state, cx| {
        run_action(state, Action::ToggleOutlineNumber, cx)
    }, cx);

    rows.separator();

    rows.action("baseline", "Set Baseline", Action::SetBaseline, true, cx);
    rows.item("network", "Network Diagram", None, true, |state, cx| {
        state.edit(cx, |s| s.view = ViewKind::NetworkDiagram)
    }, cx);
    rows.action("project-info", "Project Information...", Action::ProjectInformation, true, cx);
}

fn resource_menu(rows: &mut Rows, index: usize, cx: &App) {
    let (name, has_task) = {
        let s = rows.state.read(cx);
        (
            s.project.resources.get(index).map(|r| r.name.clone()).unwrap_or_default(),
            s.primary().is_some(),
        )
    };

    rows.header(name);

    rows.item("assign-resources", "Assign to Selected Task", None, has_task, move |state, cx| {
        state.edit(cx, |s| s.toggle_assignment(index))
    }, cx);
    rows.item("add-resource", "Add Resource", None, true, |state, cx| {
        state.edit(cx, |s| s.add_resource("New Resource"))
    }, cx);
    // Not the Delete action: that deletes the selected tasks, and this row
    // is about the resource that was right-clicked.
    rows.item("clear", "Delete Resource", Some("Delete".into()), true, move |state, cx| {
        state.edit(cx, |s| s.delete_resource(index))
    }, cx);

    rows.separator();

    rows.item("team-planner", "Team Planner", None, true, |state, cx| {
        state.edit(cx, |s| s.view = ViewKind::TeamPlanner)
    }, cx);
    rows.item("resource-usage", "Resource Usage", None, true, |state, cx| {
        state.edit(cx, |s| s.view = ViewKind::ResourceUsage)
    }, cx);
}

fn column_menu(rows: &mut Rows, index: usize, cx: &App) {
    let found = {
        let s = rows.state.read(cx);
        s.columns.get(index).map(|column| {
            (
                column.field_name(&s.project),
                s.columns.len() <= 1,
                index == 0,
                index + 1 == s.columns.len(),
            )
        })
    };
    let Some((label, only_column, at_start, at_end)) = found else {
        rows.header("That column has gone");
        return;
    };

    rows.header(label);

    rows.item("insert-column", "Insert Column...", None, true, move |state, cx| {
        state.edit(cx, |s| s.dialog = Some(Dialog::InsertColumn(index)))
    }, cx);
    rows.item("clear", "Hide Column", None, !only_column, move |state, cx| {
        state.edit(cx, |s| s.remove_column(index))
    }, cx);
    rows.item("column-settings", "Field Settings...", None, true, move |state, cx| {
        state.edit(cx, |s| s.dialog = Some(Dialog::FieldSettings(index)))
    }, cx);

    rows.separator();

    rows.item("move", "Move Left", None, !at_start, move |state, cx| {
        state.edit(cx, |s| s.move_column(index, -1))
    }, cx);
    rows.item("move", "Move Right", None, !at_end, move |state, cx| {
        state.edit(cx, |s| s.move_column(index, 1))
    }, cx);

    rows.separator();

    rows.item("column-settings", "Reset to the Entry table", None, true, |state, cx| {
        state.edit(cx, |s| s.reset_columns())
    }, cx);
}
