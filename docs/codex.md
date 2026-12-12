# Claude Code and Codex

awak runs coding agents on two engines: Anthropic's Claude Code and OpenAI's
Codex. Each chat or crew job runs on an account, and the account says which
agent it is: a Claude account runs Claude Code, a Codex account runs Codex.
Both appear in the same window, with the same sidebar, approvals, usage,
reviews, crew boards and phone app, and a chat can move from one to the other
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

## Choosing the agent for a chat

Every chat's account menu lists all your accounts, each marked with its agent:
"Claude · Work · 12% of 5 h", "Codex · ChatGPT Free · 25% of 30 days". Picking
an account of the same agent moves the chat as before. Picking one of the
other agent switches the chat to that agent, after a warning that says what
carries over.

## Switching keeps the conversation

When a chat moves between Claude and Codex (or between two Codex accounts),
awak copies its conversation over:

- **Claude → Codex**: the Claude conversation (your messages, Claude's replies,
  and each tool call with its result) is added to the new Codex thread as its
  own history.
- **Codex → Claude**: the Codex conversation is written as a Claude Code
  conversation (commands as Bash steps, file changes as Edit and Write steps)
  that Claude resumes.

What does not carry over: each agent's own hidden reasoning, images (a short
note instead), and in a very long chat the oldest part, which goes over as a
summary so the rest fits the new model. Long tool output is shortened. If the
conversation cannot be copied, the chat goes on from a summary of its recent
messages and says so.

## Limits and caps

Caps (Settings → Accounts) work on Codex plans too: a cap on the short window
and on the long one, whatever their length. With **Switch account at a usage
limit** on, a Codex chat at its limit moves to another account of the same
agent with room. "Auto" for new work picks among Claude accounts; pick a Codex
account to run new work on Codex.

## On Linux

Codex runs commands in a sandbox that needs unprivileged user namespaces.
Some distributions (Ubuntu among them) restrict these; when Codex warns about
it, awak shows how to allow them, once per chat. awak changes no system
settings itself.

## Compared with running each CLI on its own

| | Claude Code and Codex CLIs, each in a terminal | awak |
|---|---|---|
| Both agents in one place | two tools, two windows | one window and one phone app |
| Approvals | typed in each terminal | buttons in the chat |
| Several accounts of each | one login per tool at a time | any number, side by side |
| Plan usage | check each tool | sidebar, per account and window |
| Moving work between them | copy and paste | pick an account; the conversation goes along |
