---
name: codeos-review-handoff
description: Leave coding work so its owner can review and accept it hunk by hunk in the CodeOS editor (Review Agent Work, Space A), and act on their review comments (codeos review comments, review done). Use when doing a code change in a git repository whose owner uses CodeOS, when working in a git worktree or as a delegated or parallel agent, when reporting finished work for review, and when the person says they reviewed, commented on or annotated the work, or left annotations on lines in CodeOS (Space N).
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

## Review comments

The person can leave a comment on any hunk (`c` in the review). Read them from your
worktree when you report work, when you come back to it, and whenever the person says they
reviewed it:

```sh
codeos review comments          # open comments: number, file:line, the comment, the hunk
```

(or the `review_comments` MCP tool). For each one: make the change it asks for in the same
worktree, check it (`codeos diagnostics`, the tests), then mark it done with a one-line
reply saying what changed, or why you did not change it:

```sh
codeos review done 1 "added const TAX; total uses it"
```

(or `review_done`). The reply shows under the comment in their review. Don't mark a comment
done before its change is made, and don't argue in the reply: if you disagree, say so in one
line and leave it to the person. When none are open, tell the person the comments are
addressed and the work is ready for another look.

## Annotations

The person can also annotate lines of any file while they read it in CodeOS (`Space N` on a
line or a Visual selection), for the agent working in that same checkout. Annotations are
review comments on the checked-out branch, so the same commands read and answer them:
`codeos review comments` lists each one as `#<id> <file>:<first>-<last>` with the lines it
is about. Read them when the person says they annotated something, and before starting
work in a checkout they have open. Do what each one asks, then `codeos review done <id>
"<what changed>"`: the reply shows after the annotated lines in their editor. The lines may
have moved since they were written; find them by their text.

When the person says the work is taken, the worktree can go:
`git worktree remove <path>` and `git branch -D <branch>`, only when they ask.
