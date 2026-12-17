//! The parts of Resource Information that are tables: the cost rate tables
//! A to E on the Costs tab, and Resource Availability on the General tab.
//!
//! Both are lists of effective-dated rows typed into text boxes, so both
//! keep a row of inputs per entry and are read back into the plan on OK.
//!
//! An empty rate table in the plan means "the flat rates", which is how
//! every resource was costed before tables existed. The dialog shows such a
//! table as one undated row holding those rates, as Project does, and writes
//! it back as empty when it still says exactly that, so opening and closing
//! the dialog never changes how a plan is costed.

use aop_core::{AccrueAt, AvailabilityPeriod, RATE_TABLE_COUNT, RateEntry, Resource};

use super::*;

/// One row of a rate table.
pub(super) struct RateRow {
    pub from: Entity<TextInput>,
    pub standard: Entity<TextInput>,
    pub overtime: Entity<TextInput>,
    pub per_use: Entity<TextInput>,
}

/// One row of Resource Availability.
pub(super) struct AvailabilityRow {
    pub from: Entity<TextInput>,
    pub to: Entity<TextInput>,
    pub units: Entity<TextInput>,
}

/// What the plan shows for "no date": Project writes NA.
const NOT_DATED: &str = "NA";

fn date_text(value: Option<chrono::NaiveDateTime>) -> String {
    value.map(|d| d.format("%Y-%m-%d").to_string()).unwrap_or_default()
}

/// A date box read back: empty or NA is no date, anything else must read.
fn read_date(text: &str) -> Result<Option<chrono::NaiveDateTime>, ()> {
    let text = text.trim();
    if text.is_empty() || text.eq_ignore_ascii_case(NOT_DATED) {
        return Ok(None);
    }
    parse_date(text).map(Some).ok_or(())
}

/// Rate rows as typed, sorted the way Project lists them (undated first),
/// with the flat rates they replace. Rows whose date cannot be read are
/// left out rather than taken for "from the beginning".
pub(super) fn read_rates(rows: &[[String; 4]]) -> Vec<RateEntry> {
    let mut entries: Vec<RateEntry> = rows
        .iter()
        .filter_map(|[from, standard, overtime, per_use]| {
            Some(RateEntry {
                effective_from: read_date(from).ok()?,
                standard_rate: money(standard).ok()?,
                overtime_rate: money(overtime).ok()?,
                cost_per_use: money(per_use).ok()?,
            })
        })
        .collect();
    entries.sort_by_key(|entry| entry.effective_from);
    entries
}

/// Write the five tables and the flat rates from what the dialog holds.
pub(super) fn store_rates(resource: &mut Resource, tables: [Vec<RateEntry>; RATE_TABLE_COUNT]) {
    // The flat rates are table A's first row: Project's Standard Rate field
    // is that row, and the resource sheet edits it.
    if let Some(first) = tables[0].first() {
        resource.standard_rate = first.standard_rate;
        resource.overtime_rate = first.overtime_rate;
        resource.cost_per_use = first.cost_per_use;
    }
    let flat = RateEntry {
        effective_from: None,
        standard_rate: resource.standard_rate,
        overtime_rate: resource.overtime_rate,
        cost_per_use: resource.cost_per_use,
    };
    for (slot, entries) in tables.into_iter().enumerate() {
        resource.rate_tables[slot] = if entries.len() == 1 && entries[0] == flat { Vec::new() } else { entries };
    }
}

pub(super) fn read_availability(rows: &[[String; 3]]) -> Vec<AvailabilityPeriod> {
    rows.iter()
        .filter_map(|[from, to, units]| {
            let units = units.trim().trim_end_matches('%').trim().parse::<f64>().ok()?;
            Some(AvailabilityPeriod { from: read_date(from).ok()?, to: read_date(to).ok()?, units: (units / 100.0).max(0.0) })
        })
        .collect()
}

impl DialogHost {
    fn rate_row(&mut self, entry: RateEntry, cx: &mut Context<Self>) -> RateRow {
        RateRow {
            from: self.input(NOT_DATED, date_text(entry.effective_from), cx),
            standard: self.input("", format!("{:.2}", entry.standard_rate), cx),
            overtime: self.input("", format!("{:.2}", entry.overtime_rate), cx),
            per_use: self.input("", format!("{:.2}", entry.cost_per_use), cx),
        }
    }

    fn availability_row(&mut self, period: AvailabilityPeriod, cx: &mut Context<Self>) -> AvailabilityRow {
        AvailabilityRow {
            from: self.input(NOT_DATED, date_text(period.from), cx),
            to: self.input(NOT_DATED, date_text(period.to), cx),
            units: self.input("", format!("{:.0}%", period.units * 100.0), cx),
        }
    }

    /// Every table's rows, an empty table showing as the flat rates.
    pub(super) fn rate_rows(&mut self, resource: &Resource, cx: &mut Context<Self>) -> [Vec<RateRow>; RATE_TABLE_COUNT] {
        let flat = RateEntry {
            effective_from: None,
            standard_rate: resource.standard_rate,
            overtime_rate: resource.overtime_rate,
            cost_per_use: resource.cost_per_use,
        };
        std::array::from_fn(|slot| {
            let entries = &resource.rate_tables[slot];
            if entries.is_empty() {
                vec![self.rate_row(flat, cx)]
            } else {
                entries.iter().map(|entry| self.rate_row(*entry, cx)).collect()
            }
        })
    }

    pub(super) fn availability_rows(&mut self, resource: &Resource, cx: &mut Context<Self>) -> Vec<AvailabilityRow> {
        resource.availability.iter().map(|period| self.availability_row(*period, cx)).collect()
    }

    fn add_rate_row(&mut self, cx: &mut Context<Self>) {
        let Some((_, Form::Resource(f))) = &self.open else { return };
        let table = f.rate_tab;
        // A new row starts from the last one's rates, dated today, which is
        // nearly always what a rate change is.
        let last = f.rates[table].last().map(|row| {
            let read = |input: &Entity<TextInput>| input.read(cx).text().to_string();
            [read(&row.standard), read(&row.overtime), read(&row.per_use)]
        });
        let today = chrono::Local::now().naive_local().date().and_hms_opt(8, 0, 0);
        let mut entry = RateEntry { effective_from: today, standard_rate: 0.0, overtime_rate: 0.0, cost_per_use: 0.0 };
        if let Some([standard, overtime, per_use]) = last {
            entry.standard_rate = money(&standard).unwrap_or(0.0);
            entry.overtime_rate = money(&overtime).unwrap_or(0.0);
            entry.cost_per_use = money(&per_use).unwrap_or(0.0);
        }
        let row = self.rate_row(entry, cx);
        if let Some((_, Form::Resource(f))) = &mut self.open {
            f.rates[table].push(row);
        }
        cx.notify();
    }

    fn add_availability_row(&mut self, cx: &mut Context<Self>) {
        let units = match &self.open {
            Some((_, Form::Resource(f))) => money(f.max_units.read(cx).text()).unwrap_or(100.0) / 100.0,
            _ => return,
        };
        let row = self.availability_row(AvailabilityPeriod { from: None, to: None, units }, cx);
        if let Some((_, Form::Resource(f))) = &mut self.open {
            f.availability.push(row);
        }
        cx.notify();
    }

    /// The Costs tab: the five tables, one shown at a time, then accrual.
    pub(super) fn cost_tables(&mut self, f: &ResourceForm, currency: &str, cx: &mut Context<Self>) -> Div {
        let c = *cx.colours();
        let tabs = tab_strip(
            "rate-table",
            &["A (Default)", "B", "C", "D", "E"],
            f.rate_tab,
            |index| {
                Self::on_form(cx, move |form, _| {
                    if let Form::Resource(f) = form {
                        f.rate_tab = index;
                    }
                })
            },
            c,
        )
        .mx(px(-16.0));
        let rows: Vec<AnyElement> = f.rates[f.rate_tab]
            .iter()
            .enumerate()
            .map(|(at, row)| {
                let remove = Button::icon_only(("rate-remove", at), "x").tooltip("Delete this row").on_click(Self::on_form(
                    cx,
                    move |form, _| {
                        if let Form::Resource(f) = form {
                            let rows = &mut f.rates[f.rate_tab];
                            // A table always keeps one row, as Project's does.
                            if rows.len() > 1 && at < rows.len() {
                                rows.remove(at);
                            }
                        }
                    },
                ));
                div()
                    .flex()
                    .child(cell(Some(120.0), c).child(row.from.clone()))
                    .child(cell(None, c).child(row.standard.clone()))
                    .child(cell(None, c).child(row.overtime.clone()))
                    .child(cell(None, c).child(row.per_use.clone()))
                    .child(cell(Some(36.0), c).child(remove))
                    .into_any_element()
            })
            .collect();
        div()
            .child(sub("Cost rate tables", c))
            .child(hint(
                format!(
                    "Rates are {currency} per hour. An assignment is costed from the table chosen in its Assignment \
                     Information; each row applies from its effective date until the next."
                ),
                c,
            ).mt(px(0.0)).mb(px(8.0)))
            .child(tabs)
            .child(div().mt(px(8.0)).child(table(
                &[
                    ("Effective Date", Some(120.0)),
                    ("Standard Rate", None),
                    ("Overtime Rate", None),
                    ("Per Use Cost", None),
                    ("", Some(36.0)),
                ],
                rows,
                c,
            )))
            .child(div().mt(px(8.0)).child(
                Button::new("rate-add", "Add row").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.add_rate_row(cx))),
            ))
            .child(
                form_row("Cost accrual", c).mt(px(14.0)).child(
                    div().w(px(140.0)).child(
                        Select::new(
                            "resource-accrue",
                            f.accrue_at.label(),
                            AccrueAt::ALL.iter().map(|a| Choice::plain(a.label())).collect(),
                        )
                        .on_change(Self::on_pick(cx, |form, picked, _| {
                            if let Form::Resource(f) = form
                                && let Some(found) = AccrueAt::ALL.iter().find(|a| a.label() == picked)
                            {
                                f.accrue_at = *found;
                            }
                        })),
                    ),
                ),
            )
    }

    /// Resource Availability on the General tab.
    pub(super) fn availability_table(&mut self, f: &ResourceForm, cx: &mut Context<Self>) -> Div {
        let c = *cx.colours();
        let rows: Vec<AnyElement> = f
            .availability
            .iter()
            .enumerate()
            .map(|(at, row)| {
                let remove = Button::icon_only(("avail-remove", at), "x").tooltip("Delete this row").on_click(Self::on_form(
                    cx,
                    move |form, _| {
                        if let Form::Resource(f) = form
                            && at < f.availability.len()
                        {
                            f.availability.remove(at);
                        }
                    },
                ));
                div()
                    .flex()
                    .child(cell(None, c).child(row.from.clone()))
                    .child(cell(None, c).child(row.to.clone()))
                    .child(cell(Some(90.0), c).child(row.units.clone()))
                    .child(cell(Some(36.0), c).child(remove))
                    .into_any_element()
            })
            .collect();
        div()
            .child(heading("Resource Availability", c))
            .child(table(
                &[("Available From", None), ("Available To", None), ("Units", Some(90.0)), ("", Some(36.0))],
                rows,
                c,
            ))
            .child(div().mt(px(8.0)).child(
                Button::new("avail-add", "Add period")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.add_availability_row(cx))),
            ))
            .child(hint(
                "Outside every period the resource offers its Max units. Leave a date as NA to run from the \
                 beginning or for ever after.",
                c,
            ))
    }
}

/// Read a row of inputs as text.
pub(super) fn texts<const N: usize>(inputs: [&Entity<TextInput>; N], cx: &App) -> [String; N] {
    inputs.map(|input| input.read(cx).text().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use aop_core::RateTable;

    fn row(from: &str, standard: &str) -> [String; 4] {
        [from.into(), standard.into(), "0".into(), "0".into()]
    }

    #[test]
    fn an_untouched_table_stays_empty() {
        let mut resource = Resource::new(1, "Ada").with_rate(50.0);
        let tables: [Vec<RateEntry>; RATE_TABLE_COUNT] = std::array::from_fn(|_| {
            vec![RateEntry { effective_from: None, standard_rate: 50.0, overtime_rate: 75.0, cost_per_use: 0.0 }]
        });
        store_rates(&mut resource, tables);
        assert!(resource.rate_tables.iter().all(Vec::is_empty));
        assert_eq!(resource.standard_rate, 50.0);
    }

    #[test]
    fn a_dated_row_makes_a_table_and_sorts_after_the_undated_one() {
        let entries = read_rates(&[row("2026-07-01", "60"), row("NA", "50"), row("not a date", "99")]);
        assert_eq!(entries.len(), 2, "the unreadable row is dropped");
        assert_eq!(entries[0].effective_from, None);
        assert_eq!(entries[1].standard_rate, 60.0);
        let mut resource = Resource::new(1, "Ada");
        let mut tables: [Vec<RateEntry>; RATE_TABLE_COUNT] = Default::default();
        tables[RateTable::A.index()] = entries;
        store_rates(&mut resource, tables);
        assert_eq!(resource.rate_tables[0].len(), 2);
        assert_eq!(resource.standard_rate, 50.0);
    }

    #[test]
    fn availability_reads_percentages_and_open_ends() {
        let periods = read_availability(&[["".into(), "2026-03-31".into(), "200%".into()]]);
        assert_eq!(periods.len(), 1);
        assert_eq!(periods[0].from, None);
        assert_eq!(periods[0].units, 2.0);
    }
}
