# Code reviews and Jira

## Reviews that approve once the author fixes them

Reviews have their own sidebar section, apart from the crew and the
workspaces. Press **+ Review** and paste the pull request link. Optionally,
add a Slack or Teams link where the result should be posted too.

1. awak opens a chat for it (`review <repo>#<n>`) and sends it
   `/code-review <link>`, once, then what to do with the result:
   - **Nothing blocking:** it approves (`gh pr review --approve`).
   - **Blocking findings:** it requests changes, with each blocking
     finding as its own inline comment (nits go in the review's body).
   - **Your own PR:** it only comments (GitHub does not let authors approve).
   With a Slack or Teams link, it posts the verdict there: with a Slack or
   Teams tool if Claude has one, otherwise in your browser (where you are
   signed in) through Claude's browser control, otherwise it opens the link
   and puts the message on the clipboard for you to paste.
   If your own instructions say to only comment on others' PRs, the review
   goes in as a comment; each blocking finding is still its own inline
   comment, which is what awak watches.
2. While the PR waits for fixes, awak only reads GitHub, every five
   minutes. It never runs the review again, so nothing can loop. Once the
   author has resolved every blocking comment from that review, awak
   approves the PR. The chat then posts that to the Slack or Teams link,
   once. Meanwhile the review shows as **monitoring**, with how many
   comments are still open. Approved reviews leave the list, and their chats
   go to Archived once they are done.
   A merged or closed PR ends the watch.
3. If the findings were not posted as comments, awak cannot tell when they
   are fixed, and it tells you instead.

Every round is kept in `reviews.json` in awak's data folder:
`awak review list` shows them. **×** takes a review off the list (its
rounds still go in the daily log).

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
