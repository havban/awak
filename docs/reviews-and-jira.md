# Code reviews and Jira

## Reviews that approve once the author fixes them

awak installs the `review-approve` skill for every Claude account. Ask any
chat (or crew member) to use it on a pull request, e.g.
`/review-approve https://github.com/owner/repo/pull/12`:

1. It reviews the PR with `/code-review`.
2. Nothing blocking: it approves (`gh pr review --approve`).
3. Blocking findings: it posts them and records the round. awak then
   checks the PR every five minutes. When the author pushes, awak tells
   that chat to review again; it approves once nothing blocking is left.
   Merged or closed PRs end the watch.
4. On your own PR it only comments (GitHub does not let authors approve).

Every round is kept in `reviews.json` in awak's data folder:
`awak review list` shows them.

## The daily review log

In Settings, set the **Jira project** (its key) and turn on **Daily review
log** (weekdays, at the time you choose). At that time a `review-log`
chat runs `awak review report`. It then creates a ticket in that project
with the rounds no ticket has logged yet, assigns it to you and marks it
Done. Finally it runs `awak review logged <KEY> <ids>`. If a day is skipped
or the ticket could not be created, those rounds go into the next log.
No round is logged twice.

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
