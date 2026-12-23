---
name: awak
description: Hand work to the user's awak crew and check on it from any agent or terminal, with the `awak` command - add jobs to a crew member's board, request a code review, run a playbook on many repositories, message an awak chat and read its reply, see what is running and what it cost. Use when the user mentions awak, their crew or a crew member by name (e.g. "give this to Rina", "have awak review this PR", "what is my crew doing", "upgrade this library in all our repos with awak", "which chats cost the most"). Not for making awak plugins (use awak-plugin).
---

# Using awak from outside it

[awak](https://awak.sh) runs a crew of Claude Code and Codex agents. This
skill is for an agent that is **not** one of them: it hands work over with
the `awak` command and reads back what came of it.

**Are you inside awak?** If `AWAK_WORKSPACE` is set, awak started you and its
own instructions apply; follow those where they differ from this.

## Before anything else

```
awak crew      # the crew, with how much each is doing
```

- `command not found`: awak is not installed. Point the user to
  https://awak.sh; do not install it yourself unless they ask.
- `cannot reach awak … Is the app running?`: ask the user to open awak (or
  start `awak serve`). Do not start it yourself: a second one on another
  data folder would not have their crew.
- No crew: jobs need a crew member. The user hires one in the window
  (**+ Hire**).

## Give someone a job

```
awak job add "Add a CSV export to orders" "<full instructions>" --crew Rina
```

- The job runs in a chat of its own and knows nothing of this conversation.
  Write instructions that stand alone: the goal, the files or links that
  matter, what is already decided, how to check it is done.
- It works in the crew member's folder. For another folder use `awak new`,
  which picks the least busy member unless told:
  `awak new --cwd ~/src/api --name "Fix login" --crew Kai "<instructions>"`.
  `awak new` has no `--budget`. For another folder *and* a budget, use
  `awak job add … --budget` and start the instructions with "Work in
  /full/path."
- In a git repository it normally gets its own branch and worktree, so it
  does not see uncommitted changes here. Say so, or have the user commit
  first. `--no-worktree` makes it work in the folder itself, beside anyone
  else working there.
- `--budget '$5'` or `--budget 2M` (tokens), on `awak job add`, pauses it at that point instead
  of going over. Quote the dollar sign.
- Several independent pieces: one job each. Pieces that depend on each other:
  one job, or add the next once the first is done.

Tell the user what you added and to whom, then stop. Do not do the same work
yourself meanwhile.

## See how it is going

```
awak job list --crew Rina      # Backlog, Doing and Done
awak list                      # every chat: name, status, last reply
awak read <chat> -n 3          # a chat's last 3 replies
```

A job's chat is named after the crew member and the title
(`rina-add-a-csv-export-…`); `awak list` has the exact name. "waiting" means
it asks the user something: tell them, they answer in awak. Check when the
user asks, not in a loop.

Report what the replies say. "Done" on the board means the agent finished,
not that anyone has checked it.

## Talk to a chat

```
awak send <chat> "also update the changelog"
awak send <chat> --wait --timeout 300 "is the migration reversible?"   # prints the reply
awak ask --cwd ~/src/api "why does the build fail?"                    # a one-time question
```

## Request a code review

```
awak review request https://github.com/acme/api/pull/7
awak review list
```

awak reviews the pull request, posts what blocks it as review comments, and
**approves it on GitHub as the user** once nothing blocks. That is public and
in their name: request it only when they asked for an awak review of that
pull request. `--again` looks once more at one it has reviewed before.

## The same change in many repositories

```
awak playbook list
awak playbook show upgrade-dependencies
awak playbook run upgrade-dependencies --repo ~/src/a --repo ~/src/b --param package=serde --pilot 1
awak playbook status <run>
```

Each repository becomes a job. `--pilot 1` does one first and waits for
`awak playbook continue <run>`: use it for more than two or three, and show
the user the repositories before you start.

## What it cost

```
awak usage                     # tokens, their price at API rates, what awak saved
awak usage --why --days 7      # the costliest chats, by what woke them
```

The dollars are what the same tokens would cost through the API, to compare.
They are not a bill: awak uses the user's Claude or ChatGPT plan.

## Ask first

- `awak interrupt <chat>` and `awak review stop <PR>` end work in progress.
- Anything that starts many jobs at once: it uses the user's plan.

## Only inside awak

`awak watch`, `goal` and `wait` work only for agents awak started. To have
something watched ("tell me when the build passes"), add a job that does it.

`awak <command> --help` has every option.
