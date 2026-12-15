# Playbooks

A playbook is a saved multi-step workflow — "release", "upgrade
dependencies", "add a feature flag" — that awak runs on one repository or on
many at once. Each repository becomes a crew job, and the job's chat gets the
steps one at a time. awak comes with those three; make your own under
**Knowledge → Playbooks**, or let awak learn one from work you keep repeating.

## The file

A playbook is a folder, `<data>/playbooks/<name>/`, so it can be read, edited
by hand and shared:

- `playbook.md`: the playbook itself (below).
- `scripts/`: files its steps run (optional).
- `SKILL.md`: a skill its jobs read first (optional).

```markdown
---
name: upgrade-http-client
description: Upgrades the HTTP client and fixes its callers.
param.version: The version to upgrade to | 1.7.0
model: <a model, optional; default: the crew worker model>
concurrency: 3
pilot: 2
---
What the agent should know first: the goal, what to watch for.

## Bump it
@run: sh {scripts}/bump.sh {version}

## Fix the callers
Fix what the new interceptors API broke.

## Commit
@gate
Commit on deps/http-{version}. Do not push.
```

- **Front matter**: `name` (lowercase words with hyphens) and `description`
  are required. `param.<name>: <what it is> | <default>` declares a value the
  run asks for (without a default, the run must give one). Optional: `model`,
  `account`, `skill` (a skill's name to use), `concurrency`, `pilot`. Learned
  playbooks also keep `learned_from`, `learned_usd`, `learned_tokens` and
  `todo` (the repositories left).
- **The text before the first step** is sent with the first step.
- **Each `## ` heading is a step** (a `## ` inside a code fence is not). At a
  step's top:
  - `@run: <command>`: awak runs it in the repository first (with `sh -c`, up
    to 10 minutes). A step with only a command needs no agent when it works;
    when it fails, the agent gets its output and finishes the step. With
    instructions too, the agent gets the command's output with them.
  - `@gate`: the step waits for your OK (on the run view, or
    `awak playbook ok <run>`).
  - `@model: <model>`: this step runs on another model (the chat's Claude
    starts again on it; the conversation goes on).
- **`{name}`** is replaced by a parameter's value; in a command it is quoted
  for the shell. awak fills in `{repo}` (the folder), `{repo_name}`,
  `{scripts}` (the playbook's scripts folder) and `{playbook}`. Write
  `{{name}}` to keep braces as they are. A `{name}` that is not a parameter
  is an error, as are unknown keys and options, so typos show at once (the
  editor checks as you type).

## Running one

From **Run…** on the Playbooks tab, or

```
awak playbook run upgrade-http-client --repo ~/src/shop --repo ~/src/billing --param version=1.7.0 \
  [--crew Rina] [--model <model>] [--concurrency 3] [--pilot 2]
```

- One crew job per repository, on the named crew member's board, else on the
  least busy one's (per job). Jobs work in their repository and use the
  playbook's model, else the crew worker model (Settings).
- At most `concurrency` repositories at work at once (default: Settings' sub-
  agents per crew member); the crew's own limit applies too.
- **Pilot**: the first few repositories run alone; then the run waits for you
  (**Pilot done: run the other N**, or `awak playbook continue <run>`).
- The **run view** shows each repository × step (✓ done, ⚙ by script, ⏸
  waits for your OK, ✗ failed), what each step and each repository cost
  (tokens and API price), and, for a learned playbook, how that compares with
  the cost by hand. `awak playbook status <run>` prints the same.
- A job's result is its last reply and each step's mark. Stopping a run stops
  its running jobs; nothing more starts.

## Learning from repetitive work

awak looks at the work it has records of — crew jobs (their title and the start
of their instructions) and chats (their first prompt) — every minute, without
AI. Each objective becomes a set of words with the repositories' names, links,
paths and lone numbers taken out; objectives that share at least half their
words are one group. A group done **3 times, at least 2 of them finished**,
is shown once as a notification, and as a card on the Team board and the
Playbooks tab:

> You've done "upgrade the HTTP client to 1.x" in 3 repos (≈ $1.37, 52k tokens
> each). 27 similar repos left?

"Left" counts the group's unfinished repositories and the git folders next to
the ones done. **Dismiss** puts a card away for good. A playbook's own jobs are
not counted (that work is learned already).

**Learn it** shows what one agent turn will cost first, then starts a chat in a
repository the work was done in. Its prompt is built from awak's own records of
up to three finished runs, capped (about 6,000 characters each, 18,000 in all):
what was asked, the commands that ran, the files written, the commits made
meanwhile with the start of their diff (or the uncommitted diff), and the final
reply — not whole transcripts. The chat writes a `playbook.md`, scripts for the
mechanical part and optionally a `SKILL.md`, and hands them over with
`awak playbook draft --dir <folder>`.

The draft waits on the Playbooks tab. **Review** shows it, editable, with its
scripts and skill, what the work cost by hand, and the recommended model for the
rest (the crew worker model; set one in Settings if there is none). Saving
writes the playbook (with `learned_*` and `todo` in its front matter) and offers
its skill on the Skills page too. **Save and run on the N left…** opens the run
dialog with those repositories ticked and the cheaper model filled in.

## Sharing

```
awak playbook export upgrade-http-client --to ~/Downloads   # a .tar.gz with its scripts and skill
awak playbook import ~/Downloads/upgrade-http-client.playbook.tar.gz [--replace]
```

`import` also takes a folder or a bare `playbook.md`. Only `playbook.md`,
`SKILL.md` and `scripts/<name>` are read from an archive; a file that looks like
it holds a token or key is refused. `list`, `show`, `export` and `import` work
without awak running.
