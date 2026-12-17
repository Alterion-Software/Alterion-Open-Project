//! The Organizer: copying the things a plan defines (views, tables,
//! filters, groups, calendars, reports, macros, fields) from one plan to
//! another.
//!
//! Project's rules, which this follows:
//!
//! - Everything is known by its name. Copying onto a name the other plan
//!   already uses replaces that definition, which is why Project asks first;
//!   the caller asks with [`OrganizerItem::contains`].
//! - Renaming refuses a name already in use, since two definitions under one
//!   name could not be told apart in any menu.
//! - A calendar copied onto the name of the plan's own project calendar
//!   replaces that calendar's working time, and it stays the project
//!   calendar. The project calendar itself cannot be deleted.
//! - A custom field is copied as its definition (name, lookup table,
//!   formula, rollup), into the same field it occupies in the source, never
//!   the values tasks hold in it.
//!
//! Two choices go a little further than Project, to keep a copied view usable
//! and a plan consistent: copying a view also brings the table, filter, group
//! and bottom view it names when the target lacks them, and renaming a
//! table, filter, group, view or calendar updates whatever in the same plan
//! referred to it by its old name. A definition something else in the plan
//! still uses is not deleted.

use crate::model::Project;

/// The kinds of definition the Organizer copies, one tab each, in Project's
/// order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrganizerItem {
    Views,
    Reports,
    Macros,
    Tables,
    Filters,
    Calendars,
    Groups,
    Fields,
}

/// What a copy did to the target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Copied {
    Added,
    Replaced,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OrganizerError {
    /// Nothing of that kind has that name.
    NotFound(String),
    /// The new name is in use already.
    NameTaken(String),
    /// A name cannot be blank.
    EmptyName,
    /// The project calendar cannot be deleted; every task falls back on it.
    ProjectCalendar(String),
    /// Something else in the plan uses it.
    InUse { name: String, by: String },
}

impl std::fmt::Display for OrganizerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OrganizerError::NotFound(name) => write!(f, "There is nothing called {name} here."),
            OrganizerError::NameTaken(name) => write!(f, "{name} is already in use. Pick another name."),
            OrganizerError::EmptyName => write!(f, "A name cannot be blank."),
            OrganizerError::ProjectCalendar(name) => write!(
                f,
                "{name} is the project calendar, which every task without a calendar of its own follows, so it cannot be deleted."
            ),
            OrganizerError::InUse { name, by } => write!(f, "{name} is used by {by}, so it cannot be deleted."),
        }
    }
}

impl std::error::Error for OrganizerError {}

impl OrganizerItem {
    pub const ALL: [OrganizerItem; 8] = [
        OrganizerItem::Views,
        OrganizerItem::Reports,
        OrganizerItem::Macros,
        OrganizerItem::Tables,
        OrganizerItem::Filters,
        OrganizerItem::Calendars,
        OrganizerItem::Groups,
        OrganizerItem::Fields,
    ];

    pub fn label(self) -> &'static str {
        match self {
            OrganizerItem::Views => "Views",
            OrganizerItem::Reports => "Reports",
            OrganizerItem::Macros => "Modules",
            OrganizerItem::Tables => "Tables",
            OrganizerItem::Filters => "Filters",
            OrganizerItem::Calendars => "Calendars",
            OrganizerItem::Groups => "Groups",
            OrganizerItem::Fields => "Fields",
        }
    }

    /// How many of this kind `project` defines itself, which is what there
    /// is to copy out of it.
    pub fn count(self, project: &Project) -> usize {
        self.names(project).len()
    }

    /// The names of everything of this kind `project` defines, in the order
    /// the plan keeps them.
    pub fn names(self, project: &Project) -> Vec<String> {
        match self {
            OrganizerItem::Views => project.tables.views.iter().map(|v| v.name.clone()).collect(),
            OrganizerItem::Reports => project.report_designs.designs.iter().map(|r| r.name.clone()).collect(),
            OrganizerItem::Macros => (0..project.macros.len()).map(|i| macro_name(project, i)).collect(),
            OrganizerItem::Tables => project.tables.tables.iter().map(|t| t.name.clone()).collect(),
            OrganizerItem::Filters => project.filters.iter().map(|f| f.name.clone()).collect(),
            OrganizerItem::Calendars => project.calendar_library().map(|c| c.name.clone()).collect(),
            OrganizerItem::Groups => project.groups.iter().map(|g| g.name.clone()).collect(),
            OrganizerItem::Fields => project.custom_fields.values().map(|f| f.title()).collect(),
        }
    }

    /// Whether `project` has something of this kind called `name`.
    pub fn contains(self, project: &Project, name: &str) -> bool {
        self.names(project).iter().any(|held| held == name)
    }

    /// Copy the definition called `name` from `from` into `to`, replacing
    /// one of the same name there.
    pub fn copy(self, from: &Project, to: &mut Project, name: &str) -> Result<Copied, OrganizerError> {
        let missing = || OrganizerError::NotFound(name.to_string());
        let outcome = |replaced: bool| if replaced { Copied::Replaced } else { Copied::Added };
        match self {
            OrganizerItem::Views => {
                let view = from.tables.views.iter().find(|v| v.name == name).cloned().ok_or_else(missing)?;
                // What the view applies comes along when the target lacks it,
                // so the copy opens as it did where it came from. Built-in
                // names are not in the source's lists and need nothing.
                for (kind, wanted) in [
                    (OrganizerItem::Tables, view.table.as_str()),
                    (OrganizerItem::Filters, view.filter.as_str()),
                    (OrganizerItem::Groups, view.group.as_str()),
                    (OrganizerItem::Views, view.details.as_deref().unwrap_or("")),
                ] {
                    if !wanted.is_empty() && wanted != name && kind.contains(from, wanted) && !kind.contains(to, wanted) {
                        kind.copy(from, to, wanted)?;
                    }
                }
                Ok(outcome(upsert(&mut to.tables.views, view, |v| &v.name)))
            }
            OrganizerItem::Reports => {
                let design = from.report_designs.designs.iter().find(|r| r.name == name).cloned().ok_or_else(missing)?;
                Ok(outcome(upsert(&mut to.report_designs.designs, design, |r| &r.name)))
            }
            OrganizerItem::Macros => {
                let index = (0..from.macros.len()).find(|&i| macro_name(from, i) == name).ok_or_else(missing)?;
                let text = from.macros[index].clone();
                match (0..to.macros.len()).find(|&i| macro_name(to, i) == name) {
                    Some(held) => {
                        to.macros[held] = text;
                        Ok(Copied::Replaced)
                    }
                    None => {
                        to.macros.push(text);
                        Ok(Copied::Added)
                    }
                }
            }
            OrganizerItem::Tables => {
                let table = from.tables.tables.iter().find(|t| t.name == name).cloned().ok_or_else(missing)?;
                Ok(outcome(upsert(&mut to.tables.tables, table, |t| &t.name)))
            }
            OrganizerItem::Filters => {
                let filter = from.filters.iter().find(|f| f.name == name).cloned().ok_or_else(missing)?;
                Ok(outcome(upsert(&mut to.filters, filter, |f| &f.name)))
            }
            OrganizerItem::Groups => {
                let group = from.groups.iter().find(|g| g.name == name).cloned().ok_or_else(missing)?;
                Ok(outcome(upsert(&mut to.groups, group, |g| &g.name)))
            }
            OrganizerItem::Calendars => {
                let calendar = from.calendar_named(name).cloned().ok_or_else(missing)?;
                match to.calendar_named_mut(name) {
                    Some(held) => {
                        *held = calendar;
                        Ok(Copied::Replaced)
                    }
                    None => {
                        to.calendars.push(calendar);
                        Ok(Copied::Added)
                    }
                }
            }
            OrganizerItem::Fields => {
                let field = from.custom_fields.values().find(|f| f.title() == name).cloned().ok_or_else(missing)?;
                // A field lives in a fixed slot; a different field the
                // target has given this name to is the one being replaced,
                // so it goes, and the copy takes the slot it has at home.
                let elsewhere: Vec<_> =
                    to.custom_fields.iter().filter(|(slot, f)| f.title() == name && **slot != field.slot).map(|(s, _)| *s).collect();
                for slot in &elsewhere {
                    to.custom_fields.remove(slot);
                }
                let replaced = to.custom_fields.insert(field.slot, field).is_some() || !elsewhere.is_empty();
                Ok(outcome(replaced))
            }
        }
    }

    /// Rename the definition called `old` to `new`, and everything in the
    /// plan that refers to it by name.
    pub fn rename(self, project: &mut Project, old: &str, new: &str) -> Result<(), OrganizerError> {
        let new = new.trim();
        if new.is_empty() {
            return Err(OrganizerError::EmptyName);
        }
        if !self.contains(project, old) {
            return Err(OrganizerError::NotFound(old.to_string()));
        }
        if new == old {
            return Ok(());
        }
        if self.contains(project, new) {
            return Err(OrganizerError::NameTaken(new.to_string()));
        }
        let new_name = new.to_string();
        let swap = |held: &mut String| {
            if held == old {
                *held = new_name.clone();
            }
        };
        match self {
            OrganizerItem::Views => {
                for view in &mut project.tables.views {
                    swap(&mut view.name);
                    if let Some(details) = view.details.as_mut() {
                        swap(details);
                    }
                }
            }
            OrganizerItem::Reports => project.report_designs.designs.iter_mut().for_each(|r| swap(&mut r.name)),
            OrganizerItem::Macros => {
                if let Some(index) = (0..project.macros.len()).find(|&i| macro_name(project, i) == old) {
                    project.macros[index] = with_macro_name(&project.macros[index], new);
                }
            }
            OrganizerItem::Tables => {
                project.tables.tables.iter_mut().for_each(|t| swap(&mut t.name));
                project.tables.views.iter_mut().for_each(|v| swap(&mut v.table));
            }
            OrganizerItem::Filters => {
                project.filters.iter_mut().for_each(|f| swap(&mut f.name));
                project.tables.views.iter_mut().for_each(|v| swap(&mut v.filter));
            }
            OrganizerItem::Groups => {
                project.groups.iter_mut().for_each(|g| swap(&mut g.name));
                project.tables.views.iter_mut().for_each(|v| swap(&mut v.group));
            }
            OrganizerItem::Calendars => {
                if let Some(calendar) = project.calendar_named_mut(old) {
                    calendar.name = new_name.clone();
                }
                project.resources.iter_mut().for_each(|r| swap(&mut r.base_calendar));
                project.tasks.iter_mut().for_each(|t| swap(&mut t.calendar));
            }
            OrganizerItem::Fields => {
                if let Some(field) = project.custom_fields.values_mut().find(|f| f.title() == old) {
                    field.title = new_name.clone();
                }
            }
        }
        Ok(())
    }

    /// Delete the definition called `name`.
    pub fn delete(self, project: &mut Project, name: &str) -> Result<(), OrganizerError> {
        if !self.contains(project, name) {
            return Err(OrganizerError::NotFound(name.to_string()));
        }
        if let Some(by) = self.used_by(project, name) {
            return Err(OrganizerError::InUse { name: name.to_string(), by });
        }
        match self {
            OrganizerItem::Views => project.tables.views.retain(|v| v.name != name),
            OrganizerItem::Reports => project.report_designs.designs.retain(|r| r.name != name),
            OrganizerItem::Macros => {
                if let Some(index) = (0..project.macros.len()).find(|&i| macro_name(project, i) == name) {
                    project.macros.remove(index);
                }
            }
            OrganizerItem::Tables => project.tables.tables.retain(|t| t.name != name),
            OrganizerItem::Filters => project.filters.retain(|f| f.name != name),
            OrganizerItem::Groups => project.groups.retain(|g| g.name != name),
            OrganizerItem::Calendars => {
                if project.calendar.name == name {
                    return Err(OrganizerError::ProjectCalendar(name.to_string()));
                }
                project.calendars.retain(|c| c.name != name);
            }
            OrganizerItem::Fields => project.custom_fields.retain(|_, f| f.title() != name),
        }
        Ok(())
    }

    /// What in the plan still refers to the definition called `name`, in
    /// words, if anything does.
    fn used_by(self, project: &Project, name: &str) -> Option<String> {
        let view_using = |pick: fn(&crate::tables::ViewDefinition) -> &str| {
            project.tables.views.iter().find(|v| pick(v) == name).map(|v| format!("the view {}", v.name))
        };
        match self {
            OrganizerItem::Tables => view_using(|v| v.table.as_str()),
            OrganizerItem::Filters => view_using(|v| v.filter.as_str()),
            OrganizerItem::Groups => view_using(|v| v.group.as_str()),
            OrganizerItem::Views => view_using(|v| v.details.as_deref().unwrap_or("")),
            OrganizerItem::Calendars if project.calendar.name != name => project
                .resources
                .iter()
                .find(|r| r.base_calendar == name)
                .map(|r| r.name.clone())
                .or_else(|| project.tasks.iter().find(|t| t.calendar == name).map(|t| format!("the task {}", t.name))),
            _ => None,
        }
    }
}

/// Put `item` in `list`, replacing the entry of the same name. Returns
/// whether one was replaced.
fn upsert<T>(list: &mut Vec<T>, item: T, name: impl Fn(&T) -> &String) -> bool {
    match list.iter().position(|held| name(held) == name(&item)) {
        Some(at) => {
            list[at] = item;
            true
        }
        None => {
            list.push(item);
            false
        }
    }
}

/// The name a macro goes by: the `// name:` line in the comment block at the
/// top of its script, or "Macro" and its position when it has none, the same
/// reading the Macros menu takes.
pub fn macro_name(project: &Project, index: usize) -> String {
    project
        .macros
        .get(index)
        .and_then(|text| header_name(text))
        .unwrap_or_else(|| format!("Macro {}", index + 1))
}

fn header_name(text: &str) -> Option<String> {
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let comment = trimmed.strip_prefix("//")?.trim();
        if let Some(value) = comment.strip_prefix("name:") {
            let value = value.trim();
            return (!value.is_empty()).then(|| value.to_string());
        }
    }
    None
}

/// The script with its header naming it `name`: the existing `// name:`
/// line rewritten, or one added at the top when it has none.
fn with_macro_name(text: &str, name: &str) -> String {
    let mut out = Vec::new();
    let mut done = false;
    let mut in_header = true;
    for line in text.lines() {
        let trimmed = line.trim();
        if in_header && !trimmed.is_empty() && !trimmed.starts_with("//") {
            in_header = false;
        }
        if in_header && !done && trimmed.strip_prefix("//").is_some_and(|c| c.trim().starts_with("name:")) {
            out.push(format!("// name: {name}"));
            done = true;
        } else {
            out.push(line.to_string());
        }
    }
    if !done {
        out.insert(0, format!("// name: {name}"));
    }
    let mut joined = out.join("\n");
    if text.ends_with('\n') {
        joined.push('\n');
    }
    joined
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::WorkCalendar;
    use crate::custom::{CustomField, CustomKind, Slot};
    use crate::filter::FilterDef;
    use crate::tables::{TableDefinition, ViewDefinition};

    fn view(name: &str, table: &str, filter: &str) -> ViewDefinition {
        ViewDefinition {
            name: name.into(),
            screen: "Gantt Chart".into(),
            table: table.into(),
            filter: filter.into(),
            group: String::new(),
            details: None,
            show_in_menu: true,
            highlight_filter: false,
        }
    }

    /// A table with no columns. Built from its saved form so the test reads
    /// the same however many optional settings a table gains.
    fn table(name: &str) -> TableDefinition {
        serde_json::from_str(&format!(r#"{{"name":"{name}","columns":[]}}"#)).expect("a table reads from its saved form")
    }

    fn filter(name: &str) -> FilterDef {
        FilterDef { name: name.into(), rows: Vec::new(), show_summary_rows: false }
    }

    fn calendar(name: &str) -> WorkCalendar {
        let mut calendar = WorkCalendar::standard();
        calendar.name = name.into();
        calendar
    }

    #[test]
    fn copying_adds_and_copying_again_replaces() {
        let mut from = Project::default();
        from.filters.push(filter("Late"));
        let mut to = Project::default();

        assert_eq!(OrganizerItem::Filters.copy(&from, &mut to, "Late"), Ok(Copied::Added));
        from.filters[0].show_summary_rows = true;
        assert_eq!(OrganizerItem::Filters.copy(&from, &mut to, "Late"), Ok(Copied::Replaced));
        assert_eq!(to.filters.len(), 1);
        assert!(to.filters[0].show_summary_rows, "the newer definition won");
        assert_eq!(
            OrganizerItem::Filters.copy(&from, &mut to, "Nope"),
            Err(OrganizerError::NotFound("Nope".into()))
        );
    }

    #[test]
    fn a_copied_view_brings_the_table_and_filter_it_applies() {
        let mut from = Project::default();
        from.tables.tables.push(table("Costing"));
        from.filters.push(filter("Late"));
        from.tables.views.push(view("Cost Gantt", "Costing", "Late"));
        let mut to = Project::default();

        OrganizerItem::Views.copy(&from, &mut to, "Cost Gantt").unwrap();
        assert!(OrganizerItem::Tables.contains(&to, "Costing"));
        assert!(OrganizerItem::Filters.contains(&to, "Late"));
    }

    #[test]
    fn a_copied_view_does_not_replace_a_table_the_target_already_has() {
        let mut from = Project::default();
        let mut theirs = table("Costing");
        theirs.for_resources = true;
        from.tables.tables.push(theirs);
        from.tables.views.push(view("Cost Gantt", "Costing", ""));
        let mut to = Project::default();
        to.tables.tables.push(table("Costing"));

        OrganizerItem::Views.copy(&from, &mut to, "Cost Gantt").unwrap();
        assert!(!to.tables.tables[0].for_resources, "the target's own table stands");
    }

    #[test]
    fn a_calendar_copied_onto_the_project_calendar_replaces_its_working_time() {
        let mut from = Project::default();
        let mut sevens = calendar(&from.calendar.name.clone());
        sevens.week = vec![crate::calendar::DayShifts::standard(); 7];
        from.calendar = sevens.clone();
        let mut to = Project::default();
        let name = to.calendar.name.clone();

        assert_eq!(OrganizerItem::Calendars.copy(&from, &mut to, &name), Ok(Copied::Replaced));
        assert_eq!(to.calendar.week, sevens.week);
        assert!(to.calendars.is_empty(), "it is still the project calendar, not a second one");
    }

    #[test]
    fn the_project_calendar_cannot_be_deleted_nor_one_a_person_works_to() {
        let mut project = Project::default();
        project.calendars.push(calendar("Nights"));
        let ana = project.add_resource("Ana Reyes");
        project.resources.iter_mut().find(|r| r.id == ana).unwrap().base_calendar = "Nights".into();
        let standard = project.calendar.name.clone();

        assert_eq!(
            OrganizerItem::Calendars.delete(&mut project, &standard),
            Err(OrganizerError::ProjectCalendar(standard.clone()))
        );
        assert!(matches!(OrganizerItem::Calendars.delete(&mut project, "Nights"), Err(OrganizerError::InUse { .. })));
        project.resources[0].base_calendar.clear();
        assert_eq!(OrganizerItem::Calendars.delete(&mut project, "Nights"), Ok(()));
    }

    #[test]
    fn renaming_a_calendar_follows_it_to_everyone_who_uses_it() {
        let mut project = Project::default();
        project.calendars.push(calendar("Nights"));
        let ana = project.add_resource("Ana Reyes");
        project.resources.iter_mut().find(|r| r.id == ana).unwrap().base_calendar = "Nights".into();
        let id = project.allocate_task_id();
        let mut task = crate::model::Task::new(id, "Night pour", 480);
        task.calendar = "Nights".into();
        project.tasks.push(task);

        OrganizerItem::Calendars.rename(&mut project, "Nights", "Night Shift").unwrap();
        assert!(project.calendar_named("Night Shift").is_some());
        assert_eq!(project.resources[0].base_calendar, "Night Shift");
        assert_eq!(project.tasks.last().map(|t| t.calendar.as_str()), Some("Night Shift"));
    }

    #[test]
    fn renaming_a_table_updates_the_views_that_apply_it() {
        let mut project = Project::default();
        project.tables.tables.push(table("Costing"));
        project.tables.views.push(view("Cost Gantt", "Costing", ""));
        OrganizerItem::Tables.rename(&mut project, "Costing", "Cost").unwrap();
        assert_eq!(project.tables.views[0].table, "Cost");
        assert!(matches!(OrganizerItem::Tables.delete(&mut project, "Cost"), Err(OrganizerError::InUse { .. })));
    }

    #[test]
    fn a_name_in_use_or_blank_is_refused() {
        let mut project = Project::default();
        project.filters.push(filter("Late"));
        project.filters.push(filter("Early"));
        assert_eq!(
            OrganizerItem::Filters.rename(&mut project, "Late", "Early"),
            Err(OrganizerError::NameTaken("Early".into()))
        );
        assert_eq!(OrganizerItem::Filters.rename(&mut project, "Late", "  "), Err(OrganizerError::EmptyName));
    }

    #[test]
    fn a_field_is_copied_as_its_definition_into_the_same_slot() {
        let slot = Slot::new(CustomKind::Text, 4);
        let mut from = Project::default();
        let mut field = CustomField::new(slot);
        field.title = "Risk".into();
        from.custom_fields.insert(slot, field);
        let mut to = Project::default();

        OrganizerItem::Fields.copy(&from, &mut to, "Risk").unwrap();
        assert_eq!(to.custom_fields.get(&slot).map(|f| f.title()), Some("Risk".into()));
        assert!(to.tasks.iter().all(|t| t.custom.is_empty()), "only the definition travels");
    }

    #[test]
    fn macros_go_by_the_name_in_their_header() {
        let mut from = Project::default();
        from.macros.push("// name: Tidy\n// description: tidies\nreschedule\n".into());
        let mut to = Project::default();
        to.macros.push("reschedule\n".into());

        assert_eq!(OrganizerItem::Macros.names(&to), vec!["Macro 1"]);
        OrganizerItem::Macros.copy(&from, &mut to, "Tidy").unwrap();
        assert_eq!(OrganizerItem::Macros.names(&to), vec!["Macro 1", "Tidy"]);

        OrganizerItem::Macros.rename(&mut to, "Tidy", "Clean Up").unwrap();
        assert_eq!(OrganizerItem::Macros.names(&to), vec!["Macro 1", "Clean Up"]);
        assert!(to.macros[1].contains("// description: tidies"), "the rest of the header is kept");
        assert!(to.macros[1].ends_with("reschedule\n"));

        OrganizerItem::Macros.rename(&mut to, "Macro 1", "First").unwrap();
        assert!(to.macros[0].starts_with("// name: First\n"));
        OrganizerItem::Macros.delete(&mut to, "First").unwrap();
        assert_eq!(OrganizerItem::Macros.names(&to), vec!["Clean Up"]);
    }

    #[test]
    fn counts_are_the_names_there_are_to_copy() {
        let mut project = Project::default();
        project.filters.push(filter("Late"));
        assert_eq!(OrganizerItem::Filters.count(&project), 1);
        assert_eq!(OrganizerItem::Calendars.count(&project), 1, "the project calendar is one to copy");
    }
}
