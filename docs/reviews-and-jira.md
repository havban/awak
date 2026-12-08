# Code reviews and Jira

## Reviews that approve once the author fixes them

Reviews have their own sidebar section, apart from the crew and the
workspaces. Press **+ Review** and paste the pull request link. Optionally,
add a Slack or Teams link where the result should be posted too.

1.  awak opens a chat for it (`review <repo>#<n>`, in a `reviews` folder in
    awak's data folder) and sends it
    `/code-review <link>`, once, then what to do with the result:
    - **Nothing blocking:** it approves (`gh pr review --approve`).
    - **Blocking findings:** it posts one review with each blocking finding
      as its own inline comment, and nits in the review's body. If your own
      instructions say to only comment on others' PRs, the review goes in as
      a comment; the inline comments are still what awak watches.
    - **Your own PR:** it only comments (GitHub does not let authors approve).
2.  With a Slack or Teams link, it posts the verdict there: with a Slack or
    Teams tool if Claude has one, otherwise in your browser (where you are
    signed in) through Claude's browser control, only in the conversation the
    link opens, checked before sending. If the link does not open that one
    conversation, or Claude is not sure, it does not send: it opens the link
    and puts the message on the clipboard for you to paste. Use a link to the
    exact chat or thread.
3.  While the PR waits for fixes, the review shows as **monitoring**, with how
    many blocking comments are still open. awak only reads GitHub, every five
    minutes. Once the author has resolved every blocking comment, the review's
    chat takes one last look at what changed and approves the PR, posting that
    to the Slack or Teams link, once. A merged or closed PR ends the watch.
4.  If the findings were not posted as comments, awak cannot tell when they
    are fixed, and it tells you instead.
5.  Before any approval, the chat checks whether you must look first: very
    complex or suspicious changes, sensitive data (secrets, personal or
    customer data), or any potential security issue. Then it does not
    approve: the review shows **needs your OK** with the reason, you are
    notified, and **OK to approve** lets its chat approve and post. Until then
    awak never allows an approval of that PR by itself.
6.  An approval dismissed on GitHub (by someone, or by a new push) puts the
    review back on the list and reviews it again; so does a message in Slack
    or Teams asking to look again. **↻** in History does it by hand.

When a review's chat needs you (a permission, a question), its row in the
sidebar gets the orange ring, as any workspace does, and you get a
notification that stays until you answer. Approved, commented and
closed reviews fold under **History**; their chats are archived once they are
done. **×** takes a review off the list (its rounds still go in the daily
log). Every round is kept in `reviews.json` in awak's data folder:
`awak review list` shows them.

## Your own pull requests, followed up

When a chat opens a pull request (`gh pr create`), or asks for a review of
one of your pull requests in Slack or Teams, awak follows it up by itself.
It doesn't need the agent to run any command.

- awak checks the PR with `gh` every 5 minutes, without AI. When reviewers
  answer, the chat that opened or posted it gets the change and acts on it:
  - **Changes asked for or review comments:** makes them, pushes, and replies
    to each comment.
  - **Questions:** answers them.
  - **CI failing because of the PR:** fixes it.
  - **Approved with checks passing:** tells you it's ready to merge.
- **Asked in Teams:** awak also reads that thread and wakes the chat with
  replies about the PR.
- **Asked in Slack:** the chat reads the thread with the Slack connector each
  time the PR changes.
- **Merged or closed:** the chat tells you in one line and the watches end.
- **Needs you:** anything that needs your decision goes to you as a
  notification.

Only PRs you wrote (as `gh` is signed in) and that are open are followed.

## Connecting Slack, Teams and Chrome

Review chats post their verdict with whatever Claude can use on the
chat's account. Choose that account in Settings → **Reviews use**: it
should be the account where Slack or Teams is signed in.

- **A Slack or Teams plugin (MCP server) signed out:** when Claude starts,
  it reports each server. If one the chat is about (named in your prompt
  or the review's post-to link) needs a sign-in or failed, the chat shows
  a bar. **Connect…** opens Claude for that account in a terminal
  workspace and types `/mcp`. Choose the server, press Authenticate, and
  finish in the browser. Sign-ins are per account: each account needs its
  own.
- **A claude.ai connector** (e.g. claude.ai Slack) is connected at
  claude.ai → Settings → Connectors, signed in as that account.
- **Claude in Chrome:** review chats start Claude with it (`--chrome`);
  Settings can turn it on for every chat. It needs the Claude in Chrome
  extension in Chrome on the computer running awak, signed in with the
  same Claude account, and Chrome open. Claude reaches the extension only
  when it uses it; if the extension is missing, the chat says so.

## The daily work log

In Settings → Jira, set the **Jira project** (its key) and turn on **Daily
work log** (weekdays, at the time you choose). At that time a `review-log`
chat gathers the day's work:

- your pull requests opened or merged today (with `gh`);
- crew jobs finished, and the ones still under way (`awak review work`);
- code review rounds not logged yet (`awak review report`);
- replies sent in Slack and Teams, and the chats you worked in.

It creates a ticket in that project ("Work log <date>"): a short summary,
then a section for each kind of work. It assigns the ticket to you and
marks it Done, then runs `awak review logged <KEY> <ids>` for the review
rounds. If a day is skipped or the ticket could not be created, those
rounds go into the next log. No round is logged twice.

The chat uses whatever Jira access its Claude has: a Jira skill, an MCP
tool, a command line, or the REST API with credentials from its
environment. awak itself holds no Jira credentials.

## A Jira ticket for each crew job

With **A Jira ticket for every crew job** on, each new job's sub-agent
first looks for the job's ticket in the Jira project. A key or link in
the job is it; otherwise it searches for one. If none fits, it creates
one assigned to you. It gives the link in its first reply, and comments
on the ticket when it is done. The job form's **🎫 Jira ticket** box turns
this on or off for one job, and can name another project.

From the command line and plugins, `job_add` takes `jira`: a project
key, `""` for none, or nothing to follow the setting.
