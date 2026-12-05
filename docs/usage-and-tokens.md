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
- **`awak usage`** in a terminal: the same as the page.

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
everything it saved: the same work, done by sessions that check by asking
Claude.

### What is not counted

- **The search tool (Knowledge).** Agents find lines through a local index
  instead of reading whole files, which saves input tokens, but what an agent
  would have read otherwise cannot be known, so it is not in the savings. The
  Knowledge page shows how often agents search.
- **The Concierge's greeting and quick answers.** They are written by awak and
  cost nothing, but they replace no Claude turn a bare CLI would take.
- **Stopping idle chats.** A stopped Claude uses nothing, and resuming costs
  the same as continuing a session kept open: no saving, no extra cost.

### What awak adds

Each chat gets awak's instructions prompt (the `awak` commands, crew persona,
work standard), about 2,000 tokens, read from the cache after the first turn.
A plain `awak watch --every` without `--pr` or `--page` wakes Claude every
time, like a bare session. The Slack check (when the inbox is on) is a Claude
turn every few minutes; the Teams check is not.

## Cost to the app

Nothing is counted in the background. Each turn adds a few numbers to its
chat; each check bumps a counter in `savings.json` (a few hundred bytes). The
Usage page reads the chats once when it opens (one pass: a few milliseconds
for thousands of chats), and the status line and job cards show numbers the chat already holds.
