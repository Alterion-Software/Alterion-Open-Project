# aop-app on gpui

The interface is raw gpui 0.3.0 (vendored, patched to build on stable). No
gpui-component, no webview, no Dioxus. The old Dioxus crate is the reference
for what every surface did; each stub names the file it comes from with a
`PORT:` line and lists what is left under `TODO(port)`.

## Shape

```text
main.rs        handoff -> applog -> gpui app -> one window (1560x980, min 1024x640,
               client decorations) -> Entity<AppState> -> Workspace
workspace.rs   root view: layout, status bar, timers, keyboard, run_action
  ribbon::TitleBar   chrome::drag_region + chrome::window_buttons
  ribbon::Ribbon     tab strip + ribbon body
  gantt::TimelineBand
  panes::Panes       grid::TaskGrid | gantt::GanttChart, or views::ViewHost
  status bar         (workspace.rs)
  overlays           backstage::Backstage, popups::CellPopups,
                     versions::HistoryAndSync, views::SpellingPanel,
                     contextmenu::ContextMenuHost, dialogs::DialogHost,
                     welcome::Welcome, splash (workspace.rs)
```

## Rules every port follows

1. **State.** There is one `Entity<AppState>`. Read it with
   `state.read(cx)`; write it with `state.edit(cx, |s| ...)` (the `Edit`
   trait in `state.rs`), which notifies for you. Every mutation goes through
   an `AppState` method, as before, so undo and rescheduling cannot be
   forgotten. Do not add fields to `AppState` for pointer position, hover or
   draft text: those are the small entities in `workspace::Shared`
   (`hovered`, `pointing`, `drafting`, `grid_scroll`, `chart_scroll`), kept
   apart so moving a mouse does not redraw the plan.
2. **Views.** Every surface is a struct with
   `pub fn new(shared: &Shared, window: &mut Window, cx: &mut Context<Self>) -> Self`
   and `impl Render`. It keeps `shared` and any local UI state (open menus,
   `Entity<TextInput>`s, scroll handles) on itself. The workspace mounts each
   overlay only while its state says so (`state.dialog.is_some()` and so on),
   so a host can assume it has something to show. Keep the public names in
   the stubs; other files and the workspace already call them.
3. **Actions.** Keyboard shortcuts are data (`keymap::Keymap`) installed as
   gpui `KeyBinding`s of one action, `keymap::Run(Action)`, in the
   `"Workspace"` key context, and reinstalled when the keymap changes. Run any
   command a button shares with a shortcut through
   `workspace::run_action(&state, action, cx)`. Text inputs bind their own keys
   in the `"TextInput"` context, which wins while they have focus. Escape is
   `workspace::Cancel`.
4. **Clicks.** `on_click(move |_, _, cx| state.edit(cx, |s| s.method()))`. Clone
   the `Entity` into the closure; never hold `state.read(cx)` across an
   `edit`.
5. **Theme.** Colours come from `cx.colours()` (`theme::ActiveTheme`), a
   struct of `Hsla` named after the old CSS custom properties: `var(--line-soft)`
   is `colours.line_soft`. Light and dark have the old values exactly. Never
   write a hex colour in a view. Sizes from `theme::text` and
   `theme::metrics`; the raised surface from `theme::panel`.
6. **Primitives, one place each.**
   - icons: `icons::icon(name, size, cx)`, an `svg()` from the asset source in
     `icons.rs`. Set a colour with `.text_color` after; svg does not inherit.
   - text input: `controls::TextInput` (`new` single line, `multi_line`),
     events `TextInputEvent::{Changed, Submit, Cancel, Leave}`.
   - `controls::{Button, Checkbox, Select, Tooltip, Scrollbar}`.
   - floating: `floating::modal`, `floating::popover`, `floating::menu`
     with `MenuItem`. Dismissal is the caller's callback.
   - long lists: `viewport::virtual_rows` (uniform_list), or
     `viewport::lines_in_view` with `GridScroll` when two panes must scroll
     as one.
   - charts and anything drawn: `canvas` with `paint_quad` and `PathBuilder`
     (see `crates/aop-launcher`).
7. **Background work.** `cloud::off_thread(cx, work, |outcome, cx| ...)`:
   the work runs on a thread, the answer lands on the interface thread with
   the app in hand. Timers are `cx.spawn` loops on the workspace (see
   `every` in `workspace.rs`).
8. **Comments** explain why, in full sentences, as the rest of the crate
   does. No em dashes anywhere.
9. **Edits and the log.** An edit the macro vocabulary names records its
   `Cmd` with `AppState::record` before it changes anything. Any other edit
   to the plan calls `checkpoint_unscripted` instead of `checkpoint`; the
   `Edit` trait then writes what the edit left different into the change
   log as a `patch` command (`aop_core::patch`), so the log and the other
   copies of a shared plan get it too. View settings (column widths, Field
   Settings) are not plan edits and are not logged.
