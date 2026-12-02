---
name: codeos-review-handoff
description: Leave coding work so its owner can review and accept it hunk by hunk in the CodeOS editor (Review Agent Work, Space A). Use when doing a code change in a git repository whose owner uses CodeOS, when working in a git worktree or as a delegated or parallel agent, and when reporting finished work for review.
---

# Handing work to a person who reviews in CodeOS

CodeOS's **Review Agent Work** (`Space A` in vim mode, or "Git: Review Agent Work" in the
Command Palette) lists the repository's other git worktrees and its local branches not
merged into HEAD. For each it shows one diff since the branch split off: commits,
uncommitted changes and new files together. The person presses `a` to apply a hunk to
their own checkout or `x` to reject it. Nothing in your worktree is ever changed by that.

Work so that view shows exactly your change, and nothing else.

## Where to work

- **Your own worktree on your own branch.** If you were not started in one, make one:
  `git worktree add -b <type>/<short-name> ../<repo>-<short-name>` from the main checkout,
  then work there. Never edit the person's checkout (the folder they have open), and never
  commit to main or master.
- One task per branch. Two tasks in one branch become one review the person cannot split.
- Branch from the commit the person is on (`git rev-parse HEAD` in their checkout), so the
  review shows only your work.

## What to leave

- Commit or not, both show up: the review includes uncommitted changes and untracked files.
  Commit when the project's rules ask for commits; never push unless asked.
- Leave **only the change**: no debug prints, scratch files, generated build output or
  formatting of untouched code. Every stray line is a hunk the person has to reject.
- Keep unrelated fixes out, or put them on a separate branch and say so.
- Untracked files appear as new files, so delete temporary ones (logs, notes) before you
  report. Files in `.gitignore` are not shown.
- Make sure the change builds and passes its checks first; `codeos diagnostics <files>`
  (see the codeos-code-intel skill) is the quick check.

## How to report

End with where the work is and how to review it, for example:

> Done on branch `fix/login-timeout` in worktree `../app-login-timeout` (2 files, 3 hunks).
> Review it in CodeOS with `Space A` → `fix/login-timeout`: `a` accepts a hunk, `x`
> rejects it. Tests: `cargo test` passes (142).

Mention anything the person should look at closely (a migration, a changed public API, a
hunk that only makes sense with another).

## After the review

The person's accepted hunks land as uncommitted changes in their checkout; they commit
them. Do not merge or rebase your branch into theirs yourself. If they ask for changes,
make them in the same worktree: their review shows only what is new (decided hunks stay
hidden), so keep earlier hunks byte for byte unless you are asked to change them.

When the person says the work is taken, the worktree can go:
`git worktree remove <path>` and `git branch -D <branch>`, only when they ask.
