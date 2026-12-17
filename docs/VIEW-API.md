# View API

`aop_core::view` lays out every view the desktop application draws, as plain
data. A renderer (the desktop application, or a web page fed by a server)
draws the data and works out nothing itself. This document is the JSON shape
of each scene, the units, how to draw it so it looks the same as the desktop
chart, and the theme tokens with their default colours.

## Entry points

```rust
use aop_core::view::{scene, scene_json, ViewRequest, ViewKind, ViewScene};

// Typed.
let request = ViewRequest { kind: ViewKind::Gantt, zoom: "Weeks".into(), ..ViewRequest::default() };
let out: ViewScene = scene(&project, &request);
let json = serde_json::to_value(&out)?;

// As a server gets it: a JSON request in, a JSON scene out.
let json: serde_json::Value = scene_json(&project, r#"{"kind":"gantt","zoom":"Weeks"}"#)?;
```

The scene is deterministic: the same plan and request give the same JSON.
Nothing reads the clock; `today` defaults to the plan's current date.

Each view also has its own builder, for a caller that wants one view without
the request, or that measures text itself:

| View | Builder |
| --- | --- |
| Gantt | `view::gantt::scene(project, &GanttRequest, &dyn Measure)` |
| Timeline | `view::timeline::{entries_of, key_of, build}` |
| Task Usage, Resource Usage | `view::usage::usage_scene(project, period, basis, details, resources, filter)` |
| Resource Graph | `view::graph::build_graph(project, resource_row, period, basis)` |
| Network Diagram | `view::network::network_scene(project, options, descriptive, show_critical, date_pattern)` |
| Calendar | `view::calendar::calendar_page(project, &options, selected, show_critical)` |
| Team Planner | `view::team::team_layout(project, px_per_day, show_critical, &overallocated)` |
| Reports and dashboards | `view::report::build(project, kind, period)` |
| Agile burn charts | `agile::metrics(project, iteration_days)` with `view::charts::Plot` |
| Rows of any task view | `view::rows::{visible_rows, layout_rows, row_layouts}` |
| Tooltips | `view::tips::{bar_tip, indicator_tooltip, Indicator}` |

### Text measurement

Labels are fitted to the room they have (a timescale label that does not fit
its cell is left out, an inside bar label that does not fit is dropped, a
Timeline name is cut with an ellipsis). The width is asked of a `Measure`:

```rust
pub trait Measure { fn width(&self, text: &str, size: f32, bold: bool) -> f32; }
```

`Estimate::CHART` (0.62 em per character, 6% wider bold) is the default and
is what `scene` uses. It is what the desktop chart has always judged fit by,
so a web page that takes the scene as it is shows the same labels.

## The request

Every field has a default, so a request names only what it changes.

| Field | Default | Meaning |
| --- | --- | --- |
| `kind` | `"gantt"` | `gantt`, `timeline`, `task_usage`, `resource_usage`, `resource_graph`, `network`, `calendar`, `team_planner`, `report`, `agile` |
| `gantt` | `"GanttChart"` | Bar style set: `GanttChart`, `TrackingGantt`, `DetailGantt`, `LevelingGantt`, `MultipleBaselines`, `BarRollup`, `MilestoneRollup` and the other Gantt views |
| `zoom` | `"Days"` | Timescale preset: `Days` (26 px/day), `Weeks` (9), `Months` (3.4), `Quarters` (1.3). The plan's own timescale is used while it was set at this zoom |
| `timescale` | none | A full Timescale (tiers, units, labels, size) that replaces the zoom's |
| `px_per_day` | timescale's | Team Planner scale |
| `width` | 1000 | Timeline strip width |
| `range` | plan's | Timeline span, `["2026-03-02","2026-04-30"]` |
| `today` | plan's current date | Current date line |
| `collapsed` | each task's flag | Collapsed summaries, by task id |
| `quick_filter` | `"All"` | `All`, `Critical`, `Milestones`, `Incomplete` |
| `filter` | none | An applied filter (built-in, defined, or AutoFilter), `highlight` true to mark rather than hide |
| `group`, `sort` | none | Group By and Sort By, as the plan stores them |
| `hide_summaries` | false | Show/Hide Summary Tasks unticked |
| `resource_filter` | none | Resource filter for Resource Usage |
| `selected` | none | Selected task row, for the Task Path and the calendar's month |
| `show_critical`, `show_links`, `bar_text`, `status_line` | true | |
| `show_baseline`, `show_slack`, `grid_rows`, `round_bars` | false | |
| `date_pattern` | `"%d/%m/%y"` | chrono pattern every date label is written in |
| `details` | `["Work"]` | Usage detail rows: `Work`, `ActualWork`, `CumulativeWork`, `Cost`, `ActualCost`, `Overallocation`, `RemainingAvailability`, and the rest of `Detail::ALL` |
| `leveling_basis` | `"Day"` | Overallocation judged `Minute`, `Hour`, `Day`, `Week` or `Month` |
| `resource` | 0 | Resource Graph's resource row |
| `report` | `"project_overview"` | Any `ReportKind` (`cost_overview`, `cash_flow`, `earned_value`, ..., or `{"designed": 2}`) |
| `network`, `descriptive_network` | defaults | Network Diagram layout options |
| `calendar` | month around the selection | Calendar range and anchor |
| `iteration_days` | 14 | Agile iteration length |

The zoom also picks the period the usage views, graph and reports cut time
into: Days by day, Weeks by week, Months by month, Quarters by quarter.

The answer is `{"view": "<kind>", "scene": {...}}`.

## Units

* x is pixels from the chart's first day (`from`) at the scene's
  `px_per_day`: `x = days_since(from) * px_per_day`. Working time is placed
  by working minutes inside each day, so a bar that ends at 17:00 ends at the
  day's edge.
* y is pixels from the top of the body, `row_h` (22) per line: line `n`
  spans `n * 22 .. n * 22 + 22`.
* Font sizes are pixels. Chart labels are 10, inside bar labels 9, top and
  bottom bar labels 8.
* Durations and work are minutes. Money is the plan's currency, written by
  the scene where it is text.
* Dates are ISO (`2026-03-02`, `2026-03-02T08:00:00`); label text is
  already written in `date_pattern`.

## Colours

A scene never carries a colour of its own choosing, only a name:

* A **token** is a string, the theme colour's CSS name (`"bar-critical"`).
* A **paint** is a token, or `{"token": "warn", "alpha": 0.5}` (the token at
  that opacity), or `{"plan": "#9d474d", "fallback": "bar"}`: a colour the
  plan itself set (a bar style row, a gridline), which is a CSS colour or
  `var(--token)`, with the token to use if it cannot be read.

Map tokens onto CSS custom properties (`--bar-critical`) and the same scene
draws in both palettes. The defaults are at the end of this document.

## Gantt

```json
{
  "view": "gantt",
  "scene": {
    "kind": "GanttChart", "look": "chart",
    "from": "2026-03-02", "px_per_day": 26.0, "row_h": 22.0,
    "width": 600.0, "body_h": 84.0, "header_h": 37.0, "separator": true,
    "rows": [
      {"kind": "task", "line": 0, "y": 0.0, "index": 0, "id": 1, "outline_level": 0,
       "summary": false, "collapsed": false, "milestone": false}
    ],
    "tiers": [
      {"align": "Center", "tick_lines": true,
       "ticks": [{"x0": 0.0, "x1": 182.0, "label": "2 Mar '26", "working": true}]},
      {"align": "Center", "tick_lines": true,
       "ticks": [{"x0": 0.0, "x1": 26.0, "label": "M", "working": true}]}
    ],
    "nonworking": {"draw": "Behind", "paint": "nonworking", "day_w": 26.0, "days": [130.0, 156.0]},
    "bars": [
      {"index": 0, "line": 0, "lanes": 1, "lane_h": 22.0, "pieces": [], "summary": false, "marker": false,
       "segments": [
         {"task": 0, "own": true, "colour": {"plan": "#9d474d", "fallback": "bar"}, "faded": false,
          "top": 5.5, "h": 11.0, "centre": 11.0, "pattern": "Solid",
          "draw": {"kind": "chart_bar", "x1": 0.0, "x2": 52.0, "top": 5.5, "h": 11.0, "pieces": []},
          "ends": [{"shape": "None", "kind": "Solid", "x": 0.0, "colour": "",
                    "chart_bracket": false, "chart_diamond": false, "live_accent": false}]}
       ],
       "labels": [{"text": "Ana", "x": 58.0, "y": 0.5, "h": 22.0, "size": 10.0, "ink": "ink-soft",
                   "anchor": "start", "room": null}]}
    ],
    "marks": [[0, {"baseline": null, "slack": null, "slippage": null, "deadline": null}]],
    "links": [
      {"predecessor": 1, "successor": 2, "kind": "FS", "critical": true, "straight": false,
       "route": {"points": [[52.0, 11.0], [52.0, 27.0]], "head": [52.0, 27.0], "head_down": true}}
    ],
    "date_lines": [{"what": "today", "x": 26.0, "line": "Dashed", "paint": "today", "width": 1.0}],
    "progress_lines": [],
    "row_lines": null
  }
}
```

### Drawing it

Draw in this order; the desktop chart does.

1. **Heading** (`header_h` tall, `grid-header` fill). The tiers share it
   evenly, top tier first. For each tick: when `tick_lines`, a 1 px rule at
   `x0` (`line-soft` on the lowest of several tiers, `line` otherwise).
   Write `label` at size 10 in `ink` (upper tiers or a single tier),
   `ink-soft` (lowest tier, `working`) or `ink-faint` (lowest tier, not
   working). `align`: `Center` centres in `x0..x1`; `Left` starts at
   `x0 + 3`; `Right` ends 3 px before `x1`. When `separator`, a 1 px `line`
   rule under every tier but the lowest. A 1 px `line` rule along the
   heading's bottom.
2. **Nonworking time**, when `draw` is `Behind`: a column `day_w` wide at
   each x in `days`, full body height, in `paint`. `InFront` draws the same
   after the bars; `DoNotDraw` draws nothing.
3. **Row rules**, when `row_lines` is set: `[line_type, colour]` under every
   row (colour as a plan paint over `grid-line`).
4. **Links**, in `link-arrow` (the desktop draws every link in it; `critical`
   is there for a renderer that wants to tell them apart). Stroke `points` 1
   px wide. The head is a filled triangle at `head`: when `head_down`,
   `(x-3,y) (x+3,y) (x,y+5)`; otherwise `(x-5,y-3) (x,y) (x-5,y+3)`. A
   `straight` link has two points and its head points along the line.
5. **Row marks** (`marks`, by task row), under the task's bars:
   `baseline` `[x, w]` a bar 3 px tall at `y + 17` in the plan's baseline
   colour (`baseline`); `slack` `[from, to]` a 1 px line through the row's
   middle dashed 3 on 2 off in `slack`; `slippage` `[x, w]` a 1 px line
   through the middle in `ink-soft`.
6. **Bars**. For each bar, each segment, paint its `colour`. If `faded`, the
   fill is at 0.85 opacity: on the `chart` look only the `chart_bar` fill
   fades, on the `project` look everything in the segment does. Then by
   `draw.kind`:
   * `chart_bar`: a box `x1..x2` (at least 2 wide), `top`, `h`, corner
     radius 1.5, filled, with a 0.6 px `bar-edge` border (1.4 px
     `accent-bright` when pointed at). With `pieces` (`[x, w]` each), draw a
     dotted (2 on 2 off) 1 px `bar-edge` line through the middle from the
     first piece to the end of the last, then a box per piece.
   * `chart_progress`: a strip 3 px tall centred on `centre` from `x1` to
     `x2`; with `pieces`, `percent` of their total width shared out from
     the first piece.
   * `band`: for each run `[a, b]`, the box `a..b` from `top + f0*h` to
     `top + f1*h` filled with `pattern` (below). When `f0 == f1` it is a 1 px
     line at that height, dashed 3 on 2 off for the `Dashed` pattern. A
     `join` `[from, to, y]` is a dotted (2 on 2 off) line drawn first.
   * `bracket`: the summary bar. Without `occurrences`, a bar `SUMMARY_H`
     (5) tall from `left` to `right` (at least 4 wide) at
     `y + 8.5`, with a downward spike at each end: triangles
     `(left, y+13.5) (left+cap, y+13.5) (left, y+18.5)` and the mirror at the
     right, `cap = min(width/2, 5)`. With `occurrences` (a recurring task),
     a 1 px line through the row's middle at 0.5 opacity and a bar 11 tall
     (`y + 5.5`) for each occurrence `[from, to]`.
   * `nothing`: only the ends.

   Then the segment's `ends`, each at its `x`, in its `colour` when set
   (a plan paint over the segment's colour), or `accent-bright` when
   `live_accent`:
   * `chart_diamond`: the chart's milestone, a diamond 5.5 from the centre
     to each point, centred on `(x, centre)`.
   * `chart_bracket`: a post 1.5 wide from `top - 2` to `top + h + 2`
     centred on `x`, and two 3 x 1 ticks at its ends pointing into the bar
     (right of `x` for `BracketLeft`, left for `BracketRight`).
   * otherwise the end shape, from `view::gantt::end_outline(shape, x, top,
     h)`: a polygon, filled for `Solid`, outlined 1 px for `Framed`,
     outlined dashed (2 on 1.5 off) for `Dashed`. The outlines, with
     `hh = max(h/2, 4)`, `hw = 0.7*hh`, `cy = top + h/2`: diamond
     `(x,cy-hh) (x+hh,cy) (x,cy+hh) (x-hh,cy)`; square `hw` each way; circle
     of radius `hw`; house, arrow, caret, line, star and bracket shapes as in
     that function.

   When `lanes > 1`, the row is cut into bar rows `lane_h` tall; draw the
   Gridlines dialog's bar-row rule between them.

   The deadline (`marks[..].deadline` `[x, missed]`, chart look only): a
   post 1.5 x 6 at `(x - 0.75, y + 2)` and a triangle
   `(x-4,y+7) (x+4,y+7) (x,y+12)`, in `danger` when missed, `warn` when
   not.

   Last, the bar's `labels`, so no bar covers them, in their `ink` at their
   `size`, vertically centred in `y .. y + h`: `start` begins at `x`; `end`
   ends at `x` (the desktop moves the text back 5.6 px per character);
   `centre` is centred across `x .. x + room`.
7. **Date lines**: a vertical line at `x` the full body height, `width`
   pixels, in its `line` type and `paint`.
8. **Progress lines**: a polyline through `points` in its `line` type and
   `paint`; the `label` written at the top when not empty.

**Line types**: `Solid`; `Dotted` 1 on 2 off; `Dashed` 4 on 3 off;
`DenseDots` 1 on 1 off; `None` is not drawn.

**Patterns** (fill of `band` runs, in the segment's colour): `Solid` filled;
`Light` filled at 0.35 opacity; `Medium` at 0.65; `Hollow` a 1 px frame;
`Dashed` a dashed frame; `Lines` a frame and vertical 1 px lines every 3 px
from `x + 2`; `Dots` a frame and 1 x 1 dots on a 3 px grid from `(x+2, y+2)`;
`Hatch` a frame and rising diagonals every 4 px; `CrossHatch` both
diagonals.

**Rows** (`rows`): a `task` row is `{line, y, index, id, outline_level,
summary, collapsed, milestone}`; a `band` row (a group) is `{line, y, label,
count, work_minutes, cost, depth}` and draws no bar. The table beside the
chart lists the same rows in the same order.

**Tooltips**: `view::tips::bar_tip(project, index, date_pattern)` is a bar's
tooltip text.

## Timeline

```json
{"view": "timeline", "scene": {
  "width": 400.0, "first_day": "2026-03-02", "total_days": 3.0, "lanes": 1,
  "caption": "Timeline", "start": "02/03/26", "finish": "04/03/26", "key": 786211921,
  "items": [{"index": 0, "left": 0.0, "right": 266.7, "lane": 0, "marker": false, "critical": true,
             "label": {"kind": "inside", "text": "Design"}}],
  "ticks": [{"x": 0.0, "label": "Mon 02"}, {"x": 133.3, "label": "Tue 03"}]
}}
```

Lanes are 30 px (`LANE_H`); a bar is 14 tall at 13 into its lane
(`BAR_TOP`), at least 4 wide; a milestone is a diamond 6 from centre at
`left`. Show at most 5 lanes (`LANES_SHOWN`), then scroll. Labels:
`inside` starts 5 px in, in `on-bar`; `callout` is written on the line
above the bar from `x`, `width` across; `none` writes nothing. Bars take
`bar-critical` when `critical`, `bar` otherwise. The scale is a 20 px strip
of `ticks` labels at size 9.5.

## Task Usage and Resource Usage

```json
{"view": "usage", "scene": {
  "period": "Day", "column_w": 70.0,
  "columns": [{"start": "2026-03-02", "label": "Mon 02 Mar", "over": false}],
  "lines": [
    {"side": "task", "line": {"kind": "task", "index": 0}, "name": "Design", "outline_level": 0,
     "details": [{"detail": "Work", "label": "Work", "values": [480.0], "text": ["8h"], "over": [false]}]},
    {"side": "task", "line": {"kind": "booking", "task": 0, "assignment": 0}, "name": "Ana", "outline_level": 1,
     "details": [...]}
  ]
}}
```

One row per line per detail; `text` is the cell as written (hours for work,
money for cost, units for a material, blank for zero). A cell with `over`
set is written in `danger`. Resource Usage lines are `head` (a resource with
its total `work`, `cost`, `span`), `booking`, `idle`, `unassigned_head`
and `unassigned`.

## Resource Graph

`{"view": "resource_graph", "scene": {"name", "index", "count", "labels",
"column_w", "columns": {"work", "capacity", "cost", "peak",
"available_units"}, "currency"}}` or `null` when the plan has no resource at
that row. Pick a measure with `view::graph::measure_series(columns,
measure)`, which gives the values, the limit line and the unit; the axis top
is `nice_top(peak)`, and `reading(value, unit, currency)` writes a value.

## Network Diagram

```json
{"view": "network", "scene": {
  "box_w": 176.0, "box_h": 76.0, "width": 504.0, "height": 340.0, "padding": 22.0, "descriptive": false,
  "boxes": [{"task": 0, "x": 0.0, "y": 0.0, "kind": "plain", "critical": true, "edge": "bar-critical-edge",
             "title": "Design", "lines": [["Start: 02/03/26", "ID: 1"], ["Finish: 03/03/26", "Dur: 2 days"]],
             "progress": 0}],
  "links": [{"from": 0, "to": 1, "label": "",
             "route": {"points": [[176.0, 38.0], [204.0, 38.0], [232.0, 38.0]], "head": [232.0, 38.0],
                       "label_at": [204.0, 38.0]}}]
}}
```

Box positions are inside `padding`. `kind` is `plain`, `milestone` or
`summary`. A box with `progress` gets the progress marks (a diagonal for
started, a cross for finished).

## Calendar

`{"view": "calendar", "scene": {"label": "March 2026", "range": "Month",
"anchor": "2026-03-02", "week_start": 0, "lines": 4, "weeks": [[{"date":
"2026-02-23", "working": true, "outside": true, "chips": [{"task", "text",
"name", "kind"}], "more": 0}, ...]]}}`. Draw a grid of weeks, faded where
`outside`, nonworking days in `nonworking`. Chips: `plain` in `bar` with
`on-bar` text, `critical` `bar-critical`/`on-bar`, `summary`
`bar-inactive`/`ink`, `milestone` `surface-3`/`ink` with an `ink-soft`
border. `more` is how many did not fit ("+N more").

## Team Planner

`{"view": "team_planner", "scene": {"px_per_day", "total_w", "height",
"bands": [{"resource", "y", "height", "fill", "name", "name_ink", "detail",
"detail_ink", "italic", "note", "bars": [{"task", "name", "x", "y", "w",
"fill", "ink", "inside", "outside"}]}]}}`. The name column is 190 px; bar x
includes it. Bars are 18 tall; `inside` is written in the bar, `outside`
after it when it does not fit.

## Reports and dashboards

`{"view": "report", "scene": {"kind": "project_overview", "period", "as_of",
"totals", "budget_cost", "budget_work", "currency", "data": {"kind":
"project", "data": {...}}}}`. `data.kind` is `project`, `cost`, `work`,
`upcoming`, `resources`, `resource_cost`, `task_cost`, `critical`, `late`,
`milestones`, `cash_flow`, `overruns`, `earned_value`, `slipping`,
`overallocated`, `designed` (`{name, comparison, elements}`) or `gone`.
Every figure is in its field: minutes, money, percent, dates.

Charts: series and slices take `view::report::SERIES` in turn
(`accent-bright`, `bar-progress`, `warn`, `bar-critical`, `baseline`,
`bar-summary`, `contextual`, `danger`). Axes run from
`view::charts::axis_range(values)` (zero to a round number above the data,
and to one below zero when anything is negative); ticks are written with
`view::report::tick_for(unit)` (`1.2M`, `12k`, `40h`, `3d`, `75%`). Money
cells use `view::report::money` (`$1,234.50`).

## Agile

`{"view": "agile", "scene": {"basis", "status_date", "points": [...],
"iterations": [...], "total", "completed", "incomplete", "baseline_total",
"average_velocity", "projected_finish", ...}}`: `agile::Metrics`. A burn
chart's points are placed with `view::charts::Plot::new(width,
height).point(index, count, value, nice_peak(peak))`; a series that stops at
the status date uses `partial_points` so it keeps the full axis.

## Theme tokens

Dark and light values as the desktop application ships them
(`view::theme::DEFAULTS`).

| Token | Dark | Light |
| --- | --- | --- |
| `bg` | `#0d0f10` | `#eaefef` |
| `surface` | `#131718` | `#ffffff` |
| `surface-2` | `#0d1a1a` | `#f2f7f7` |
| `surface-3` | `#171d1e` | `#f7fafa` |
| `surface-4` | `#1b2223` | `#ffffff` |
| `accent` | `#81b5b5` | `#2f5f5e` |
| `accent-bright` | `#a5d3d3` | `#1e4746` |
| `on-accent` | `#0b1414` | `#f4f8f8` |
| `on-bar` | `#f2f7f7` | `#f2f7f7` |
| `accent-dim` | `rgba(129, 181, 181, 0.14)` | `rgba(47, 95, 94, 0.10)` |
| `accent-line` | `rgba(129, 181, 181, 0.42)` | `rgba(47, 95, 94, 0.38)` |
| `contextual` | `#8aa2c4` | `#45699b` |
| `line` | `#27302f` | `#d2dedd` |
| `line-soft` | `#1d2425` | `#e6eded` |
| `ink` | `#d8e7e8` | `#10201f` |
| `ink-soft` | `#8fafaf` | `#4a6362` |
| `ink-faint` | `#5f7676` | `#7b9291` |
| `hover` | `rgba(216, 231, 232, 0.065)` | `rgba(16, 32, 31, 0.055)` |
| `pressed` | `rgba(216, 231, 232, 0.12)` | `rgba(16, 32, 31, 0.10)` |
| `selection` | `rgba(129, 181, 181, 0.17)` | `rgba(47, 95, 94, 0.13)` |
| `selection-line` | `rgba(129, 181, 181, 0.55)` | `rgba(47, 95, 94, 0.5)` |
| `focus` | `#81b5b5` | `#2f5f5e` |
| `grid-line` | `#27302f` | `#d2dedd` |
| `grid-header` | `#171d1e` | `#f2f7f7` |
| `nonworking` | `rgba(216, 231, 232, 0.032)` | `rgba(16, 32, 31, 0.038)` |
| `bar` | `#3f7d7d` | `#4b8b8b` |
| `bar-edge` | `#6aadad` | `#2f5f5e` |
| `bar-progress` | `#a5d3d3` | `#1e4746` |
| `bar-critical` | `#9d474d` | `#b3565c` |
| `bar-critical-edge` | `#d9636a` | `#8b393f` |
| `bar-progress-critical` | `#e79aa0` | `#7a2f34` |
| `bar-summary` | `#cfe3e3` | `#20403f` |
| `bar-inactive` | `#414c4c` | `#b9c6c6` |
| `baseline` | `#6b7f7f` | `#8aa3a2` |
| `slack` | `#4d6060` | `#a9bdbc` |
| `today` | `#d9636a` | `#b3565c` |
| `link-arrow` | `#7e9a9a` | `#6d8786` |
| `danger` | `#d9636a` | `#ac5157` |
| `danger-bg` | `rgba(217, 99, 106, 0.12)` | `rgba(172, 81, 87, 0.10)` |
| `warn` | `#d9b06a` | `#9d6f16` |
