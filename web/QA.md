# Browser QA

The browser build (`web/build.sh`, served by `web/serve.py`) driven through
every ribbon command it draws, every export and import format, and a few
multi-step scenarios, by `web/qa.py` in headless Chromium (WebGL2 through
SwiftShader, as no GPU is present). Rerun with:

    web/build.sh && python3 web/serve.py 8765 &
    python3 web/qa.py http://127.0.0.1:8765/index.html?qa qa-out

Each command runs on a fresh copy of the Residential Construction template
(32 tasks) with task 2 selected, through the same closure a click runs.
"pass" means the command was drawn, ran and left no panic (the console is
kept in results.json for each one), and
"opened" is what was on screen afterwards: a dialog, a File page or the
view. "disabled" is a button greyed out for this plan, as on the desktop
(nothing to sync, no link to respect, no baseline to clear).

Not covered here: anything a person has to answer after the first dialog
(the dialogs' own buttons), printing to a physical printer (Print renders the
PDF and hands it to the browser), and sign-in, which was tested against a
fake identity provider separately.

## Found and fixed by these runs

| problem | fix |
|---|---|
| Export to Excel panicked: rust_xlsxwriter reads std's clock, which wasm lacks | its `wasm` feature on wasm builds (aop-core) |
| New Window said "A new window could not be opened" (one canvas, one window) | extra plan windows are tabs inside the page |
| Menu rows, split buttons and tick boxes were invisible to the run | the ribbon probe records them too (shell) |
| Every command after Collapse Ribbon was "not drawn" | the test hook expands the ribbon (test only) |
| The macro scenario found no Record row after the sweep had started a recording | the scenario stops it first (test only) |

## Results

Run 2026-12-18 02:21: 421 pass, 0 fail, 8 disabled (the macro scenario from the rerun at 03:05)


### Task

| command | id | result | opened |
|---|---|---|---|
| Gantt Chart > Gantt Chart | `task-view:GanttChart` | pass | GanttChart |
| Gantt Chart > Tracking Gantt | `task-view:TrackingGantt` | pass | TrackingGantt |
| Gantt Chart > Task Usage | `task-view:TaskUsage` | pass | TaskUsage |
| Gantt Chart > Network Diagram | `task-view:NetworkDiagram` | pass | NetworkDiagram |
| Gantt Chart > Calendar | `task-view:CalendarView` | pass | CalendarView |
| Gantt Chart > Task Sheet | `task-view:TaskSheet` | pass | TaskSheet |
| Gantt Chart > Team Planner | `task-view:TeamPlanner` | pass | TeamPlanner |
| Gantt Chart > Resource Sheet | `task-view:ResourceSheet` | pass | ResourceSheet |
| Gantt Chart > Resource Usage | `task-view:ResourceUsage` | pass | ResourceUsage |
| Gantt Chart > Burndown | `task-view:Burndown` | pass | Burndown |
| Gantt Chart > Burnup | `task-view:Burnup` | pass | Burnup |
| Gantt Chart > Velocity | `task-view:Velocity` | pass | Velocity |
| Gantt Chart > Critical path | `task-view:CriticalPath` | pass | CriticalPath |
| Gantt Chart > Detail Gantt | `task-view:DetailGantt` | pass | DetailGantt |
| Gantt Chart > Leveling Gantt | `task-view:LevelingGantt` | pass | LevelingGantt |
| Gantt Chart > Multiple Baselines Gantt | `task-view:MultipleBaselinesGantt` | pass | MultipleBaselinesGantt |
| Gantt Chart > Bar Rollup | `task-view:BarRollup` | pass | BarRollup |
| Gantt Chart > Milestone Rollup | `task-view:MilestoneRollup` | pass | MilestoneRollup |
| Gantt Chart > Descriptive Network Diagram | `task-view:DescriptiveNetwork` | pass | DescriptiveNetwork |
| Gantt Chart > Relationship Diagram | `task-view:RelationshipDiagram` | pass | RelationshipDiagram |
| Gantt Chart > Task Form | `task-view:TaskForm` | pass | TaskForm |
| Gantt Chart > Task Entry | `task-view:TaskEntry` | pass | GanttChart |
| Gantt Chart > More Views... | `task-view:more-views` | pass | Views |
| Paste > Paste | `task-paste:paste` | pass | GanttChart |
| Paste > Paste Special... | `task-paste:special` | pass | PasteSpecial |
| Paste > Copy Picture | `task-paste:picture` | pass | GanttChart |
| Cut | `task-cut` | pass | GanttChart |
| Copy | `task-copy` | pass | GanttChart |
| Format Painter | `task-painter` | pass | GanttChart |
| Bold | `font-bold` | pass | GanttChart |
| Italic | `font-italic` | pass | GanttChart |
| Underline | `font-underline` | pass | GanttChart |
| Mark on Track > Mark on Track | `task-mark:track` | pass | GanttChart |
| Mark on Track > Update Tasks... | `task-mark:update` | pass | UpdateTasks |
| Mark on Track > Mark complete (100%) | `task-mark:100` | pass | GanttChart |
| Mark on Track > Mark 75% complete | `task-mark:75` | pass | GanttChart |
| Mark on Track > Mark 50% complete | `task-mark:50` | pass | GanttChart |
| Mark on Track > Mark 25% complete | `task-mark:25` | pass | GanttChart |
| Mark on Track > Mark not started (0%) | `task-mark:0` | pass | GanttChart |
| Respect Links | `task-respect` | disabled |  |
| Link | `task-link` | disabled |  |
| Unlink | `task-unlink` | pass | GanttChart |
| Inactivate | `task-inactivate` | pass | GanttChart |
| Split Task | `task-split` | pass | GanttChart |
| Manually Schedule | `task-manual` | pass | GanttChart |
| Auto Schedule | `task-auto` | pass | GanttChart |
| Inspect > Task Information... | `task-inspect:info` | pass | TaskInformation(2) |
| Inspect > Assign Resources... | `task-inspect:resources` | pass | AssignResources |
| Inspect > Show on the network diagram | `task-inspect:network` | pass | NetworkDiagram |
| Move > Move up | `task-move:up` | pass | GanttChart |
| Move > Move down | `task-move:down` | pass | GanttChart |
| Move > Indent | `task-move:indent` | pass | GanttChart |
| Move > Outdent | `task-move:outdent` | pass | GanttChart |
| Move > Move Task Forward 1 Day | `task-move:forward-1d` | pass | GanttChart |
| Move > Move Task Forward 1 Week | `task-move:forward-1w` | pass | GanttChart |
| Move > Move Task Forward 4 Weeks | `task-move:forward-4w` | pass | GanttChart |
| Move > Move Task Forward... | `task-move:forward-custom` | pass | MoveTasks |
| Move > Move Task Back 1 Day | `task-move:back-1d` | pass | GanttChart |
| Move > Move Task Back 1 Week | `task-move:back-1w` | pass | GanttChart |
| Move > Move Task Back 4 Weeks | `task-move:back-4w` | pass | GanttChart |
| Move > Move Task Back... | `task-move:back-custom` | pass | MoveTasks |
| Move > Incomplete Parts to Status Date | `task-move:incomplete` | pass | GanttChart |
| Move > When Resources Are Available | `task-move:resources` | pass | GanttChart |
| Mode > Auto Scheduled | `task-mode:auto` | pass | GanttChart |
| Mode > Manually Scheduled | `task-mode:manual` | pass | GanttChart |
| Mode > As Soon As Possible | `task-mode:asap` | pass | GanttChart |
| Task > Task | `task-insert:task` | pass | GanttChart |
| Task > Summary task | `task-insert:summary` | pass | GanttChart |
| Task > Milestone | `task-insert:milestone` | pass | GanttChart |
| Task > Recurring Task... | `task-insert:recurring` | pass | RecurringTask(None) |
| Task > Hyperlink... (Ctrl+K) | `task-insert:hyperlink` | pass | Hyperlink |
| Summary | `task-summary` | pass | GanttChart |
| Milestone | `task-milestone` | pass | GanttChart |
| Deliverable | `task-deliverable` | pass | GanttChart |
| Information | `task-information` | pass | TaskInformation(2) |
| Notes | `task-notes` | pass | TaskInformation(2) |
| Details | `task-details` | pass | GanttChart |
| Add to Timeline | `task-timeline` | pass | GanttChart |
| Scroll to Task | `task-scroll` | pass | GanttChart |
| Find > Find... (Ctrl+F) | `task-find:find` | pass | FindReplace { replace: false } |
| Find > Replace... (Ctrl+H) | `task-find:replace` | pass | FindReplace { replace: true } |
| Find > Go to selected task | `task-find:goto` | pass | GanttChart |
| Find > Go to the critical path | `task-find:critical` | pass | GanttChart |
| Find > Go To... (F5) | `task-find:go-to` | pass | GoTo |
| Clear > Clear Formatting | `task-clear:formats` | pass | GanttChart |
| Clear > Clear All | `task-clear:all` | pass | GanttChart |
| Clear > Clear Notes | `task-clear:notes` | pass | GanttChart |
| Clear > Clear Hyperlinks | `task-clear:hyperlinks` | pass | GanttChart |
| Clear > Clear Entire Row | `task-clear:row` | pass | GanttChart |
| Clear > Clear links | `task-clear:links` | pass | GanttChart |
| Clear > Clear progress | `task-clear:progress` | pass | GanttChart |
| Clear > Clear constraint | `task-clear:constraint` | pass | GanttChart |
| Fill > Fill down | `task-fill:down` | pass | GanttChart |

### Resource

| command | id | result | opened |
|---|---|---|---|
| Team Planner > Team Planner | `res-view:TeamPlanner` | pass | TeamPlanner |
| Team Planner > Resource Sheet | `res-view:ResourceSheet` | pass | ResourceSheet |
| Team Planner > Resource Usage | `res-view:ResourceUsage` | pass | ResourceUsage |
| Team Planner > Resource Graph | `res-view:ResourceGraph` | pass | ResourceGraph |
| Team Planner > Resource Form | `res-view:ResourceForm` | pass | ResourceForm |
| Team Planner > Resource Allocation | `res-view:ResourceAllocation` | pass | ResourceUsage |
| Team Planner > Gantt Chart | `res-view:GanttChart` | pass | GanttChart |
| Team Planner > More Views... | `res-view:more-views` | pass | Views |
| Assign Resources | `res-assign` | pass | AssignResources |
| Resource Pool > Share Resources... | `res-pool:share` | pass | ShareResources |
| Resource Pool > Update Resource Pool | `res-pool:update` | pass | Message { title: "Update Resource Pool", body: "This plan uses its own resources, so there is no pool to update." } |
| Resource Pool > Refresh Resource Pool | `res-pool:refresh` | pass | Message { title: "Refresh Resource Pool", body: "This plan uses its own resources, so there is no pool to update." } |
| Resource Pool > Open the resource sheet | `res-pool:sheet` | pass | ResourceSheet |
| Resource Pool > Open resource usage | `res-pool:usage` | pass | ResourceUsage |
| Add Resources > Work resource | `res-add:Work` | pass | ResourceSheet |
| Add Resources > Material resource | `res-add:Material` | pass | ResourceSheet |
| Add Resources > Cost resource | `res-add:Cost` | pass | ResourceSheet |
| Information | `res-information` | pass | ResourceInformation { row: 0, tab: 0 } |
| Notes | `res-notes` | pass | ResourceInformation { row: 0, tab: 2 } |
| Details | `res-details` | pass | GanttChart |
| Leveling Options | `res-level-options` | pass | LevelingOptions |
| Level Resource | `res-level-one` | pass | GanttChart |
| Level All | `res-level-all` | pass | GanttChart |
| Clear Leveling | `res-clear-leveling` | pass | ClearLeveling |
| Next Overallocation | `res-next-over` | disabled |  |
| Level Selection | `res-level-selection` | pass | GanttChart |

### Report

| command | id | result | opened |
|---|---|---|---|
| Dashboards > Burndown | `rep-dashboards:Burndown` | pass | Burndown |
| Dashboards > Cost Overview | `rep-dashboards:cost-overview` | pass | Report |
| Dashboards > Project Overview | `rep-dashboards:project-overview` | pass | Report |
| Dashboards > Upcoming Tasks | `rep-dashboards:upcoming-tasks` | pass | Report |
| Dashboards > Work Overview | `rep-dashboards:work-overview` | pass | Report |
| Resources > Overallocated Resources | `rep-resources:overallocated-resources` | pass | Report |
| Resources > Resource Overview | `rep-resources:resource-overview` | pass | Report |
| Costs > Cash Flow | `rep-costs:cash-flow` | pass | Report |
| Costs > Cost Overruns | `rep-costs:cost-overruns` | pass | Report |
| Costs > Earned Value Report | `rep-costs:earned-value` | pass | Report |
| Costs > Resource Cost Overview | `rep-costs:resource-cost-overview` | pass | Report |
| Costs > Task Cost Overview | `rep-costs:task-cost-overview` | pass | Report |
| In Progress > Critical Tasks | `rep-progress:critical-tasks` | pass | Report |
| In Progress > Late Tasks | `rep-progress:late-tasks` | pass | Report |
| In Progress > Milestone Report | `rep-progress:milestone-report` | pass | Report |
| In Progress > Slipping Tasks | `rep-progress:slipping-tasks` | pass | Report |
| In Progress > Tracking Gantt | `rep-progress:TrackingGantt` | pass | TrackingGantt |
| Custom > New Report... | `rep-custom:new` | pass | NewReport |
| Other > Burnup | `rep-other:Burnup` | pass | Burnup |
| Other > Velocity | `rep-other:Velocity` | pass | Velocity |
| Other > Critical path | `rep-other:CriticalPath` | pass | CriticalPath |
| Other > Network Diagram | `rep-other:NetworkDiagram` | pass | NetworkDiagram |
| Other > Calendar | `rep-other:CalendarView` | pass | CalendarView |
| Other > Project statistics | `rep-other:info` | pass | Info |
| Schedule Risk | `rep-risk` | pass | ScheduleRisk |
| PERT Entry Sheet | `rep-pert-entry` | pass | PertEntry |
| PERT Weights | `rep-pert-weights` | pass | PertWeights |
| Calculate PERT | `rep-pert-calc` | pass | GanttChart |
| Compare Projects | `rep-compare` | pass | CompareProjects |
| New Report | `rep-new` | pass | NewReport |
| Export | `rep-export` | pass | Export |
| Print | `rep-print` | pass | Print |
| Page Setup | `rep-page-setup` | pass | PageSetup |

### Project

| command | id | result | opened |
|---|---|---|---|
| Subproject | `proj-subproject` | pass | InsertSubproject |
| Organizer | `proj-organizer` | pass | Organizer |
| External Dependencies | `proj-external` | pass | ExternalDependencies |
| Project Information | `proj-information` | pass | ProjectInformation |
| Custom Fields | `proj-custom-fields` | pass | CustomFields |
| Links Between Projects | `proj-links-between` | pass | LinksBetweenProjects |
| Change Log | `proj-change-log` | pass | History |
| WBS > Define Code... | `proj-wbs:define` | pass | WbsCode |
| WBS > Renumber selected tasks | `proj-wbs:renumber-selected` | pass | GanttChart |
| WBS > Renumber entire project | `proj-wbs:renumber-all` | pass | GanttChart |
| WBS > Show outline numbers | `proj-wbs:show` | pass | GanttChart |
| WBS > Hide outline numbers | `proj-wbs:hide` | pass | GanttChart |
| Change Working Time | `proj-working-time` | pass | ChangeWorkingTime |
| Calculate Project | `proj-calculate` | pass | GanttChart |
| Set Baseline > Set Baseline... | `proj-baseline:set` | pass | SetBaseline |
| Set Baseline > Clear Baseline... | `proj-baseline:clear` | pass | ClearBaseline |
| Set Baseline > Show baseline on the chart | `proj-baseline:show` | pass | GanttChart |
| Clear Baseline | `proj-clear-baseline` | disabled |  |
| Move Project | `proj-move` | pass | MoveProject |
| Status Date | `proj-status-date` | pass | StatusDate |
| Update Project | `proj-update` | pass | UpdateProject |
| Spelling | `proj-spelling` | pass | GanttChart |

### View

| command | id | result | opened |
|---|---|---|---|
| Gantt Chart > Gantt Chart | `view-gantt:GanttChart` | pass | GanttChart |
| Gantt Chart > Tracking Gantt | `view-gantt:TrackingGantt` | pass | TrackingGantt |
| Gantt Chart > Detail Gantt | `view-gantt:DetailGantt` | pass | DetailGantt |
| Gantt Chart > Leveling Gantt | `view-gantt:LevelingGantt` | pass | LevelingGantt |
| Gantt Chart > Multiple Baselines Gantt | `view-gantt:MultipleBaselinesGantt` | pass | MultipleBaselinesGantt |
| Gantt Chart > Bar Rollup | `view-gantt:BarRollup` | pass | BarRollup |
| Gantt Chart > Milestone Rollup | `view-gantt:MilestoneRollup` | pass | MilestoneRollup |
| Task Usage > Task Usage | `view-task-usage:TaskUsage` | pass | TaskUsage |
| Task Usage > Task Sheet | `view-task-usage:TaskSheet` | pass | TaskSheet |
| Network Diagram | `view-network` | pass | NetworkDiagram |
| Calendar | `view-calendar` | pass | CalendarView |
| Other Views > Gantt Chart | `view-other-tasks:GanttChart` | pass | GanttChart |
| Other Views > Tracking Gantt | `view-other-tasks:TrackingGantt` | pass | TrackingGantt |
| Other Views > Task Usage | `view-other-tasks:TaskUsage` | pass | TaskUsage |
| Other Views > Network Diagram | `view-other-tasks:NetworkDiagram` | pass | NetworkDiagram |
| Other Views > Calendar | `view-other-tasks:CalendarView` | pass | CalendarView |
| Other Views > Task Sheet | `view-other-tasks:TaskSheet` | pass | TaskSheet |
| Other Views > Team Planner | `view-other-tasks:TeamPlanner` | pass | TeamPlanner |
| Other Views > Resource Sheet | `view-other-tasks:ResourceSheet` | pass | ResourceSheet |
| Other Views > Resource Usage | `view-other-tasks:ResourceUsage` | pass | ResourceUsage |
| Other Views > Burndown | `view-other-tasks:Burndown` | pass | Burndown |
| Other Views > Burnup | `view-other-tasks:Burnup` | pass | Burnup |
| Other Views > Velocity | `view-other-tasks:Velocity` | pass | Velocity |
| Other Views > Critical path | `view-other-tasks:CriticalPath` | pass | CriticalPath |
| Other Views > Detail Gantt | `view-other-tasks:DetailGantt` | pass | DetailGantt |
| Other Views > Leveling Gantt | `view-other-tasks:LevelingGantt` | pass | LevelingGantt |
| Other Views > Multiple Baselines Gantt | `view-other-tasks:MultipleBaselinesGantt` | pass | MultipleBaselinesGantt |
| Other Views > Bar Rollup | `view-other-tasks:BarRollup` | pass | BarRollup |
| Other Views > Milestone Rollup | `view-other-tasks:MilestoneRollup` | pass | MilestoneRollup |
| Other Views > Descriptive Network Diagram | `view-other-tasks:DescriptiveNetwork` | pass | DescriptiveNetwork |
| Other Views > Relationship Diagram | `view-other-tasks:RelationshipDiagram` | pass | RelationshipDiagram |
| Other Views > Task Form | `view-other-tasks:TaskForm` | pass | TaskForm |
| Other Views > Task Entry | `view-other-tasks:TaskEntry` | pass | GanttChart |
| Other Views > More Views... | `view-other-tasks:more-views` | pass | Views |
| Team Planner | `view-team-planner` | pass | TeamPlanner |
| Resource Usage | `view-resource-usage` | pass | ResourceUsage |
| Resource Sheet | `view-resource-sheet` | pass | ResourceSheet |
| Other Views > Team Planner | `view-other-resources:TeamPlanner` | pass | TeamPlanner |
| Other Views > Resource Sheet | `view-other-resources:ResourceSheet` | pass | ResourceSheet |
| Other Views > Resource Usage | `view-other-resources:ResourceUsage` | pass | ResourceUsage |
| Other Views > Resource Graph | `view-other-resources:ResourceGraph` | pass | ResourceGraph |
| Other Views > Resource Form | `view-other-resources:ResourceForm` | pass | ResourceForm |
| Other Views > Resource Allocation | `view-other-resources:ResourceAllocation` | pass | ResourceUsage |
| Other Views > Gantt Chart | `view-other-resources:GanttChart` | pass | GanttChart |
| Other Views > More Views... | `view-other-resources:more-views` | pass | Views |
| Sort > by Start Date | `view-sort:start` | pass | GanttChart |
| Sort > by Finish Date | `view-sort:finish` | pass | GanttChart |
| Sort > by Priority | `view-sort:priority` | pass | GanttChart |
| Sort > by Cost | `view-sort:cost` | pass | GanttChart |
| Sort > by ID | `view-sort:id` | pass | GanttChart |
| Sort > Sort By... | `view-sort:by` | pass | SortBy |
| Outline > All Subtasks | `view-outline:expand` | pass | GanttChart |
| Outline > Collapse all | `view-outline:collapse` | pass | GanttChart |
| Outline > Indent selection | `view-outline:indent` | pass | GanttChart |
| Outline > Outdent selection | `view-outline:outdent` | pass | GanttChart |
| Outline > Level 1 | `view-outline:level1` | pass | GanttChart |
| Outline > Level 2 | `view-outline:level2` | pass | GanttChart |
| Outline > Level 3 | `view-outline:level3` | pass | GanttChart |
| Outline > Level 4 | `view-outline:level4` | pass | GanttChart |
| Outline > Level 5 | `view-outline:level5` | pass | GanttChart |
| Outline > Level 6 | `view-outline:level6` | pass | GanttChart |
| Outline > Level 7 | `view-outline:level7` | pass | GanttChart |
| Outline > Level 8 | `view-outline:level8` | pass | GanttChart |
| Outline > Level 9 | `view-outline:level9` | pass | GanttChart |
| Tables > Cost | `view-tables:Cost` | pass | GanttChart |
| Tables > Entry | `view-tables:Entry` | pass | GanttChart |
| Tables > Hyperlink | `view-tables:Hyperlink` | pass | GanttChart |
| Tables > Schedule | `view-tables:Schedule` | pass | GanttChart |
| Tables > Summary | `view-tables:Summary` | pass | GanttChart |
| Tables > Tracking | `view-tables:Tracking` | pass | GanttChart |
| Tables > Usage | `view-tables:Usage` | pass | GanttChart |
| Tables > Variance | `view-tables:Variance` | pass | GanttChart |
| Tables > Work | `view-tables:Work` | pass | GanttChart |
| Tables > Reset to Default | `view-tables:reset` | pass | GanttChart |
| Tables > Save Fields as a New Table... | `view-tables:save` | pass | TableDefinition |
| Tables > More Tables... | `view-tables:more` | pass | Tables |
| Highlight > Critical path on the chart | `view-highlight:critical-path` | pass | GanttChart |
| Highlight > Slack on the chart | `view-highlight:slack` | pass | GanttChart |
| Highlight > Clear Highlight | `view-highlight:clear` | pass | GanttChart |
| Highlight > Active Tasks | `view-highlight:built:1` | pass | GanttChart |
| Highlight > Completed Tasks | `view-highlight:built:2` | pass | GanttChart |
| Highlight > Cost Greater Than... | `view-highlight:built:3` | pass | Filters |
| Highlight > Cost Overbudget | `view-highlight:built:4` | pass | GanttChart |
| Highlight > Created After... | `view-highlight:built:5` | pass | Filters |
| Highlight > Critical | `view-highlight:built:6` | pass | GanttChart |
| Highlight > Date Range... | `view-highlight:built:7` | pass | Filters |
| Highlight > Inactive Tasks | `view-highlight:built:8` | pass | GanttChart |
| Highlight > In Progress Tasks | `view-highlight:built:9` | pass | GanttChart |
| Highlight > Incomplete Tasks | `view-highlight:built:10` | pass | GanttChart |
| Highlight > Late Tasks | `view-highlight:built:11` | pass | GanttChart |
| Highlight > Manually Scheduled Tasks | `view-highlight:built:12` | pass | GanttChart |
| Highlight > Milestones | `view-highlight:built:13` | pass | GanttChart |
| Highlight > Should Start By... | `view-highlight:built:14` | pass | Filters |
| Highlight > Should Start/Finish By... | `view-highlight:built:15` | pass | Filters |
| Highlight > Slipped/Late Progress | `view-highlight:built:16` | pass | GanttChart |
| Highlight > Slipping Tasks | `view-highlight:built:17` | pass | GanttChart |
| Highlight > Summary Tasks | `view-highlight:built:18` | pass | GanttChart |
| Highlight > Task Range... | `view-highlight:built:19` | pass | Filters |
| Highlight > Tasks With Attachments | `view-highlight:built:20` | pass | GanttChart |
| Highlight > Tasks With Deadlines | `view-highlight:built:21` | pass | GanttChart |
| Highlight > Tasks With Estimated Durations | `view-highlight:built:22` | pass | GanttChart |
| Highlight > Tasks With Fixed Dates | `view-highlight:built:23` | pass | GanttChart |
| Highlight > Tasks/Assignments With Overtime | `view-highlight:built:24` | pass | GanttChart |
| Highlight > Top Level Tasks | `view-highlight:built:25` | pass | GanttChart |
| Highlight > Unstarted Tasks | `view-highlight:built:26` | pass | GanttChart |
| Highlight > Using Resource in Date Range... | `view-highlight:built:27` | pass | Filters |
| Highlight > Using Resource... | `view-highlight:built:28` | pass | Filters |
| Highlight > Work Overbudget | `view-highlight:built:29` | pass | GanttChart |
| Highlight > New Filter... | `view-highlight:new` | pass | Filters |
| Highlight > More Highlight Filters... | `view-highlight:more` | pass | Filters |
| Filter: All Tasks > Clear Filter | `view-filter:clear` | pass | GanttChart |
| Filter: All Tasks > Active Tasks | `view-filter:built:1` | pass | GanttChart |
| Filter: All Tasks > Completed Tasks | `view-filter:built:2` | pass | GanttChart |
| Filter: All Tasks > Cost Greater Than... | `view-filter:built:3` | pass | Filters |
| Filter: All Tasks > Cost Overbudget | `view-filter:built:4` | pass | GanttChart |
| Filter: All Tasks > Created After... | `view-filter:built:5` | pass | Filters |
| Filter: All Tasks > Critical | `view-filter:built:6` | pass | GanttChart |
| Filter: All Tasks > Date Range... | `view-filter:built:7` | pass | Filters |
| Filter: All Tasks > Inactive Tasks | `view-filter:built:8` | pass | GanttChart |
| Filter: All Tasks > In Progress Tasks | `view-filter:built:9` | pass | GanttChart |
| Filter: All Tasks > Incomplete Tasks | `view-filter:built:10` | pass | GanttChart |
| Filter: All Tasks > Late Tasks | `view-filter:built:11` | pass | GanttChart |
| Filter: All Tasks > Manually Scheduled Tasks | `view-filter:built:12` | pass | GanttChart |
| Filter: All Tasks > Milestones | `view-filter:built:13` | pass | GanttChart |
| Filter: All Tasks > Should Start By... | `view-filter:built:14` | pass | Filters |
| Filter: All Tasks > Should Start/Finish By... | `view-filter:built:15` | pass | Filters |
| Filter: All Tasks > Slipped/Late Progress | `view-filter:built:16` | pass | GanttChart |
| Filter: All Tasks > Slipping Tasks | `view-filter:built:17` | pass | GanttChart |
| Filter: All Tasks > Summary Tasks | `view-filter:built:18` | pass | GanttChart |
| Filter: All Tasks > Task Range... | `view-filter:built:19` | pass | Filters |
| Filter: All Tasks > Tasks With Attachments | `view-filter:built:20` | pass | GanttChart |
| Filter: All Tasks > Tasks With Deadlines | `view-filter:built:21` | pass | GanttChart |
| Filter: All Tasks > Tasks With Estimated Durations | `view-filter:built:22` | pass | GanttChart |
| Filter: All Tasks > Tasks With Fixed Dates | `view-filter:built:23` | pass | GanttChart |
| Filter: All Tasks > Tasks/Assignments With Overtime | `view-filter:built:24` | pass | GanttChart |
| Filter: All Tasks > Top Level Tasks | `view-filter:built:25` | pass | GanttChart |
| Filter: All Tasks > Unstarted Tasks | `view-filter:built:26` | pass | GanttChart |
| Filter: All Tasks > Using Resource in Date Range... | `view-filter:built:27` | pass | Filters |
| Filter: All Tasks > Using Resource... | `view-filter:built:28` | pass | Filters |
| Filter: All Tasks > Work Overbudget | `view-filter:built:29` | pass | GanttChart |
| Filter: All Tasks > New Filter... | `view-filter:new` | pass | Filters |
| Filter: All Tasks > More Filters... | `view-filter:more` | pass | Filters |
| Group: None > No Group | `view-group:built:0` | pass | GanttChart |
| Group: None > Auto Scheduled v. Manually Scheduled | `view-group:built:1` | pass | GanttChart |
| Group: None > Complete and Incomplete Tasks | `view-group:built:2` | pass | GanttChart |
| Group: None > Constraint Type | `view-group:built:3` | pass | GanttChart |
| Group: None > Critical | `view-group:built:4` | pass | GanttChart |
| Group: None > Duration | `view-group:built:5` | pass | GanttChart |
| Group: None > Duration then Priority | `view-group:built:6` | pass | GanttChart |
| Group: None > Milestones | `view-group:built:7` | pass | GanttChart |
| Group: None > Priority | `view-group:built:8` | pass | GanttChart |
| Group: None > Resource | `view-group:built:9` | pass | GanttChart |
| Group: None > Start | `view-group:built:10` | pass | GanttChart |
| Group: None > Finish | `view-group:built:11` | pass | GanttChart |
| Group: None > Status | `view-group:built:12` | pass | GanttChart |
| Group: None > More Groups... | `view-group:more` | pass | Groups |
| Zoom In | `view-zoom-in` | pass | GanttChart |
| Zoom Out | `view-zoom-out` | pass | GanttChart |
| Entire Project | `view-entire` | pass | GanttChart |
| Selected Tasks | `view-selected` | pass | GanttChart |
| Timescale | `view-timescale` | pass | Timescale |
| Timeline | `view-timeline` | pass | GanttChart |
| Details | `view-details` | pass | GanttChart |
| History and Sync | `view-history` | pass | GanttChart |
| Sync Now | `view-sync` | disabled |  |
| Pull Changes | `view-pull` | disabled |  |
| Check Server | `view-check` | disabled |  |
| Live Editing: Off | `view-live` | disabled |  |
| Collapse Ribbon | `view-collapse` | pass | GanttChart |
| Window > New Window | `view-window:new` | pass | GanttChart |
| Window > Switch Windows | `view-window:switch` | pass | GanttChart |
| Window > Arrange All | `view-window:arrange` | pass | GanttChart |
| Window > Hide | `view-window:hide` | pass | GanttChart |
| Window > Unhide | `view-window:unhide` | pass | GanttChart |
| Window > Table only | `view-window:table` | pass | GanttChart |
| Window > Chart only | `view-window:chart` | pass | GanttChart |
| Macros > Record New Macro | `view-macros:record` | pass | GanttChart |
| Macros > Macro Security... | `view-macros:security` | pass | MacroSecurity |

### Format

| command | id | result | opened |
|---|---|---|---|
| Text Styles | `format-text-styles` | pass | TextStyles |
| Gridlines > Row lines | `format-gridlines:rows` | pass | GanttChart |
| Gridlines > Column lines | `format-gridlines:columns` | pass | GanttChart |
| Gridlines > Status date line | `format-gridlines:status` | pass | GanttChart |
| Gridlines > Gridlines... | `format-gridlines:dialog` | pass | Gridlines |
| Gridlines > Progress Lines... | `format-gridlines:progress` | pass | ProgressLines |
| Layout | `format-layout` | pass | Layout |
| Insert Column | `format-insert-column` | pass | InsertColumn(8) |
| Column Settings > Insert a column... | `format-column-settings:insert` | pass | InsertColumn(8) |
| Column Settings > Reset to the Entry table | `format-column-settings:reset` | pass | GanttChart |
| Column Settings > Show outline numbers | `format-column-settings:outline` | pass | GanttChart |
| Column Settings > Hide outline numbers | `format-column-settings:plain` | pass | GanttChart |
| Custom Fields | `format-custom-fields` | pass | CustomFields |
| Format > Critical Tasks | `format-bars:critical` | pass | GanttChart |
| Format > Slack | `format-bars:slack` | pass | GanttChart |
| Format > Late Tasks | `format-bars:late` | pass | GanttChart |
| Format > Slippage | `format-bars:slippage` | pass | GanttChart |
| Format > Baseline | `format-bars:baseline` | pass | GanttChart |
| Format > Show Baseline | `format-bars:base:0` | pass | GanttChart |
| Format > Show Baseline1 | `format-bars:base:1` | pass | GanttChart |
| Format > Show Baseline2 | `format-bars:base:2` | pass | GanttChart |
| Format > Show Baseline3 | `format-bars:base:3` | pass | GanttChart |
| Format > Show Baseline4 | `format-bars:base:4` | pass | GanttChart |
| Format > Show Baseline5 | `format-bars:base:5` | pass | GanttChart |
| Format > Show Baseline6 | `format-bars:base:6` | pass | GanttChart |
| Format > Show Baseline7 | `format-bars:base:7` | pass | GanttChart |
| Format > Show Baseline8 | `format-bars:base:8` | pass | GanttChart |
| Format > Show Baseline9 | `format-bars:base:9` | pass | GanttChart |
| Format > Show Baseline10 | `format-bars:base:10` | pass | GanttChart |
| Format > Task Path: Predecessors | `format-bars:path:predecessors` | pass | GanttChart |
| Format > Task Path: Driving Predecessors | `format-bars:path:driving` | pass | GanttChart |
| Format > Task Path: Successors | `format-bars:path:successors` | pass | GanttChart |
| Format > Task Path: Driven Successors | `format-bars:path:driven` | pass | GanttChart |
| Format > Remove Task Path Highlighting | `format-bars:path:none` | pass | GanttChart |
| Format > Links: elbow | `format-bars:links:elbow` | pass | GanttChart |
| Format > Links: straight | `format-bars:links:straight` | pass | GanttChart |
| Format > Links: hidden | `format-bars:links:hidden` | pass | GanttChart |
| Format > Taller bars | `format-bars:height:up` | pass | GanttChart |
| Format > Shorter bars | `format-bars:height:down` | pass | GanttChart |
| Format > Always roll up Gantt bars | `format-bars:rollup` | pass | GanttChart |
| Format > Show bar splits | `format-bars:splits` | pass | GanttChart |
| Format > Bar Styles... | `format-bars:dialog` | pass | BarStyles |
| Critical Tasks | `format-critical` | pass | GanttChart |
| Slack | `format-slack` | pass | GanttChart |
| Baseline | `format-baseline` | pass | GanttChart |
| Outline Number | `format-outline-number` | pass | GanttChart |
| Project Summary Task | `format-project-summary` | pass | GanttChart |
| Summary Tasks | `format-summary-tasks` | pass | GanttChart |
| Timeline | `format-timeline` | pass | GanttChart |
| Drawing > Line | `format-drawing:Line` | pass | GanttChart |
| Drawing > Arrow | `format-drawing:Arrow` | pass | GanttChart |
| Drawing > Rectangle | `format-drawing:Rectangle` | pass | GanttChart |
| Drawing > Oval | `format-drawing:Oval` | pass | GanttChart |
| Drawing > Text Box | `format-drawing:TextBox` | pass | GanttChart |
| Show Drawings | `format-show-drawings` | pass | GanttChart |

### Help

| command | id | result | opened |
|---|---|---|---|
| Help | `help-help` | pass | About |
| About | `help-about` | pass | About |
| More > Keyboard Shortcuts | `help-more:keys` | pass | Options |
| More > What's New | `help-more:new` | pass | GanttChart |
| More > Feedback | `help-more:feedback` | pass | GanttChart |
| Check Collaborate | `help-check` | pass | HealthCheck |

### Formats

| format | direction | result | detail |
|---|---|---|---|
| pdf | export | pass | 33862 bytes |
| html | export | pass | 22174 bytes |
| xlsx | export | pass | 9098 bytes |
| csv | export | pass | 3109 bytes |
| xml | export | pass | 65695 bytes |
| mpp | export | pass | 68096 bytes |
| mpt | export | pass | 68096 bytes |
| xlsx | import | pass | 32 tasks |
| csv | import | pass | 32 tasks |
| xml | import | pass | 32 tasks |
| mpp | import | pass | 32 tasks |
| mpt | import | pass | 32 tasks |

### Scenarios

| scenario | result | detail |
|---|---|---|
| macro record and run | pass | Recorded Macro1: 2 command(s); Ran Macro1: 2 command(s) (rerun after the fix to the scenario below) |
| window tabs | pass | No window is hidden. |
| dictionary download | pass | 1230571 bytes, checksum matched |
| compare projects dialog | pass | dialog CompareProjects |
