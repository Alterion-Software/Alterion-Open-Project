# Microsoft Project Professional parity audit: Alterion Open Project

Audit date: 2026-12-15. Read-only. Target: Project Professional 2021 desktop (perpetual). Re-verified against the code after packages P1 to P12 and the integration pass (same date). Re-audited again on 2026-12-18 by reading the code behind each Done claim rather than the doc: see "Re-audit 2026-12-18" below for the claims that were wrong and what changed. Status cells below are current as of that date. This file remains the single parity document; no separate FEATURES.md supersedes it.
Project for the web, Project Online/Server and the subscription-only agile boards are out of scope (marked N/A where they appear).

Sources for the MSP inventory: Microsoft's own support and learn pages for Project desktop (ribbon reference, "Available views", "Available tables", "Available filters", built-in reports, Options dialog pages, Task/Resource/Assignment Information) plus product knowledge of Project 2021. One support.microsoft.com page fetched during the audit returned 404 (Microsoft has been moving Project docs), so names follow the shipping product.

Code verified by grep and reading, not by file names. Paths below are relative to `crates/`.

Status key:

- **Done**: present and behaves like MSP in the way that matters to a user.
- **Partial**: present but something MSP users expect is missing (stated).
- **Missing**: no implementation found.
- **N/A**: server or SharePoint only, not counted.

---

## 1. File tab (Backstage)

Backstage pages: `aop-app/src/state.rs` `BackstagePage` = Home, Info, New, Open, Save, SaveAs, Print, Export, Import, About, Options.

| MSP item | Status | Evidence / what is missing |
|---|---|---|
| Info: project statistics card | Done | `backstage.rs` `info()`: tasks, milestones, summary, cost, work, baseline, overallocated |
| Info: Project Information / Advanced Properties (title, subject, manager, keywords, category) | Done | `dialogs.rs project_information` Advanced Properties: subject, author, manager, company, category, keywords, comments, hyperlink base (`model.rs` Project). Category is read and written by MSPDI; MSPDI has no Keywords element |
| Info: Organizer | Done | `aop-core/src/organizer.rs`, `dialogs/organizer.rs` (views, reports, macros, tables, filters, calendars, groups, fields; other side defaults to `Global.aprj`). Opened from Project > Insert and More Tables/Views, not from File > Info |
| Info: Manage Accounts / Open in Project Online | N/A | |
| New: blank project | Done | `new_page`, "Start from nothing" |
| New: templates | Done | `aop-core/src/templates.rs` 8 built-ins with preview dialog (`Dialog::TemplatePreview`) |
| New from existing project | Done | New page "New from existing project..." (`backstage.rs new_page`, `state.rs new_from_existing`): an untitled copy with a fresh change log |
| New from Excel workbook / SharePoint list | Partial | Excel via Import page (mapping wizard). SharePoint N/A |
| Open (.aprj, recent, browse) | Done | `backstage.rs` Open with Recent/Browse |
| Open .mpp | Done | `aop-core/src/mpp.rs` reads costs, rates, accrual, baselines, custom field values, hyperlinks, notes, assignment notes; views, tables, filters, groups, bar styles, text formatting, custom field and outline code definitions come back from the `/AlterionPlan` stream (`mpp_extras.rs`) in files this program wrote. A file from Microsoft Project still opens without its views and formatting |
| Open .xml (MSPDI) | Done | `aop-core/src/mspdi.rs` incl. ExtendedAttributes, outline codes, WBS masks, calendars, rates, availability, contours, interims, baselines, timephased read |
| Open .mpt (template) | Done | `persist.rs IMPORTED_EXTENSIONS` includes mpt; read as an `.mpp` compound file (`mspdi.rs open`) and opened as an import (untitled) |
| Open .mpx | Done | `aop-core/src/persist/mpx.rs` (`from_mpx`), in `IMPORTED_EXTENSIONS` |
| Open .xlsx/.xls/.ods | Done | File > Open of a workbook or CSV runs the Import mapping wizard (`state.rs carry_out`, `is_spreadsheet`, `import_request`; `backstage.rs choose_spreadsheet`) |
| Open .csv/.txt | Done | `IMPORTED_EXTENSIONS` has csv/txt; `persist.rs open_any` and `state.rs open_any` route them through the spreadsheet import (`excel.rs`, `sheet.rs`) |
| Save / Save As (native format) | Done | `.aprj`, overwrite confirm (`Dialog::ConfirmOverwrite`) |
| Save As template (.mpt equivalent) | Done | Export page "Project template (.mpt)" (`backstage.rs Format::Template`, `export_mpp` with `templates::scrub` clearing what Save As Template clears) |
| Save As .mpp | Done | `mpp_write.rs` writes work, costs, rates, baselines and custom field values; hyperlinks, custom field names and lookups, formatting and views go in the `/AlterionPlan` stream (`mpp_extras.rs embed`), which Microsoft Project ignores and this program reads back |
| Save As .xml (MSPDI) | Done | `mspdi_write.rs` full schema order, TimephasedData now written |
| Save As PDF | Done | `aop-core/src/pdf.rs`, Print page "Save PDF" (print/export package) |
| Save As XPS | Done | Export card XPS document (`aop-core/src/xps.rs`): the PDF's own pages (`pdf::page_streams`) translated to fixed pages, text as selectable Glyphs runs, font embedded obfuscated per ECMA-388 |
| Save As Excel / CSV / text | Done | `excel.rs`, Export page (xlsx, csv) |
| Save to SharePoint / Project Online | N/A | Alterion has its own cloud sync instead (see section 15) |
| Password protection / encryption on save | Done | File > Info > Protect with Password (`dialogs/password.rs`): AES-256-CTR under a PBKDF2-HMAC-SHA256 key with an HMAC-SHA256 tag over the whole file (`persist/protect.rs`); opening asks for it; no recovery snapshot of a protected plan |
| Auto-save every N minutes | Done | File > Options > Save "Auto save every" Off/1 to 30 minutes (`backstage.rs autosave_select`, `settings.rs autosave_minutes`); `state.rs autosave_due/autosave` saves a dirty .aprj plan on a 20 s timer in `workspace.rs`. Crash recovery as before (`recovery.rs`) |
| Print (printer, copies, pages, paper, orientation, margins) | Done | `backstage.rs print_page`: printer list (PDF as a destination), copies, page range, dates from/to, paper, orientation, margins (`pdf.rs PrintOptions`, `PageSetup`) |
| Page Setup: header, footer, legend, view tab | Done | `dialogs/page_setup.rs`, `pdf.rs PageSetup` (header/footer bands with `&[...]` codes, legend placement and text, View tab); kept per view and saved with the plan (`views/persisted.rs`) |
| Page Setup: scaling, fit to N pages wide/tall | Done | `pdf.rs Scaling::{AdjustTo, FitTo}` |
| Print any view (usage, network, calendar, reports) | Done | `backstage.rs for_view` maps every printable view; Network Diagram, Descriptive Network, Calendar and reports print through `pdf/views.rs ViewPrint` |
| Print preview | Done | Print page previews the document's own pages with Page, Width and Pages zooms (`backstage.rs Zoom`); covers what Print covers (see row above) |
| Share: email, sync with SharePoint | N/A | |
| Export: Create PDF/XPS, Save project as file | Done | PDF, XPS, html, xlsx, Visual Reports xlsx, csv, xml, mpp, mpt (`backstage.rs Format`) |
| Close | Done | `Action::CloseProject` |
| Account / Feedback | N/A | |
| Options | Partial | see section 9 |

## 2. Task tab

| Group / command | Status | Evidence / what is missing |
|---|---|---|
| View: Gantt Chart split button (view list) | Done | `ribbon.rs task_tab` "View" menu |
| Clipboard: Paste | Done | |
| Clipboard: Paste Special (text, picture, link) | Partial | `dialogs/clipboard_special.rs PasteSpecialDialog`: paste as Project data or as text data. Paste Link shown but not offered; no paste as picture |
| Clipboard: Cut, Copy | Done | `Action::Cut/Copy` |
| Clipboard: Copy Picture | Partial | `clipboard_special.rs copy_picture` (Paste menu and context menu): selected table rows as an SVG plus text. No chart in the picture, no to-file or for-printer options |
| Clipboard: Format Painter | Done | `textstyle.rs pick_up/brush` |
| Font: face, size, bold, italic, underline, fill, font colour | Done | `ribbon.rs font_group`, `Task.bold/italic/underline/font_family/font_size_pt/text_colour/fill_colour` |
| Schedule: 0% / 25% / 50% / 75% / 100% Complete | Done | Inside "Mark on Track" menu (`set_percent_complete`) |
| Schedule: Mark on Track (actuals up to status date) | Done | `dialogs/tracking.rs mark_on_track`: `update_project` with `complete_through` the status date for the selection |
| Schedule: Update Tasks dialog | Done | `dialogs/tracking.rs UpdateTasksDialog`: % complete, actual and remaining duration, actual start and finish |
| Schedule: Respect Links | Done | `aop-core/src/schedule.rs respect_links`: moves manual tasks to the link-driven date and keeps them manual. Corrected 2026-12-18: it used to force Auto, ASAP and clear constraints |
| Schedule: Inactivate | Done | `Action::ToggleActive`, `Task.active` |
| Schedule: Link / Unlink | Done | `Action::Link/Unlink` |
| Schedule: Indent / Outdent | Done | in Move menu and keymap |
| Schedule: Split Task | Done | `arm_split`, `Task.segments`, pieces draggable in `gantt.rs` |
| Tasks: Manually Schedule / Auto Schedule | Done | `TaskMode` |
| Tasks: Inspect (Task Inspector pane: driving predecessors, factors, repair options) | Partial | "Inspect" is a menu (Information, Assign, Network). Schedule warnings with fixes exist (`issues.rs task_issues/apply_fix`, `Dialog::FixIssue`), `schedule.rs critical_reason`. No inspector pane listing driving predecessors, calendars, constraints |
| Tasks: Move (task forward/back N days, incomplete parts to status date, when resources are available) | Done | `dialogs/tracking.rs move_menu`/`pick_move`, `MoveTasksDialog`: forward/back 1 day, 1 week, 4 weeks or custom; incomplete parts to status date; when resources are available |
| Tasks: Mode | Done | |
| Insert: Task, Blank Row | Partial | Task yes; no blank row |
| Insert: Recurring Task | Done | `Dialog::RecurringTask`, `aop-core/src/recurrence.rs` |
| Insert: Import Outlook Tasks | Done | Task > Insert > Task > Import Outlook Tasks (`dialogs/outlook.rs`): iCalendar/vCalendar VTODO or Outlook CSV export (`aop-core/src/outlook.rs`), with notes, progress, start constraint, due-date duration and deadline |
| Insert: Summary, Milestone | Done | |
| Insert: Deliverable | Done | Deliverable button inserts a milestone (`ribbon.rs` task tab, `Action::InsertMilestone`); MSP deliverables are SharePoint-backed |
| Properties: Information | Done | see Task Information (section 8) |
| Properties: Notes | Done | opens Task Information on its Notes tab (`state.rs open_task_notes`). Corrected 2026-12-18: it opened the General tab |
| Properties: Details (split Task Form) | Done | `views/forms.rs toggle_details` opens the Details pane (Task Form) under the view |
| Properties: Add to Timeline | Done | `views/gantt_format.rs add_to_timeline` toggles `Task.on_timeline`; `gantt.rs` timeline draws flagged tasks |
| Editing: Scroll to Task | Done | |
| Editing: Find, Replace | Done | `find_replace.rs`, `Dialog::FindReplace` |
| Editing: Go To (F5, by ID or date) | Done | `dialogs/tracking.rs GoToDialog` (ID, date), `Action::GoTo` on F5 (`keymap.rs`), Find menu row |
| Editing: Clear (All, Formats, Contents, Notes, Hyperlinks, Entire Row) | Done | `dialogs/clipboard_special.rs clear_menu`/`pick_clear`, `aop-core/src/grouping.rs clear_contents`. Corrected 2026-12-18: Clear Contents was missing, Clear All left contents, and "Clear constraint" ran Respect Links |
| Editing: Fill (down) | Done | `grouping.rs fill_down` |

## 3. Resource tab

| Group / command | Status | Evidence / what is missing |
|---|---|---|
| View: Team Planner split button | Done | |
| Assignments: Assign Resources (assign, remove, units, cost) | Partial | `dialogs.rs assign_resources`: tick, name, group, rate, Units (25 to 300%), Cost, Replace with. No Graphs, no filter or availability options |
| Assignments: Resource Pool: Share Resources | Done | `dialogs/pool.rs ShareResourcesDialog`, `aop-core/src/pool.rs share` (own resources or pool, pool or sharer takes precedence) |
| Assignments: Update Resource Pool, Refresh Resource Pool | Done | `pool.rs update`/`refresh`, `dialogs/pool.rs pool_menu`; pool refreshed on open (integration pass, `state.rs` open path) |
| Insert: Add Resources: Work, Material, Cost | Done | `ResourceKind::{Work,Material,Cost}` |
| Insert: Active Directory, Address Book | N/A | |
| Properties: Information | Done | see Resource Information (section 8) |
| Properties: Notes | Done | |
| Properties: Details (Resource Form split) | Done | `views/forms.rs toggle_details(true)` puts the Resource Form in the Details pane |
| Level: Level Selection, Level Resource, Level All | Done | `aop-core/src/leveling.rs` |
| Level: Leveling Options | Done | `dialogs/leveling.rs` (basis, range, order, slack, manual, splits, individual assignments, clear first) |
| Level: Clear Leveling | Done | `Dialog::ClearLeveling` |
| Level: Next Overallocation | Done | `aop-core/src/availability.rs next_overallocated_row`, `state.rs next_overallocation`. Corrected 2026-12-18: it never stepped and switched to the Resource Sheet |

## 4. Report tab

Reports engine: `aop-core/src/reports.rs`; pages: `aop-app/src/reporting.rs`, `views.rs`.

| Item | Status | Evidence / what is missing |
|---|---|---|
| Project: Compare Projects (two files, comparison report) | Done | `dialogs/compare.rs CompareProjectsDialog` over `reports::compare_projects`: pick two files, rows with current/previous/difference, legend, show/filter choices. Report drawn in the dialog, not a new comparison plan |
| New Report (Blank, Chart, Table, Comparison) | Done | `reports.rs NewReport::ALL`, `dialogs/report_designer.rs NewReportDialog`, Report > Project > New Report |
| Report design: Chart Tools / Table Tools / field list / edit report | Partial | `report_designer.rs` + `reports.rs ReportDesign`: text boxes, charts, tables over tasks or resources, field list, filter, outline level, sort, chart type (4). No images or shapes; built-in reports cannot be edited |
| Dashboards: Burndown | Done | `ViewKind::Burndown`, `agile.rs` |
| Dashboards: Cost Overview | Done | `ReportKind::CostOverview` |
| Dashboards: Project Overview | Done | |
| Dashboards: Upcoming Tasks | Done | |
| Dashboards: Work Overview | Done | |
| Resources: Overallocated Resources | Done | `reporting.rs ReportKind::OverallocatedResources` (one menu entry after the integration pass) |
| Resources: Resource Overview | Done | |
| Costs: Cash Flow | Done | `ReportKind::CashFlow`, `reports.rs CashFlow` |
| Costs: Cost Overruns | Done | `ReportKind::CostOverruns`, `reports.rs CostOverruns` |
| Costs: Earned Value Report (EV over time) | Done | `ReportKind::EarnedValue`, `reports.rs earned_value` (over time, to status date) |
| Costs: Resource Cost Overview, Task Cost Overview | Done | |
| In Progress: Critical Tasks, Late Tasks, Milestone Report | Done | |
| In Progress: Slipping Tasks | Done | `ReportKind::SlippingTasks` |
| Getting Started: Best Practice Analyzer, Getting Started | Done | Report > Best Practice Analyzer (`dialogs/best_practice.rs`, `aop-core/src/best_practice.rs`): twelve rules, worst first, click to go to the row |
| Custom / Recent reports, Manage (Organizer) | Partial | Custom menu lists designed reports (`reporting.rs custom_menu`/`pick_custom`, Report tab entry added in the integration pass); Organizer Reports tab copies them. No Recent list |
| Export: Visual Reports (Excel/Visio pivots) | Done | Report > Visual Reports and Export card (`aop-core/src/visual_reports.rs`): Task Usage, Resource Usage, Tasks, Cash Flow and Resource Work Excel Tables by days, weeks, months or quarters, hours, for PivotTables, with Cash Flow and Work/Availability charts. No Visio |
| Extra (beyond MSP): Burnup, Velocity, Critical Path page, Schedule Risk (Monte Carlo), PERT entry/weights | Done (extra) | `risk.rs`, `pert.rs`, `pert_risk.rs` |

## 5. Project tab

| Group / command | Status | Evidence / what is missing |
|---|---|---|
| Insert: Subproject | Done | `aop-core/src/subproject.rs`: copied or linked (`insert_linked`, read-only option), refreshed on open (`refresh_all`), saved back with the master (`save_linked`), expand reloads (`set_expanded`); open/save wiring is the integration pass |
| Properties: Project Information | Done | `dialogs.rs project_information`: name, start or finish (by schedule from; `schedule.rs set_project_finish`), current date, status date, priority, calendar, Advanced Properties, Statistics button (`Dialog::ProjectStatistics`, `baselines.rs statistics`) |
| Properties: Custom Fields | Done | `dialogs/fields.rs` with a Task/Resource switch (`state.rs custom_fields_resources`, `model.rs custom_defs`, `resource_custom_fields`) |
| Properties: Links Between Projects | Done | `Dialog::LinksBetweenProjects`, plus External Dependencies (extra) |
| Properties: WBS Define Code, Renumber | Done | `outline_code.rs set_wbs_code/renumber_wbs`, `Dialog::WbsCode` |
| Properties: Change Working Time | Done | `dialogs/calendar.rs`: recurring exceptions, dated work weeks, a resource's own working week; see section 8 |
| Schedule: Calculate Project | Done | `project_options.rs calculate_project`; manual calculation option honoured by every reschedule (integration pass) |
| Schedule: Set Baseline / Clear Baseline (0 to 10, interims, roll-up options) | Done | `dialogs/baseline.rs`, `baselines.rs` |
| Schedule: Move Project | Done | `dialogs/tracking.rs MoveProjectDialog`: new start date, Move deadlines checkbox |
| Status: Status Date | Done | `dialogs/tracking.rs StatusDateDialog` (Project > Status Date), also in Project Information |
| Status: Update Project | Done | `update.rs update_project`, `Dialog::UpdateProject` |
| Proofing: Spelling | Done | `spelling.rs`, `SpellingPanel`, downloadable dictionaries |
| Apps / Add-ins | N/A | |

## 6. View tab

| Group / command | Status | Evidence / what is missing |
|---|---|---|
| Task Views: Gantt Chart, Task Usage, Network Diagram, Calendar, Other Views | Done | `ribbon.rs task_view_options`: Gantt variants (Detail, Leveling, Multiple Baselines, Bar/Milestone Rollup), Descriptive Network, Relationship Diagram, Task Form, Task Entry, More Views... (`Dialog::Views`, `dialogs/tables.rs`) |
| Resource Views: Team Planner, Resource Usage, Resource Sheet, Other Views | Done | `ribbon.rs resource_view_options`: Resource Graph (`views/resource_graph.rs`), Resource Form, Resource Allocation, More Views... |
| Data: Sort (by Start, Finish, Priority, Cost, ID, Sort By dialog) | Done | `dialogs/sorting.rs sort_menu`: Start, Finish, Priority, Cost, ID, Sort By... Sort is a view sort (`set_view_sort`); `renumber_by` only on "Permanently renumber" |
| Data: Outline (Show Level 1 to 9, All Subtasks, Hide Subtasks) | Done | `dialogs/sorting.rs outline_menu`: All Subtasks, Hide Subtasks, Collapse all, Level 1 to 9. Corrected 2026-12-18: Hide Subtasks was not on the menu |
| Data: Tables (Entry, Cost, Work, ... More Tables) | Done | `dialogs/tables.rs tables_menu`: task and resource lists, Reset, Save Fields as a New Table, More Tables. Built-ins in `aop-core/src/tables.rs built_in_tables` |
| Data: Highlight | Done | `filter_options(.., true)` |
| Data: Filter (built-ins, New Filter, More Filters, AutoFilter, Display AutoFilter) | Done | Task filters `filters.rs BuiltIn` (30), resource filters `ResourceFilter` (10) on resource views, AutoFilter header dropdowns (`grid.rs autofilter`). No Display AutoFilter toggle: always shown |
| Data: Group By (built-ins, New Group, More Groups) | Partial | 12 built-in task groups (`filters.rs BUILT_IN_GROUPS`, `built_in_group`) plus resource groups on resource views, custom, More Groups. Missing: group intervals (`grouping.rs`: "Bands are exact values, never intervals") |
| Zoom: Timescale dropdown (Hours to Years) | Done | `state.rs Zoom` has Hours, Days, Weeks, Thirds of Months, Months, Quarters, Half Years, Years, each from `barstyle/timescale.rs Timescale::preset` |
| Zoom: Timescale dialog (tiers, units, labels, count, non-working time shading) | Done | `dialogs/timescale.rs`, `aop-core/src/barstyle/timescale.rs`: 1 to 3 tiers, Minutes to Years, label formats, count, align, fiscal, size %, non-working draw and colour; header grows with tiers |
| Zoom: Zoom In/Out, Entire Project, Selected Tasks | Done | `state.rs zoom_to_fit/zoom_to_selection/fit_zoom`, scrolled in `workspace.rs after_state_changed`. Corrected 2026-12-18: Selected Tasks only re-selected and Entire Project only picked a unit |
| Split View: Timeline | Done | `gantt.rs TimelineBand` |
| Split View: Details (choose any bottom-pane view) | Done | `views/forms.rs Lower`: forms, Leveling Gantt, and Task Usage, Resource Usage, Resource Sheet, Resource Graph, Network Diagram, Calendar, Team Planner drawn by a pinned `ViewHost` (`panes.rs lower_view`) |
| Window: New Window, Switch Windows, Arrange All, Hide/Unhide | Partial | `workspace/windows.rs window_menu`: New Window, Switch Windows, Arrange All, Hide, Unhide. A second window shows only the table and chart and has no ribbon of its own |
| Macros: View Macros, Record Macro, Pause | Done | `macros/manager.rs MacrosDialog` (run, edit script, delete), `state.rs toggle_recording_pause`. Corrected 2026-12-18: View Macros and Pause were missing |
| Macros: Visual Basic editor, macro security | Partial | Macro security in `macros/security.rs` (`Dialog::MacroSecurity`, three of Project's four levels). No VBA editor: macros use the app's own language |
| Extra: History and Sync, Sync Now, Pull, Check Server | Done (extra) | `versions.rs`, `cloud/` |

## 7. Format tab (one per view in MSP)

Alterion's `format_tab` (`aop-app/src/ribbon.rs`) shows the chart groups (Bar Styles, Gantt Chart Style, Drawings) only on views with a chart, as Project gives each view its own Format tab. For non-Gantt views it puts a view-named Format group first, with rows from `aop-app/src/views/view_format.rs format_menu(view)` (Usage/Graph zoom, Team Planner, Network, Calendar, Resource Sheet tables).

| Item | Status | Evidence / what is missing |
|---|---|---|
| Gantt Format: Text Styles (by item type) | Done | `Dialog::TextStyles`, `textstyle.rs`, saved with the plan; Row Headings style the ID column, Column Headings the titles (`grid.rs styled_text`), and bar text takes the row's style (`gantt.rs styled_font`) |
| Gantt Format: Gridlines dialog (line type, colour, interval per line) | Done | `dialogs/gridlines.rs`, `barstyle.rs Gridlines/LineSpec` (type, colour, every-n interval with own type and colour) |
| Gantt Format: Layout (link style, date format on bars, bar height, round bars, show splits, draw bars with exact dates) | Done | `dialogs.rs fn layout`: link style, bar date format, bar height, always roll up, show splits, round to days (`barstyle.rs GanttLayout`) |
| Columns: Insert Column (field picker) | Done | `Dialog::InsertColumn` |
| Columns: Align Left/Centre/Right, Wrap Text | Partial | Data and title alignment and header wrap per column via Field Settings and Table Definition (`aop-core/src/tables.rs TableColumn align_data/align_title/wrap_header`). No ribbon align buttons, no cell-text Wrap |
| Columns: Column Settings: Field Settings, Hide Column, Wrap, Display Hidden | Partial | Field Settings, Hide Column (`contextmenu.rs`), reset to Entry, outline numbers. No Display Hidden Columns, no cell Wrap Text |
| Columns: Custom Fields | Done | |
| Bar Styles: Format Bar (single bar override) | Done | `dialogs/barstyles.rs format_bars` (Format Bar for the selected tasks, `barstyle.rs BarFormat`) |
| Bar Styles: Bar Styles dialog (shapes, patterns, ends, text positions, Show For conditions, From/To fields, rows) | Done | `dialogs/barstyles.rs`, `barstyle.rs BarStyleRow` (show_for, colour, row, from/to, middle shape, pattern, start/end shapes, text). Applies to every Gantt view, Gantt Chart and Tracking Gantt included |
| Bar Styles: Critical Tasks, Slack, Late Tasks checkboxes | Done | `views/gantt_format.rs bar_format_menu`: Critical, Slack, Late Tasks (`ShowOptions.late_tasks`) |
| Bar Styles: Baseline dropdown (pick baseline 0 to 10 to draw), Slippage | Done | `bar_format_menu` "Show Baseline N" (`ShowOptions.baseline`), Slippage (`ShowOptions.slippage`, drawn in `gantt.rs`) |
| Bar Styles: Task Path (Predecessors, Driving Predecessors, Successors, Driven Successors) | Done | `bar_format_menu` path rows, `barstyle/path.rs TaskPath`, highlighted in `gantt.rs` |
| Gantt Chart Style gallery | Done | `Gantt Chart Style` group |
| Show/Hide: Outline Number, Project Summary Task | Done | |
| Show/Hide: Summary Tasks | Done | `ribbon.rs` "Summary Tasks" check (`hides_summary_tasks`, `ShowOptions.hide_summary_tasks`) |
| Drawings: Drawing tools | Done | `aop-core/src/draw.rs`, `Dialog::FormatDrawing` |
| Progress Lines (Gridlines > Progress Lines dialog) | Done | `dialogs/gridlines.rs` Progress Lines, `barstyle/progress.rs`, drawn in `gantt.rs` |
| Task Usage / Resource Usage Format: Details (Work, Actual Work, Cumulative Work, Overallocation, Cost, Remaining Availability, Baseline Work, Add Details dialog) | Done | `usage.rs Detail` (ten details), the strip above the grid, and an Add Details panel with Show, Hide, Move Up and Move Down (`views.rs add_details_panel`, `usage.rs show_detail/hide_detail/move_detail`) |
| Network Diagram Format: Box Styles, Box, Layout, Collapse Boxes, show/hide fields | Partial | `view_format.rs` Network rows: summary tasks, progress marks, link labels, Collapse Boxes, rectilinear or straight links; drag one box onto another to link (`views.rs`). Missing: Box Styles (fields and shapes per box), manual box positions |
| Calendar Format: Bar Styles, Layout, Timescale | Partial | `view_format.rs` Calendar rows: Month, Week, two-week range, summary tasks, bar text; week start from options. Missing: Bar Styles per task type, Timescale dialog |
| Team Planner Format: Prevent Overallocations, Show unassigned, Task Path | Partial | Prevent Overallocations (`view_format.rs`, levels on turn-on); Unassigned band always shown (`views.rs team_layout`). Missing: Show Unassigned toggle, Task Path |
| Resource Sheet Format: Text Styles, Gridlines, Insert Column | Partial | Columns from resource tables (`view_format.rs` Table rows, `dialogs/tables.rs applied_resource_table`, editable in Table Definition). Missing: Text Styles, Gridlines and Insert Column on the sheet |
| Timeline Format: Text Styles, Insert Task/Callout/Milestone, Existing Tasks, Date Format, Pan and Zoom, Add Timeline Bar, Copy Timeline | Partial | Timeline Format dialog from the band's FORMAT corner (`dialogs/timeline_format.rs`, `Project.timeline_format`): Show/Hide, Date Format, Text Styles, bar colour, Display as Bar or Callout, Add Timeline Bar and Remove Last Bar, selection to a bar, Copy Timeline (SVG picture and text). Missing: Insert Task/Callout/Milestone, Existing Tasks picker, Pan and Zoom |
| Report Design / Chart Tools / Table Tools | Partial | `dialogs/report_designer.rs`, `reports.rs ReportDesign/ReportElement` (charts, tables, text boxes, fields, filter, sort, chart type). Missing: images, free placement and styling, editing the built-in reports |

## 8. Dialogs

Dialog enum: `aop-app/src/state.rs:646`. Renderers: `dialogs.rs`, `dialogs/*.rs`, `taskdialogs.rs`, `filter_dialogs.rs`.

| Dialog | Status | Evidence / what is missing |
|---|---|---|
| Task Information: General (name, duration, estimated, % complete, priority, start, finish, mode, inactive, hide bar, rollup) | Done | `dialogs.rs` General tab: editable Start and Finish (typed dates set SNET/FNET, or move a manual task) and the Estimated box (`apply_task`). Corrected 2026-12-18: Start and Finish were read-only and there was no Estimated box |
| Task Information: Predecessors (type, lag, ID) | Done | plus Successors tab (extra) |
| Task Information: Resources (units, cost, Assignment Information link) | Done | |
| Task Information: Advanced (constraint, deadline, task type, effort driven, calendar, ignore resource calendars, WBS, earned value method, mark as milestone) | Done | `dialogs.rs` Advanced adds Earned Value Method and Mark Task as Milestone (`marked_milestone`) |
| Task Information: Notes | Partial | Plain text; MSP notes are rich text with objects |
| Task Information: Custom Fields tab | Done | `dialogs.rs` "Custom Fields" tab (`custom_rows`) |
| Resource Information: General (name, email, initials, group, code, type, material label, generic, budget, inactive, booking type, availability table, Change Working Time) | Done | `dialogs.rs` General: Material label, Generic, Inactive, Booking type (`ResourceForm`); own working week `Resource.week` via `dialogs/calendar.rs` |
| Resource Information: Costs (rate tables A to E with effective dates, cost accrual) | Done | `dialogs/rates.rs` |
| Resource Information: Notes | Done | |
| Resource Information: Custom Fields | Done | `dialogs.rs` tabs General, Costs, Notes, Custom Fields (`Resource.custom`) |
| Assignment Information: General (work, units, contour, start, finish, cost rate table, cost) | Partial | `dialogs/assignment.rs`: work, units, contour, delay, rate table, overtime. Missing: assignment booking type; Start/Finish are the task's, read only |
| Assignment Information: Tracking (actual work, actual start/finish, % work complete) | Partial | `dialogs/assignment.rs` Tracking: actual work, actual cost, remaining, % work complete. Missing: per-assignment actual start/finish (the task's are shown read only) |
| Assignment Information: Notes | Done | `dialogs/assignment.rs` Notes tab (`Task::assignment_notes`) |
| Project Information (plus Statistics) | Done | see section 5 |
| Change Working Time: calendars, create new, base on, exceptions, work weeks | Done | `dialogs/calendar.rs`: recurring exceptions (`ExceptionRecurrence`, `RecurrencePattern`), dated work weeks (`week_slot`), a resource's own working week |
| Change Working Time: Options (default start/end time, hours per day/week, days per month) | Done | On Options > Schedule (`project_options.rs` default start/end time, `minutes_per_day`, per week, days per month), wired into duration parsing and display by the integration pass. No Options button inside Change Working Time |
| Options (all pages) | Partial | see section 9 |
| Level Resources / Leveling Options | Done | `dialogs/leveling.rs` incl. "Level resources with the proposed booking type" (`LevelingOptions.level_proposed`); Automatic leveling on Options > Calculation |
| Clear Leveling | Done | |
| Set Baseline / Clear Baseline | Done | |
| Update Project | Done | |
| Update Tasks | Done | `dialogs/tracking.rs` (`UpdateTasksDialog`) |
| Move Project | Done | `dialogs/tracking.rs` (`MoveProjectDialog`) |
| Organizer (views, reports, modules, tables, filters, calendars, maps, fields, groups, between files and Global.MPT) | Done | `aop-core/src/organizer.rs` (Views, Reports, Macros, Tables, Filters, Calendars, Groups, Fields), `dialogs/organizer.rs` against any plan or `Global.aprj`. No Maps tab |
| Custom Fields (rename, lookup, formula, graphical indicators, summary/assignment calc, values to display) | Partial | `dialogs/fields.rs` for tasks and resources (Task/Resource switch). No assignment-row calculation option |
| Outline Codes (Outline Code1 to 10, mask, lookup table) | Done | `dialogs/codes.rs`, `outline_code.rs` (task and resource) |
| WBS Code Definition | Done | |
| Filter Definition / More Filters | Done | `filter_dialogs.rs` |
| Group Definition / More Groups | Done | `filter_dialogs.rs` |
| Sort By (three keys, renumber permanently) | Done | `dialogs/sorting.rs SortByDialog`, `renumber_by` |
| Table Definition / More Tables | Done | `dialogs/tables.rs` (column align, wrap, lock first column); lock first column holds the first column in place when the table scrolls (`grid.rs frozen`) |
| View Definition / More Views (single and combination) | Done | `dialogs/tables.rs` View Definition (show in menu, highlight filter); combinations from `ViewDefinition::details` (`views/forms.rs`) |
| Bar Styles | Done | see section 7 |
| Text Styles | Done | see section 7 |
| Gridlines | Done | `dialogs/gridlines.rs` |
| Layout | Done | `dialogs.rs fn layout` |
| Timescale | Done | `dialogs/timescale.rs` |
| Field Settings (title, alignment, width, wrap) | Done | `taskdialogs.rs` |
| Page Setup | Done | `dialogs/page_setup.rs`, `pdf.rs PageSetup`: Page (scaling, first page number), Margins and borders, Header/Footer, Legend, View; kept per view and saved with the plan |
| Print | Done | `backstage.rs print_page` (printer, copies, pages, dates, paper, orientation, margins); prints every view: Gantt, sheets, usage, Network Diagram, Calendar and reports |
| Insert Project (subproject) | Done | `aop-core/src/subproject.rs` linked or copied, Read only, refresh on open, save back on save, expand reloads |
| Share Resources (resource pool) | Done | `dialogs/pool.rs ShareResourcesDialog`, `aop-core/src/pool.rs`; Update and Refresh pool, refresh on open |
| Compare Project Versions | Done | `dialogs/compare.rs CompareProjectsDialog` over `compare.rs`. Paths are typed (no native file picker) |
| Task Inspector pane | Partial | `Dialog::FixIssue` and `issues.rs` |
| Spelling | Done | |
| AutoCorrect | Done | `dialogs/autocorrect.rs`, Options > Proofing; applied to task and resource names |
| Recurring Task Information | Done | |
| Assign Resources | Partial | no Graphs, no filter or availability options |
| Find / Replace | Done | |
| Go To | Done | `dialogs/tracking.rs GoToDialog` (F5, by ID or date) |
| Macros / Record Macro | Done | own language, View Macros dialog (`macros/manager.rs`); VBA Missing |
| Customize Ribbon, Quick Access Toolbar | Partial | Quick Access Toolbar fully customisable (`Dialog::CustomizeQat`). Customize Ribbon only collapses the ribbon; `backstage.rs` says adding and removing ribbon commands "is not available in this build" |
| Paste Special | Partial | `dialogs/clipboard_special.rs`: Project data or text; Copy Picture. Missing: Paste Link (OLE), paste as picture |
| Hyperlink (insert/edit) | Done | `dialogs/hyperlink.rs`, `Task::hyperlink`, `Resource::hyperlink`, Ctrl+K |
| Import/Export Wizard (maps) | Partial | Excel import mapping wizard yes; no saved maps, no export maps |

## 9. Options dialog

`aop-app/src/state.rs OptionsPage` = General, Display, Schedule, Calculation, Proofing, Save, Advanced, Collaborate, Keyboard, CustomizeRibbon, QuickAccess. Schedule (second half), Calculation, Proofing and Advanced (second half) are drawn by `aop-app/src/project_options.rs`; the settings are `aop-core/src/parity.rs ProjectOptions`, saved with the plan.

| MSP page / setting | Status | Evidence / what is missing |
|---|---|---|
| General: user name, theme, default view, date format | Done | user name, company, theme, date format |
| Display: calendar type, currency options (symbol, placement, decimals, currency code) | Partial | symbol only |
| Display: show indicators, entry bar, scroll bars | N/A for native UI | |
| Schedule: week starts on, fiscal year starts in, use starting year | Done | `project_options.rs schedule_page`; `ProjectOptions::{week_starts_on, fiscal_year_starts, fiscal_year_uses_starting_year}` read by the `gantt.rs` timescale and the Calendar view |
| Schedule: default start time, default end time, hours per day/week, days per month | Done | All editable on Options > Schedule (`project_options.rs`), and typed dates take the default start and end time (`aop-core/src/command/arg.rs typed_start/typed_finish`) |
| Schedule: show scheduling messages, show assignment units as percentage or decimal | Done | `ProjectOptions::{show_scheduling_messages, units_as_decimal}`: a conflict message after an edit (`state.rs scheduling_message`), units shown and read through `ProjectOptions::{units_text, parse_units}` |
| Schedule: new tasks created (manual/auto) | Done | "New tasks created as" |
| Schedule: auto scheduled tasks scheduled on project start/current date | Done | `ProjectOptions::new_tasks_on_current_date`, `schedule.rs apply_new_task_start` on insert and in replay |
| Schedule: duration entered in, work entered in (default units) | Done | `ProjectOptions::{duration_entry_unit, work_entry_unit}`, read wherever a duration or work is typed |
| Schedule: default task type, new tasks are effort driven | Done | `project_options.rs`; `schedule.rs apply_new_task_defaults` on insert (integration pass) |
| Schedule: autolink inserted or moved tasks | Done | `ProjectOptions::autolink`; `schedule.rs autolink_into_chain/autolink_out_of_chain` on insert, delete and move (integration pass) |
| Schedule: split in-progress tasks | Done | `ProjectOptions::split_in_progress`, read in `schedule.rs` |
| Schedule: update manually scheduled tasks when editing links | Partial | "Manual tasks ignore their links" |
| Schedule: tasks will always honor their constraint dates | Done | `ProjectOptions::honor_constraints`, read in `schedule.rs`, editable on Options > Schedule |
| Schedule: show tasks have estimated durations, new tasks have estimated durations | Partial | `Task.estimated` exists, no options |
| Schedule: keep task on nearest working day when changing to manual | Done | `ProjectOptions::keep_manual_on_working_day`, `state.rs set_task_mode` via `schedule.rs next_working_moment` |
| Schedule alerts / Task Inspector warnings toggle | Partial | `issues.rs` ignore per task |
| Calculation: Calculate project after each edit (On/Off) | Done | `project_options.rs calculation_page`; `manual_calculation` honoured by every reschedule, Project > Calculate Project (integration pass) |
| Calculation: updating task status updates resource status | Done | `ProjectOptions::task_status_updates_resources`, `schedule.rs spread_status_to_assignments` from `set_percent_complete` |
| Calculation: inserted projects are calculated like summary tasks | Done | `ProjectOptions::inserted_projects_like_summary`; off, `schedule.rs inserted_project_finishes` gives each inserted project its own critical path |
| Calculation: actual costs are always calculated by Project; edits to total actual cost spread to status date | Partial | `ProjectOptions::actual_costs_calculated` shown read-only on Options > Calculation and not read by the engine; no spread-to-status-date option |
| Calculation: default fixed cost accrual | Done | `default_fixed_cost_accrual`, editable on Options > Calculation, applied to new tasks (`schedule.rs`) |
| Calculation: move end of completed parts after status date back / move start of remaining parts before status date forward (and the reverse pair) | Done | All four on Options > Calculation (`project_options.rs`), read by `schedule.rs` |
| Calculation: earned value options (default EV method, baseline for EV) | Done | `default_earned_value_method` (new tasks), `earned_value_baseline` read by `earned_value.rs` |
| Calculation: calculate multiple critical paths | Done | `multiple_critical_paths`, read in `schedule.rs` |
| Calculation: tasks are critical if slack is less than or equal to | Done | `critical_slack_minutes`, near-critical extra |
| Proofing (AutoCorrect, spelling options) | Partial | Proofing page (`project_options.rs proofing_page`) opens AutoCorrect (`dialogs/autocorrect.rs`). No spelling options (ignore uppercase, words with numbers, and so on) |
| Save: format, default location, auto-save, cache | Done | format, location and auto save every N minutes (`backstage.rs opt_save`) |
| Language | Done | Options > Language, editing language (`project_options.rs language_page`): the dictionaries spelling reads (`dictionary.rs in_language`), cached per language |
| Advanced: general (undo levels, show Add New Column, auto add new resources and tasks, default standard/overtime rates) | Partial | Undo levels shown fixed at 60. Default rates applied to new resources (`schedule.rs apply_new_resource_defaults`) but shown read-only (`project_options.rs advanced_page`). No auto-add resources toggle |
| Advanced: project web app, planning wizard | N/A | |
| Advanced: display (recently used count, status bar, windows in taskbar, OLE, indicators) | Done | `settings.rs AdvancedPrefs::{recent_count, show_status_bar, show_indicators}` on Options > Advanced, read by the recent list, `workspace.rs` and `grid.rs`. Windows in taskbar and OLE are N/A here |
| Advanced: link options, cross project linking options (show external successors/predecessors, accept new external data) | Partial | external links shown; no options |
| Advanced: edit options (drag and drop, move selection after enter, ask to update links, edit directly in cell) | Done | `AdvancedPrefs::{drag_and_drop, move_after_enter, ask_update_links, edit_in_cell}`, read by `grid.rs` and the open path (`Dialog::UpdateLinks`) |
| Customize Ribbon | Partial | Collapse the ribbon only; `backstage.rs` says adding and removing ribbon commands "is not available in this build" |
| Quick Access Toolbar | Done | |
| Add-ins, Trust Center (macro settings) | Partial | Macro security (Trust Center macro settings, trusted plans) in `aop-app/src/macros/security.rs`. No add-ins |
| Extra: Keyboard shortcuts, Collaborate | Done (extra) | |

## 10. Views

`aop-app/src/state.rs ViewKind`: GanttChart, TrackingGantt, TaskSheet, TaskUsage, NetworkDiagram, CalendarView, ResourceSheet, ResourceUsage, TeamPlanner, Burndown, Burnup, Velocity, CriticalPath, Report, DetailGantt, LevelingGantt, MultipleBaselinesGantt, BarRollup, MilestoneRollup, ResourceGraph, DescriptiveNetwork, RelationshipDiagram, TaskForm, ResourceForm, TaskEntry, ResourceAllocation. Gantt views draw through `aop-core/src/barstyle.rs` rows per `GanttKind`.

| MSP view | Status | Evidence / what is missing |
|---|---|---|
| Gantt Chart | Done | `gantt.rs`: drag move, resize, progress, Shift-drag link, split pieces, deadlines, manual brackets, externals, drawings |
| Tracking Gantt | Done | `ViewKind::TrackingGantt` |
| Detail Gantt (slack and slippage bars) | Done | `ViewKind::DetailGantt`; `barstyle.rs` rows Slippage and Slack |
| Leveling Gantt (pre-leveled vs leveled, delay bars) | Done | `ViewKind::LevelingGantt`; `barstyle.rs` rows Preleveled Task and Leveling Delay; also in the Details pane (`views/forms.rs Lower::LevelingGantt`) |
| Multiple Baselines Gantt | Done | `barstyle.rs GanttKind::MultipleBaselines` (Baseline, Baseline1, Baseline2 rows) |
| Gantt with Timeline | Done | |
| Bar Rollup, Milestone Rollup, Milestone Date Rollup | Partial | Bar Rollup and Milestone Rollup (`barstyle.rs` Rolled Up rows). No Milestone Date Rollup view |
| Network Diagram | Partial | `views.rs network`: click to select, double click for Task Information, drag box to box to link; Format rows for summary tasks, progress marks, link labels, collapse boxes, link style (`views/view_format.rs`). No Box Styles (field templates per box type), no manual box positions |
| Descriptive Network Diagram | Done | `ViewKind::DescriptiveNetwork`, labelled boxes in `views.rs network` |
| Relationship Diagram | Done | `views/relationship.rs` |
| Calendar | Partial | Drag a bar to reschedule, Month/Week/Custom range, bar text choice, summary toggle, week start from options (`views.rs calendar`, `views/view_format.rs`). No Bar Styles per task type, no timescale settings |
| Task Sheet | Done | |
| Task Usage | Done | Editable Work cells kept per day as Contoured (`usage.rs`, `Task::contoured_work`, integration pass); details Work, Actual Work, Cumulative Work, Overtime Work, Baseline Work, Cost, Actual Cost, Baseline Cost, Overallocation, Remaining Availability |
| Task Form, Task Details Form, Task Name Form | Done | `views/forms.rs TaskFormKind` |
| Task Entry (Gantt plus Task Form combination) | Done | `ViewKind::TaskEntry`, `views/forms.rs` |
| Resource Sheet | Partial | Tables (Entry, Entry - Material, Entry - Work, Cost, Earned Value, Summary, Work, Hyperlink, Usage, and defined ones), 36 fields incl. Ovt. Rate, Cost/Use, Accrue At, Code, Material Label, Generic, Booking Type, inline editing (`views.rs RES_COLUMNS`). No resource custom fields (Text1 and so on) or resource outline codes as columns |
| Resource Usage | Done | Same as Task Usage plus overallocation (`usage.rs`) |
| Resource Graph | Done | `views/resource_graph.rs` (Peak Units, Work, Cumulative Work, Overallocation, Percent Allocation, Remaining Availability, Cost, Cumulative Cost, Work/Unit Availability) |
| Resource Form, Resource Name Form | Done | `views/forms.rs` |
| Resource Allocation (Resource Usage plus Leveling Gantt) | Done | `ViewKind::ResourceAllocation`; Leveling Gantt in the Details pane (integration pass) |
| Team Planner | Partial | Drag to reassign or reschedule, drop on the unassigned band, Prevent Overallocations (`views.rs team_planner_drop`, `view_format.rs`). No timescale header, no Task Path |
| Timeline (as its own view, multiple bars, callouts) | Partial | Band with per-task membership, callouts, up to five timeline bars (`Task.timeline_bar`) and its own format (`gantt/timeline.rs`, `view/timeline.rs`, `dialogs/timeline_format.rs`). Not a view of its own |
| Task Board / Backlog / Sprint views | N/A | subscription-only agile |
| Reports (dashboard host) | Done | `ViewKind::Report` |
| Extra: Burndown, Burnup, Velocity, Critical Path page | Done (extra) | |
| Combination views in general (top/bottom pane) | Partial | Details pane split (`panes.rs`, `views/forms.rs`); View Definition combinations applied (`dialogs/tables.rs`). The bottom pane shows only the forms and the Leveling Gantt, not any view (no Task Usage or Resource Graph below) |

## 11. Tables

MSP has named tables per view (columns plus settings). Alterion now has the same: `aop-core/src/tables.rs` (`TableLibrary`, built-in task and resource tables, `TableDefinition` with column align/wrap and lock first column, `ViewDefinition`), applied and edited from `aop-app/src/dialogs/tables.rs` (More Tables, Table Definition, More Views, View Definition). Column picker sources: `aop-core/src/fields.rs Field` and `aop-app/src/taskfields.rs TaskField`.

| MSP table | Status | What is missing |
|---|---|---|
| Entry (task) | Done | default column set |
| Cost | Done | `tables.rs` built-in (incl. Fixed Cost Accrual, Remaining Cost) |
| Work | Done | `tables.rs` built-in (Overtime Work now a field) |
| Schedule | Done | `tables.rs` built-in (Early Start/Finish fields added) |
| Tracking | Done | `tables.rs` built-in |
| Variance | Done | `tables.rs` built-in |
| Summary | Done | `tables.rs` built-in |
| Usage | Done | `tables.rs` built-in |
| Baseline | Done | `tables.rs` built-in |
| Earned Value, EV Cost Indicators, EV Schedule Indicators | Done | `tables.rs` built-ins |
| Constraint Dates | Done | `tables.rs` built-in |
| Delay | Done | `tables.rs` built-in |
| Export | Done | `tables.rs` built-in |
| Hyperlink | Done | `tables.rs` built-in; `Field::Hyperlink` |
| Rollup Table | Done | `tables.rs` built-in; `Field::Rollup` |
| Resource tables (Entry, Cost, Work, Usage, Summary, Earned Value, Hyperlink, Entry - Material, Entry - Work) | Done | `tables.rs built_in_resource_tables`, drawn on the Resource Sheet (`dialogs/tables.rs applied_resource_table`) |
| Table Definition dialog / Organizer | Done | `dialogs/tables.rs` (More Tables, Table Definition align, header wrap, lock first column, drawn by `grid.rs frozen`); Organizer in `dialogs/organizer.rs` |
| Missing task fields frequently used in tables: Unique ID, Type (as task field label), Remaining Cost, Overtime Work, Actual Overtime Work, Overtime Cost, Contact, Created, Hyperlink, Early Start/Finish, Start/Finish Slack, Duration Variance on its own, BCWS/BCWP/ACWP aliases, Assignment fields | Done | All in `fields.rs Field` (BCWS and so on as EV field labels, e.g. "Planned Value (BCWS)"); assignment values on usage lines; `Task::created` stamped on local insert (integration pass) |

## 12. Filters, groups, highlights

| Item | Status | Evidence / what is missing |
|---|---|---|
| Task filters: All, Active, Completed, Critical, Date Range, In Progress, Incomplete, Late, Milestones, Summary, Task Range, Tasks With Deadlines, Tasks With Estimated Durations, Using Resource | Done | `filters.rs BuiltIn` |
| Task filters: Cost Greater Than, Cost Overbudget, Created After, Incomplete, Linked Fields, Should Start By, Should Start/Finish By, Slipped/Late Progress, Slipping Tasks, Tasks With Attachments, Tasks With Fixed Dates, Tasks/Assignments With Overtime, Top Level Tasks, Unstarted, Work Overbudget, Using Resource in Date Range, Late Tasks variants, Manually Scheduled, Inactive, Placeholder tasks | Partial | `filters.rs BuiltIn` has all of them except Linked Fields and the placeholder-task filters |
| Resource filters (Overallocated Resources, Resources Work/Material/Cost, Group, Cost Overbudget, Slipping Assignments, Resources With Attachments) | Done | `filters.rs ResourceFilter` (plus Resource Range), `filter_dialogs.rs`, applied on resource views |
| AutoFilter column dropdowns | Done | `grid.rs` (`autofilter`, `autofilter_ticked`) |
| Highlight filters | Done | |
| Custom filter definition (AND/OR, tests, prompts) | Done | `aop-core/src/filter.rs`, `filter_dialogs.rs` |
| Built-in groups (Complete/Incomplete, Constraint Type, Critical, Duration, Duration then Priority, Milestones, Priority, Priority Keeping Outline, Resource, Status, Auto/Manual) | Partial | 12 in `filters.rs BUILT_IN_GROUPS` (plus Start, Finish), applied via `built_in_group`. No Priority Keeping Outline |
| Resource groups (Assignments Keeping Outline, Resource Type, Standard Rate, Work vs Material) | Partial | `filters.rs ResourceGroup`: Resource Type, Standard Rate, Work vs. Material. No Assignments Keeping Outline |
| Custom group definition, intervals, maintain hierarchy | Partial | Definitions yes (`grouping.rs`). No intervals (bands are exact values) and only one then-by level, per the `grouping.rs` header |

## 13. Scheduling engine and fields

Engine: `aop-core/src/schedule.rs`, `effective.rs`, `assignment.rs`, `calendar.rs`, `cost.rs`, `earned_value.rs`, `baselines.rs`, `update.rs`, `leveling.rs`, `availability.rs`, `parity.rs`.

| Concept | Status | Evidence / what is missing |
|---|---|---|
| Auto vs manual scheduling | Done | `TaskMode` |
| Forward / backward scheduling (schedule from finish) | Done | `ScheduleFrom` |
| Link types FS, SS, FF, SF; lag and lead; percent lag; elapsed lag | Done | `LinkType`, `parity.rs LagFormat` |
| Summary task roll-up, project summary task | Done | |
| Constraints: all 8 types | Done | `model.rs ConstraintType`, `schedule.rs`. Corrected 2026-12-18: SNLT and FNLT did not hold a task back in the forward pass; now tested with ALAP, SF links and scheduling from the finish (`schedule.rs option_tests`) |
| Honor constraints over links toggle | Done | `ProjectOptions::honor_constraints`, `schedule.rs` |
| Deadlines with negative slack and indicator | Done | |
| Task calendars, ignore resource calendars, resource calendars | Done | `Task.calendar`, `ignore_resource_calendars`, `Resource.base_calendar` |
| Elapsed durations (ed, eh) | Done | `Task.elapsed_duration`, `duration.rs` |
| Estimated durations (?) | Done | `Task.estimated` |
| Task types (fixed units, work, duration), rule of three | Done | `parity.rs TaskType`, `assignment.rs set_duration/set_units/set_work` |
| Effort driven | Done | `assignment.rs is_effort_driven` |
| Work contours (flat to back loaded, contoured) | Done | 9 contours; Contoured from typed usage cells (`Task::contoured_work`, `assignment.rs`, `cost.rs`) |
| Splits (manual, leveling) | Done | |
| Inactive tasks | Done | |
| Recurring tasks | Done | |
| Total slack, free slack, late start/finish | Done | `compute_slack` |
| Critical path, critical slack threshold, near-critical | Done | `critical_slack_threshold`, `near_critical_slack_minutes` |
| Multiple critical paths | Done | `multiple_critical_paths`, `schedule.rs` |
| Driving predecessors / task path | Done | Task Path highlighting (`aop-core/src/barstyle/path.rs`, `views/gantt_format.rs`) |
| Resources: work, material, cost; max units; availability periods | Done | `ResourceKind`, `availability.rs` |
| Generic resources, booking type (proposed/committed), material label | Done | `Resource::{generic, booking, material_label}`, on Resource Information and Resource Sheet; leveling leaves proposed bookings alone unless asked |
| Rate tables A to E with effective dates | Done | `rate_tables`, `cost.rs rate_at` |
| Standard, overtime, per-use costs; overtime work | Done | `cost.rs`, `Assignment.overtime_work_minutes` |
| Cost accrual (start, prorated, end) for resources and fixed cost | Done | `AccrueAt` |
| Budget resources and budget cost/work | Done | `Resource.budget`, `cost.rs budget_cost` |
| Fixed cost | Done | |
| Actuals: actual start/finish, actual work, actual cost, actual/remaining duration, remaining work | Done | `Task` fields |
| Assignment-level actuals (actual work per assignment, timephased actuals) | Partial | Assignment Information Tracking (`dialogs/assignment.rs`: actual work, cost, remaining, % work complete). No timephased actual entry (only Work cells are editable in usage, `usage.rs Detail::is_editable`) |
| % Complete vs % Work Complete vs Physical % Complete | Done | `percent_complete`, `percent_work_complete`, `physical_percent_complete` |
| Status date, Update Project, reschedule uncompleted work | Done | `update.rs` |
| Move completed/remaining parts around status date (4 options) | Done | all four, `schedule.rs` |
| Earned value: PV/BCWS, EV/BCWP, AC/ACWP, CV, SV, CV%, SV%, CPI, SPI, EAC, BAC, VAC, TCPI | Done | `Field::PlannedValue..Tcpi`, `earned_value.rs` |
| EV method per task (% complete or physical) | Done | `Task.earned_value_method`, on Task Information Advanced (`dialogs.rs`) |
| EV baseline choice (Baseline 0 to 10) | Done | `ProjectOptions::earned_value_baseline`, `earned_value.rs` |
| Baselines 0 to 10 with variance fields | Done | `BASELINE_COUNT = 11`, `BaselineColumn` |
| Interim plans Start1..10 / Finish1..10 | Done | `INTERIM_COUNT = 10`, `set_interim` |
| Assignment baselines, timephased baseline | Partial | task baseline only; baseline work curve in usage is task level |
| Custom fields: Text 30, Number 20, Flag 20, Date 10, Duration 10, Cost 10, Start 10, Finish 10 | Done | `custom.rs`; task and resource fields each have their own definitions (`Project.custom_fields`, `resource_custom_fields`) |
| Custom field formulas (MSP function library) | Done | `formula.rs` (maths, string, date, project date functions) |
| Graphical indicators, lookup tables, summary rollup | Done | `custom.rs Indicator/LookupValue/Rollup` |
| Outline codes 1 to 10 with masks and lookup | Done | |
| WBS codes with masks, renumber | Done | |
| Priority 0 to 1000, Do Not Level at 1000 | Done | `parity.rs MAX_PRIORITY` |
| Leveling: order (ID only, Standard, Priority Standard), basis, range, within slack, splits, individual assignments, manual tasks, clear first, leveling delay, assignment delay | Done | `leveling.rs LevelingOptions` |
| Leveling: automatic mode | Done | `ProjectOptions::automatic_leveling` (Options > Calculation), `schedule.rs` |
| Leveling: proposed booking | Done | `leveling.rs level_proposed`, test `a_proposed_booking_is_levelled_only_when_asked` |
| Hyperlinks on tasks and resources | Done | `Task/Resource::hyperlink`, `dialogs/hyperlink.rs` (insert, edit, follow) |
| Hide task bar, rollup to summary | Done | `Task::{hide_bar, rollup}` drawn in `gantt.rs`, on Task Information |
| PERT three-point estimates (old MSP PERT Analysis add-in) | Done (extra) | `pert.rs`, `pert_risk.rs` |
| Calculation mode manual | Done | `manual_calculation`, Calculate Project (integration pass wires every reschedule) |
| Undo multi-level | Done | `history.rs`, Options undo levels |

## 14. Import / export formats summary

| Format | Read | Write |
|---|---|---|
| Native (.aprj) | Done | Done |
| .mpp | Done (Project's tables; views and formatting from files this program wrote, via `mpp_extras.rs`) | Done (tables plus the `/AlterionPlan` stream for views, formatting, field names, hyperlinks) |
| MSPDI .xml | Done | Done (TimephasedData written, `mspdi_write.rs`) |
| .mpt template | Done (`persist.rs IMPORTED_EXTENSIONS`) | Done (Save as Template, `backstage.rs Format::Template`) |
| .mpx | Done (`persist/mpx.rs`) | n/a (MSP cannot write it either) |
| Excel .xlsx/.xls/.ods | Done (File > Open runs the mapping wizard) | Done (.xlsx) |
| CSV / TXT | Done (sheet wizard, `persist.rs`) | Done (CSV) |
| PDF | n/a | Done |
| XPS | n/a | Done (`xps.rs`, from the PDF's pages) |
| HTML web page | n/a | Done (extra; MSP dropped HTML) |
| Outlook tasks | Done (`outlook.rs`: .ics, .vcs, Outlook CSV) | n/a |
| Visio / Excel visual reports | n/a | Partial (Excel pivot-ready tables and charts, any period, `visual_reports.rs`; no Visio) |
| Copy Picture to clipboard/image | n/a | Partial (`dialogs/clipboard_special.rs`: table rows as SVG, no chart) |

## 15. Collaboration

| MSP feature | Status | Evidence |
|---|---|---|
| Save to SharePoint, sync task list, Project Online publish, timesheets, resource engagements | N/A | |
| Share via email | N/A | |
| Alterion equivalent: cloud sign-in, sync, pull, server check, version history and restore, share links, live co-editing with cursors | Done (extra) | `aop-app/src/cloud/`, `collaborate.rs`, `cursors.rs`, `versions.rs`, `aop-collaborate` crate |
| Master project / shared resource pool across files | Done | `aop-core/src/pool.rs` (share, update, refresh on open), `aop-core/src/subproject.rs` linked inserts (read only, refresh on open, save back, expand reloads), `dialogs/pool.rs` |

## 16. Help tab and misc

| Item | Status |
|---|---|
| Help, About | Done |
| Contact Support, Feedback, Show Training, What's New | Partial (What's New and Feedback in Help > More, `workspace/windows.rs help_menu`; no Contact Support or Show Training) |
| Accessibility (screen reader) | Partial (AccessKit roles and names on task rows, cells, dialogs, the chart and the Timeline; the shell's ribbon, buttons and inputs still need roles) |
| Status bar: new tasks mode indicator, view shortcuts, zoom slider | Partial (status bar exists in `workspace.rs`; not audited field by field) |

---

## Counts

Counted over the status cells of every table above (rows marked N/A, "Done (extra)" items beyond MSP, and the import/export grid in section 14 are excluded; section 14 duplicates rows from section 1):

- **Done: 288** (277 earlier on 2026-12-19, 258 on 2026-12-18, 258 on 2026-12-15, 135 in the first audit)
- **Partial: 56** (57 earlier on 2026-12-19, 69 on 2026-12-18, 68 on 2026-12-15, 84 in the first audit)
- **Missing: 0** (10 earlier on 2026-12-19, 17 on 2026-12-18, 18 on 2026-12-15, 125 in the first audit)
- Not counted: 6 "Done (extra)" features MSP lacks, 11 N/A rows.

Recounted 2026-12-15 after packages P1 to P12 and the integration pass. Of the 344 counted rows, 150 changed status: 84 Missing to Done, 41 Partial to Done, 23 Missing to Partial, and 2 Done to Partial. Those two were downgraded because a closer read found a gap: Customize Ribbon cannot add or remove commands. Reading: the user-facing surface the first audit flagged has largely landed. Named tables, view and table definitions, Bar Styles, Timescale, Gridlines and Progress Lines, the Gantt variants, forms and the Details pane, Organizer, resource pool and linked subprojects, the report designer and compare, tracking dialogs, and the options pages that drive the engine are all in place. What remains Partial is mostly depth inside surfaces that exist: the bottom pane cannot hold any view, the Network Diagram has no Box Styles, the Calendar and Timeline have little formatting, Print does not cover every view, and .mpp formatting does not round-trip. The 18 Missing rows are low-value Options switches, XPS, password-protected save, New from existing project, Outlook import, Visual Reports, the Best Practice Analyzer, proposed-booking leveling and screen reader support.

Recounted 2026-12-18 after the re-audit. The totals hide movement in both directions: nine rows that said Done were found to be Partial (see the corrections below), while seven Partial rows became Done and one Missing row became Partial through the fixes of the same pass.

Recounted 2026-12-19 after the second pass. Nineteen rows moved to Done and seven Missing rows left Missing: .mpp read and write now carry views, formatting, field definitions and hyperlinks in a stream of their own (`mpp_extras.rs`); File > Open of a workbook runs the mapping wizard; Print covers the Network Diagram, Calendar and reports; the Details pane holds any single-pane view; Add Details, lock first column, the Custom Fields Task/Resource switch and Text Styles on headings and bar text are drawn; New from existing project, password-protected save, Import Outlook Tasks, Visual Reports, the Best Practice Analyzer and proposed-booking leveling exist; the Timeline has a Format dialog with callouts; and the parts the app draws itself carry screen reader roles. The ten Missing rows left are XPS and Options switches. The Format tab now shows Bar Styles, Gantt Chart Style and Drawings only on views with a chart (`ribbon.rs format_tab`, with `web_export.rs` marking those groups `"when": "chart"` in `web/ribbon.json`).

Recounted 2026-12-19 after the third pass. Eleven rows moved to Done and none is left Missing: Save As XPS writes the PDF's own pages as XPS with the font embedded (`xps.rs`), which also completes the Export row; the nine Options rows and Language now have switches that change what the application does (`ProjectOptions` for the plan's, `settings.rs AdvancedPrefs` for the application's). Timeline gained several bars and Copy Timeline, and Visual Reports gained any period plus Cash Flow and Resource Work charts, but the Timeline rows stay Partial for what is still missing (Timeline as its own view; Insert Task, Existing Tasks and Pan and Zoom on the format tab), and Visio stays out of reach. New from existing project on a protected plan now opens the copy after the password.

## Re-audit 2026-12-18

Every Done claim was checked against the code that implements it. These were wrong, that is marked Done when the code did not do what the row said:

| Row | What the code really did | Now |
|---|---|---|
| Task > Editing > Clear | No Clear Contents; Clear All left the cell contents; "Clear constraint" ran Respect Links, which switched manual tasks to automatic | Fixed: `dialogs/clipboard_special.rs`, `aop-core/src/grouping.rs clear_contents` |
| Task > Properties > Notes | Opened Task Information on the General tab | Fixed: `state.rs open_task_notes` |
| Task > Schedule > Respect Links | Forced the task to Auto, As Soon As Possible and cleared its constraint | Fixed: `aop-core/src/schedule.rs respect_links` keeps it manual |
| Task > Tasks > Mode > As Soon As Possible | Ran Respect Links | Fixed: now Clear Constraint (`state.rs clear_constraints`) |
| Resource > Level > Next Overallocation | Always went to the first overallocation, switched to the Resource Sheet, never stepped | Fixed: `aop-core/src/availability.rs next_overallocated_row` |
| Constraints: all 8 types | Start No Later Than and Finish No Later Than never held a task back in the forward pass | Fixed with tests: `schedule.rs` forward pass, `option_tests` |
| Task Information General | Start and Finish read-only, no Estimated box | Fixed: `dialogs.rs apply_task` |
| View > Zoom Entire Project / Selected Tasks | Selected Tasks only re-selected the row; Entire Project only picked a unit | Fixed: `state.rs zoom_to_fit/zoom_to_selection/fit_zoom`, `workspace.rs` |
| View > Outline > Hide Subtasks | Not on the menu (the action existed) | Fixed: `dialogs/sorting.rs outline_menu` |
| View > Macros: View Macros, Pause | Neither existed; only Record and run-by-name | Fixed: `macros/manager.rs`, `state.rs toggle_recording_pause` |
| Report > Other > Project statistics | Opened File > Info | Fixed: Project Statistics dialog (`dialogs.rs project_statistics`, `aop-core/src/baselines.rs statistics`) |
| Format > Text Styles | Styles lived only in memory, Row and Column headings are not drawn with their style, bar text ignores the styles | Partial: now saved with the plan (`views/persisted.rs text_styles`); drawing gaps remain |
| Open .xlsx/.xls/.ods | File > Open guesses the heading row; the mapping wizard runs only from File > Import | Partial, unchanged |
| Table Definition: lock first column | Stored, never read by any renderer; the resource sheet also ignores align title and header wrap | Partial, unchanged |
| Usage Format: Add Details dialog | No dialog; only the detail strip above the grid | Partial, unchanged |
| Project > Custom Fields | Section 5 said Done while section 8 said Partial: there is no Task/Resource switch | Partial, unchanged |
| Info: keywords "read and written by MSPDI" | MSPDI has no Keywords element; keywords live in the native file only | Wording fixed; Category now goes through MSPDI |
| Filters "in `filters.rs`" | Built-in task filters live in `aop-core/src/view/filter.rs`; Late Tasks and Tasks With Attachments are approximations | Wording only |

Not claimed wrong but untested before this pass: start-to-finish links and scheduling from the project finish (both now tested). Baselines 4 to 9 got tests of their own on 2026-12-19 (`baselines.rs baselines_four_to_nine_each_hold_their_own_snapshot`, `baselines_four_to_nine_survive_mspdi`).

Also done in this pass, beyond the corrections: Project Information (finish date when scheduling from the finish via `schedule.rs set_project_finish`, current date, priority, Advanced Properties with category, comments and hyperlink base), default start and end time applied to typed dates (`command/arg.rs typed_start/typed_finish`), auto save every N minutes, the timescale dropdown from Hours to Years, Assign Resources units, cost and Replace with, and Print of the view on screen including Task Usage and Resource Usage (`pdf.rs usage_pages`).

## Still Partial or Missing after the integration pass

Every row above whose status is Partial or Missing, by section, with the short reason. This list was written on 2026-12-15 and is kept as it was; the status cells above are current, and the 2026-12-19 recount in Counts says what has since moved.

**1. File tab**
- Missing: New from existing project.
- Partial: New from Excel workbook. Done through the import wizard (SharePoint is N/A).
- Partial: Open .mpp. No views, tables or bar/text formatting are read.
- Partial: Save As .mpp. Hyperlinks, custom field names and lookups, formatting and views are not written.
- Missing: Save As XPS.
- Missing: password protection on save.
- Partial: Print any view. Gantt, sheet and usage views print; Network Diagram, Calendar and reports do not.
- Partial: Open .xlsx/.xls/.ods. File > Open skips the mapping wizard (Import has it).
- Partial: Export. No XPS.
- Partial: Options. See section 9.

**2. Task tab**
- Partial: Paste Special. No Paste Link, no paste as picture.
- Partial: Copy Picture. Table rows only, with no chart and no to-file or for-printer options.
- Partial: Inspect. Warnings and fixes exist, but there is no Task Inspector pane.
- Partial: Insert Blank Row. Not available.
- Missing: Import Outlook Tasks.

**3. Resource tab**
- Partial: Assign Resources. No Graphs, no filter or availability options.

**4. Report tab**
- Partial: Report design. No images or shapes, and the built-in reports cannot be edited.
- Missing: Best Practice Analyzer, Getting Started.
- Partial: Custom / Recent reports. No Recent list.
- Missing: Visual Reports.

**5. Project tab**
- Partial: Custom Fields. Task fields only; no Task/Resource switch.

**6. View tab**
- Partial: Group By. No group intervals.
- Partial: Details pane. It holds only forms and the Leveling Gantt, not any view.
- Partial: Window commands. A second window has a table and chart only, with no ribbon.
- Partial: Macros. View Macros, Record, Pause and security; no VBA editor.

**7. Format tab**
- Partial: Text Styles. Saved with the plan, but Row and Column headings are not drawn with their style and bar text ignores the styles.
- Partial: Usage Details. No Add Details dialog.
- Partial: Align / Wrap Text. No ribbon align buttons, no cell-text wrap.
- Partial: Column Settings. No Display Hidden Columns, no cell wrap.
- Partial: Network Diagram Format. No Box Styles, no manual box positions.
- Partial: Calendar Format. No Bar Styles per task type, no Timescale.
- Partial: Team Planner Format. No Show Unassigned toggle, no Task Path.
- Partial: Resource Sheet Format. No Text Styles, Gridlines or Insert Column on the sheet.
- Partial: Timeline Format. No callouts, no extra timeline bars, no date format, no text styles, no Copy Timeline.
- Partial: Report Design tools. No images, free placement or styling.

**8. Dialogs**
- Partial: Task Information Notes. Plain text only.
- Partial: Assignment Information General. No booking type; Start and Finish are the task's.
- Partial: Assignment Information Tracking. No per-assignment actual start or finish.
- Partial: Table Definition. Lock first column is stored but not drawn.
- Partial: Options. See section 9.
- Partial: Leveling Options. No "level with proposed booking type".
- Partial: Custom Fields dialog. Tasks only, and no assignment-row calculation.
- Partial: Print. Not Network Diagram, Calendar or reports.
- Partial: Task Inspector pane. Fix Issue dialog only.
- Partial: Assign Resources. No Graphs.
- Partial: Customize Ribbon, Quick Access Toolbar. Ribbon commands cannot be added or removed.
- Partial: Paste Special. No Paste Link or picture.
- Partial: Import/Export Wizard. No saved maps, no export maps.

**9. Options dialog**
- Partial: currency options. Symbol only.
- Missing: show scheduling messages, assignment units as percentage or decimal.
- Missing: new auto-scheduled tasks start on the project start or the current date.
- Missing: duration entered in, work entered in.
- Partial: update manually scheduled tasks when editing links. Fixed behaviour, no option.
- Partial: estimated durations options. No options.
- Missing: keep task on nearest working day when changing to manual.
- Partial: schedule alerts toggle. Ignore is per task only.
- Missing: updating task status updates resource status.
- Missing: inserted projects are calculated like summary tasks.
- Partial: actual costs always calculated. Shown read-only and not read by the engine.
- Partial: Proofing. No spelling options.
- Missing: Language.
- Partial: Advanced general. Undo levels and default rates are read-only; no auto-add toggle.
- Missing: Advanced display options.
- Partial: cross-project link options. No options.
- Missing: Advanced edit options.
- Partial: Customize Ribbon. Collapse only.
- Partial: Add-ins, Trust Center. Macro security yes; no add-ins.

**10. Views**
- Partial: Bar Rollup, Milestone Rollup, Milestone Date Rollup. No Milestone Date Rollup.
- Partial: Network Diagram. No Box Styles, no manual positions.
- Partial: Calendar. No Bar Styles per task type, no timescale settings.
- Partial: Resource Sheet. Resource custom fields and outline codes cannot be columns.
- Partial: Team Planner. No timescale header, no Task Path.
- Partial: Timeline. A band only, with no callouts, no multiple bars and no Copy Timeline.
- Partial: Combination views. The bottom pane cannot hold any view.

**11. Tables**
- Partial: Table Definition dialog. Lock first column is stored but not drawn.

**12. Filters, groups, highlights**
- Partial: extra task filters. No Linked Fields filter, no placeholder-task filters.
- Partial: Built-in groups. No Priority Keeping Outline.
- Partial: Resource groups. No Assignments Keeping Outline.
- Partial: Custom group definition. No intervals, one then-by level.

**13. Scheduling engine and fields**
- Partial: Assignment-level actuals. No timephased actual entry.
- Partial: Assignment baselines, timephased baseline. Task level only.
- Missing: Leveling with proposed booking.

**15. Collaboration**: none.

**16. Help tab and misc**
- Partial: Contact Support, Feedback, Show Training, What's New. No Contact Support or Show Training.
- Missing: Accessibility (screen reader).
- Partial: Status bar. Not audited field by field.

---

## Prioritised gap list as independent work packages

Historical: packages P1 to P12 have landed, and the tables above reflect the state after the integration pass (2026-12-15).

### Ownership rules (read before splitting work)

- `aop-app/src/state.rs` (9892 lines), `ribbon.rs`, `aop-core/src/model.rs` and the `Dialog`/`ViewKind`/`RibbonTab` enums are touched by almost every gap. To keep packages parallel, **Package 0 runs first** and is the only one allowed to edit those files. It adds every enum variant, model field (with serde defaults) and ribbon entry the other packages need, each pointing at a stub function in the package's own new file. After Package 0 merges, those files are frozen until a final integration pass.
- Every other package adds behaviour in its own module with its own `impl AppState { ... }` block (the pattern `aop-app/src/filters.rs` already uses), and its own dialog file under `aop-app/src/dialogs/`.
- `backstage.rs` belongs to the other agent (print/export redesign). Options pages live in it too: Package 5 moves its work to `aop-app/src/project_options.rs` and needs only the one-line dispatch arms, which Package 0 adds.

### Package 0: Scaffolding for everything below (size M, run first)

Owns: `aop-app/src/state.rs`, `aop-app/src/ribbon.rs`, `aop-app/src/workspace.rs`, `aop-app/src/keymap.rs`, `aop-core/src/model.rs`, `aop-core/src/parity.rs`, the dispatch `match` blocks in `aop-app/src/dialogs.rs` (lines ~310 to ~440, ~717 to ~770, ~1150 to ~1210) and `aop-app/src/views.rs` (`ViewHost` dispatch only).

- New `ViewKind` variants: DetailGantt, LevelingGantt, MultipleBaselinesGantt, ResourceGraph, TaskForm, ResourceForm, TaskEntry, ResourceAllocation, DescriptiveNetwork, RelationshipDiagram, BarRollup, MilestoneRollup.
- New `Dialog` variants: UpdateTasks, MoveProject, MoveTasks, SortBy, Tables, TableDefinition, Views, ViewDefinition, Timescale, Gridlines, ProgressLines, Organizer, ShareResources, CompareProjects, NewReport, GoTo, PasteSpecial, Hyperlink, PageSetup (stub for print package).
- Model fields: `Task.hyperlink`, `Task.hide_bar`, `Task.rollup`, `Task.on_timeline`, `Assignment.delay_minutes`, `Assignment.notes`, `Resource.material_label`, `Resource.generic`, `Resource.booking`, `Resource.active`, `Resource.week` (own working week), resource custom values, `CalendarException.recurrence`, dated work weeks, Project options (default task type, effort driven default, autolink, split in progress, honor constraints, multiple critical paths, calc manual, auto leveling, week start, fiscal year, default start/end time, hours per day/week, days per month, default rates, EV method/baseline, actual costs calculated, 4 status-date move options, project priority, subject, manager, keywords).
- Ribbon: replace mislabeled commands (Mark on Track, Move Project, Add to Timeline, Details, Tables, Resource Pool) with entries calling the new stubs.

### Package 1: Named tables, table and view definitions, missing fields (size L)

Owns: new `aop-core/src/tables.rs`, new `aop-app/src/tables.rs`, new `aop-app/src/dialogs/tables.rs`, `aop-core/src/fields.rs`, `aop-app/src/taskfields.rs`, `aop-app/src/grid.rs`.

- Built-in task tables: Entry, Cost, Work, Schedule, Tracking, Variance, Summary, Usage, Baseline, Earned Value, EV Cost Indicators, EV Schedule Indicators, Constraint Dates, Delay, Export, Hyperlink, Rollup Table.
- Built-in resource tables (shared with Package 4 for rendering on the Resource Sheet: this package defines them, Package 4 consumes).
- Table Definition and More Tables dialogs; More Views / View Definition dialog (single and combination definitions; combination rendering is Package 2).
- Missing fields: Unique ID, Remaining Cost, Overtime Work, Actual Overtime Work, Overtime Cost, Early Start/Finish, Start/Finish Slack, Created, Contact, Hyperlink, Fixed Cost Accrual, Earned Value Method, Hide Bar, Rollup.
- Column Wrap Text and align buttons; AutoFilter header dropdowns (grid.rs).

### Package 2: Task and resource tracking dialogs (size M)

Owns: `aop-app/src/dialogs.rs` (Task Information and Resource Information bodies only, not the dispatch), `aop-app/src/dialogs/assignment.rs`, `aop-app/src/dialogs/rates.rs`, new `aop-app/src/dialogs/tracking.rs`, `aop-core/src/update.rs`.

- Update Tasks dialog; real Mark on Track (actuals through status date via `update.rs complete_through`); Move Task (forward/back N days, incomplete parts to status date, when resources available); Move Project dialog (shift constraints, deadlines optionally).
- Task Information: Custom Fields tab, Hide Task Bar, Rollup, Mark as Milestone, Inactive, Earned Value Method.
- Resource Information: material label, generic, inactive, booking type, Custom Fields tab, own working week.
- Assignment Information: delay, Tracking tab, Notes.
- Go To (F5) dialog.

### Package 3: Gantt rendering and Format tab parity (size L)

Owns: `aop-app/src/gantt.rs`, new `aop-core/src/barstyle.rs`, new `aop-app/src/dialogs/barstyles.rs`, new `aop-app/src/dialogs/timescale.rs`, `aop-app/src/chrome.rs` if needed for nothing else.

- Full Bar Styles (shape, pattern, colour, ends, text left/right/top/bottom/inside, Show For conditions, From/To, rows), Format Bar override.
- Timescale dialog: up to three tiers, Hours/Thirds of Months/Half Years/Years units, label formats, count, non-working shading options.
- Gridlines dialog with types and intervals; Layout dialog completion (link style, bar height, date format).
- Progress Lines; Late Tasks and Slippage display; Baseline N picker; Task Path highlighting (expose `schedule.rs` driving chains); Show/Hide Summary Tasks.
- Gantt variants: Detail Gantt, Leveling Gantt, Multiple Baselines Gantt, Bar/Milestone Rollup.
- Timeline: per-task membership (`Task.on_timeline`), callouts, multiple timeline bars, Copy Timeline.

### Package 4: Interactive non-Gantt views (size L)

Owns: `aop-app/src/views.rs` (all bodies except `ViewHost` dispatch), `aop-app/src/usage.rs`, new `aop-app/src/resource_graph.rs`.

- Team Planner: drag to reassign and reschedule, unassigned tasks pane, Prevent Overallocations.
- Network Diagram: drag to link, select and edit, box styles, layout options; Descriptive Network and Relationship Diagram.
- Calendar view: drag to reschedule, week and custom range, bar styles.
- Task/Resource Usage: editable timephased cells (produces Contoured), Add Details (Cumulative Work, Overallocation, Remaining Availability, Overtime, Actual Cost, Baseline Cost), details picker.
- Resource Sheet: all MSP resource columns, render Package 1's resource tables, inline editing for every column.
- Resource Graph view.

### Package 5: Scheduling and calculation options (size M)

Owns: `aop-core/src/schedule.rs`, `aop-core/src/effective.rs`, `aop-core/src/leveling.rs`, `aop-core/src/calendar.rs`, `aop-core/src/earned_value.rs`, `aop-app/src/project_options.rs`, `aop-app/src/settings.rs`, the Change Working Time body in a new `aop-app/src/dialogs/calendar.rs` (moved out of `dialogs.rs` by Package 0 as a stub).

- Behaviour behind the Package 0 option fields: default task type and effort driven, autolink, split in-progress, honor constraints off, multiple critical paths, manual calculation mode with Calculate Project, automatic leveling, editable hours per day/week and days per month, default start/end time, week start and fiscal year, default rates, actual costs calculated vs entered, all four status-date move options, EV baseline choice and default EV method.
- Calendars: recurring exceptions, dated Work Weeks, resource own working week.
- Options pages rendered from `project_options.rs` (Schedule, Calculation, Advanced, Proofing stub).

### Package 6: Combination views and split Details pane (size L)

Owns: `aop-app/src/panes.rs`, new `aop-app/src/forms.rs`.

- Top/bottom split with any view in the Details pane, driven by Package 1's view definitions.
- Task Form, Task Details Form, Task Name Form, Resource Form, Resource Name Form; Task Entry and Resource Allocation combinations.
- View > Details dropdown and Task/Resource > Details buttons call into this.

### Package 7: Reports and comparison (size L)

Owns: `aop-core/src/reports.rs`, `aop-app/src/reporting.rs`, `aop-app/src/charts.rs`, new `aop-app/src/report_designer.rs`, new `aop-app/src/compare_view.rs`.

- Missing built-ins: Cash Flow, Cost Overruns, Earned Value Report, Slipping Tasks, Overallocated Resources (as a report), Best Practice Analyzer (optional).
- New Report (Blank, Chart, Table, Comparison) and report design (field list, chart type, table fields, filters, text boxes, images).
- Compare Projects UI over `aop-core/src/compare.rs`: pick two files, comparison report with legend.

### Package 8: Multi-project, resource pool, Organizer (size L)

Owns: `aop-core/src/subproject.rs`, new `aop-core/src/pool.rs`, new `aop-core/src/organizer.rs`, new `aop-app/src/dialogs/pool.rs`, new `aop-app/src/dialogs/organizer.rs`.

- Share Resources (use own resources, use pool, pool takes precedence), Update and Refresh Resource Pool, pool file open behaviour.
- Linked subprojects: insert linked vs copied, read-only, open/save of inserted files from the master, cross-project link maintenance.
- Organizer: copy views, tables, filters, groups, calendars, reports, macros, fields between plans and a global template.
- Assign Resources: Replace, Graphs.

### Package 9: Editing conveniences (size M)

Owns: `aop-app/src/find_replace.rs`, `aop-app/src/contextmenu.rs`, `aop-app/src/controls.rs` (clipboard parts only), new `aop-app/src/clipboard_special.rs`, new `aop-app/src/sorting.rs`, `aop-app/src/spooler.rs` is excluded (print package).

- Paste Special, Copy Picture, Clear submenu (formats, notes, hyperlinks, entire row), Insert Blank Row.
- Hyperlink insert/edit/follow.
- Sort By dialog with view-only sort plus "permanently renumber" choice (replacing the current reorder in `state.rs sort_tasks` at integration time); Outline Show Level 1 to 9.
- AutoCorrect.
- Resource filters and the missing built-in task filters and groups (`aop-app/src/filters.rs`, `aop-app/src/filter_dialogs.rs`, `aop-core/src/filter.rs`, `aop-core/src/grouping.rs`).

### Package 10: File formats engine (size M, L if .mpp gaps need the parser crate)

Owns: `aop-core/src/mpp.rs`, `aop-core/src/mpp_write.rs`, `aop-core/src/mspdi.rs`, `aop-core/src/mspdi_write.rs`, `aop-core/src/excel.rs`, `aop-core/src/sheet.rs`, `aop-core/src/persist.rs`, `aop-core/src/templates.rs`.

- .mpp read and write of costs, baselines, custom fields, formatting (depends on the external `alterion-mpp-parser`).
- MSPDI TimephasedData write.
- .mpt-equivalent: Save as Template, open template, New from existing project.
- MPX read; CSV/TXT import through the existing sheet wizard; saved import/export maps.
- Optional password-protected save.
- UI entries for these go through Package 11.

### Package 11: Print, Page Setup, export UI (size M, owned by the other agent)

Owns: `aop-app/src/backstage.rs` (print_page, export_page, import_page), `aop-core/src/pdf.rs`, `aop-app/src/spooler.rs`, `aop-app/src/preview.rs`.

- Page Setup: header, footer, legend, view tab, scaling and fit to N pages.
- Print any view (usage, network, calendar, team planner, reports), print preview per view.
- XPS (optional), Visual Reports export (optional), export entries for Package 10 formats, auto-save option.

### Package 12: Window, help and leftovers (size S)

Owns: new `aop-app/src/windows.rs`, `aop-app/src/macros/` (security prompt only).

- New Window, Switch Windows, Arrange All, Hide/Unhide.
- Macro security setting; Help extras (What's New, Feedback).
- Accessibility pass is a separate decision (see `docs/native-parity.md`).

### Order of work

1. Package 0 (M), alone.
2. In parallel, most user-visible first: Package 1 Tables (L), Package 2 Tracking dialogs (M), Package 3 Gantt formatting (L), Package 4 Interactive views (L), Package 6 Combination views (L, needs Package 1's view definitions; can start on forms first).
3. In parallel: Package 5 Options (M), Package 7 Reports (L), Package 9 Editing (M).
4. Package 10 Formats (M/L) and Package 8 Pool/Organizer (L).
5. Package 11 Print/Export (M) continues independently with the other agent.
6. Package 12 (S) any time.
7. Final integration pass: remove superseded code in `state.rs` (old `sort_tasks` reorder, ribbon placeholders), run the suite.

---

## P0 handoff

Package 0 is done. Everything below builds with `cargo build --workspace`, `cargo clippy --workspace --all-targets` reports nothing, and `cargo test --workspace` passes (including the font, icon and persistence tests, and two new tests in `aop-core/src/parity.rs` proving an older plan opens with defaults and schedules identically).

### Rules for every package from here on

- **Frozen shared files** (only the final integration pass edits them): `aop-app/src/state.rs`, `ribbon.rs`, `keymap.rs`, `workspace.rs` (its own code; `workspace/windows.rs` is Package 12's), `extra_dialogs.rs`, `panes.rs` dispatch, the dispatch parts of `dialogs.rs` (the `Form` enum, `build`, `confirm`, `shape`, module list) and of `views.rs` (`ViewHost`, `refresh`, the `render` dispatch, the module list), `backstage.rs` Options dispatch, `macros/cmd.rs` `enum_arg!` lists, `aop-core/src/model.rs`, `parity.rs`, `lib.rs`, and the struct definitions of `CalendarException` and `WorkCalendar` in `calendar.rs`.
- **`main.rs` is off limits**, so every new module is a child of an existing one: dialogs under `aop-app/src/dialogs/`, views under `aop-app/src/views/`, window commands under `aop-app/src/workspace/`, macro security under `aop-app/src/macros/`. The paths below are where each package's "new file" from the list above actually lives.
- **Ribbon menus that will grow take their rows from the owning module**: a `*_menu() -> Vec<MenuOption>` and a `pick_*(state, value, cx)` pair. Add rows there; never in `ribbon.rs`. Every row's glyph must be a name `icons.rs` already has (or one the owning package adds to `icons.rs` through the integration pass).
- **Every new dialog** is a view entity mounted by `extra_dialogs::take_over`. Its starting body is `extra_dialogs::closable(...)` (title, a line, Close). Replace the body freely; keep the struct name and `new(shared, window, cx)`. Use `extra_dialogs::{frame, labelled, note, take_focus}` for the frame.
- **`AppState` gets no new fields.** View state a package needs lives on its own entity (the dialog or view struct it owns) or in a gpui `Global` in its own module (as `extra_dialogs::HostGlobal` does). New `impl AppState` blocks go in the package's own module.
- **Plan edits** follow ARCHITECTURE.md rule 9: `checkpoint_unscripted()` (or `owe_unscripted()` before a method that checkpoints itself) so the change log and collaboration get a patch.
- **Model defaults**: every field P0 added is off, empty or absent by default and skipped when saving at its default, and nothing in the scheduler reads any of them yet. A package that makes the engine read one must keep old plans scheduling identically (the defaults were chosen to say "what the engine does today"; `ProjectOptions::split_in_progress` defaults to on and `autolink` to off on that basis, and must be checked against the engine when Package 5 wires them).
- `Zoom` (in `state.rs`) is frozen. Hours, Thirds of Months, Half Years and Years belong in Package 3's own timescale state, read by `gantt.rs`, not in new `Zoom` variants.
- `Task::created` is never stamped yet: stamping it at insert would differ between collaborating copies when commands replay. Decide the rule in the integration pass.

### Package 1: tables and views

- Owns: `aop-core/src/tables.rs` (`TableLibrary { tables, views }`, `TableDefinition`, `TableColumn`, `ViewDefinition`; stored on `Project::tables`), `aop-app/src/dialogs/tables.rs` (the app-side `tables.rs` of the plan lives here), `aop-core/src/fields.rs`, `aop-app/src/taskfields.rs`, `aop-app/src/grid.rs`.
- Waiting: `Dialog::Tables`, `TableDefinition`, `Views`, `ViewDefinition` (structs `TablesDialog`, `TableDefinitionDialog`, `ViewsDialog`, `ViewDefinitionDialog`); View > Tables menu via `tables_menu()` / `pick_table` (Entry, More Tables); More Views rows in both Other Views menus open `Dialog::Views`.
- Fields for the missing columns: `Task::{hyperlink, hide_bar, rollup, created, contact, marked_milestone}`, `Task::earned_value_method` and `fixed_cost_accrual` (existing), `Assignment::{overtime_work_minutes, delay_minutes}`, `Resource::{material_label, generic, booking, active, custom, hyperlink}`.
- Must not touch: `ribbon.rs`, `state.rs`, `model.rs`, `dialogs.rs` dispatch.

### Package 2: tracking dialogs

- Owns: `aop-app/src/dialogs/tracking.rs`, the Task/Resource Information bodies in `dialogs.rs` (`task_information`, `resource_information`, their forms and apply functions), `dialogs/assignment.rs`, `dialogs/rates.rs`, `aop-core/src/update.rs`.
- Waiting: `Dialog::UpdateTasks`, `MoveProject`, `MoveTasks`, `StatusDate`, `GoTo` (structs `UpdateTasksDialog`, `MoveProjectDialog`, `MoveTasksDialog`, `StatusDateDialog`, `GoToDialog`); `AppState::mark_on_track` (already real: `update_project` with `complete_through` the status date, for the selection, logged as a patch); Mark on Track menu via `mark_on_track_menu()` / `pick_mark_on_track`; Move menu via `move_menu()` / `pick_move` (Move Task row); `Action::UpdateTasks` (unbound), `Action::GoTo` (F5). Project tab Move Project and Status Date now open their own dialogs.
- Fields: `Task::{marked_milestone, hide_bar, rollup, active, earned_value_method, custom}`, `Task::assignment_notes` (assignment notes by resource; `Assignment` stays `Copy`), `Assignment::delay_minutes`, `Resource::{material_label, generic, booking, active, week, custom}`, `Project::{subject, manager, keywords, priority}`.
- Must not touch: the `Form` enum, `build`, `confirm` and `shape` in `dialogs.rs` beyond the Information bodies; to add a field to `TaskForm` or `ResourceForm` is fine (they are the bodies' own structs).

### Package 3: Gantt rendering and Format

- Owns: `aop-app/src/gantt.rs`, `aop-core/src/barstyle.rs` (`BarStyleLibrary { rows }`, `BarStyleRow`; stored on `Project::bar_style_rows`), `aop-app/src/dialogs/barstyles.rs` (moved out of `dialogs.rs` by P0: the existing colour dialog body), `aop-app/src/dialogs/timescale.rs`, `aop-app/src/dialogs/gridlines.rs`, `aop-app/src/views/gantt_format.rs`, `chrome.rs` if needed.
- Waiting: `Dialog::Timescale`, `Gridlines`, `ProgressLines` (structs `TimescaleDialog`, `GridlinesDialog`, `ProgressLinesDialog`); `ViewKind::{DetailGantt, LevelingGantt, MultipleBaselinesGantt, BarRollup, MilestoneRollup}` already render through the Gantt panes (tell them apart in `gantt.rs` by `s.view`; `ViewKind::is_gantt_variant`, `has_chart` includes them); Gridlines menu via `gridlines_menu()` / `pick_gridlines`, Bar Styles Format menu via `bar_format_menu()` / `pick_bar_format` (add Late Tasks, Slippage, Baseline N, Task Path, Summary Tasks rows here); `AppState::add_to_timeline` (Task > Add to Timeline, sets `Task::on_timeline`; the band does not read it yet); View > Zoom > Timescale button.
- Fields: `Task::{on_timeline, hide_bar, rollup, marked_milestone}`, `Project::bar_style_rows`.
- Must not touch: `panes.rs`, `state.rs` (`Zoom` included), `ribbon.rs`.

### Package 4: interactive non-Gantt views

- Owns: `aop-app/src/views.rs` bodies (everything but the dispatch named above), `aop-app/src/usage.rs`, `aop-app/src/views/resource_graph.rs` (`ResourceGraphView`), `aop-app/src/views/relationship.rs` (`RelationshipView`), `aop-app/src/views/view_format.rs`.
- Waiting: `ViewKind::ResourceGraph`, `RelationshipDiagram` (own entities), `DescriptiveNetwork` (drawn by the Network Diagram's `Built::Network` until it has boxes of its own; branch on the view inside `network`); Format tab rows for non-Gantt views via `format_menu(view)` / `pick_format` (the tab shows a group named after the view whenever this returns rows).
- Fields: `Resource::{material_label, generic, booking, active, custom}` for the Resource Sheet columns; Package 1's resource tables in `Project::tables`.
- Must not touch: `ViewHost`'s fields, `new`, `refresh` arms and `render` dispatch; `panes.rs`.

### Package 5: scheduling and calculation options

- Owns: `aop-core/src/{schedule,effective,leveling,calendar,earned_value}.rs` (calendar: not the two struct definitions), `aop-app/src/project_options.rs`, `aop-app/src/settings.rs`, `aop-app/src/dialogs/calendar.rs` (Change Working Time, moved out of `dialogs.rs` by P0 with its form, helpers and import step).
- Waiting: `OptionsPage::Calculation` and `OptionsPage::Proofing` (drawn by `project_options::calculation_page`, `proofing_page`); the Schedule and Advanced pages append `project_options::schedule_page` and `advanced_page`. All four currently show `Project::options` read only; make them editable here (each change through `checkpoint_unscripted` and `reschedule`, as `set_move_remaining_to_status_date` does).
- Fields: `Project::options: ProjectOptions` (`default_task_type`, `new_tasks_effort_driven`, `autolink`, `split_in_progress`, `honor_constraints`, `multiple_critical_paths`, `manual_calculation`, `automatic_leveling`, `week_starts_on`, `fiscal_year_starts`, `fiscal_year_uses_starting_year`, `default_start_time`, `default_end_time`, `minutes_per_day`, `minutes_per_week`, `days_per_month`, `default_standard_rate`, `default_overtime_rate`, `default_fixed_cost_accrual`, `default_earned_value_method`, `earned_value_baseline`, `actual_costs_calculated`, `move_completed_back`, `and_move_remaining_back`, `and_move_completed_forward`; the fourth status-date option stays `Project::move_remaining_to_status_date`), `CalendarException::recurrence: Option<ExceptionRecurrence>`, `WorkCalendar::work_weeks: Vec<WorkWeek>`, `Resource::week`.
- Must not touch: `backstage.rs` (the dispatch arms are in), `model.rs`, `parity.rs`.

### Package 6: combination views and Details

- Owns: `aop-app/src/panes.rs` (the split itself; not the existing view `match` arms P0 extended), `aop-app/src/views/forms.rs` (`FormsView`, `AppState::toggle_details`, `AppState::details_shown`).
- Waiting: `ViewKind::{TaskForm, ResourceForm, TaskEntry, ResourceAllocation}` (drawn by `FormsView` today); Task > Details, Resource > Details and View > Details call `toggle_details` (Task Entry or Resource Form today; make it the split pane here). Package 1's `ViewDefinition::details` names the bottom view of a combination.
- Must not touch: `ribbon.rs`, `state.rs`, `views.rs` dispatch.

### Package 7: reports and comparison

- Owns: `aop-core/src/reports.rs` (now also `ReportLibrary { designs }`, `ReportDesign`; stored on `Project::report_designs`), `aop-app/src/reporting.rs`, `aop-app/src/charts.rs`, `aop-app/src/dialogs/report_designer.rs` (`NewReportDialog`), `aop-app/src/dialogs/compare.rs` (`CompareProjectsDialog`; the plan's `compare_view.rs`).
- Waiting: `Dialog::NewReport`, `Dialog::CompareProjects` (Report tab, new Project group). New built-in reports appear in the Report tab menus by being added to `ReportKind::ALL` in `reporting.rs`, which the ribbon already reads.
- Must not touch: `ribbon.rs`, `model.rs`.

### Package 8: pool, subprojects, Organizer

- Owns: `aop-core/src/subproject.rs` (now also `SubprojectLink`; stored on `Task::subproject`), `aop-core/src/pool.rs` (`PoolLink`; stored on `Project::pool`), `aop-core/src/organizer.rs` (`OrganizerItem` with labels and per-plan counts), `aop-app/src/dialogs/pool.rs` (`ShareResourcesDialog`, `pool_menu()` / `pick_pool`), `aop-app/src/dialogs/organizer.rs` (`OrganizerDialog`).
- Waiting: `Dialog::ShareResources` (Resource > Resource Pool > Share Resources; add Update and Refresh rows to `pool_menu`), `Dialog::Organizer` (Project tab, Insert group). Assign Resources Replace and Graphs are in the Assign Resources body in `dialogs.rs`, which is yours for that body only.
- Must not touch: `ribbon.rs`, `model.rs`, `dialogs.rs` dispatch.

### Package 9: editing conveniences

- Owns: `aop-app/src/find_replace.rs`, `contextmenu.rs`, `controls.rs` clipboard parts, `aop-app/src/dialogs/clipboard_special.rs` (`PasteSpecialDialog`, `paste_menu()` / `pick_paste`, `clear_menu()` / `pick_clear`), `aop-app/src/dialogs/sorting.rs` (`SortByDialog`, `sort_menu()` / `pick_sort`, `outline_menu()` / `pick_outline`), `aop-app/src/dialogs/hyperlink.rs` (`HyperlinkDialog`), `aop-app/src/dialogs/autocorrect.rs` (`AutoCorrectDialog`), `filters.rs`, `filter_dialogs.rs`, `aop-core/src/filter.rs`, `aop-core/src/grouping.rs`.
- Waiting: `Dialog::PasteSpecial` (`Action::PasteSpecial`, Ctrl+Alt+V, and the Paste menu), `Dialog::Hyperlink` (`Action::InsertHyperlink`, Ctrl+K, and Task > Task > Hyperlink), `Dialog::SortBy` (View > Sort > Sort By), `Dialog::AutoCorrect` (Options > Proofing). Add Show Level 1 to 9 to `outline_menu`, Copy Picture to `paste_menu`, the rest of Clear to `clear_menu`. Insert Blank Row has no ribbon row yet: add it in the integration pass or offer it from the context menu you own.
- Fields: `Task::hyperlink`, `Resource::hyperlink` (`Hyperlink { text, address, sub_address }`).
- Must not touch: `ribbon.rs`, `state.rs` (`sort_tasks` is replaced in the integration pass).

### Package 10: file formats

- Owns: `aop-core/src/{mpp,mpp_write,mspdi,mspdi_write,excel,sheet,persist,templates}.rs`.
- Waiting: every new model field above, to read and write: MSPDI `Hyperlink`/`HyperlinkAddress`/`HyperlinkSubAddress`, `HideBar`, `Rollup`, `Milestone`, `Created`, `Contact`, assignment `Delay` and `Notes`, resource `MaterialLabel`, `IsGeneric`, `BookingType`, `IsInactive`, resource `ExtendedAttribute`s, calendar exception recurrence and `WorkWeeks`, project `Subject`, `Manager`, `Keywords`, `Priority` and the option elements (`HonorConstraints`, `MultipleCriticalPaths`, `WeekStartDay`, `FYStartDate`, `DefaultStartTime`, `MinutesPerDay` and so on), which `mspdi_write.rs` writes as constants today.
- Must not touch: `model.rs`, `parity.rs` (fields exist; change them in the integration pass only).

### Package 11: print, Page Setup, export

- Owns: the print, export and import sections of `aop-app/src/backstage.rs`, `aop-core/src/pdf.rs`, `aop-app/src/spooler.rs`, `aop-app/src/preview.rs`, `aop-app/src/dialogs/page_setup.rs` (`PageSetupDialog`).
- Waiting: `Dialog::PageSetup` (Report tab, Export group, Page Setup).
- Must not touch: the Options dispatch in `backstage.rs`.

### Package 12: windows, help, macro security

- Owns: `aop-app/src/workspace/windows.rs` (`window_menu()` / `pick_window`, `help_menu()` / `pick_help`), `aop-app/src/macros/security.rs` (`MacroSecurityDialog`).
- Waiting: View > Window group's Window menu (rows today: Table only, Chart only; add New Window, Switch Windows, Arrange All, Hide, Unhide), Help tab More menu (row today: Keyboard Shortcuts; add What's New, Feedback), `Dialog::MacroSecurity` (View > Macros > Macro Security).
- Must not touch: `workspace.rs` itself, `ribbon.rs`, `macros/cmd.rs`.
