//! The view settings saved with the plan, in `Project::view_settings`.
//!
//! Project saves a view's settings with the plan: the Details pane under it,
//! the Network Diagram's and Calendar's formatting, the Resource Sheet's
//! table, each view's Page Setup. Here they live on the interface thread
//! (`forms`, `view_format`, `dialogs::page_setup`), so this module copies
//! them into the plan just before a save and back out when a plan comes on
//! screen. They are view settings, not plan edits: storing them is not an
//! undo step and is not written to the change log.
//!
//! Each setting is one key holding its own JSON. A key is written only when
//! its setting differs from the default and removed otherwise, so a plan
//! whose views were never changed saves exactly as it did before views were
//! saved at all. A key this build cannot read is treated as absent, and the
//! setting falls back to its default rather than refusing the plan.

use std::collections::BTreeMap;

use aop_core::Project;
use aop_core::pdf::PageSetup;
use serde::Serialize;
use serde::de::DeserializeOwned;

use super::forms;
use super::view_format::{self, CalendarOptions, NetworkOptions};

const DETAILS: &str = "details_pane";
const NETWORK: &str = "network_diagram";
const CALENDAR: &str = "calendar";
const PREVENT_OVERALLOCATIONS: &str = "team_planner.prevent_overallocations";
const RESOURCE_TABLE: &str = "resource_sheet.table";
/// Format > Text Styles, kept with the plan as Project keeps them with
/// the view.
const TEXT_STYLES: &str = "text_styles";
/// Page Setup is kept per view, under this prefix and the view's name.
const PAGE_SETUP: &str = "page_setup:";

/// Put the settings `project` carries into the views, or the defaults for
/// any it does not carry. Called whenever a different plan comes on screen.
pub fn restore(project: &Project) {
    let settings = &project.view_settings;
    forms::restore_details(read(settings, DETAILS));
    let network: NetworkOptions = read(settings, NETWORK);
    let calendar: CalendarOptions = read(settings, CALENDAR);
    let prevent: bool = read(settings, PREVENT_OVERALLOCATIONS);
    let table: String = read(settings, RESOURCE_TABLE);
    view_format::change_options(|o| {
        o.network = network;
        o.calendar = calendar;
        o.prevent_overallocations = prevent;
        o.resource_table = table;
    });
    let setups: BTreeMap<String, PageSetup> = settings
        .iter()
        .filter_map(|(key, json)| {
            let view = key.strip_prefix(PAGE_SETUP)?;
            let setup: PageSetup = serde_json::from_str(json).ok()?;
            (setup != PageSetup::default()).then(|| (view.to_string(), setup))
        })
        .collect();
    crate::dialogs::page_setup::replace_all(setups);
}

/// Write the views' current settings into `project`, ready to be saved.
pub fn store(project: &mut Project) {
    let settings = &mut project.view_settings;
    let options = view_format::options();
    write(settings, DETAILS, &forms::details());
    write(settings, NETWORK, &options.network);
    write(settings, CALENDAR, &options.calendar);
    write(settings, PREVENT_OVERALLOCATIONS, &options.prevent_overallocations);
    // Entry is the table an unset name means, so naming it is no change.
    let table = if options.resource_table.eq_ignore_ascii_case("Entry") { String::new() } else { options.resource_table };
    write(settings, RESOURCE_TABLE, &table);
    settings.retain(|key, _| !key.starts_with(PAGE_SETUP));
    for (view, setup) in crate::dialogs::page_setup::all() {
        write(settings, &format!("{PAGE_SETUP}{view}"), &setup);
    }
}

/// The Text Styles a plan carries, or none.
pub fn text_styles(project: &Project) -> aop_core::textstyle::TextStyles {
    read(&project.view_settings, TEXT_STYLES)
}

/// Keep the Text Styles with the plan, ready to be saved.
pub fn store_text_styles(project: &mut Project, styles: &aop_core::textstyle::TextStyles) {
    write(&mut project.view_settings, TEXT_STYLES, styles);
}

/// The setting under `key`, or its default when there is none or it cannot
/// be read.
fn read<T: DeserializeOwned + Default>(settings: &BTreeMap<String, String>, key: &str) -> T {
    settings.get(key).and_then(|json| serde_json::from_str(json).ok()).unwrap_or_default()
}

/// Keep `value` under `key` when it is not the default, and drop the key
/// when it is.
fn write<T: Serialize + Default + PartialEq>(settings: &mut BTreeMap<String, String>, key: &str, value: &T) {
    let json = (*value != T::default()).then(|| serde_json::to_string(value).ok()).flatten();
    match json {
        Some(json) => {
            settings.insert(key.to_string(), json);
        }
        None => {
            settings.remove(key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views::forms::{Details, Lower, TaskDetails};
    use crate::views::view_format::CalendarRange;

    /// Every setting this module keeps, put back to its default, as on a
    /// thread that has drawn nothing yet.
    fn reset() {
        restore(&Project::default());
    }

    #[test]
    fn text_styles_ride_with_the_plan() {
        use aop_core::textstyle::{StyleTarget, TextStyles};
        let mut project = Project::default();
        let mut styles = TextStyles::new();
        let mut critical = styles.style_of(StyleTarget::Critical);
        critical.bold = true;
        styles.set(StyleTarget::Critical, critical);
        store_text_styles(&mut project, &styles);
        assert_eq!(text_styles(&project), styles);
        store_text_styles(&mut project, &TextStyles::new());
        assert!(!project.view_settings.contains_key(TEXT_STYLES), "nothing kept at the default");
    }

    #[test]
    fn view_settings_survive_a_store_and_a_restore() {
        reset();
        let mut details = Details { lower: Some(Lower::TaskForm), share: 0.4, ..Details::default() };
        details.task_details = TaskDetails::Work;
        forms::restore_details(details);
        view_format::change_options(|o| {
            o.network.collapsed = true;
            o.calendar.range = CalendarRange::Weeks(3);
            o.prevent_overallocations = true;
            o.resource_table = "Cost".into();
        });
        let mut setup = PageSetup::default();
        setup.header.center = "&[Project Title]".into();
        crate::dialogs::page_setup::set_for("Resource Sheet", setup.clone());

        let mut project = Project::default();
        store(&mut project);
        reset();
        assert_eq!(forms::details(), Details::default());

        restore(&project);
        assert_eq!(forms::details(), details);
        let options = view_format::options();
        assert!(options.network.collapsed);
        assert_eq!(options.calendar.range, CalendarRange::Weeks(3));
        assert!(options.prevent_overallocations);
        assert_eq!(options.resource_table, "Cost");
        assert_eq!(crate::dialogs::page_setup::setup_for("Resource Sheet"), setup);
        assert_eq!(crate::dialogs::page_setup::setup_for("Gantt Chart"), PageSetup::default());
        reset();
    }

    #[test]
    fn views_left_at_their_defaults_store_nothing() {
        reset();
        let mut project = Project::default();
        // A setting put back to its default takes its key with it.
        project.view_settings.insert(NETWORK.into(), "{\"collapsed\":true}".into());
        view_format::change_options(|o| o.resource_table = "Entry".into());
        store(&mut project);
        assert!(project.view_settings.is_empty(), "{:?}", project.view_settings);
        reset();
    }

    #[test]
    fn a_plan_saved_before_view_settings_restores_the_defaults() {
        forms::restore_details(Details { lower: Some(Lower::ResourceForm), ..Details::default() });
        view_format::change_options(|o| o.network.straight_links = true);
        crate::dialogs::page_setup::set_for("Gantt Chart", PageSetup { notes: true, ..PageSetup::default() });
        restore(&Project::default());
        assert_eq!(forms::details(), Details::default());
        assert_eq!(view_format::options(), view_format::ViewOptions::default());
        assert!(crate::dialogs::page_setup::all().is_empty());
    }

    #[test]
    fn a_setting_this_build_cannot_read_falls_back_to_its_default() {
        let mut project = Project::default();
        project.view_settings.insert(CALENDAR.into(), "not json".into());
        // Fields a later build added are ignored, and missing ones default.
        project.view_settings.insert(NETWORK.into(), "{\"collapsed\":true,\"from_the_future\":1}".into());
        restore(&project);
        assert_eq!(view_format::options().calendar, CalendarOptions::default());
        assert!(view_format::options().network.collapsed);
        assert!(view_format::options().network.progress_marks, "a missing field takes its default");
        reset();
    }
}
