//! What an `.mpp` written here carries beyond the fields Project reads.
//!
//! The `.mpp` writer fills in Project's own tables: tasks, resources,
//! bookings, calendars, baselines and spare field values. The rest of what
//! makes a plan look and work the way it was left (views and their settings,
//! tables, filters, groups, bar styles, text formatting, drawings, the names
//! and lookups of spare fields, hyperlinks, macros and the Advanced
//! Properties) has no place in those tables that this writer knows how to
//! fill. It goes into one extra stream of the compound file instead, as JSON,
//! keyed by the identifiers the `.mpp` tables use.
//!
//! Project ignores streams it does not know, so the file still opens there
//! with its schedule intact. Opened here again, the stream puts the
//! formatting back on top of what the tables say, so a plan survives a round
//! trip through `.mpp` with its views and formatting. A file saved by
//! Project itself has no such stream, and opens with the defaults.

use std::collections::HashMap;
use std::io::{Cursor, Read, Write};

use serde_json::{Map, Value};

use crate::model::Project;

/// The stream's name, at the root of the compound file.
pub const STREAM: &str = "/AlterionPlan";

/// The plan-level fields that travel in the stream, by their serialized name.
const PROJECT_KEYS: &[&str] = &[
    "outline_codes",
    "wbs_mask",
    "bar_styles",
    "bar_style_rows",
    "tables",
    "filters",
    "groups",
    "report_designs",
    "view_settings",
    "macros",
    "subject",
    "manager",
    "keywords",
    "category",
    "comments",
    "hyperlink_base",
    "currency_symbol",
    "show_project_summary",
    "priority",
    "options",
    "timeline_format",
];

/// A task's own formatting and the fields the `.mpp` tables here leave out.
const TASK_KEYS: &[&str] = &[
    "text_colour",
    "fill_colour",
    "bold",
    "italic",
    "underline",
    "font_family",
    "font_size_pt",
    "collapsed",
    "on_timeline",
    "timeline_callout",
    "timeline_bar",
    "hyperlink",
    "outline_codes",
    "wbs_code",
    "estimated",
    "priority",
    "task_type",
    "effort_driven",
    "elapsed_duration",
    "calendar",
    "ignore_resource_calendars",
    "earned_value_method",
];

const RESOURCE_KEYS: &[&str] = &["hyperlink", "email", "code", "outline_codes", "notes", "booking", "budget"];

/// The stream's JSON for a plan, with tasks and resources keyed by the
/// identifier the `.mpp` gives them (`uid`).
pub fn extras(project: &Project, uid: impl Fn(u32) -> u32) -> Value {
    // The spare field definitions are keyed by their slot, which JSON cannot
    // have as a key; they travel as a list, each naming its own slot.
    let mut copy = project.clone();
    let fields: Vec<_> = std::mem::take(&mut copy.custom_fields).into_values().collect();
    let resource_fields: Vec<_> = std::mem::take(&mut copy.resource_custom_fields).into_values().collect();
    let whole = serde_json::to_value(&copy).unwrap_or(Value::Null);
    let pick = |from: &Value, keys: &[&str]| -> Map<String, Value> {
        keys.iter().filter_map(|k| from.get(*k).map(|v| ((*k).to_string(), v.clone()))).collect()
    };
    let mut out = pick(&whole, PROJECT_KEYS);
    let rows = |list: &str, keys: &[&str]| -> Map<String, Value> {
        whole
            .get(list)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|row| {
                let id = row.get("id")?.as_u64()? as u32;
                Some((uid(id).to_string(), Value::Object(pick(row, keys))))
            })
            .collect()
    };
    out.insert("tasks".into(), Value::Object(rows("tasks", TASK_KEYS)));
    out.insert("resources".into(), Value::Object(rows("resources", RESOURCE_KEYS)));
    if let Some(drawings) = whole.get("drawings") {
        out.insert("drawings".into(), drawings.clone());
    }
    if let Ok(fields) = serde_json::to_value(fields) {
        out.insert("custom_fields".into(), fields);
    }
    if let Ok(fields) = serde_json::to_value(resource_fields) {
        out.insert("resource_custom_fields".into(), fields);
    }
    out.insert("version".into(), Value::from(1));
    Value::Object(out)
}

/// Add the stream to a compound file's bytes.
pub fn embed(bytes: Vec<u8>, extras: &Value) -> std::io::Result<Vec<u8>> {
    let mut file = cfb::CompoundFile::open(Cursor::new(bytes))?;
    let mut stream = file.create_stream(STREAM)?;
    stream.write_all(&serde_json::to_vec(extras).map_err(std::io::Error::other)?)?;
    drop(stream);
    file.flush()?;
    Ok(file.into_inner().into_inner())
}

/// The stream, when the file has one that reads.
pub fn extract(bytes: &[u8]) -> Option<Value> {
    let mut file = cfb::CompoundFile::open(Cursor::new(bytes)).ok()?;
    if !file.is_stream(STREAM) {
        return None;
    }
    let mut text = Vec::new();
    file.open_stream(STREAM).ok()?.read_to_end(&mut text).ok()?;
    serde_json::from_slice(&text).ok()
}

/// Put the stream's fields back on a plan read from the `.mpp` tables.
/// `tasks` and `resources` map the file's identifiers to the plan's.
pub fn apply(project: &mut Project, extras: &Value, tasks: &HashMap<u32, u32>, resources: &HashMap<u32, u32>) {
    let fields = std::mem::take(&mut project.custom_fields);
    let resource_fields = std::mem::take(&mut project.resource_custom_fields);
    let Ok(mut whole) = serde_json::to_value(&*project) else {
        project.custom_fields = fields;
        project.resource_custom_fields = resource_fields;
        return;
    };
    let Some(target) = whole.as_object_mut() else { return };
    for key in PROJECT_KEYS {
        if let Some(value) = extras.get(*key) {
            target.insert((*key).to_string(), value.clone());
        }
    }
    let merge = |target: &mut Map<String, Value>, list: &str, ids: &HashMap<u32, u32>| {
        let Some(saved) = extras.get(list).and_then(Value::as_object) else { return };
        let Some(rows) = target.get_mut(list).and_then(Value::as_array_mut) else { return };
        for row in rows {
            let Some(id) = row.get("id").and_then(Value::as_u64) else { continue };
            let Some(file_id) = ids.iter().find(|(_, plan)| u64::from(**plan) == id).map(|(file, _)| *file) else {
                continue;
            };
            let (Some(fields), Some(row)) = (saved.get(&file_id.to_string()).and_then(Value::as_object), row.as_object_mut())
            else {
                continue;
            };
            for (key, value) in fields {
                row.insert(key.clone(), value.clone());
            }
        }
    };
    merge(target, "tasks", tasks);
    merge(target, "resources", resources);
    if let Some(drawings) = extras.get("drawings") {
        let mut drawings = drawings.clone();
        // Saved against the file's identifiers less one, as the writer moved
        // every identifier up by one; a shape whose task is gone is dropped.
        let keep = remap_anchors(&mut drawings, &|saved| tasks.get(&(saved + 1)).copied());
        if keep {
            target.insert("drawings".into(), drawings);
        }
    }
    match serde_json::from_value::<Project>(whole) {
        Ok(restored) => *project = restored,
        Err(_) => {
            project.custom_fields = fields;
            project.resource_custom_fields = resource_fields;
        }
    }
    let list = |key: &str| {
        extras
            .get(key)
            .and_then(|v| serde_json::from_value::<Vec<crate::custom::CustomField>>(v.clone()).ok())
            .map(|saved| saved.into_iter().map(|field| (field.slot, field)).collect::<crate::custom::CustomFields>())
    };
    if let Some(saved) = list("custom_fields") {
        project.custom_fields = saved;
    }
    if let Some(saved) = list("resource_custom_fields") {
        project.resource_custom_fields = saved;
    }
}

/// Point every task anchor in the drawings at the plan's task. Shapes whose
/// task is not in the plan any more are taken out.
fn remap_anchors(drawings: &mut Value, map: &dyn Fn(u32) -> Option<u32>) -> bool {
    let Some(list) = drawings.as_array_mut() else { return false };
    list.retain_mut(|shape| {
        let mut ok = true;
        walk(shape, &mut |anchor| {
            if let Some(task) = anchor.get_mut("task") {
                match task.as_u64().and_then(|t| map(t as u32)) {
                    Some(new) => *task = Value::from(new),
                    None => ok = false,
                }
            }
        });
        ok
    });
    true
}

fn walk(value: &mut Value, visit: &mut dyn FnMut(&mut Map<String, Value>)) {
    match value {
        Value::Object(map) => {
            if let Some(Value::Object(anchor)) = map.get_mut("Task") {
                visit(anchor);
            }
            for child in map.values_mut() {
                walk(child, visit);
            }
        }
        Value::Array(list) => list.iter_mut().for_each(|child| walk(child, visit)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use chrono::NaiveDate;

    use crate::custom::{CustomField, CustomKind, Slot};
    use crate::model::{Project, Resource, Task};
    use crate::parity::Hyperlink;

    #[test]
    fn views_formatting_fields_and_hyperlinks_survive_an_mpp_round_trip() {
        let start = NaiveDate::from_ymd_opt(2026, 3, 2).unwrap().and_hms_opt(8, 0, 0).unwrap();
        let mut project = Project::blank(start);
        // A gap in the identifiers, as deleting a task leaves, so the
        // mapping by the file's identifiers is what is tested.
        project.allocate_task_id();
        for name in ["Design", "Build"] {
            let id = project.allocate_task_id();
            project.tasks.push(Task::new(id, name, 480));
        }
        project.tasks[1].bold = true;
        project.tasks[1].fill_colour = "#ffcc00".into();
        project.tasks[1].hyperlink =
            Some(Hyperlink { text: "Spec".into(), address: "https://example.com/spec".into(), sub_address: String::new() });
        let rid = project.allocate_resource_id();
        let mut person = Resource::new(rid, "Ana".to_string());
        person.email = "ana@example.com".into();
        project.resources.push(person);
        let slot = Slot::new(CustomKind::Text, 3);
        let mut field = CustomField::new(slot);
        field.title = "Risk owner".into();
        project.custom_fields.insert(slot, field);
        project.view_settings.insert("gantt.columns".into(), "[\"name\",\"duration\"]".into());
        project.keywords = "pilot".into();
        crate::schedule::schedule(&mut project).unwrap();

        let bytes = crate::mpp_write::to_bytes(&project).expect("writes");
        let back = crate::mpp::open_bytes(&bytes, Path::new("plan.mpp")).expect("reads");

        let build = back.tasks.iter().find(|t| t.name == "Build").expect("the task");
        assert!(build.bold);
        assert_eq!(build.fill_colour, "#ffcc00");
        assert_eq!(build.hyperlink.as_ref().map(|h| h.address.as_str()), Some("https://example.com/spec"));
        assert!(!back.tasks.iter().find(|t| t.name == "Design").unwrap().bold, "formatting stays on its own row");
        assert_eq!(back.resources[0].email, "ana@example.com");
        assert_eq!(back.custom_fields.get(&slot).map(|f| f.title.as_str()), Some("Risk owner"));
        assert_eq!(back.view_settings.get("gantt.columns"), project.view_settings.get("gantt.columns"));
        assert_eq!(back.keywords, "pilot");
    }

    #[test]
    fn a_file_without_the_stream_reads_as_before() {
        assert!(super::extract(b"not a compound file").is_none());
    }
}
