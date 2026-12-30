# Worktrees

Git: Worktrees lists a repository's worktrees and opens, makes and deletes them, as the
Worktrees tab of JetBrains IDEs does. Nothing uncommitted is ever deleted from here.

## Decisions

```mermaid
flowchart TD
  D["Delete a worktree"] --> A{"The main one, the open one, or locked?"}
  A -->|yes| R["Refused, with the reason"]
  A -->|no| B{"Uncommitted changes, or commits on no branch?"}
  B -->|yes| R
  B -->|no| C["Asks; the same key again deletes the folder and keeps the branch"]
```

```mermaid
flowchart TD
  N["New worktree of a name"] --> A{"Is there such a branch?"}
  A -->|"a local one"| L["Its folder holds that branch"]
  A -->|"only on origin"| T["A local branch that tracks it"]
  A -->|no| B["A new branch from the open commit"]
```

## Requirements

- R-001: Git: Worktrees in All Commands lists every worktree: its branch and its state, and
  marks the open one and the main one. The selected one's folder, uncommitted files and commits
  show beside the list.
  - AC-001: Given a worktree with a commit main does not have and one with an uncommitted
    change, when the list opens, then their rows say `1 commit ahead of main` and
    `1 uncommitted change`.
- R-002: Enter opens the selected worktree in this terminal, in place of the folder open now.
  - AC-002: Given a clean editor, when Enter is pressed on another worktree, then CodeOS leaves
    for that folder; on the open one it says so and stays.
  - AC-003: Given a file with unsaved edits, when Enter is pressed, then CodeOS stays and names
    the file. Given a running terminal, then it asks first.
- R-003: Ctrl+N makes a worktree of the typed name beside the main one, in a folder named
  after both.
  - AC-004: Given a name with no branch, when Ctrl+N is pressed, then the folder and a branch
    from the open commit exist and its row is selected. Given a branch's name, then that branch
    is in the folder.
- R-004: Ctrl+D, or `dd` in Normal mode, deletes a worktree after asking, and keeps its branch.
  - AC-005: Given a clean worktree, when Ctrl+D is pressed twice, then the folder is gone and
    the branch is not.
  - AC-006: Given the main worktree, the open one, one with uncommitted changes, a locked one
    or one with commits on no branch, when Ctrl+D is pressed, then it is refused with the
    reason and the folder stays.
- R-005: The Branches list leads here: Ctrl+T makes a worktree of the selected branch, and
  Enter on a branch another worktree holds shows that worktree instead of git's error.
  - AC-007: Given a branch without a worktree, when Ctrl+T is pressed, then it has one, selected
    in the Worktrees list. Given a branch with one, when Enter is pressed, then the Worktrees
    list shows it selected.
- R-006: Ctrl+R opens Review Agent Work on the selected worktree.
  - AC-008: Given a worktree with a change, when Ctrl+R is pressed on it, then its review opens
    and `a` accepts the change into the open folder. Given the open worktree or one with nothing
    new, then a message says so and the list stays.
