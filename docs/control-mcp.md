# Controlling awak from an agent (`awak mcp-control`)

`awak mcp-control` is an MCP server that lets an agent (Claude Code or any
MCP client) drive the awak running on the same computer: test a plugin,
look at and use the window, start and talk to workspaces, give the crew
jobs. It talks to the app through its control socket (the one the `awak`
command uses), so the app must be running.

## Set it up

```sh
claude mcp add awak -- awak mcp-control                        # all tools
claude mcp add awak -- awak mcp-control --only plugins,window  # just these groups
```

Or for one project, in its `.mcp.json` (handy in a plugin's repository):

```json
{ "mcpServers": { "awak": { "command": "awak", "args": ["mcp-control", "--only", "plugins,window"] } } }
```

To drive another awak (a test copy with its own data folder), set
`AWAK_DATA` for the server: `"env": {"AWAK_DATA": "/tmp/awak-test"}`.

## The tools

| Group | Tool | What it does |
|---|---|---|
| plugins | `plugin_list` | Plugins: status, last error, version, contributions, sidebar items, settings (secrets left out) |
| | `plugin_install` | Install from a folder or Rust project (built first) and start it; `link` runs it from the project |
| | `plugin_restart` | Restart one, e.g. after a rebuild |
| | `plugin_remove` | Stop and delete one |
| | `plugin_logs` | Its last lines: stderr, `awak/log`, starts, stops and unexpected exits (with the exit code); kept across restarts |
| | `plugin_page` | A page's blocks as JSON, straight from the plugin |
| | `plugin_action` | Call an action (button, item action, form submit) straight; returns toast/refresh/open |
| | `plugin_settings` | Save settings as the settings page does |
| | `plugin_tool` | Call a tool the plugin gives agents (`<plugin>__<tool>`) |
| | `plugin_event` | Send a test event (e.g. `chat.finished`) and say which plugins got it |
| window | `ui_state` | What the window shows: page, open workspace, plugin page (view, error, typed values), notifications, message box text, running sub-agents, plugins |
| | `ui_navigate` | Go to a page: workspace, plugin, crew, settings, schedules, knowledge, team, new, hire |
| | `ui_screenshot` | A PNG of the window (or saved to `path`); `wait_ms` lets a page load first |
| | `ui_click` | Press a button on the open plugin page as the user would (types form values first); the window shows the toast and refreshes |
| | `ui_type` | Type into the open workspace's message box; `send` presses Send |
| | `ui_resize` | Resize the window |
| | `ui_clear_toasts` | Close the notifications on screen |
| | `notify` | Show a notification |
| workspaces | `workspace_list`, `workspace_new`, `workspace_send` (with `wait` for the reply), `workspace_read`, `workspace_interrupt`, `ask` | Run agents |
| crew | `crew_list`, `job_add`, `job_list` | The crew and their boards |

The window tools need the desktop app; under `awak serve` they answer
that no window is open, and the other groups work as usual.

## Scenarios

**Testing a plugin while writing it.** With `--only plugins,window`, ask
the agent to build and check it end to end:

1. `plugin_install` with `link: true` (runs your debug build in place).
2. `ui_navigate` to `plugin` / its page, then `ui_screenshot` (with
   `wait_ms: 500`): does the page look right?
3. `ui_click` its buttons and forms; read the answer and `ui_state`
   (toasts, the refreshed view, sidebar items).
4. `plugin_settings` to try settings, `plugin_tool` for its agent tools,
   `plugin_event` to fire `chat.finished` without running a chat.
5. Something wrong: `plugin_logs` (stderr, crashes with exit codes).
   Fix, `cargo build`, `plugin_restart`, repeat.

**Checking a layout.** `ui_resize` to a narrow width, `ui_screenshot`,
and compare; useful for plugin pages with tables or long text, and for
awak's own pages while working on awak.

**Reproducing a bug report.** `ui_navigate` to the workspace, `ui_type`
the message (e.g. a `/` command to see completion), `ui_screenshot`, and
`ui_state` for exactly what the window holds.

**A supervising agent.** One agent fans work out: `workspace_new` in each
repository with a prompt, `workspace_send` with `wait` to collect the
replies, `workspace_interrupt` when one goes astray; or `ask` for one-off
questions in a folder.

**Feeding the crew.** An agent triaging issues or alerts adds jobs with
`job_add` and checks progress with `job_list`, while awak runs them.

**Long scripts.** `notify` when a long run finishes, so it shows in awak
and on the desktop.

## Safety

These tools can do what you can do in awak: start agents, send them
messages, change plugin settings. Offer only the groups a task needs
(`--only`). The socket is readable by your user only. There is no tool to
answer a permission request: an agent cannot approve another agent's
actions.
