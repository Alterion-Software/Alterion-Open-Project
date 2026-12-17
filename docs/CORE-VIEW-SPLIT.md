# Core and view split

Every calculation behind the views lives in `aop-core` (no gpui), under
`aop_core::view`. The desktop application (`aop-app`) asks the core for a
layout and paints it. A web front end (DuneSpan's PM pages, through the Rust
backend plugin that depends on `aop-core` by path) asks the same functions,
or the single entry point `aop_core::view::scene`, and gets the same numbers
as JSON. `docs/VIEW-API.md` describes the JSON.

## What moved

| Core module | What it holds | Came from (aop-app) |
| --- | --- | --- |
| `view::scale` | Row height, header and tier heights, `Scale` (date to x and back, working-time x), start of week, chart range and width, `bar_edges` (a task's bar from its dates, Round Bars) | `gantt.rs` |
| `view::window` | `RowWindow`, `SpanWindow`: which rows and which stretch of x a pane shows, content height, scroll limits | `viewport.rs` |
| `view::links` | Bar boxes per task, the link index (which arrow crosses which row), elbow routing (`elbow_route`, `arrow_path`), straight links, arrow heads | `gantt.rs` |
| `view::gantt` | `build_layout` (tiers and ticks, nonworking days, today, bar boxes, link index, effective bar style rows, Task Path roles), `styled_bar` (every bar style row of a task placed: segments, ends, rolled-up subtasks, split pieces, drag ghosts, labels and their placement), `bar_marks` (baseline, slack, slippage, deadline), `bar_accent` (Task Path and Late Tasks colours), `end_outline`, `summary_outline`, `fit_label`, `timescale_for`, and `scene` (the whole chart as data: rows, tiers with fitted labels, nonworking spans, bars, marks, links with the critical flag, date lines, progress lines) | `gantt.rs` |
| `view::timeline` | The Timeline strip: entries, lane packing, label placement (inside or callout), tick step and labels, hit testing | `gantt/timeline.rs` |
| `view::rows` | Rows a task view shows: outline with collapsed summaries, Hide Summary Tasks, the quick filter, applied filters, Sort By, group bands with restated totals, `RowLayout` (line, y, outline level) | `state.rs` (`visible_rows`, `layout_rows`, `restate_bands`), `filters.rs` (`advanced_filter_rows`) |
| `view::filter` | `TaskFilter`, the built-in task filters, `Params`, `FilterKind::passes`, `ActiveFilter`, built-in groups, resource filters and groups, `resource_lines` | `filters.rs`, `state.rs` |
| `view::usage` | Timephased usage (`Phasing`), details, column labels and widths, cell text, Task Usage and Resource Usage lines, booking cost and work, `usage_scene` | `usage.rs`, `views.rs` |
| `view::graph` | The Resource Graph: measures, series, peak units per column, nice top, readings | `views/resource_graph.rs` |
| `view::charts` | Axis arithmetic shared by every chart: `nice_ceiling`, `axis_range`, `nice_peak`, `axis_tick`, `Plot` (burn chart point placement) | `charts.rs`, `views.rs` |
| `view::network` | Network Diagram options, box size, column and row placement, link routes and labels, box lines, `network_scene` | `views.rs`, `views/view_format.rs` |
| `view::calendar` | Calendar view options, month/week span, paging, chips per day and their colours, `calendar_page` | `views.rs`, `views/view_format.rs` |
| `view::team` | Team Planner: lane packing per resource, band heights, bar labels that fit, caps, `team_layout` | `views.rs` |
| `view::report` | `ReportKind`, `build` (every dashboard and report read off one `ReportBasis`), money, work and tick formatting, designed report cell text, the series colour order | `reporting.rs` |
| `view::tips` | Bar tooltip text, Indicators column mark and tooltip text | `gantt.rs`, `grid.rs` |
| `view::theme` | `Token` (every theme colour by CSS name), `DEFAULTS` (dark and light values), `Paint` (a token, a faded token, or a plan colour with a token to fall back on) | values from the app shell's theme |
| `view::scene` | `ViewKind`, `ViewRequest`, `ViewScene`, `scene`, `scene_json` | new |
| `view` (mod) | `Measure` trait and the `Estimate` default (0.62 em per character, the chart's old 6.2 px at size 10) | `gantt.rs` (`fit`) |

The report, agile, earned value and leveling basis types in the core
(`reports::*`, `agile::Metrics`, `earned_value::EarnedValue`,
`availability::LevelBasis`, `barstyle::GanttKind`, `grouping::GroupRow`) now
derive `Serialize` so a scene can carry them.

## How the application uses it

* `gantt.rs` builds its `ChartLayout` from `view::gantt::build_layout` (the
  layout plus the view it was built for) and draws each task through
  `view::gantt::styled_bar`, painting the segments, ends and labels it returns.
  Tooltip text comes from `view::tips`.
* `gantt/timeline.rs` lays the strip out with `view::timeline` and paints it.
* `state.rs` answers `visible_rows` and `layout_rows` through `view::rows`
  with a `RowRequest` built from the state (`AppState::row_request`).
* `filters.rs` re-exports `view::filter` and keeps only the state glue (which
  filter is in force, the thread-local resource view, status messages).
* `views.rs`, `views/resource_graph.rs`, `usage.rs` and `reporting.rs` read
  their figures from `view::usage`, `view::graph`, `view::network`,
  `view::calendar`, `view::team` and `view::report`.
* `paint.rs` maps a `Token` or a `Paint` onto the running theme's colours.

## Logic still in aop-app, and why

| Where | What | Why it stays |
| --- | --- | --- |
| `gantt.rs` hit testing (`HitBar`, `HitMap`, `Zone`, `Target`, `cursor_for`, `press`, `track_hover`) | Which bar, edge or link the pointer is on and what a drag does | Interaction, not layout. A web page has its own pointer handling; the geometry it tests against is in the scene. |
| `gantt.rs` drag previews (`BarDragKind`, ghost offsets, `PieceDrag`) | How far a drag has moved a bar | Live input. The core takes the result (`BarInput::ghost_dx` and friends) and lays the bar out with it. |
| `gantt.rs` painter (`Painter`, `Op`, `paint_ops`, `fill_pattern`, `chart_bar`, `chart_progress`, `chart_bracket_end`, `draw_end`, `rule`) | Turning segments into gpui quads and paths, pattern fills (hatch, dots, lines) | Pure drawing. `VIEW-API.md` describes each pattern so the web can draw the same. |
| `gantt.rs` `paint_head`, `paint_body` scrolling, `settle_scroll`, `scroll_by` | Scroll position, which part of the layout is on screen | Viewport state of one window. The windowing maths (`RowWindow`, `SpanWindow`, `tick_window`) is in the core. |
| `gantt.rs` drawings (`draw_shape`, `shape_hit`, `ChartView`) | The planner's drawn shapes on the chart | Placement is already `aop_core::draw`; what remains is painting and hit testing. |
| `gantt.rs` externals and "what the plan is waiting on" rows | Cross-project link markers | Reads collaboration state the application owns (the open project set), not the plan alone. |
| `state.rs` `Zoom` | The four zoom steps and their px per day | Application setting; the core takes a zoom name or a `Timescale`. |
| `views.rs` sheet figures (`sheet_figures`, `peak_units`, `resource_cell_text`, `parse_work_cell`) | Resource Sheet cells and typed work | Editable grid behaviour. The values they show are core fields (`Field::value`). |
| `views.rs` burn charts (`measure_title`, `against_plan` text) | Captions on the agile page | Wording of one page; the numbers are `agile::Metrics` and the point maths is `view::charts::Plot`. |
| `charts.rs` `clip_label` | Shortening a category label to the room a bar chart has | Depends on the measured text width of the running font. |
| `grid.rs` cell editing, column drag and resize, AutoFilter menus | Table interaction | Interaction. Column values are `Field::value`; AutoFilter values are core. |
| `views/relationship.rs` (`neighbours`, `stack_y`) | Relationship Diagram stacking | Small, and drawn only on the desktop today. Candidate to move next. |
| `views/forms.rs` (`task_assignments` and the form fields) | Task and resource forms | Editing forms, not views. |
| `panes.rs` `thumb_span` | Scrollbar thumb size | Scrollbar of one window. |
| `reporting.rs` page layout (`design_table`, tables, column widths) | How a report page is arranged | Page composition; every figure on it is `view::report::Built`. |

## Equivalence

The application's tests (490) run unchanged against the core layouts,
including the ones that read painted primitives back (bar boxes, edges,
dotted split lines, progress strips, labels, link routes, tier labels), so
the desktop chart draws exactly what it drew before. The core's own tests pin
the numbers a web renderer depends on: route points, lane packing, tick
positions and labels, bar boxes, nonworking spans, usage cells, report keys
and the JSON shape of every scene.
