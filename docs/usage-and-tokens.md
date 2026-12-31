# Usage and token savings

awak runs Claude Code on your Claude plan, which is not billed per token. To
show what the work takes, and what awak saves compared with running bare
Claude CLI sessions, it keeps a few numbers. You see them in four places:

- **Under the message box** of every chat: its context size, the tokens it has
  used and what they would cost at API prices.
- **On job cards** and in each crew member's **Report**: the same per job, and
  for the crew member with all their jobs.
- **The Usage page** (sidebar footer, desktop and web): the totals, per crew
  member and recent job, what awak saved, and the two side by side.
- **`awak usage`** in a terminal: the same as the page, with the forecasts
  and budgets. `awak usage --why` lists the chats that cost most in the last
  week (`--days`, `--chat`), each with its spend split by what woke it (see
  [Where a chat's spend goes](#where-a-chats-spend-goes)).

## Tokens used

After every turn Claude Code reports the tokens it used: new input, input
written to the prompt cache, input read from the cache, and output. awak adds
them to the chat (`tokens_in`, `tokens_out`, `tokens_cached`,
`tokens_cache_write` in `workspaces.json`) and prices the turn with the model
the chat runs on (`crates/awak/src/cost.rs`):

| Model | Input | Output | Cache read |
|---|---|---|---|
| Fable 5.1 | $10 | $50 | $0.25 |
| Opus 5.5 | $4 | $20 | $0.20 |
| Opus 5 / 4.x | $5 | $25 | $0.50 |
| Sonnet 5.5 / 5 | $2 | $10 | $0.20 |
| Sonnet 4.x | $3 | $15 | $0.30 |
| Haiku 5.5 | $0.10 | $0.50 | $0.01 |
| Haiku 4.5 | $1 | $5 | $0.10 |

Prices are per million tokens, from Anthropic's published API prices; a cache
write costs 1.25x the input price. The dollars are for comparison only.
Counting starts with awak 0.2.59 (an older cost field added Claude's running
total on every turn and was dropped).

Chats that run in the terminal (Remote Control) do not report tokens to awak,
so their own use is not in these numbers.

## Tokens saved

Much of what agents do is waiting: is the build green, did the author push,
did someone answer in the thread. In a bare Claude CLI session every such
check is a Claude turn, and each turn reads the whole conversation again.

awak does these checks itself, without AI, and wakes Claude only when
something changed:

| Check | How awak looks |
|---|---|
| Pull requests watched (`awak watch --pr`) | `gh`: state, commits, reviews, comments |
| Builds and CI runs watched (`awak watch --cmd "…" --until "…"`) | A read-only status command (`gh run view`, a curl GET of Jenkins' API), run by awak; the chat wakes once the output says it is done |
| Goals (`awak goal --check "…" --done "…"`): "keep going until CI is green" | The check, run by awak while the chat is free; the chat wakes only with a new failing result (a round, up to 5) or once when it is met |
| Threads and pages watched (`awak watch --page`) | reads the page in the browser |
| Teams activity (the inbox) | reads Teams' Activity through the extension |
| Reviews waiting for fixes | `gh`: are the blocking comments resolved |

Each check that finds nothing new is logged (`savings.json`) as one Claude
turn saved, valued at the chat's current size read from the cache, plus a
short answer of 200 output tokens, at that chat's model price. A chat whose
size is not known yet counts as 20,000 tokens, about a fresh Claude Code
chat's prompt and tools. This is an estimate on the low side: once the cache
has expired (after about 5 minutes), a real turn pays more than a cache read.

**Compared with the bare Claude CLI** on the Usage page is what awak used plus
everything it saved, in dollars at API prices: the same work, done by sessions
that check by asking Claude. It is in dollars, not tokens, for two reasons:
dollars and savings are counted over the same time (from awak 0.2.59, or the
first check, as the page says), while the token totals go back to the first
run; and dollars weigh tokens fairly, since a cache read costs a fraction of
new input and output several times it.

### Other savings (estimates)

Three more savings are shown on their own, each worked out by its own rule.
They are not in the comparison with the bare CLI, which counts only the checks
above.

- **Search tool (Knowledge).** For each search an agent runs, the files its
  hits came from, read whole, minus what the search returned. Each file counts
  at most 25,000 tokens (about 4 bytes a token), what Claude's Read tool takes
  in at once. Priced as new input on the chat's model. An agent might have read
  only part of a file, so this is an upper estimate.
- **Compaction.** When a chat is compacted (at 150k tokens, Settings), the
  tokens it removed would have been read again on every later turn. Each later
  turn adds them, at the cache read price.
- **Cheaper model for jobs.** When jobs run on the cheaper sub-agent model
  (Settings), each turn is also priced on the crew member's own model; the
  difference is the saving. Dollars only: the tokens are the same.

### The project map: before and after

The **Project map** section compares, for each repository awak has mapped,
the input tokens of an average turn (new input plus what was read from the
cache) in its chats before the map was first built and since; the day it was
built counts as since. All time, whatever dates are picked. Chats deleted
since are left out (the day-by-day counts know a chat by its id only). It is
a comparison, not an estimate of a saving: what the chats asked about changes
too. `awak usage` prints the same.

### What is not counted

- **The Concierge's greeting and quick answers.** They are written by awak and
  cost nothing, but they replace no Claude turn a bare CLI would take.
- **Stopping idle chats.** A stopped Claude uses nothing, and resuming costs
  the same as continuing a session kept open: no saving, no extra cost.

### What awak adds

Each chat gets awak's instructions prompt (the `awak` commands, crew persona,
work standard), about 2,000 tokens, read from the cache after the first turn.
A plain `awak watch --every` without `--pr` or `--page` wakes Claude every
time, like a bare session. The Slack check (when the inbox is on) is a Claude
turn every few minutes; the Teams check is not. Both look less often while
they find nothing (below).

### Fewer wake-ups

Every turn in a long chat reads its whole context from the cache again, so a
turn that only says "nothing changed" costs much the same as one that works.
awak avoids those:

- **After a restart** only jobs whose turn awak's quit cut off are told to
  carry on: their chat was working, or asking you something mid-turn, or its
  Claude ended with an error as awak quit while its log shows a prompt with no
  finished turn after it. A job that was idle, watching or waiting for a
  message just waits for its next message, watch or timer.
- **The crew's shared memory** (TEAM.md) changing starts no turn. A crew chat
  in the middle of a tool step hears it at once (Claude reads it when the step
  ends, in the same turn); every other crew chat hears it with its next
  message, from you, a watch, a plugin or anyone, added to that message once.
- **Timed watches and the Slack check look less often while they find
  nothing.** The check is told to reply only "Nothing changed." (the Slack
  check: "Nothing new in Slack.") when it finds nothing. Each such answer in
  a row doubles the wait before the next check: a timed watch up to 8 times
  its interval, the Slack check up to 4 times, neither past an hour (an
  interval set longer stays as set). Any other turn in the chat (you, a
  plugin, a check that found something, Teams waking the Concierge) puts it
  back on its interval. Checks are only later, never skipped: the Slack
  check always searches back from its last check, at least 3 hours.
- **A timed watch on something awak can check itself** (a pull request link,
  a page, a build) is told, when it is set and with each check, to use
  `--pr`, `--page` or `--cmd`, which wake the chat only on a change.
- **Long plugin messages** (over 4,000 characters) reach a chat as their
  start, with the whole text in a file in awak's uploads folder, which every
  chat reads without a permission prompt. A long message would otherwise be
  read from the cache again on every later turn. Terminals get it whole.

### Where a chat's spend goes

`awak usage --why` ties each turn in a chat's log to the prompt that started
it and prices it with the usage Claude reported at its end (in the log since
this version; older turns are counted without a price). The reasons: you
(`user`), `timed watch`, `watch (a change found)`, `schedule: <name>` (the
Slack check among them), `crew memory`, `restart`, `from <name>` (a plugin or
another agent), and `task notification` (a turn Claude started itself, such
as a background task reporting back). The share is of weighted tokens: input
1, cache read 0.1, cache write 1.25, output 5.

## Agents compared

With accounts of more than one agent, the Usage page puts Claude, Codex and
Antigravity side by side, for the days picked:

- **A finished job**: its cost at API prices, its tokens, how long the agent
  worked on it, how often you sent it back and how often it failed. Medians, so
  one huge job does not decide it. A job that changed agent counts for none,
  and jobs and turns without a recorded price are left out of the costs.
- **A plan**: what a full window of it does, at API prices, and per month. It is
  the cost of the work awak ran, divided by the share of the window that used.
  Compare it with what the plan costs. It needs a tenth of a window, and use of
  the account outside awak makes it look smaller than it is.
- **Turns and limits**: a turn's cost, input read from cache, how often a plan
  ran out.

Tokens alone say little between agents: each counts them its own way. The lowest
is marked once two agents have five finished jobs each. Jobs differ, so for a
real decision give each agent the same jobs. Working time, failed turns and
plans that ran out are counted from awak 0.6.0 on.

## Budgets

A budget caps what work may use, so it pauses instead of going over:

- **Per job**: in the new job's form (Budget), or `awak job add --budget $5`.
- **Per crew member**: Budget… on their page (desktop) or the About tab
  (web): a budget for each of their jobs that has none of its own, and one for
  all their work in a day (their chat and jobs).
- **Per day, all of awak**: Settings → Speed and tokens.

**The unit.** Budgets are kept in dollars at API prices (the prices above),
the one unit that weighs tokens fairly: a token read from the cache costs a
tenth of new input and output five times it, and most of a Claude Code turn is
cache reads, so a raw token count says little about what a job used. Type
either: `$5`, `5 usd` are dollars; `2M`, `500k`, `250000` are tokens (input,
output and cache reads, counted as awak counts them everywhere), turned into
dollars at what the last week's turns cost per token (about $0.70 a million
with little history). The field shows both: "$5.00 (≈ 7.1M tokens)".

**What counts.** A job: what all its chats used. A crew member's day and
awak's day: the day's turns in `usage.db` (local days), the crew member's
through their chat and job chats. A turn under way counts as it goes, from
each step's usage as Claude reports it; the turn's end replaces that estimate
with Claude's own count.

**Reached.** The turn under way is let finish, unless it runs past 110% of the
budget: then awak interrupts it at its next step (a job's turn is often the
whole job, so letting it finish could double the spend). Then the chat (and
its job) is paused: the chat says "Paused: this job's budget of $2.00 reached
(used $2.13)" with **Raise by …** (half the budget, at least $0.50), **Continue
once** and **Stop**, and you get one notification.

- A paused chat starts no new turn by itself: messages from agents, schedules
  and awak wait with the pause (it says how many) and go when it goes on.
- A job cut short goes back to the backlog, paused, its chat kept; the board
  starts no paused job. A queued job whose budget (or its crew member's day,
  or awak's day) is used up is paused instead of started.
- **Raise by** raises the budget that paused it: a job's own (from what it
  used); a day budget for today only (kept in `budget.json`). The work goes
  on: what waited is sent, and a job cut short is told to continue.
- **Continue once** lets one turn through over the budget (and messages
  queued behind it); then it pauses again.
- **Stop** drops what waited; a job is done, marked unfinished.
- Your own message in a paused chat goes: typing is a Continue once.
- Day budgets reset at local midnight; what they paused goes on then (Settings:
  Go on at midnight). A job's own budget does not reset.

## Forecasts

Each time an account reports its plan usage, awak keeps a sample of its
windows (`usage_samples.json`, one in five minutes, a month kept), and
forecasts when each window reaches its cap (or 100%) at the current pace:

- Windows under a day (the 5 hours): the last hour's pace, so bursts of work
  average out.
- A week or longer (Codex's 30 days too): the mean of the last day's pace and
  the window's own average so far (nights and weekends are in it).
- With no samples yet: the window's own average.

It says "at this pace your week runs out Thu 14:00", "5-hour window: lasts
until reset", or nothing when there was no use lately. The sidebar shows a
line under an account's bars only when a window runs out before it resets;
Settings → Accounts shows each account's forecast; the Usage page, the
Concierge's welcome and `awak usage` show them all, with the day budget's
("$3.10 of $10.00 today · at this pace it runs out 16:40", from the day's
turns). A notification warns once per window when the week will run out 12
hours or more before it resets (Settings → Speed and tokens; 0 turns it off).

## Cost to the app

Nothing is counted in the background. Each turn adds a few numbers to its
chat; each check bumps a counter in `savings.json` (a few hundred bytes). The
Usage page reads the chats once when it opens (one pass: a few milliseconds
for thousands of chats), and the status line and job cards show numbers the chat already holds.
