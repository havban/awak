# Code reviews and Jira

## Reviews that approve once the author fixes them

Reviews have their own sidebar section, apart from the crew and the
workspaces. Press **+ Review** and paste the pull request link. Optionally,
add a Slack or Teams link where the result should be posted too.

1.  awak opens a chat for it (`review <repo>#<n>`, in a `reviews` folder in
    awak's data folder). The review runs on Jenkins, once you have set a job
    ([below](#reviews-on-jenkins)); otherwise awak sends the chat
    `/code-review <link>`, once. Then the chat acts on the result:
    - **Nothing blocking:** it approves (`gh pr review --approve`).
    - **Blocking findings:** it posts one review with each blocking finding
      as its own inline comment, and nits in the review's body. If your own
      instructions say to only comment on others' PRs, the review goes in as
      a comment; the inline comments are still what awak watches.
    - **Your own PR:** it comments (GitHub does not let authors approve). If
      your own instructions (CLAUDE.md) say to fix the findings on your PRs,
      it also fixes, tests, commits and pushes them. It never changes the
      branch of someone else's PR.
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

## Reviews on Jenkins

A review can run on your Jenkins instead of in its chat. This is the
default, but it needs a job: until you set one, reviews run here, and each
says so in the list. In Settings → **Accounts**:

| Setting | In `settings.json` | Default |
|---|---|---|
| Code reviews run | `review_runner`: `jenkins` or `local` | `jenkins` |
| Jenkins job | `jenkins_review_job`: the job's address | `JENKINS_REVIEW_JOB` |
| Jenkins user | `jenkins_user` | `JENKINS_USER` |
| Its parameters | `jenkins_review_params` | `PR_URL={pr_url}; HEAD_SHA={head}; MODEL={model}; EFFORT={effort}` |
| Run log | `jenkins_run_log`: a repository and a branch | none |
| Model on Jenkins | `jenkins_review_model` | `opus` |
| Effort on Jenkins | `jenkins_review_effort` | `medium` |

The model and effort are apart from those of local reviews.

**Signing in.** As for Jira, awak reads your environment (its own, or your
login shell's), and Settings can override it: a job or user set there is
used instead of `JENKINS_REVIEW_JOB` and `JENKINS_USER`. The token (an API
token, from your Jenkins user's Security page) is only read from
`JENKINS_TOKEN`: awak never stores it, and sends it only to the job's own
host. With `JENKINS_URL` set, the token is used on that Jenkins only.
`JENKINS_USER_ID`, `JENKINS_API_TOKEN`, `JENKINS_CI_URL`,
`JENKINS_CI_USER_ID` and `JENKINS_CI_TOKEN` work too. **Test connection**
says whether the job can be reached and has the parameters.

**The job.** awak uses only Jenkins' own REST API, so no plugin is needed. A
ready one is [examples/jenkins/code-review/Jenkinsfile](../examples/jenkins/code-review/Jenkinsfile):
it reviews with Claude Code and changes nothing on GitHub. Any job of your
own works too, if:

- its parameters can be written as `NAME=value`, separated by semicolons
  (`\n` for a new line in a value). awak fills in `{pr_url}`, `{repo}`,
  `{number}`, `{base}`, `{head}`, `{model}` and `{effort}`, and `{own}` and
  `{others}`: `true` for your own pull requests, and for other people's
  (both `false` if awak cannot tell). For a job that can also push fixes,
  they say on whose branches it may;
- one of them has the pull request's link, so awak finds its runs again;
- it archives its findings as `code_review.json`: `summary`, and `comments`
  with `path`, `line`, `severity` (blocker, critical, high, medium or low)
  and `body`. Without the file, the chat reads what the job posted on the
  pull request.

**What happens.** awak first looks for a run of the pull request's newest
commit. One that is going on or has succeeded is used; otherwise it starts
one. It then looks at the run every 10 seconds, without AI: waiting uses no
Claude turns. When the run has succeeded, the review's chat gets the result
and the run's link, checks each finding against the code, and posts the
verdict as always, without repeating what the job already posted. This goes for
every review, also those **Auto review** starts. After the author's fixes, the last look stays in the chat.

If the job goes on in another run for the same pull request (to fix what it
found, say), the chat waits for that one too.

With a **Run log**, awak adds an empty commit to that branch for each run it
starts, with the parameters it sent. A log that cannot be written is noted
in the chat and never stops a review.

**When it does not work.** If Jenkins rejects the run, cannot be reached or
fails twice, or if someone cancels the run, you are notified and the review
shows **needs you**: **Try Jenkins again** or **Review locally** (`awak
review jenkins <url>`, `awak review local <url>`). awak never starts a local
review by itself instead.

| You | The run on Jenkins | The review |
|---|---|---|
| **Pause** | goes on | the result waits; its chat is not woken |
| **Resume** | goes on | gets the result, or goes on waiting |
| **Stop** | is cancelled, if awak started it; someone else's goes on | goes to History |
| **needs your OK** | not changed | the approval waits for you, as with a local review |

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

## Tickets and issues beside the chat

A Jira link, a bare ticket key or a GitHub issue link in a chat (a reply,
Outputs, Claude's question and its options) opens in a tab of the side
panel, next to Outputs, like a pull request. Keys become links once the
Jira site is known: the one the chat's links name, else `JIRA_URL`, else
Settings → Jira → Site. "PROJ-5761 and 5774" counts as two keys (a number
right after a key, with as many digits); keys in code or inside a link do
not count. Right-click offers awak or the browser; Settings → General can
send every click to the browser.

A ticket's tab shows its type, status, priority, people, labels, fix
version, parent, sub-tasks and linked tickets (each opens in a tab of its
own), the pull requests in its development panel, its description and its
newest comments. An issue's tab shows its state, labels, people, the pull
requests that mention it, its body and comments.

Jira is read with your own credentials, from the environment awak runs in
(nothing is stored by awak, nor shown in the web app or handed to agents):

| Variable | What |
|---|---|
| `JIRA_TOKEN` | An API token (Jira Cloud) or a personal access token (Server/Data Center). `JIRA_API_TOKEN` works too. |
| `JIRA_USER` | Your login email, for Jira Cloud (Basic auth, API v3). Not set: the token is a Server/Data Center PAT (Bearer, API v2). `JIRA_EMAIL` works too. |
| `JIRA_URL` | The site, e.g. `https://acme.atlassian.net`. `JIRA_BASE_URL` works too. |

Export them in `~/.zshrc` or `~/.bashrc`: awak started from the Dock or a
launcher reads them from your login shell. The token goes only to
`JIRA_URL` (else the site in Settings); with neither, only to an Atlassian
Cloud site over https. Settings → Jira shows which variables were found
(never the token) and **Test** says who they sign in as. GitHub issues use
the same GitHub login as pull requests (`gh auth login`, or `GH_TOKEN`).

## Jenkins runs beside the chat

A Jenkins link in a chat opens the same way: a run (its console or any
other page of it), a job or a folder. awak knows a link is Jenkins' when it
is on the review job's Jenkins or on `JENKINS_URL`, when the host is called
something with "jenkins" or `ci.…`, or when the job is in a folder.

A run's tab shows its result, how long it took or is expected to take, who
started it, its stages, failed tests, parameters, files, the pull requests
it names, and the end of its log (**Show more** for a longer piece). While
it runs, the tab reads it again every five seconds, and **Stop run** stops
it, after asking. A job's tab lists its newest runs, a folder's its jobs.

awak signs in as for reviews (above): with `JENKINS_USER` and
`JENKINS_TOKEN`, only at `JENKINS_URL`, or, that not set, at the review
job's Jenkins. Any other Jenkins is read without signing in.
