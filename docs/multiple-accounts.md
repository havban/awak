# Multiple Claude accounts

awak runs Claude Code on several Claude accounts side by side, out of the
box: a work plan and a personal one, or a few Max plans for a team of agents.
It is a multi-account switcher for Claude Code that does the switching for
you: each chat or crew job runs on an account, you see how much of each
account's 5-hour and weekly limits is used, and when one account runs out (or
reaches the cap you set), its chats move to the account with the most plan
left and carry on, conversation and all.

No API keys are involved: every account is a normal Claude login (Pro or
Max), and awak never picks up an `ANTHROPIC_API_KEY` from your shell by
accident.

## How it works

Claude Code keeps its login, settings and conversations in one config
folder, `~/.claude`, or the folder named by `CLAUDE_CONFIG_DIR`. awak gives
each account its own folder (for example `~/.claude-work`) and starts each
chat's Claude with that account's `CLAUDE_CONFIG_DIR`. So several accounts
are signed in at the same time, each chat on its own, with no logging out and
in.

## Adding an account

1. **Settings → Accounts → + Add account**: a name (e.g. "Work") and a config
   folder (e.g. `~/.claude-work`; a new folder is fine). Save.
2. **Sign in**: opens Claude for that account in a terminal in awak.
   Claude asks you to sign in
   on its first start; follow the link, paste the code back.
3. Settings then shows the account as signed in, with its email.

The Default account is your usual `~/.claude` login.

## Choosing the account for a chat

- **Every chat's header** has an account menu showing each account and how
  much of its 5-hour window is used ("Work · 62% of 5 h"). Pick another to
  move the chat; its conversation moves with it, so Claude carries on where
  it was.
- **Auto** picks the account with the most plan left when work starts, or the
  first in your order (below).
- **New work and crew** (Settings → Accounts) is the account new chats and
  crew members start on: one account, or Auto.
- **Reviews** can have their own account, e.g. the one where your Slack or
  Teams connector is set up.
- Each **crew member** can have an account of their own (their About tab).

## Spend one account first

To use up one plan before another (your work plan before your own), put the
accounts in that order in **Settings → Accounts → Order**, turn on **Use them
in this order**, and set **New work and crew** to Auto. New work then starts on
the first account that has plan left. At its limit or cap, chats move to the
next one in the order. Once an earlier account has plan again (a tenth of it
or more), new work starts there, and those chats go back to it with their next
message, never in the middle of a turn. A chat whose account you picked
yourself stays on it. A chat that needs a connector
(Slack, Teams) still prefers the accounts where it is connected. awak asks
each Claude account for its connectors when it starts, every hour and when you
open Settings → Accounts (**Check again** there asks at once; it uses no plan).
Chats get the connectors of that account on claude.ai, so connect Slack there: a
sign-in to a Slack plugin in the terminal may not count.

The order covers Claude, Codex and Antigravity together: put a Codex account
first and new work starts on Codex. Accounts that are not signed in are passed
over. A chat that changes agent takes its conversation along as described
under [Codex accounts](#codex-accounts), and gets its own model back when it
returns. Terminals stay on Claude. **When an account runs out** is not shown
while the order is on: the order decides.

## Usage per account

- **The sidebar** shows each account's 5-hour window and its week, with when
  each resets, so you can see at a glance which account has room.
- **The Usage page** shows tokens and their price at API rates per account,
  so you see how each plan is used.
- Settings → Accounts lists both windows for every account.

## Caps: keep part of a plan

Each account can have two caps, in percent:

- **5-hour cap**: use up to this much of its 5-hour window.
- **Week cap**: use up to this much of its week.

Past either cap the account gets no new work, and its chats move to the
account with the most room (compacting first, so the new account starts from
a summary). Caps are a buffer, or a way to keep part of a plan for yourself
or for scheduled jobs. An account whose week is used up is never picked,
even with a fresh 5-hour window.

Stopped and archived chats stay where they are until their next message, so
moving them uses no plan for nothing.

A cap is not a hard stop: a long turn, background work or Claude run outside
awak can still go over it. A crew job moves with its next message, never in
the middle of a turn.

## Switching at a usage limit

With **Switch account at a usage limit** on (Settings → Accounts), a chat
whose account hits its limit moves to the account with the most plan left
and goes on with the same conversation. If every account is at its limit,
it says so and waits for a reset. Chats that need a connector (Slack, Jira)
prefer the accounts where it is connected.

## Skills on every account

A skill saved "for all projects" (Knowledge → Skills) is kept once and
linked into every account's skills folder, so a chat keeps its skills when
it moves to another account. Skills from plugins show which accounts have
them.

## Codex accounts

A chat can also run on OpenAI's Codex: add a Codex account in **Settings →
Accounts → Codex accounts** (a name and a folder such as `~/.codex-work`; awak
runs Codex with that folder as `CODEX_HOME`). **Sign in** shows a link and a
code: open the link, sign in with your ChatGPT account, enter the code.

Every chat's account menu lists both agents' accounts, marked "Claude · …" and
"Codex · …". Picking an account of the other agent switches the chat to that
agent, after a warning: the conversation goes over, with its messages and the
commands and tools that ran and their output. What does not: the agent's own
reasoning, images, and in a very long chat the oldest part, which goes over as
a short summary. Caps and switching at a limit work on Codex plans too, whatever
their window (the Free plan's is 30 days). Auto picks among Claude accounts, unless accounts are used in order. More in
[Claude Code, Codex and Antigravity](https://awak.sh/docs/codex/).

## A model and effort for each account

**Settings → Accounts** has a **Model for new chats** on each account, and an
**Effort** where its agent and model have one. Left on the default, it says what
that comes to: the model for new work (Speed and tokens), else what the agent is
set to itself. A model you name for a chat, a job, a crew member or reviews still wins,
and a chat on its account's default takes the new account's when it moves.
Codex's effort is set in its own config.toml.

## Antigravity, and moving between agents at a limit

Google's Antigravity has one account in awak, on its own command line's sign-in
(**Settings → Accounts → Antigravity account**). With accounts of more than one
agent, **When an account runs out** says for each what its chats do when no
account of the same agent has plan left: wait for the reset, move to the account
with the most plan left, or move to one you pick.

## Compared with switching by hand

| | By hand (`/login`, swapping config folders) | awak |
|---|---|---|
| Several accounts signed in at once | no, one at a time | yes, each with its own config folder |
| Which account has room | check each one | sidebar: 5-hour and week, per account |
| When an account runs out | stop, log in to another, start over | the chat moves and carries on |
| Keep part of a plan | discipline | 5-hour and week caps |
| Usage per account | not shown | tokens and API-price estimate per account |
