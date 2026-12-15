# Writing awak plugins

A plugin adds things to awak without changing awak itself: a Jenkins
plugin can list builds in the sidebar, show a page with *Build* and
*Give to Haruka* buttons, and give agents a tool to read a build's log.

A plugin is **its own program**. awak starts it and they talk JSON-RPC
over the plugin's stdin and stdout. Write it in Rust with the
[`awak-plugin`](../crates/awak-plugin) crate (this guide), or in any
language that can read and write lines of JSON (see
[plugin-api.md](plugin-api.md), the full protocol).

> The plugin UI (pages, sidebar, settings) is in the desktop app for now.
> Tools and events work everywhere awak runs.

## What a plugin can add

| | What it is | In the plugin |
|---|---|---|
| **Pages** | Its own pages, listed in the sidebar under *Plugins*. A page is made of blocks: text, item cards (status, link, buttons), a table, a form, buttons. | `Info::page`, `Plugin::page` |
| **Sidebar section** | A titled list of items with a status dot; a click opens the item's link or the plugin's page. | `Info::sidebar`, `Plugin::sidebar` |
| **Settings** | Fields on awak's Settings page (text, secret, number, true/false, choice). awak stores them and hands them to the plugin. | `Info::setting`, `Plugin::settings_changed` |
| **Tools for agents** | Tools Claude can call in every awak chat, next to awak's own `search`. | `Info::tools`, `Plugin::tools`, `Plugin::call_tool` |
| **Events** | When a chat or a crew job finishes. | `Info::event`, `Plugin::event` |
| **A timer** | Runs every N seconds, e.g. to poll a build server. | `Plugin::tick_every`, `Plugin::tick` |

And through `Host` it can ask awak to:

- show a notification (`host.notify`),
- add a job to a crew member's backlog (`host.add_job`),
- send a message to a chat (`host.send`),
- list workspaces and crew (`host.workspaces`, `host.crew`),
- fetch its sidebar or a page again (`host.refresh_sidebar`, `host.refresh_page`).

## A first plugin

```sh
cargo new --bin my-plugin
cd my-plugin
cargo add awak-plugin --path /path/to/awak/crates/awak-plugin
```

`src/main.rs`:

```rust
use awak_plugin::*;

struct Mine;

impl Plugin for Mine {
    fn info(&self) -> Info {
        Info::new("mine", "0.1.0", "My first plugin").page("main", "Mine")
    }

    fn page(&mut self, _page: &str, _host: &Host) -> View {
        View::new("Mine")
            .text("Hello from **my plugin**.")
            .items(vec![Item::new("a", "Something").status(Status::Ok).action("poke", "Poke")])
    }

    fn action(&mut self, call: ActionCall, _host: &Host) -> ActionResult {
        ActionResult::toast(&format!("{} on {:?}", call.action, call.item))
    }
}

fn main() {
    awak_plugin::run(Mine);
}
```

`plugin.json`, next to the program:

```json
{ "name": "mine", "command": "./my-plugin", "description": "My first plugin" }
```

## Install it

From its Rust project (with `plugin.json` next to `Cargo.toml`):

```sh
awak plugin install ./my-plugin          # builds it (release), copies it in, starts it
awak plugin list                         # name, version, state
awak plugin restart mine                 # e.g. after it crashed
awak plugin remove mine                  # stops and deletes it
```

While developing, **link** it instead: nothing is copied, awak runs the
debug build from your project, so a change is one build and one restart
away:

```sh
awak plugin install --link ./my-plugin
cargo build                              # in ./my-plugin, after each change
awak plugin restart mine                 # or Settings → Plugins → Restart
```

In the app the same is in **Settings → Plugins**: *Install from
folder* (with a *for development (link)* box), *Restart*, *Remove* and
*Reload plugins*. A running awak starts a newly installed plugin at once;
otherwise it starts with awak.

A folder holding an already built plugin (its program and `plugin.json`)
installs the same way, without building. By hand: copy both into
`<awak data>/plugins/<name>/` (macOS: `~/Library/Application
Support/awak/plugins/`, Linux: `~/.local/share/awak/plugins/`) and press
*Reload plugins*.

### From a git repo

A plugin can come from a git repo, and one repo can hold several plugins,
each in its own folder with its `plugin.json`:

```sh
awak plugin find --git git@example.com:acme/awak-plugins.git      # the plugin folders, name and description
awak plugin install --git git@example.com:acme/awak-plugins.git \
    --ref main --path plugins/jenkins --path plugins/deploys     # one or several folders
awak plugin install --git https://example.com/acme/mine.git      # a repo with one plugin
```

- **The repo**: an `https://` or `ssh://` URL, `git@host:owner/repo`, or a
  folder's full path. git runs as you, with your own access (ssh keys, a
  credential helper), so private repos work. awak refuses URLs with a
  password or token in them (keep those in git's credential helper),
  `ext::` URLs and anything that looks like an option.
- **The ref** (`--ref`): a branch, a tag or a commit (full or short);
  without one, the repo's default branch.
- **The folder** (`--path`, repeat it for several): without one, the
  repo's root if it is a plugin, else its only plugin. Folders and the
  links in them must stay inside the repo.

Installing builds a Rust plugin (which runs its build script) as for a
folder: install only from repos you trust. awak keeps one clone per repo
in `<awak data>/plugin-src/` and checks out only the folders it installs;
each plugin's `source.json` says where it came from and which commit is
installed. `awak plugin list` shows it.

**Updates.** A plugin on a branch is updated automatically: awak checks
its branch a minute after it starts and then every few hours; a new
commit is built, installed and the plugin restarted. If that fails, the
installed version keeps running and the error shows in Settings →
Plugins (and once as a notification). A tag or a commit is pinned and
never changes. Update now, or with automatic updates off:

```sh
awak plugin update jenkins            # fetch; reinstall if the branch moved on
awak plugin update --all --force      # every git plugin, rebuilt even at the same commit
awak plugin source jenkins --ref release/2.x      # follow another branch (installed now)
awak plugin source jenkins --ref 4f2a9c1          # pin a commit
awak plugin source jenkins --auto-update off
```

Plugins from one repo share its clone: one fetch updates each of them,
and a plugin whose folder did not change in the new commit is not
reinstalled or restarted.

In the app, **Settings → Plugins → Add from git** does the same: type the
repo and a ref, *Find plugins* lists its plugin folders to tick, then
*Install* (with *Update automatically*). Each git plugin shows its repo,
ref and commit, an *Update automatically* box, a ref to *Switch* to, the
last check and a *Reload from repo* button (fetch and reinstall now).

Its page shows in the sidebar under *Plugins*; its state, last error and
settings are in Settings → Plugins.

The plugin runs in its own folder, with `AWAK_PLUGIN_DIR` and `AWAK_DATA`
set. Anything it prints to stderr goes to awak's log (the last line shows
in Settings → Plugins). Its stdout is the protocol: print nothing else
there.

## Test it with an agent

`awak mcp-control` lets Claude Code drive the running awak: install your
plugin, open its page, take a screenshot, press its buttons, fire events,
read its logs, restart it after a build.

```sh
claude mcp add awak -- awak mcp-control --only plugins,window
```

Then ask, for example: *"Install ./my-plugin linked, open its page,
screenshot it, submit the form with a test value and check the log."*
The tools and more uses are in [Controlling awak from an
agent](control-mcp.md).

## Pages

A page is a title and blocks, drawn by awak:

```rust
View::new("Builds")
    .text("3 jobs, **1 failing**")                         // markdown
    .items(vec![
        Item::new("deploy-api", "deploy-api #412")
            .subtitle("failed 3 min ago")
            .status(Status::Failed)                          // ok, failed, running, waiting, info
            .url("https://ci/job/deploy-api/412")            // an Open button
            .action("build", "Rebuild"),                     // buttons → Plugin::action
    ])
    .table(&["Job", "Last"], vec![vec!["docs".into(), "#31".into()]])
    .form("trigger", vec![Field::string("branch", "Branch").value("main")], "Build")
    .buttons(vec![Action::new("refresh", "Refresh now")])
```

A button press or a form submit calls `Plugin::action` with an
`ActionCall`: which page (`source: "page:<id>"` or `"sidebar"`), the
action's id, the item's id (for item buttons) and the form's values. It
answers with an `ActionResult`: a toast, `refresh` (fetch the page again)
and/or a link to `open`.

When something changes on its own (a timer, an event), call
`host.refresh_page("<id>")` and `host.refresh_sidebar()`.

## Settings

```rust
Info::new("jenkins", "0.1.0", "Jenkins builds")
    .setting(Field::string("url", "Jenkins URL").help("e.g. https://ci.example.com"))
    .setting(Field::secret("token", "API token"))
```

awak shows them in Settings → Plugins and stores them in the plugin's
folder (`settings.json`, readable only by the user). `settings_changed`
gets them at start and after every Save, secrets in clear text. The UI
never shows a saved secret again: leaving the field empty keeps it.

## Tools for agents

```rust
fn tools(&self) -> Vec<Tool> {
    vec![Tool {
        name: "log".into(),
        description: "The end of a Jenkins job's last build log".into(),
        input_schema: json!({"type": "object", "properties": {"job": {"type": "string"}}, "required": ["job"]}),
    }]
}

fn call_tool(&mut self, name: &str, args: &Value, _host: &Host) -> Result<String, String> {
    match name {
        "log" => self.log_tail(args["job"].as_str().unwrap_or("")),
        _ => Err(format!("no tool {name}")),
    }
}
```

Claude sees it as `mcp__awak__<plugin>__<tool>` (here
`mcp__awak__jenkins__log`). Tools are listed when a chat's Claude starts:
after installing a plugin, start a new chat (or stop and resume one) for
its tools. Calls go through awak's permission prompt like any other tool;
"Always allow … here" and trusted workspaces apply.

## Events

```rust
Info::new(...).event("chat.finished").event("job.finished")

fn event(&mut self, ev: &Value, host: &Host) {
    if ev["type"] == "job.finished" {
        host.notify("Job done", ev["job"]["title"].as_str().unwrap_or(""), None);
    }
}
```

See [plugin-api.md](plugin-api.md#events) for what each event carries.

## Examples

- [`examples/plugins/hello`](../examples/plugins/hello): every extension
  point, small enough to copy.
- [`examples/plugins/jenkins`](../examples/plugins/jenkins): Jenkins
  builds in the sidebar, a page with *Build* and *Give to <crew member>*,
  tools `status`, `build` and `log`, a notification when a job turns red.

## Tips

- Keep handlers quick: awak waits up to 30 s for an answer. Do slow work
  in `tick` and keep the result.
- One plugin, one name: the folder, `plugin.json`'s `name` and
  `Info::new`'s name should match.
- Version your plugin (`Info::new(_, "0.2.0", _)`): Settings shows it.
- Test without awak: `awak_plugin::serve` runs the loop on any streams
  (see the crate's tests), or pipe JSON lines into the binary.
