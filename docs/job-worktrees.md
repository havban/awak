# A worktree per job

Crew members run their jobs in parallel (three at a time by default). When
those jobs work in the same git repository, each one gets its own branch and
its own git worktree, so they never step on each other: no job switches the
branch under another, commits another's half-done files or touches the
checkout you work in.

## What happens when a job starts

When a job starts and its folder (the crew member's, or the one given with
`awak new --cwd`) is inside a git repository:

1. awak fetches the repository's remote (best effort: offline, or without a
   remote, it uses what it has).
2. It makes a branch `awak/<job id>-<title>` from the default branch: the
   local one when it has everything the remote has, else the remote's
   (`origin/main`); without a remote, the branch checked out.
3. It adds a git worktree for that branch in awak's data folder
   (`worktrees/<repository>-<job id>`; never inside the repository itself),
   and the job's sub-agent runs there, in the same subfolder as the job's
   folder.
4. The sub-agent is told it works on that branch in its own worktree: to
   commit there, push that branch and open the pull request from it, and
   never to switch branches or change the main checkout.

Two jobs on one repository get two worktrees. A branch or folder name already
taken gets a suffix (`-2`, `-3`). `.env` and `.env.local` (in the repository's
top folder and the job's subfolder) are copied into the worktree when git
ignores them there, so builds and tests that need them work and they cannot
be committed from it; no other untracked file is copied (`node_modules`,
build output and the like are not: the sub-agent installs what it needs).
When the repository is trusted for the job's Claude account, its worktree is
trusted too.

A job whose folder is not in a git repository runs in the folder, as before.
So do jobs made before this feature, and jobs that say no.

## On the board

The job card shows its branch, and while the worktree is there, what is in it
that is not saved elsewhere: `● 2 changed` (uncommitted files), `↑3 ahead`
(commits on the branch), `not pushed`. awak looks again every minute. The
job's chat header shows the worktree's folder and branch, marked "own
worktree".

## Cleaning up

When a job is done (or stopped, or its crew member let go):

- **Nothing would be lost** (no uncommitted changes, and every commit is
  merged into the base or on a remote): the worktree is removed. Its branch
  goes too when it has no commits of its own; a pushed branch stays.
- **Unsaved work** (uncommitted changes, or commits only this branch has):
  the worktree is kept, and the card says so ("Worktree kept: 1 uncommitted
  change") with **Remove worktree…**. Removing asks first; over uncommitted
  changes it asks a second time, as they are then discarded for good. The
  branch stays when it has commits of its own, so no commit is lost.
- Stopping a running job whose worktree has unsaved work keeps the job on the
  board (in Done, stopped), with its worktree, instead of removing it.

Sending a job back with feedback, or writing to its chat, brings its worktree
back (same folder and branch) when it was removed. awak runs `git worktree
prune` every minute for worktrees deleted by hand.

## Choosing

- **Settings → General → Crew → A worktree per job**: on by default.
- **A crew member**: their page (the About tab in the web app) has
  Worktrees: Settings, A worktree per job, or Jobs in the folder itself.
- **A job**: the new-job form's **⎇ Own worktree** box, or
  `awak job add --worktree` / `--no-worktree` (also on `awak new`). A job
  meant to work on the branch checked out in your folder says no.

`awak job list` shows each job's branch, and where a worktree was kept.
