//! Visual Reports: Project's Report > Visual Reports exports the plan's
//! timephased usage to Excel as a cube for PivotTables and PivotCharts.
//!
//! Here the export is a workbook of flat, long-format tables, one row per
//! line per period, which is the shape Excel (or LibreOffice, or any BI
//! tool) builds a PivotTable from without reshaping. Each table is an Excel
//! Table (a ListObject), so Insert > PivotTable picks the range up as a
//! named source and it grows when the data is refreshed.
//!
//! ```text
//!   Task Usage       one row per assignment per week (tasks with no one
//!                    on them get a row with an empty Resource)
//!   Resource Usage   one row per resource per week, with capacity
//!   Tasks            one row per task: the fields a pivot filters on
//! ```
//!
//! Work is in hours and cost in the plan's currency, so a pivot's Sum needs
//! no conversion. Year, Quarter and Month columns sit beside each period's
//! start so the pivot can roll the weeks up without a date grouping.

use chrono::{Datelike, NaiveDate};
use rust_xlsxwriter::{Format, Table, Workbook, Worksheet};

use crate::availability::LevelBasis;
use crate::earned_value::Period;
use crate::excel::ExcelError;
use crate::model::Project;
use crate::view::usage::{Detail, Key, Phasing};

/// The headings of the Task Usage table.
pub const TASK_USAGE: [&str; 15] = [
    "Task ID", "WBS", "Task", "Outline Level", "Resource", "Week Starting", "Year", "Quarter", "Month",
    "Work (h)", "Actual Work (h)", "Baseline Work (h)", "Cost", "Actual Cost", "Baseline Cost",
];

/// The headings of the Resource Usage table.
pub const RESOURCE_USAGE: [&str; 11] = [
    "Resource", "Type", "Group", "Week Starting", "Year", "Quarter", "Month", "Work (h)", "Available (h)",
    "Overallocation (h)", "Cost",
];

/// The headings of the Tasks table.
pub const TASKS: [&str; 10] =
    ["Task ID", "WBS", "Task", "Outline Level", "Summary", "Critical", "Start", "Finish", "% Complete", "Cost"];

/// One row of a usage table before it is written: the text columns, the
/// period, and the numbers.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageRow {
    pub labels: Vec<String>,
    pub week: NaiveDate,
    pub values: Vec<f64>,
}

/// The Task Usage rows: per assignment per week, where anything is booked.
pub fn task_usage(project: &Project, phasing: &Phasing) -> Vec<UsageRow> {
    let details = [
        Detail::Work,
        Detail::ActualWork,
        Detail::BaselineWork,
        Detail::Cost,
        Detail::ActualCost,
        Detail::BaselineCost,
    ];
    let mut rows = Vec::new();
    for (index, task) in project.tasks.iter().enumerate() {
        if project.is_summary(index) {
            continue;
        }
        let mut keys: Vec<(Key, String)> = task
            .assignments
            .iter()
            .enumerate()
            .map(|(n, a)| {
                let name = project.resource(a.resource).map(|r| r.name.clone()).unwrap_or_default();
                (Key::Assignment { task: index, assignment: n }, name)
            })
            .collect();
        if keys.is_empty() {
            keys.push((Key::Task(index), String::new()));
        }
        for (key, resource) in keys {
            let curves: Vec<_> = details.iter().map(|&d| phasing.values(project, key, d)).collect();
            for (column, &week) in phasing.periods.iter().enumerate() {
                let values: Vec<f64> = details
                    .iter()
                    .zip(&curves)
                    .map(|(d, curve)| {
                        let v = curve.get(column).copied().unwrap_or(0.0);
                        if d.is_money() { v } else { v / 60.0 }
                    })
                    .collect();
                if values.iter().all(|v| v.abs() < 1e-9) {
                    continue;
                }
                rows.push(UsageRow {
                    labels: vec![
                        task.id.to_string(),
                        project.wbs(index),
                        task.name.clone(),
                        task.outline_level.to_string(),
                        resource.clone(),
                    ],
                    week,
                    values,
                });
            }
        }
    }
    rows
}

/// The Resource Usage rows: per resource per week, where it is booked or
/// has time to offer.
pub fn resource_usage(project: &Project, phasing: &Phasing) -> Vec<UsageRow> {
    let mut rows = Vec::new();
    for resource in &project.resources {
        let key = Key::Resource(resource.id);
        let work = phasing.values(project, key, Detail::Work);
        let capacity = phasing.capacity(project, resource.id);
        let over = phasing.values(project, key, Detail::Overallocation);
        let cost = phasing.values(project, key, Detail::Cost);
        for (column, &week) in phasing.periods.iter().enumerate() {
            let at = |curve: &[f64]| curve.get(column).copied().unwrap_or(0.0);
            let values = vec![at(&work) / 60.0, at(&capacity) / 60.0, at(&over) / 60.0, at(&cost)];
            if values[0].abs() < 1e-9 && values[3].abs() < 1e-9 {
                continue;
            }
            rows.push(UsageRow {
                labels: vec![resource.name.clone(), resource.kind.label().to_string(), resource.group.clone()],
                week,
                values,
            });
        }
    }
    rows
}

/// Write the workbook.
pub fn save(path: &std::path::Path, project: &Project) -> Result<(), ExcelError> {
    let bytes = to_bytes(project)?;
    alterion_fs::write(path, bytes)?;
    Ok(())
}

/// The workbook as bytes.
pub fn to_bytes(project: &Project) -> Result<Vec<u8>, ExcelError> {
    let phasing = Phasing::build(project, Period::Week, LevelBasis::Day);
    let mut book = Workbook::new();
    let date = Format::new().set_num_format("yyyy-mm-dd");
    let hours = Format::new().set_num_format("#,##0.00");

    let sheet = book.add_worksheet().set_name("Task Usage").map_err(wrote)?;
    let rows = task_usage(project, &phasing);
    write_usage(sheet, &TASK_USAGE, &rows, &date, &hours, "TaskUsage")?;

    let sheet = book.add_worksheet().set_name("Resource Usage").map_err(wrote)?;
    let rows = resource_usage(project, &phasing);
    write_usage(sheet, &RESOURCE_USAGE, &rows, &date, &hours, "ResourceUsage")?;

    let sheet = book.add_worksheet().set_name("Tasks").map_err(wrote)?;
    for (index, task) in project.tasks.iter().enumerate() {
        let row = index as u32 + 1;
        sheet.write_number(row, 0, task.id as f64).map_err(wrote)?;
        sheet.write_string(row, 1, project.wbs(index)).map_err(wrote)?;
        sheet.write_string(row, 2, &task.name).map_err(wrote)?;
        sheet.write_number(row, 3, task.outline_level as f64).map_err(wrote)?;
        sheet.write_boolean(row, 4, project.is_summary(index)).map_err(wrote)?;
        sheet.write_boolean(row, 5, task.scheduled.critical).map_err(wrote)?;
        sheet.write_date_with_format(row, 6, excel_date(task.scheduled.start.date()), &date).map_err(wrote)?;
        sheet.write_date_with_format(row, 7, excel_date(task.scheduled.finish.date()), &date).map_err(wrote)?;
        sheet.write_number(row, 8, task.percent_complete as f64).map_err(wrote)?;
        sheet.write_number_with_format(row, 9, task.scheduled.cost, &hours).map_err(wrote)?;
    }
    table(sheet, &TASKS, project.tasks.len(), "Tasks")?;

    book.save_to_buffer().map_err(wrote)
}

fn write_usage(
    sheet: &mut Worksheet,
    headings: &[&str],
    rows: &[UsageRow],
    date: &Format,
    number: &Format,
    name: &str,
) -> Result<(), ExcelError> {
    for (n, item) in rows.iter().enumerate() {
        let row = n as u32 + 1;
        let mut column = 0u16;
        for label in &item.labels {
            // The ID and outline level are numbers, so a pivot sorts them as
            // numbers.
            match label.parse::<f64>() {
                Ok(value) if !label.is_empty() && headings[column as usize] != "WBS" => {
                    sheet.write_number(row, column, value).map_err(wrote)?
                }
                _ => sheet.write_string(row, column, label).map_err(wrote)?,
            };
            column += 1;
        }
        sheet.write_date_with_format(row, column, excel_date(item.week), date).map_err(wrote)?;
        sheet.write_number(row, column + 1, item.week.year() as f64).map_err(wrote)?;
        sheet.write_string(row, column + 2, format!("Q{}", (item.week.month() - 1) / 3 + 1)).map_err(wrote)?;
        sheet.write_string(row, column + 3, item.week.format("%m %b").to_string()).map_err(wrote)?;
        for (k, value) in item.values.iter().enumerate() {
            sheet.write_number_with_format(row, column + 4 + k as u16, *value, number).map_err(wrote)?;
        }
    }
    table(sheet, headings, rows.len(), name)
}

/// An Excel Table over the headings and `rows` data rows, so a PivotTable
/// can take it as a named source. A table needs at least one data row.
fn table(sheet: &mut Worksheet, headings: &[&str], rows: usize, name: &str) -> Result<(), ExcelError> {
    let columns: Vec<rust_xlsxwriter::TableColumn> =
        headings.iter().map(|h| rust_xlsxwriter::TableColumn::new().set_header(*h)).collect();
    let last_column = headings.len() as u16 - 1;
    for (column, heading) in headings.iter().enumerate() {
        sheet.set_column_width(column as u16, (heading.len() as f64 + 4.0).max(12.0)).map_err(wrote)?;
    }
    let table = Table::new().set_name(name).set_columns(&columns);
    sheet.add_table(0, 0, rows.max(1) as u32, last_column, &table).map_err(wrote)?;
    Ok(())
}

fn excel_date(date: NaiveDate) -> rust_xlsxwriter::ExcelDateTime {
    rust_xlsxwriter::ExcelDateTime::from_ymd(date.year() as u16, date.month() as u8, date.day() as u8)
        .unwrap_or_else(|_| rust_xlsxwriter::ExcelDateTime::from_ymd(1900, 1, 1).expect("a valid date"))
}

fn wrote(error: rust_xlsxwriter::XlsxError) -> ExcelError {
    ExcelError::Write(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Assignment, Resource, Task};

    fn plan() -> Project {
        let start = NaiveDate::from_ymd_opt(2026, 3, 2).unwrap().and_hms_opt(8, 0, 0).unwrap();
        let mut project = Project::blank(start);
        let id = project.allocate_resource_id();
        project.resources.push(Resource::new(id, "Ana"));
        let task_id = project.allocate_task_id();
        let mut task = Task::new(task_id, "Pour", 10 * 480);
        task.assignments.push(Assignment::new(id, 1.0));
        project.tasks.push(task);
        let other = project.allocate_task_id();
        project.tasks.push(Task::new(other, "Inspect", 480));
        crate::schedule::schedule(&mut project).unwrap();
        project
    }

    #[test]
    fn usage_rows_add_up_to_the_plan_in_hours() {
        let project = plan();
        let phasing = Phasing::build(&project, Period::Week, LevelBasis::Day);
        let tasks = task_usage(&project, &phasing);
        let pour: f64 = tasks.iter().filter(|r| r.labels[2] == "Pour").map(|r| r.values[0]).sum();
        assert!((pour - 80.0).abs() < 1e-6, "ten days of work is 80 hours, got {pour}");
        assert!(tasks.iter().filter(|r| r.labels[2] == "Pour").all(|r| r.labels[4] == "Ana"));
        assert!(tasks.iter().filter(|r| r.labels[2] == "Pour").count() >= 2, "a row per week");
        let resources = resource_usage(&project, &phasing);
        let ana: f64 = resources.iter().map(|r| r.values[0]).sum();
        assert!((ana - 80.0).abs() < 1e-6);
        assert!(resources.iter().all(|r| r.values[1] > 0.0), "capacity sits beside the work");
    }

    #[test]
    fn the_workbook_has_three_pivot_ready_tables() {
        let bytes = to_bytes(&plan()).expect("written");
        // A workbook is a zip, whose file names are stored as they are: once
        // in each file's header and once in the directory at the end.
        let needle = b"xl/tables/table";
        let found = bytes.windows(needle.len()).filter(|w| w == needle).count();
        let tables = found / 2;
        assert_eq!(tables, 3);
    }
}
