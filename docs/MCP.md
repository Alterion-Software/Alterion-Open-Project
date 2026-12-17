# Working on a plan with an AI assistant (MCP)

Alterion Open Project can let an AI assistant, such as Claude Code, read and
edit the plan that is open in the window, while you watch. The assistant can
build a schedule, rename and move tasks, link them, book resources, change
calendars, set a baseline, save and export. Every change appears on screen as
it is made, can be undone with Ctrl+Z, and is written in the change log as
"AI assistant". The assistant is also told what you change, so the two of you
can work on the same plan at the same time.

This uses the Model Context Protocol (MCP), which is how assistants connect to
tools.

## How it fits together

```text
  AI assistant  --stdin/stdout, MCP-->  alterion-mcp  --127.0.0.1, token-->  Alterion Open Project
  (Claude Code)                         (the bridge)                         (the open window)
```

- `alterion-mcp` is a small program installed beside the application. The
  assistant starts it; you never run it yourself.
- The application listens on the loopback address only (127.0.0.1), on a
  port chosen at random each time it starts. It writes the port and a random
  key to `mcp.json` in its configuration folder:
  - Linux and macOS: `~/.config/alterion-open-project/mcp.json`
    (or `$XDG_CONFIG_HOME/alterion-open-project/mcp.json`)
  - Windows: `%APPDATA%\Alterion Open Project\mcp.json`
- The bridge reads that file and connects. If the application is not running,
  every tool answers with a message saying so, and the `open_app` tool can
  start it.

## Connecting Claude Code

Linux, after `install.sh` (which installs to `~/.local/bin` by default):

```sh
claude mcp add alterion-open-project -- ~/.local/bin/alterion-mcp project
```

Installed from the AUR, the bridge is `/usr/bin/alterion-mcp`. On Windows it is
`alterion-mcp.exe` in the installation folder: by default
`%LOCALAPPDATA%\Programs\Alterion Open Project\`, or
`C:\Program Files\Alterion\Alterion Open Project\` for an install for
everyone. On macOS it is inside the
application bundle:

```sh
claude mcp add alterion-open-project -- "/Applications/Alterion Open Project.app/Contents/MacOS/alterion-mcp" project
```

The `project` argument picks the application. The same bridge will serve the
other Alterion applications as they gain assistant support.

Other MCP clients are configured the same way: the command is the path to
`alterion-mcp`, and its one argument is `project`.

## Security

- **Local only.** The application listens on 127.0.0.1, never on a network
  address. Nothing outside the computer can reach it.
- **A key on every connection.** A connection must present the random 256 bit
  key from `mcp.json` before anything else; a wrong or missing key closes the
  connection without an answer. A new key is made each time the application
  starts. On Linux and macOS the file is readable by your user only (mode
  0600). Anything running as your user can read it, the same as it can read
  your plans; the key keeps out other users and other machines.
- **You are asked first.** The first time an assistant connects in a session,
  the application asks: *"An AI assistant wants to read and edit your plans in
  Alterion Open Project."* You can choose Deny, Allow for this session, or
  Always allow. Nothing about the plan is read until you answer, and closing
  the question without choosing counts as Deny.
- **Always visible.** While an assistant is connected, the title bar shows an
  "AI connected" chip. Click it to disconnect the assistant. If it connects
  again, you are asked again, unless you chose Always allow.
- **Your choice can be changed.** File, Options, General, "AI assistant": turn
  off "Let AI assistants connect" to refuse every connection, or press Forget
  to stop always allowing them.
- **Everything goes through the normal edit path.** The assistant's edits are
  checked by the same scheduling engine as yours, are undoable (one tool call
  is one undo step, so a batch of twenty tasks is undone in one go), and are
  sent to collaborators in a shared plan like any other change. A call that
  is refused, or that would leave the plan unable to schedule (a link loop,
  for example), changes nothing.
- **Unsaved work is protected.** `open_file` and `new_project` refuse to throw
  away unsaved changes unless the assistant passes `discard_unsaved: true`,
  which it should only do after asking you. `save_as` and `export` refuse to
  replace an existing file unless told to overwrite it.

## Tools

Tasks are identified by their **uid**, which never changes. Row numbers move
as tasks are inserted and deleted; tools report them only for reference.
Durations are text like `3d`, `4h`, `2w` or `3d?`; lags like `2d`, `-1d`,
`50%` or `3ed` (elapsed days); dates are ISO, `2027-03-01` or
`2027-03-01T13:00`. Units are percentages (`100` is full time). Outline
level 1 is the top level. Each call is all or nothing.

### Reading

| Tool | What it does |
| --- | --- |
| `get_project` | Name, file, dates, counts, calculation mode, whether there is unsaved work, undo and redo state |
| `list_tasks` | Tasks in outline order, with paging (`offset`, `limit`), chosen `fields`, and filters (`uids`, `text`, `max_outline_level`, `parent`, `critical_only`) |
| `get_task` | Every field of one task, with its children, predecessors, successors and assignments |
| `list_resources` | Resources with their rates, units, assignments and whether they are over allocated |
| `list_calendars` | Calendars with their working week and exceptions |
| `get_critical_path` | The critical chain from start to finish |
| `get_schedule_summary` | Start, finish, duration, work, cost, the tasks with least slack, over allocations |
| `get_selection` | The rows selected in the window |
| `list_templates` | The templates `new_project` can start from |

### Editing the plan

| Tool | What it does |
| --- | --- |
| `create_tasks` | Add a batch of tasks, with durations, dates, constraints, parents, predecessors and resources. Items can refer to each other by index |
| `update_tasks` | Change any of those fields on existing tasks |
| `delete_tasks` | Delete tasks (a summary takes its subtasks with it) |
| `indent_tasks`, `outdent_tasks` | Move tasks one outline level in or out |
| `move_tasks` | Move tasks, with their subtasks, before or after another task |
| `link_tasks`, `unlink_tasks` | Add or remove dependencies: FS, SS, FF or SF, with lag |
| `create_resources`, `update_resources`, `delete_resources` | Manage work, material and cost resources |
| `assign_resources`, `update_assignments`, `unassign_resources` | Book resources on tasks, with units and work |
| `set_working_time` | Change the working hours of days of the week in a calendar |
| `set_calendar_exceptions` | Add or remove holidays and other exceptions |
| `set_project_info` | Project name, start or finish date, schedule from start or finish, status date, author and so on |
| `set_baseline`, `clear_baseline` | Save or clear the baseline |
| `undo`, `redo` | Undo or redo the last change, whoever made it |

### The window and files

| Tool | What it does |
| --- | --- |
| `select_tasks` | Select tasks in the window, to show you what is being talked about |
| `scroll_to` | Bring a task into view and select it |
| `save` | Save to the plan's file |
| `save_as` | Save to a new path |
| `export` | Write a PDF, Excel workbook, Project XML or MPP file |
| `open_file` | Open a plan or an imported file |
| `new_project` | Start a new plan, blank or from a template |
| `open_app` | Start the application, optionally with a file, when it is not running |

### Following your changes

| Tool | What it does |
| --- | --- |
| `wait_for_changes` | Wait up to `timeout_seconds` for something to happen, and return what did since the cursor `since`: tasks added, changed or removed, other edits with who made them, the selection changing, a file opened or saved |

The same events are offered as the resource `alterion://project/changes`, which
a client can subscribe to and be notified when it changes.

## Things to know

- The assistant works on whatever plan is open in the window. Opening another
  plan, by you or by the assistant, changes what it sees.
- While a dialog such as Task Information is open, an assistant's edit still
  goes through, and the dialog's own Apply then works from what it read when
  it opened. Close dialogs before asking the assistant to edit the same task.
- The assistant cannot answer questions the application asks you, such as
  whether to save. It is told the plan has unsaved changes instead.
