# awak plugin API: protocol `awak-plugin/1`

This is the full protocol between awak and a plugin, for writing a plugin
in any language. In Rust, the [`awak-plugin`](../crates/awak-plugin) crate
implements it (see [plugins.md](plugins.md)).

## Overview

- A plugin is a program in its own folder: `<awak data>/plugins/<name>/`.
- awak starts it, in that folder, when awak starts (and on *Reload* /
  *Restart*), with `AWAK_PLUGIN_DIR` and `AWAK_DATA` set.
- They talk **JSON-RPC 2.0** over the plugin's **stdin** (from awak) and
  **stdout** (to awak): one JSON object per line, UTF-8, no other output
  on stdout. **stderr** is the plugin's log.
- Both sides send requests (with `id`, answered) and notifications (no
  `id`). Ids are each side's own; a reply carries the request's id.
- awak waits **30 seconds** for an answer, then gives up on that request.
- When awak stops the plugin it sends the notification `shutdown`, then
  closes stdin; the plugin should exit.

### Data folder

| OS | `<awak data>` |
|---|---|
| macOS | `~/Library/Application Support/awak` |
| Linux | `$XDG_DATA_HOME/awak` or `~/.local/share/awak` |
| any | `$AWAK_DATA` if set |

### plugin.json

```json
{
  "name": "jenkins",
  "command": "./jenkins-plugin",
  "description": "Jenkins builds in awak"
}
```

| Field | | |
|---|---|---|
| `name` | required | Unique; used in tool names (`<name>__<tool>`) and the UI. Letters, digits, `-`. |
| `command` | required | A string, or an array (program and arguments). A program starting with `./` is in the plugin's folder; otherwise it is looked up on `PATH`. |
| `description` | | Shown in Settings when the plugin's `initialize` answer has none. |

awak also keeps `settings.json` in the folder (see *Settings*). Anything
else in the folder is the plugin's own.

## Lifecycle

```
awak                                   plugin
 │ ── initialize {protocol, awak, settings} ──▶ │
 │ ◀── {name, version, description, contributes, protocol} ── │
 │ ── tools/list ──▶ (if contributes.tools)     │
 │ ── sidebar/get ──▶ (if contributes.sidebar)  │
 │            … requests both ways …            │
 │ ── shutdown (notification), stdin closed ──▶ │
```

## Methods awak calls

### `initialize` (request)

Params:
```json
{
  "protocol": "awak-plugin/1",
  "awak": { "version": "0.2.19" },
  "settings": { "url": "https://ci.example.com", "token": "…" }
}
```

Result: the plugin's **Info**:
```json
{
  "protocol": "awak-plugin/1",
  "name": "jenkins",
  "version": "0.1.0",
  "description": "Jenkins builds in awak",
  "contributes": {
    "pages": [ { "id": "builds", "title": "Jenkins builds", "icon": "🔧" } ],
    "sidebar": { "title": "Jenkins" },
    "settings": [ Field, … ],
    "tools": true,
    "events": [ "chat.finished", "job.finished" ]
  }
}
```

All of `contributes` is optional. A plugin answering another `protocol`
is not used (its state shows the mismatch).

### `settings/changed` (notification)

After the user saves the plugin's settings. Params: `{ "settings": { key: value } }`,
all values as strings, secrets in clear text.

### `page/get` (request)

Params: `{ "page": "<page id>" }`. Result: a **View**. Called when the page
is opened, on *Refresh*, after an action answered `refresh: true`, and
when the plugin asks (`awak/refresh` with `page`).

### `sidebar/get` (request)

Params: `{}`. Result: `{ "items": [ Item, … ] }`. Called at start, after an
action answered `refresh: true`, and when the plugin asks (`awak/refresh`
with `sidebar: true`).

### `action` (request)

A button pressed or a form submitted. Params:
```json
{
  "source": "page:builds",
  "action": "build",
  "item": "deploy-api",
  "values": { "branch": "main" }
}
```
`source` is `page:<id>` or `sidebar`; `item` is the item whose button it
was (or null); `values` are a form's fields (for a form's submit, `action`
is the form's id).

Result (all optional):
```json
{ "toast": "Build started", "refresh": true, "open": "https://ci/job/x" }
```
`toast` is shown; `refresh` makes awak fetch the page and sidebar again;
`open` is opened in the browser.

### `tools/list` (request)

Params: `{}`. Result: `{ "tools": [ { "name", "description", "inputSchema" } ] }`
(MCP tool shape; `inputSchema` is a JSON Schema). Agents see each tool as
`<plugin>__<tool>` through awak's MCP server, from the next chat start.

### `tools/call` (request)

Params: `{ "name": "<tool>", "arguments": { … }, "workspace": "<id>" }`
(`workspace`: the chat calling it, if known). Result (MCP shape):
```json
{ "content": [ { "type": "text", "text": "…" } ], "isError": false }
```

### `event` (notification)

An event the plugin listed in `contributes.events`. Params: the event
(see *Events*).

### `ping` (request)

Params: `{}`. Result: `{}`.

### `shutdown` (notification)

Exit soon. stdin closes after it.

## Methods the plugin calls

Requests get a result or a JSON-RPC error (`{"code": -32000, "message": …}`).

### `awak/notify` (notification or request)

Params: `{ "title": "…", "body": "…", "workspace": "<id or name>" }`
(`workspace` optional: the chat it is about). A toast in awak, and a
system notification when awak is not in front.

### `awak/refresh` (notification or request)

Params: `{ "sidebar": true }` and/or `{ "page": "<id>" }`. awak fetches
them again (a page only if it is open).

### `awak/log` (notification or request)

Params: `{ "message": "…" }`. A line in awak's log.

### `awak/workspaces` (request)

Params: `{}`. Result: `[ { "id", "name", "cwd", "kind", "status", "crew", "job" } ]`.
`kind`: `chat` or `terminal`; `status`: `idle`, `working`, `waiting`,
`stopped` or `error`.

### `awak/crew` (request)

Params: `{}`. Result: the crew members, as `awak crew` lists them (id,
name, status, jobs…).

### `awak/addJob` (request)

Params: `{ "crew": "<name or id>", "title": "…", "prompt": "…", "account": "<optional>" }`.
Adds a job to that crew member's backlog. Result: the job.

### `awak/send` (request)

Params: `{ "workspace": "<name or id>", "text": "…" }`. Sends a message to
that workspace's agent (it shows as from the plugin). Result:
`{ "workspace": "<name>" }`. Every message wakes the agent for a turn and
stays in its context, so send a short summary (what finished, what failed)
and let the agent read details with one of your tools. A message over 4,000
characters reaches a chat as its start, with the whole text in a file the
agent can read.

## Types

### View

```json
{ "title": "Jenkins builds", "blocks": [ Block, … ] }
```

### Block

Every block has a `type`:

| `type` | Fields | Shown as |
|---|---|---|
| `text` | `text` (markdown) | text |
| `items` | `items`: [Item] | cards |
| `table` | `columns`: [string], `rows`: [[string]] | a table |
| `form` | `id`, `fields`: [Field], `submit` (button label) | fields and a submit button; submitting sends `action` with `action` = the form's `id` and `values` |
| `buttons` | `actions`: [Action] | a row of buttons |

### Item

```json
{
  "id": "deploy-api",
  "title": "deploy-api #412",
  "subtitle": "failed 3 min ago",
  "status": "failed",
  "url": "https://ci/job/deploy-api/412",
  "actions": [ Action, … ]
}
```
`status`: `none` (default), `ok`, `failed`, `running`, `waiting`, `info`
(a colored dot). On a page, `url` adds an *Open* button; in the sidebar a
click opens `url` (or the plugin's first page).

### Action

```json
{ "id": "build", "label": "Build", "style": "primary" }
```
`style`: `primary`, `danger` or empty.

### Field

```json
{ "key": "token", "label": "API token", "type": "secret", "help": "…", "options": [], "value": "" }
```
`type`: `string` (default), `secret` (hidden; never shown again once
saved), `number`, `bool` (`"true"`/`"false"`), `select` (one of
`options`). `value`: the starting value (forms).

## Events

| `type` | Fields |
|---|---|
| `chat.finished` | `workspace`: {id, name, cwd}, `text`: the final reply |
| `job.finished` | `job`: {id, title, crew}, `workspace`: {id, name, cwd}, `result` |

## Settings

awak stores a plugin's settings in `<plugin folder>/settings.json`
(mode 0600), as a JSON object of strings. Secrets are kept there and sent
to the plugin (`initialize`, `settings/changed`) but never back to the UI.

## Example session

```
→ {"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocol":"awak-plugin/1","awak":{"version":"0.2.19"},"settings":{}}}
← {"jsonrpc":"2.0","id":1,"result":{"protocol":"awak-plugin/1","name":"hello","version":"0.1.0","contributes":{"pages":[{"id":"main","title":"Hello"}]}}}
→ {"jsonrpc":"2.0","id":2,"method":"page/get","params":{"page":"main"}}
← {"jsonrpc":"2.0","id":1000001,"method":"awak/workspaces","params":{}}
→ {"jsonrpc":"2.0","id":1000001,"result":[{"id":"a1","name":"api", …}]}
← {"jsonrpc":"2.0","id":2,"result":{"title":"Hello","blocks":[{"type":"text","text":"awak has 1 workspace"}]}}
→ {"jsonrpc":"2.0","id":3,"method":"action","params":{"source":"page:main","action":"greet","item":null,"values":{"name":"Ana"}}}
← {"jsonrpc":"2.0","method":"awak/refresh","params":{"sidebar":true}}
← {"jsonrpc":"2.0","id":3,"result":{"toast":"Hello Ana!","refresh":true}}
```

(`→` awak to plugin, `←` plugin to awak.) Note the plugin calling
`awak/workspaces` while answering `page/get`: requests may interleave.

## Versioning

The protocol is `awak-plugin/1`. Additions that old plugins can ignore
(new optional fields, methods, block types, events) keep the version; a
change that breaks plugins gets `awak-plugin/2`. awak ignores fields it
does not know, and draws an unknown block type as a note; plugins should
ignore unknown fields and methods (answer unknown requests with error
`-32601`).
