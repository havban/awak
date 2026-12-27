# Claude Code, Codex and Antigravity

awak runs coding agents on three engines: Anthropic's Claude Code, OpenAI's
Codex and Google's Antigravity. Each chat or crew job runs on an account, and the account says which
agent it is: a Claude account runs Claude Code, a Codex account runs Codex, and
the Antigravity account runs Antigravity. All appear in the same window, with the same sidebar, approvals, usage,
reviews, crew boards and phone app, and a chat can move from one to another
without losing its conversation.

## What Codex chats can do

- **Streamed replies, commands and file changes**, shown like Claude's: each
  command as a step with its output, each file change with its diff.
- **Approvals as buttons**: when Codex asks to run a command or change a file,
  the chat shows Allow, Always allow or Deny, as for Claude.
- **awak's own tools and instructions**: Codex gets awak's MCP server and its
  instructions, so it can list other chats, send them messages, add crew jobs,
  search the project and post where awak posts (`awak list`, `awak send`, ...).
- **Resume**: a stopped Codex chat picks up the same conversation when you
  write to it again.
- **Usage and limits**: tokens per chat and per account on the Usage page, and
  each Codex plan's limits in the sidebar, whatever their window (the Free
  plan's is 30 days, others have 5 hours and a week).
- **Crew members on Codex**: give a crew member a Codex account and its jobs
  run on Codex.

## Adding a Codex account

1. Install Codex (`npm i -g @openai/codex`, or `bun add -g @openai/codex`).
2. In awak: **Settings → Accounts → Codex accounts → + Add Codex account**:
   a name and a folder, such as `~/.codex` or `~/.codex-work`. awak runs Codex
   with that folder as `CODEX_HOME`, so several Codex accounts are signed in at
   once, each on its own.
3. **Sign in** shows a link and a code: open the link, sign in with your
   ChatGPT account, enter the code. No terminal needed.

## Antigravity

Antigravity chats run on Google's own command line, `agy`, which awak starts
as it is, through the interface it has for other apps (the Agent Client
Protocol). They stream replies, show commands and file changes with their
diffs, ask before acting with the same buttons, use awak's tools and
instructions, resume, and count on the Usage page, like Codex chats.

1. Install it: `curl -fsSL https://antigravity.google/cli/install.sh | bash`.
2. In awak: **Settings → Accounts → Antigravity account → + Add Antigravity
   account**, then **Save settings**.
3. **Sign in** opens a terminal with a link: open it, sign in with your Google
   account, and paste the code back into that terminal. The sign-in stays with
   `agy`; awak never reads it.

What is different:

- **One account.** `agy` keeps one sign-in, so awak has one Antigravity
  account.
- **"Ask before acting"** works through a small hook awak hands to `agy` for
  its own chats, which makes it ask before it changes a file or runs a
  command. Your Antigravity settings are not touched.
- **"Accept edits" and "Auto"** both let it edit files inside the chat's folder
  without asking. Commands, files elsewhere, and files such as `.git` or
  `.agents`, are still asked about.
- **Saying no** to a request ends its turn. If you give a reason, awak sends it
  as the next message.
- **Disk writes**: `agy` saves its whole reply again for each piece that
  streams in (measured with 1.6.4: 2 to 4 MB for a reply of 3 to 12 KB, 60 MB
  or more for one of 60 KB). It has no setting for this, but on Linux awak can
  avoid nearly all of it: **Settings → Accounts → Antigravity account → Keep its
  conversations in memory** (off by default). A restart of the computer clears
  them. awak's chats then go on from awak's own record of them; conversations
  you started with `agy` in a terminal are lost. Those on disk when you turn it
  on are set aside, and come back when you turn it off. Old conversations stay
  on disk until you remove them: `agy conversations clean --older-than` (try it
  with `--dry-run` first).
- **Models** go by Google's names, such as `gemini-4-neon-high`. A name it does
  not have gets a note with the list.

## Choosing the agent for a chat

Every chat's account menu lists all your accounts, each marked with its agent:
"Claude · Work · 12% of 5 h", "Codex · ChatGPT Free · 25% of 30 days". Picking
an account of the same agent moves the chat as before. Picking one of
another agent switches the chat to that agent, after a warning that says what
carries over.

## Switching keeps the conversation

When a chat moves between agents (or between two Codex accounts),
awak copies its conversation over:

- **Claude → Codex**: the Claude conversation (your messages, Claude's replies,
  and each tool call with its result) is added to the new Codex thread as its
  own history.
- **Codex → Claude**: the Codex conversation is written as a Claude Code
  conversation (commands as Bash steps, file changes as Edit and Write steps)
  that Claude resumes.
- **To Antigravity**: it takes no history from outside, so the conversation goes
  in front of your next message, as text (the newest part, if it is long).
- **From Antigravity**: awak's own record of the chat becomes the new agent's
  history, in the same way as above.

What does not carry over: each agent's own hidden reasoning, images (a short
note instead), and in a very long chat the oldest part, which goes over as a
summary so the rest fits the new model. Long tool output is shortened. If the
conversation cannot be copied, the chat goes on from a summary of its recent
messages and says so.

## Limits and caps

Caps (Settings → Accounts) work on Codex plans too: a cap on the short window
and on the long one, whatever their length. With **Switch account at a usage
limit** on, a chat at its limit moves to another account of the same agent with
room. "Auto" for new work picks among Claude accounts; pick another account to
run new work on Codex or Antigravity.

### When an account runs out

If no other account of the same agent has plan left, the chat waits for the
reset, unless you say otherwise. With accounts of more than one agent, **Settings
→ Accounts → When an account runs out** has a choice for each account:

- **Wait for its reset** (the default);
- **Move to the most plan left**, whichever agent that is;
- **Move to** one account, such as "Claude · Work".

The chat then carries on there by itself, told the conversation so far.

## On Linux

Codex runs commands in a sandbox that needs unprivileged user namespaces.
Some distributions (Ubuntu among them) restrict these; when Codex warns about
it, awak shows how to allow them, once per chat. awak changes no system
settings itself.

## Compared with running each CLI on its own

| | Each agent's CLI in a terminal of its own | awak |
|---|---|---|
| Every agent in one place | a window for each | one window and one phone app |
| Approvals | typed in each terminal | buttons in the chat |
| Several accounts | one login per tool at a time | any number of Claude and Codex accounts, side by side |
| Plan usage | check each tool | sidebar, per account and window |
| Moving work between them | copy and paste | pick an account; the conversation goes along |
