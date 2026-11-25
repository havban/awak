---
name: review-approve
description: Review a GitHub pull request and approve it once nothing blocking is left. With blocking findings it posts them and awak watches the PR, asking you to review again when the author pushes fixes. Use when asked to review and approve a PR, or when awak says a reviewed PR has new commits.
---

# Review a pull request, approve when it is clean

The argument is a pull request link (or the PR awak told you about).

1. Register it: `awak review start <pr-url>`.
2. Review it with the `/code-review` skill on that PR (default level, or the
   level asked). When this is a re-review after the author pushed, also check
   each finding you posted before: fixed, or still open.
3. Decide:
   - **The user's own PR** (`gh pr view <url> --json author` is the user
     `gh api user` reports): GitHub does not let authors approve. Post the
     findings as a comment if there are any, then
     `awak review result <url> --verdict own --findings <n> --summary "<one line>"`.
   - **Nothing blocking** (no correctness bugs, security problems or broken
     behaviour; style nits do not block): approve with
     `gh pr review <url> --approve --body "<short summary, nits if any>"`, then
     `awak review result <url> --verdict approved --findings <nits> --summary "<one line>"`.
   - **Blocking findings**: post them on the PR (inline comments, or
     `gh pr review <url> --request-changes --body "<findings>"`), then
     `awak review result <url> --verdict changes --findings <n> --summary "<one line>"`.
     awak watches the PR; when the author pushes, it sends you a message to
     review again. Do not wait or poll yourself.
4. Reply with the verdict and the PR link.

Merged or closed PRs end the watch on their own. Never approve a PR with an
open blocking finding, and never approve one you could not review fully.
