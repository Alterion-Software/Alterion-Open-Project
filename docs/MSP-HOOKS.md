## P8 hooks (pool, subprojects, organizer)
1. state.rs insert_subproject: take `link: bool, read_only: bool`; when link, call `aop_core::subproject::insert_linked(&mut self.project, &path, at, read_only)`.
2. dialogs.rs Form::Subproject + insert_subproject body: add "Link to project" and "Read only" checkboxes passed to (1); hint "copied in, not linked" depends on the box.
3. state.rs save path, after master saves: `for (path, r) in aop_core::subproject::save_linked(&self.project, &master_path_string)`; Err -> Message dialog.
4. state.rs open_path after load: `aop_core::subproject::refresh_all(&mut self.project)` + reschedule; if `aop_core::pool::pool_of(&project).is_some()` call `self.refresh_resource_pool()`.
5. grid expand toggle: if row has `subproject.linked`, call `aop_core::subproject::set_expanded(...)` instead of only flipping collapsed.
6. Pool usage/leveling could read `pool::overbooked` / `pool::booked_elsewhere` (optional).
## P6 hooks (forms, details pane)
1. gantt.rs: Leveling Gantt in the lower pane should read `forms::details().lower` (chart picks variant by s.view, so lower pane draws plain Gantt).
2. Apply `ViewDefinition::details` when a custom view is applied (needs P1's view application).
3. views.rs ~397 `unfinished` now dead: remove unless P4 uses it. ViewHost arms TaskEntry/ResourceAllocation unreachable (panes settle them), can go.
4. Details pane state is thread-local, not saved with plan/settings: decide whether to persist (settings or view state).
## P2/P12 notes
- Assignment delay scheduling sent to P5 (verify it landed).
- Move Project shifts by calendar time and moves actuals: verify vs MSP (MSP: Move Project dialog shifts start; check working-day behaviour and actuals).
- Custom fields picker lists all 130 slots in one dropdown: consider grouping by type.
- 4 failing tests at P2 report time: report_designer (P7), state::a_browser_offers_everything_the_opener_can_read (P10), usage::a_resource_overbooked (P4), leveling::levelling_leaves_a_task_under_way_whole (P5). Re-check after all land.
## P7 hooks (reports, compare)
1. ribbon.rs report_tab Resources menu: delete `resources.push(MenuOption::new("resource-usage", "Overallocated Resources", "ResourceUsage"));` (now listed twice via ReportKind::ALL).
2. ribbon.rs report_tab "View Reports" group: add `k.menu(("rep-custom", "report-custom"), "Custom", LARGE, crate::reporting::custom_menu(k.state.read(cx)), crate::reporting::pick_custom, cx)` (icon "report-custom" must exist).
3. Compare Projects: consider a native file picker (cx.prompt_for_paths) instead of a text path.
## P10/P11 hooks (formats, page setup)
1. state.rs ~9816 test a_browser_offers_everything_the_opener_can_read: change `!offered_in_browser("notes.txt", false)` path to "notes.docx" (.txt now importable). Only failing aop-app test from P10.
2. Optional state.rs open_any: add "csv" | "txt" to import_excel arm.
3. Optional: persist Page Setup per view: Project::page_setups (serde on pdf::PageSetup). Currently session-only Global.
## P4 hooks (interactive views)
1. model.rs: add `Task::contoured_work: BTreeMap<ResourceId, Vec<(NaiveDate, i64)>>` (serde default, skip if empty); cost.rs phase_assignment uses it for Contoured; usage.rs set_usage_work writes typed period. (Typed usage cells currently re-spread flat.)
2. dialogs/tables.rs pick_table: when s.view == ResourceSheet, call `crate::views::view_format::update_options(state, cx, |o| o.resource_table = name)`.
3. Persist view_format::ViewOptions (network/calendar/team planner/resource table options) with plan; currently thread-local.
4. Calendar week start should read options.week_starts_on (Monday hard-coded). Team Planner lacks timescale header. Network has no manual box positions.
## P5 hooks (scheduling options, calendars)
1. state.rs AppState::reschedule: return early when project.options.manual_calculation, else call self.calculate_project() (instead of schedule()).
2. ribbon.rs ~1686 Project > Calculate Project: call s.calculate_project() not s.reschedule().
3. state.rs insert_task/insert_milestone: after insert, aop_core::schedule::apply_new_task_defaults(&options.clone(), task) then autolink_into_chain(&mut project, at).
4. state.rs delete_selected: autolink_out_of_chain before each delete_task(row). move_selected: out_of_chain at old row, into_chain at new row.
5. Resource::new sites in state.rs: apply_new_resource_defaults(&options, &mut resource).
6. backstage.rs opt_schedule: drop duplicate "Move start of remaining parts" (now on Calculation page).
7. availability.rs worked_spans / usage: pass assignment delay so usage shows the shift.
8. Decide: wire minutes_per_day/week, days_per_month into duration parsing/formatting (still crate constants). week_starts_on/fiscal year for P3 timescale + P4 calendar.
9. Duration does not stretch for delayed assignment (MSP does): decide.
10. Failing test dictionary::addition_tests::a_remembered_word_is_written_to_the_list_and_read_back (dictionary.rs:485): check after P9.
## P1/P9 hooks (tables, editing)
1. ribbon.rs group picker: replace `field.map(GroupBy::new)` with `crate::filters::built_in_group(i)`.
2. state.rs sort_tasks: macros/cmd.rs:916 only caller; change to set_view_sort(SortSpec::by(field, desc)), delete sort_tasks.
3. extra_dialogs.rs `closable` unused: delete.
4. backstage.rs Options > Proofing: add "AutoCorrect Options..." button -> Dialog::AutoCorrect.
5. Resource views: use dialogs::tables::applied_resource_table(project, cx) + built-in resource tables; paste resource filters/groups from docs/P4-resource-filters-and-groups.rs; autocorrect::correct on resource name commit. Also P4 hook 2 (pick_table drives Resource Sheet).
6. P6 to read ViewDefinition.details (combination views).
7. P10 mspdi: Contact/Hyperlink/HideBar/Rollup already written per P10; add tables.sort if wanted.
8. Table def column align/wrap/lock-first-column and view def show-in-menu/highlight-filter blocked by persist.rs test literal: add fields now.
## P3 hooks (Gantt format)
1. state.rs chart_scale() ~6568: `px_per_day: crate::gantt::px_per_day(self)`; same in finish_draw_drag ~6686 (drawings/peer cursors misplaced with custom timescale).
2. schedule.rs: make `fn is_driving` pub; barstyle::drives should call it.
3. grid.rs/panes.rs: header height from gantt (3 tiers squeezed in HEADER_H 37px); grow header per tier count.
4. dialogs.rs fn layout: rows for project.bar_style_rows.layout (link style, bar height, date format, always roll up, show splits) via s.format_chart.
5. extra_dialogs.rs closable unused: delete.
6. Show/Hide Summary Tasks: row filtering in layout_rows (state.rs).
7. Gantt Chart & Tracking Gantt still use old drawing: give them built-in rows so Bar Styles applies everywhere.
8. MenuOption lacks checked flag: Format menu rows show no state.
9. Leveling Gantt in lower pane: read forms::details().lower (P6 hook 1).

## Status after the integration pass (2026-12-15)

Every numbered hook above is applied, except the ones listed under "Not done" at the end of Decisions.

## Decisions

Each open question was decided in favour of MS Project, unless matching it would corrupt data. Where this build differs from MS Project, the reason is given.

### Calculation (P5 hooks 1, 2)
- `AppState::reschedule` returns early when Calculation is set to Manual. Edits then leave dates as they are until F9 or Project > Calculate Project, as in MSP.
- Calculate Project runs `calculate_project`, which also runs automatic leveling when it is on.
- Opening a file and importing a file always calculate once, even in manual mode. Otherwise a plan imported without scheduled dates would show none.

### Created date (P0 field, integration item)
- `Task::created` is stamped once, by the copy where the planner made the task. The stamp is a `Cmd::Patch` that is written to the same log entry as the insert (one undo step, one change).
- A replay on a collaborating copy applies the recorded patch. It never stamps again, because `stamp_created` returns early while replaying. A test pins that the replayed copy gets the same timestamp.
- Insert Task, Insert Milestone, append and Insert Summary stamp. Inserted subprojects and imports keep whatever the source file says.
- The stamp is kept out of recorded macros. A macro run later creates a new task, and that task gets its own stamp.
- The entry is named after the insert, not after the stamp.

### Autolink and new-item defaults (P5 hooks 3, 4, 5)
- With Autolink on, a task inserted into a chain of finish-to-start links is linked into the chain. Deleting a task closes the chain behind it. Moving one row does both (out at the old place, in at the new). With Autolink off, nothing changes, as before.
- A multi-row move does not autolink. MSP's own rule for a block move is unclear, and relinking a block can silently rewrite logic.
- New tasks take the defaults from Options > Schedule (task type, effort driven, and so on). New resources take the default rates and the other resource defaults from Options.
- Insert Summary Task applies the defaults but does not autolink. A summary carries no links of its own in MSP's chain logic.

### Duration units (P5 hook 8)
- Hours per day, Hours per week and Days per month are on Options > Schedule. They control what "1d", "1w" and "1mo" mean wherever a duration is typed or shown:
  - grid cells, Task Information, lag text in Predecessors, the Assignment dialog delay, the tracking dialogs (Update Tasks, Move Tasks), Paste Special;
  - the duration status line, bar resize, CSV/Excel/PDF/print output, Compare Projects, and the critical-path explanation.
- The defaults are the old constants (480, 2400, 20), so old plans read, show and schedule as before. Tests pin both (`default_units_are_the_old_constants`, `a_plan_of_short_days_reads_and_shows_its_own_day`, `durations_are_typed_and_shown_in_the_plans_own_day`).
- Like MSP, these settings convert units only. When work happens is still decided by the calendars.
- Kept at the default lengths:
  - custom Duration fields (stored as text);
  - formulas, filters and PERT;
  - the importers (each file format states its own minutes-per-day in its header, and the importers read that).

### Delayed assignments (P5 hooks 7, 9)
- MSP stretches a task's Duration to the latest delayed finish. This build keeps Duration as the working duration that was entered, and stretches only the scheduled Finish (`schedule::delayed_finish`).
- Reason: Duration is the input that every assignment's Work is calculated from (`work_over(duration)`). If Duration were stretched, every assignment on a Fixed Units task would gain Work equal to the delay. This would corrupt Work and Cost.
- Each assignment is now laid out from its own delayed start: usage views, time-phased costs, overallocation (`cost::assignment_window`, availability). So a delayed assignment's hours move later, and the undelayed ones keep to the front. Test: `a_delayed_assignment_works_later_and_its_work_holds`.

### Typed timescale work (P4 hook 1)
- Typing into a usage cell keeps that day's work exactly (`Task::contoured_work`). The other days keep their own work, the assignment's Work becomes the sum, and the contour becomes Contoured, as in MSP.
- If the task moves, the typed shape is scaled to the assignment's Work. Picking a named contour removes the typed days.
- A task-level usage row still re-spreads its total in proportion.

### Linked subprojects (P8 hooks 1 to 5)
- Insert Project defaults to "Link to project" on and "Read only" off, as in MSP.
- Linked subprojects are re-read when the plan opens, written back when the master saves, and re-read on expand (logged as a patch).
- Insert Project is now logged. It was not logged before.
- If the plan uses a resource pool, the pool is refreshed on open.

### Sort (P1/P9 hook 2)
- The `sort_by` macro command now applies a view sort, which is MSP's Sort without "Permanently renumber". Old logs that replay `sort_by` sort the view and no longer reorder rows.
- `sort_tasks` and its helpers are removed.

### Show/Hide Summary Tasks (P3 hook 6)
- This is a Format tab check box. It is stored in `bar_style_rows.show.hide_summary_tasks`, so it is saved with the plan but not logged, like other view formatting.
- When summaries are hidden, every subtask is listed, whatever is collapsed, as in MSP.

### Menus (P3 hook 8, P7 hooks 1, 2)
- `MenuOption` has a `checked` flag. Format menu toggles show a tick.
- The Report tab has the Custom menu of designed reports. The duplicate "Overallocated Resources" entry is removed.
- Views defined in the plan with "Show in menu" set are listed in the View tab view menus (task views or resource views, according to their screen).

### View settings saved with the plan (P6 hook 4, P4 hook 3, P10/P11 hook 3)
- Stored in `Project::view_settings`, one JSON value per setting:
  - the Details pane;
  - the Network Diagram, Calendar and Team Planner options;
  - the Resource Sheet table;
  - Page Setup for each view (keyed by view name).
- A setting is written only when it differs from its default, so old plans save byte-identical. A value this build cannot read falls back to the default.
- View settings are not logged, in line with ARCHITECTURE.md.
- The resource filter and group stay session-only. MSP also re-applies them through the view definition.

### Resource tables, filters and groups (P1/P9 hook 5, P4 hook 2)
- The Resource Sheet table has one store (`ViewOptions::resource_table`, where empty means Entry). Pick Table, More Tables, Table Definition and View Definition all set it.
- The resource filters and groups from `docs/P4-resource-filters-and-groups.rs` are in `filters.rs`. The ribbon Filter and Group menus offer them over a resource view, and the Group caption names the resource group there.
- A resource name typed in the grid goes through AutoCorrect.

### Combination views (P6 hooks 2, 3, 1)
- Applying a view definition with Details shows the details view in the Details pane.
- The pane draws forms and the Leveling Gantt. Any other details view is reported on the status line.
- The unreachable `TaskEntry` / `ResourceAllocation` ViewHost arms and `unfinished` are removed. `forms::settle` turns those views into their top view before anything is drawn.

### Opening files (P10 hooks 1, 2)
- `.csv` and `.txt` open through the spreadsheet reader, as MSP opens delimited text.
- The browser test now uses `notes.docx` as the file type that cannot be opened.

### Calendar (P4 hook 4)
- The Calendar view starts its week on Options > Schedule > Week starts on.

### Gantt drawing (P3 hooks 1, 2, 3, 4, 7, 9; P6 hook 1)
- Gantt Chart and Tracking Gantt share one built-in row set (`barstyle::chart_rows`), so Bar Styles applies to every Gantt view.
- The rows reproduce this chart's own look, not MSP's default lists, so an unformatted plan draws as before. A test (`the_gantt_charts_rows_draw_what_its_own_drawing_drew`) compares 37 recorded paint calls against the old drawing.
- What rows cannot express (rounded edged box, hover edge, 3px progress, tick brackets, fixed milestone diamond) is a view-level `ChartLook::Chart` in gantt.rs, not a row field.
- The row model gained `MiddleShape::Bracket` (summary bracket, recurring occurrences) and a "Near Critical" Show For condition.
- A task marked as a milestone with a duration now draws as a diamond, as in MSP. Inactive tasks on a Task Path now take the path colour. These are the only known differences from the old drawing.
- Round Bars and resumed-task splits apply in every Gantt view. Task Path and Late Tasks recolour only a task's own Start-to-Finish rows.
- The timescale heading is `max(37, tiers * 18)` px: one or two tiers keep 37px, three give 54px. The table and chart read the same function.
- The Layout dialog has link style, date format, bar height, "Always roll up Gantt bars" and "Show bar splits". These are plan edits through `format_chart`.
- `chart_scale` and drawing drags use the custom timescale's px per day. `barstyle::drives` uses `schedule::is_driving`.
- The Leveling Gantt in the Details pane is drawn as the Leveling Gantt (`gantt::drawn_view`).

### Test fixes
- `dictionary::addition_tests::a_remembered_word_is_written_to_the_list_and_read_back` failed now and then.
- Cause: it wrote to the user's real `dictionary-added.txt` in the config folder, and parallel test runs (the twelve package agents) wrote to the same file at the same time.
- Fix: the reading and writing are now `additions_in(path)` / `remember_in(path, word)`, and the test uses its own temporary folder.

### Not done
- P8 hook 6, pool overbooking in usage and leveling: optional. Not done.
- P7 hook 3, a native file picker for Compare Projects: optional. Not done.
- P2/P12, grouping the custom field picker by type: optional. Not done.
- P2/P12, Move Project: shifts by calendar time and moves actuals. Kept as it was. It has not been checked against MSP's working-day behaviour.
- P4 hook 4: the Team Planner has no timescale header, and the Network Diagram has no manual box positions.
- P1/P9 hook 7: the table sort is not written to or read from MSPDI.
- Lock first column and header wrap are saved and editable, but the grid does not use them yet.
