//! The Format tab of the views that are not Gantt charts, and the display
//! options those views keep.
//!
//! Owned by the interactive views work (Package 4 in `docs/MSP-PARITY.md`).
//! The ribbon shows the Format tab for a view when this offers it rows, and
//! takes the rows from here, so each view's own formatting (box styles,
//! calendar range, Prevent Overallocations, the resource table) can be added
//! without the ribbon changing.
//!
//! The options are view settings, not plan edits: Project keeps them with the
//! view, and they are not undone or written to the change log. They live
//! here, on the interface thread, because `AppState` takes no new fields and
//! the ribbon asks for the Format rows without the app in hand; changing one
//! notifies the state so every view observing it redraws.

use std::cell::RefCell;

use gpui::{App, Entity};

use crate::controls::MenuOption;
use crate::keymap::Action;
use crate::state::{AppState, Edit, ViewKind};
use crate::workspace::run_action;

pub use aop_core::view::calendar::{CalendarLabel, CalendarOptions, CalendarRange};
pub use aop_core::view::network::NetworkOptions;

/// The resource tables Project builds in, by the names its Tables menu gives
/// them, as the Resource Sheet's columns. Their columns come from the plan's
/// table library, which holds the built-in ones and any the planner edited.
pub const RESOURCE_TABLES: [&str; 8] = [
    "Entry",
    "Entry - Work Resources",
    "Entry - Material Resources",
    "Cost",
    "Work",
    "Summary",
    "Usage",
    "Hyperlink",
];

#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ViewOptions {
    pub network: NetworkOptions,
    pub calendar: CalendarOptions,
    /// Team Planner's Prevent Overallocations: a task dropped where its
    /// resource is already busy waits until the resource is free.
    pub prevent_overallocations: bool,
    /// The Resource Sheet's table, by name. Empty means Entry.
    pub resource_table: String,
}

thread_local! {
    static OPTIONS: RefCell<ViewOptions> = RefCell::new(ViewOptions::default());
}

/// The view options as they stand.
pub fn options() -> ViewOptions {
    OPTIONS.with(|o| o.borrow().clone())
}

/// Change the view options and redraw the views that read them.
pub fn update_options(state: &Entity<AppState>, cx: &mut App, change: impl FnOnce(&mut ViewOptions)) {
    change_options(change);
    state.update(cx, |_, cx| cx.notify());
}

/// Change the view options without a redraw, for a caller that is already
/// changing the state (applying a view) or putting a plan on screen.
pub fn change_options(change: impl FnOnce(&mut ViewOptions)) {
    OPTIONS.with(|o| change(&mut o.borrow_mut()));
}

/// A menu row that switches something on and off, ticked while it is on.
fn toggle(on: bool, label: &str, value: &str) -> MenuOption {
    MenuOption::new("hide", label, value).checked(on)
}

fn zoom_rows() -> Vec<MenuOption> {
    vec![MenuOption::new("zoom-in", "Zoom In", "in"), MenuOption::new("zoom-out", "Zoom Out", "out")]
}

/// The rows of the Format menu for `view`. Empty means the view has no
/// Format tab.
pub fn format_menu(view: ViewKind) -> Vec<MenuOption> {
    let now = options();
    match view {
        ViewKind::TaskUsage | ViewKind::ResourceUsage | ViewKind::ResourceGraph => zoom_rows(),
        ViewKind::TeamPlanner => {
            let mut rows = vec![toggle(now.prevent_overallocations, "Prevent Overallocations", "prevent")];
            rows.push(MenuOption::separator());
            rows.extend(zoom_rows());
            rows
        }
        ViewKind::NetworkDiagram | ViewKind::DescriptiveNetwork => {
            let n = now.network;
            vec![
                toggle(n.show_summary, "Summary Tasks", "net-summary"),
                toggle(n.progress_marks, "Progress Marks", "net-progress"),
                toggle(n.link_labels, "Link Labels", "net-labels"),
                toggle(n.collapsed, "Collapse Boxes", "net-collapse"),
                MenuOption::separator(),
                toggle(!n.straight_links, "Rectilinear Links", "net-rect"),
                toggle(n.straight_links, "Straight Links", "net-straight"),
            ]
        }
        ViewKind::CalendarView => {
            let c = now.calendar;
            vec![
                toggle(c.range == CalendarRange::Month, "Month", "cal-month"),
                toggle(c.range == CalendarRange::Week, "Week", "cal-week"),
                toggle(matches!(c.range, CalendarRange::Weeks(_)), "Custom: Two Weeks", "cal-custom"),
                MenuOption::separator(),
                toggle(c.show_summary, "Summary Tasks", "cal-summary"),
                toggle(c.label == CalendarLabel::Name, "Bar Text: Name", "cal-name"),
                toggle(c.label == CalendarLabel::NameAndDuration, "Bar Text: Name and Duration", "cal-duration"),
                toggle(c.label == CalendarLabel::IdAndName, "Bar Text: ID and Name", "cal-id"),
            ]
        }
        ViewKind::ResourceSheet => {
            let current = if now.resource_table.is_empty() { "Entry" } else { now.resource_table.as_str() };
            RESOURCE_TABLES
                .iter()
                .map(|name| {
                    let label = format!("Table: {name}");
                    toggle(*name == current, &label, &format!("table:{name}"))
                })
                .collect()
        }
        _ => Vec::new(),
    }
}

/// Act on a row of the Format menu.
pub fn pick_format(state: &Entity<AppState>, value: &str, cx: &mut App) {
    match value {
        "in" => run_action(state, Action::ZoomIn, cx),
        "out" => run_action(state, Action::ZoomOut, cx),
        "prevent" => {
            let on = !options().prevent_overallocations;
            update_options(state, cx, |o| o.prevent_overallocations = on);
            // Turning it on settles what is already overbooked, as Project
            // does: the planner never shows an overallocation while it is on.
            if on {
                state.edit(cx, |s| s.level(aop_core::leveling::LevelScope::EntireProject));
            }
        }
        "net-summary" => update_options(state, cx, |o| o.network.show_summary = !o.network.show_summary),
        "net-progress" => update_options(state, cx, |o| o.network.progress_marks = !o.network.progress_marks),
        "net-labels" => update_options(state, cx, |o| o.network.link_labels = !o.network.link_labels),
        "net-collapse" => update_options(state, cx, |o| o.network.collapsed = !o.network.collapsed),
        "net-rect" => update_options(state, cx, |o| o.network.straight_links = false),
        "net-straight" => update_options(state, cx, |o| o.network.straight_links = true),
        "cal-month" => update_options(state, cx, |o| o.calendar.range = CalendarRange::Month),
        "cal-week" => update_options(state, cx, |o| o.calendar.range = CalendarRange::Week),
        "cal-custom" => update_options(state, cx, |o| o.calendar.range = CalendarRange::Weeks(2)),
        "cal-summary" => update_options(state, cx, |o| o.calendar.show_summary = !o.calendar.show_summary),
        "cal-name" => update_options(state, cx, |o| o.calendar.label = CalendarLabel::Name),
        "cal-duration" => update_options(state, cx, |o| o.calendar.label = CalendarLabel::NameAndDuration),
        "cal-id" => update_options(state, cx, |o| o.calendar.label = CalendarLabel::IdAndName),
        other => {
            if let Some(name) = other.strip_prefix("table:") {
                let name = name.to_string();
                update_options(state, cx, |o| o.resource_table = name);
            }
        }
    }
}
