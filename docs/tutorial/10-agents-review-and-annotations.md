# 10. Agents: review and annotations

In this tutorial you will learn to review a coding agent's work hunk by hunk, leave comments for the agent, and annotate lines for the agent that works in your checkout.

You need a git repository. For the review part, the agent works in its own git worktree or branch (for example `git worktree add -b fix/login ../app-login`). The agent's side of these steps is in [11. The CLI and MCP server for AI agents](11-ai-agent-cli-and-mcp.md).

## 1. Open Review Agent Work

1. Press `Space A` in vim mode, or run "Git: Review Agent Work..." in All Commands (`Cmd+Shift+P` or `F1`).
2. You see a list of sources:
   - every other worktree of the repository, with how many files are uncommitted and how many commits it is ahead;
   - every local branch that is not merged into HEAD and that no worktree has checked out.
3. Each source also shows how many review comments are open.
4. Move to a source and press Enter.

A review tab opens. It shows one diff from where the agent's work split off from your branch to its files now: commits, uncommitted changes and new files together. The heading counts the hunks and files left, for example `# 3 hunks in 2 files.`

## 2. Accept or reject hunks

The cursor starts on the first hunk.

1. Press `a` to accept the hunk. CodeOS applies it to the files in your checkout.
2. The cursor moves to the next hunk. Press `x` to reject it. The hunk is hidden from the review.
3. Press `A` to accept every hunk of the file under the cursor, or `X` to reject every hunk of it.
4. Press `F7` and `Shift+F7` (or `]c` and `[c`) to move to the next and previous change.
5. Press `r` to read the agent's work again. Hunks you already decided stay hidden, so you see only what is new.

What happens to your files:

- Accepting writes files only. Nothing is staged or committed. Source Control, the gutter and open tabs show the change.
- To undo an accepted hunk, press `u` in the file, or discard it in Source Control (see [9. Git](09-git.md)).
- The agent's worktree is never written to. Rejecting only hides the hunk.
- If a file with the hunk is open with unsaved edits, it is not changed. Save or close it first.
- If the same lines changed in your checkout too, you see `Can't apply to <file>`. Take the change by hand, or press `x`.

## 3. Comment on a hunk

When a hunk is nearly right, ask the agent to change it.

1. Put the cursor on the hunk and press `c`.
2. Type the comment, for example `use a TAX constant instead of 11`, and press Enter.

You see the comment under the hunk:

```
 ▸ #1 open: use a TAX constant instead of 11
```

3. Tell the agent you left comments. The agent reads them, changes its work, and marks each one done with a reply.
4. Press `r` in the review. When the agent changed the hunk, the comment moves to the heading with the reply:

```
 Comments on hunks that changed since:
 ▸ #1 lib.rs:1 done: use a TAX constant instead of 11
   agent: added const TAX, total uses it
```

Comments are saved per branch in the repository's shared git folder (`<git common dir>/codeos/review/<branch>.json`). They never show in a diff or a commit.

## 4. Annotate lines for an agent

An annotation is a note on one line or several lines of any file. It is for the agent that works in the same checkout as you.

1. Open a file in a git repository and save it.
2. Put the cursor on a line. To annotate several lines, press `V` and select them.
3. Press `Space N`, or run "Agent: Annotate Lines..." in All Commands.
4. Type what the agent should do, for example `make these upper case`, and press Enter.

The status bar says `Annotation #1 saved: the agent reads it with codeos review comments`. You see the annotation after its first line, and `┊` on the other lines it covers:

```
TWO  ◆ #1 make these upper case (2 lines)
three  ┊
```

The annotation follows its lines when they move.

## 5. Let the agent read and answer it

An annotation is a review comment on the branch that is checked out. The agent reads it with the same command as a hunk comment:

```
$ codeos review comments
#1 a.txt:2-3 (open)
  make these upper case
  on these lines:
    TWO
    three
```

An agent that uses MCP calls the `review_comments` tool instead. The agent makes the change, then marks the annotation done with a reply:

```
$ codeos review done 1 "THREE now"
```

The MCP tool for this is `review_done`.

## 6. See the reply

You do not need to do anything. As soon as the agent writes the reply, the annotation changes in your editor:

```
TWO  ✓ #1 make these upper case (2 lines) → THREE now
```

`◆` means open, `✓` means done.

## 7. Remove an annotation

1. Put the cursor on the line that shows the annotation.
2. Run "Agent: Remove Annotations on Line" in All Commands.

The status bar says `Removed 1 annotation`. If there is none on the line, you see `No annotation on this line`.

## Keys in this tutorial

| Vim key | Default key or command | Action |
|---|---|---|
| `Space A` | "Git: Review Agent Work..." | Open Review Agent Work |
| `a` / `x` | same | In the review: accept or reject the hunk |
| `A` / `X` | same | In the review: accept or reject every hunk of the file |
| `c` | same | In the review: comment on the hunk |
| `F7` / `Shift+F7`, `]c` `[c` | same | In the review: next or previous change |
| `r` | same | In the review: read the agent's work again |
| `Space N` | "Agent: Annotate Lines..." | Annotate the line or the selected lines |
| | "Agent: Remove Annotations on Line" | Remove the annotations on the cursor's line |

| Command (agent side) | MCP tool | Action |
|---|---|---|
| `codeos review comments [--all] [--json]` | `review_comments` | List open comments and annotations (`--all`: done ones too) |
| `codeos review done <id> [reply...]` | `review_done` | Mark one done, with a reply |

Next: [11. The CLI and MCP server for AI agents](11-ai-agent-cli-and-mcp.md).
