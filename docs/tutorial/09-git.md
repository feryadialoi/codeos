# 9. Git

In this tutorial you will learn to see, stage, commit and undo changes, read blame and history, switch branches and resolve merge conflicts without leaving CodeOS.

Open a project that is a git repository. Most steps show the vim key first and then the default key or All Commands name. Open All Commands with `Space Space` in vim mode, or `Cmd+Shift+P` / `F1` in default mode.

## 1. See your changes in the gutter

1. Open a file that git tracks.
2. Change a line, add a new line, and delete a line.
3. Save the file (`Space w`, or `Cmd+S`).

You see a mark in the gutter, next to the line numbers:

| Mark | Meaning |
|---|---|
| green `▎` | The line is new |
| yellow `▎` | The line changed |
| red `▔` | Lines were deleted above this line |

The marks compare the file with the git index.

## 2. Move between changes

1. Press `]c` to go to the next change in the file.
2. Press `[c` to go to the previous change.

The status bar says `Change 2 of 3`. A count works: `3]c` moves three changes. In default mode, use "Git: Next Change" and "Git: Previous Change" in All Commands.

## 3. Preview, stage or reset one hunk

Put the cursor in a changed hunk.

1. Press `Space i` ("Git: Preview Hunk"). You see the hunk as a diff in a popup.
2. Press `Space S` ("Git: Stage Hunk"). Only this hunk goes into the git index. Its gutter mark goes away.
3. On another hunk, press `Space U` ("Git: Reset Hunk"). The lines go back to the text in the index.

Reset is one undo step and is not saved. Press `u` (or `Cmd+Z`) to get the lines back, or save to keep the reset.

If the file has unsaved edits, save it first: hunks compare the saved file with git.

## 4. Open Source Control

1. Press `Space G` (or `Ctrl+Shift+G`). The Source Control view opens on the side.
2. You see the changed files in two sections, staged and not staged. Files with merge conflicts show first, under MERGE CHANGES.
3. Files show as a tree of folders. Press `h` or `l` (or Enter) on a folder to close or open it.
4. Run "Source Control: View as Tree or List" in All Commands to switch to a flat list and back.
5. Press `Space o` to move the focus from Source Control to the file or diff, and again to come back.

## 5. Read a diff

1. In Source Control, move to a file and press Enter. Its diff opens in a tab.
2. The first row names the file, what happened to it, and which change the cursor is in. Added lines are on green, changed lines on blue with the changed words brighter, deleted lines on gray. In one column, a changed line shows as the old line on gray with the new one on blue under it.
3. When the window is 160 columns or wider, the diff is side by side: Before on the left, Now on the right. On a narrow window it is one column.
4. Press `t` to switch between side by side and one column. The command name is "View: Diff Side by Side or One Column".
5. Press `F7` to go to the next change and `Shift+F7` to the previous one. `]c` and `[c` do the same.
6. Between changes a row says how many lines did not change, for example "7 unchanged lines". Press Enter on it to show them.
7. Press Enter on a diff line to open the file at that line.

## 6. Stage, discard and commit

In Source Control:

| Key | Action |
|---|---|
| `s` | Stage the file, or unstage it if it is staged. On a folder, stage or unstage all of it |
| `a` | Stage all changes |
| `d` | Discard the file's changes. CodeOS asks first and keeps a copy in the Trash |
| `c` | Commit the staged files |

In a diff tab, the same keys work on one hunk:

| Key | Action |
|---|---|
| `s` | Stage the hunk under the cursor (or unstage it in a staged diff) |
| `d` | Discard the hunk. CodeOS asks first and keeps a copy in the Trash |
| Enter | Open the file at that line |

To commit:

1. Stage what you want with `s` or `a`.
2. Press `c`. A prompt asks for the commit message.
3. Type the message and press Enter.

The status bar shows `Committed [branch abc1234] message`. If nothing is staged, you see `Nothing staged: stage files with s, or all with a`.

## 7. Pull and push

In Source Control:

1. Press `p` to pull.
2. Press `P` to push.

## 8. Blame

Blame is on when CodeOS starts. The cursor line shows its author, age and commit.

1. Move the cursor to a line. You see who changed it last and when.
2. Press `gb` (or `Ctrl+Alt+B`, `Cmd+Alt+B` on macOS) to turn blame off. Press it again to turn it on. The command name is "Git: Toggle Blame".

To start with blame off, set this in `~/.config/codeos/config.toml`:

```toml
blame = false
```

You can also change "blame" in Settings (`Space ,` in vim, `Cmd+,` or `Ctrl+,` in default mode). Settings writes the line to config.toml for you.

## 9. File History and Log

1. Open a file and press `Space L` ("Git: File History"). You see the file's commits in a picker. The history follows renames.
2. Move through the list. The preview shows the selected commit's diff.
3. Press Enter. The whole commit opens in a tab: its message, the files it changed, and every diff.
4. In that tab, press Enter on a file row to jump to its diff. Press Enter on a diff line to open the file at that line.

To see the commits of the whole repository, run "Git: Log" in All Commands. It works the same way.

## 10. Branches

1. Press `Space V` ("Git: Branches..."). You see local branches, then remote branches. The current one is marked. Each shows the age of its last commit, and the preview shows its log.
2. Press Enter on a branch to switch to it. Open files reload.
3. To make a branch, type its name and press `Ctrl+N`.
4. To delete a branch, press `Ctrl+D` (or `dd` in Normal mode). CodeOS asks first.

If a switch would overwrite uncommitted changes, CodeOS refuses it and names the files. Nothing is stashed or discarded for you.

### Worktrees

A worktree is a second folder of the same repository with another branch checked out, so you can work on two branches without switching.

1. Run "Git: Worktrees..." in All Commands. You see each worktree's branch and what it holds: uncommitted changes, and commits main does not have. The preview names its folder and lists both.
2. Press Enter to open one. CodeOS starts again in that folder, with the tabs it had there. Save your files first: with unsaved edits it stays.
3. To make one, type a branch name and press `Ctrl+N`. A new name makes a new branch. The folder goes beside the project: `fix/tax` in `shop` becomes `shop-fix-tax`.
4. To read what one holds and accept it into this folder, press `Ctrl+R`. Its review opens (see [10. Agents: review and annotations](10-agents-review-and-annotations.md)).
5. To delete one, press `Ctrl+D` (or `dd` in Normal mode) twice. The folder goes, ignored files too; the branch stays.

CodeOS does not delete the main worktree, the open one, a locked one, or one with uncommitted changes or commits on no branch.

In the Branches list, `Ctrl+T` makes a worktree of the selected branch. Enter on a branch that another worktree holds shows that worktree.

## 11. Resolve a merge conflict

CodeOS reads git's conflict markers, also the base section of `diff3` and `zdiff3`. To get the base section, set git's conflict style:

```sh
git config merge.conflictstyle zdiff3
```

1. Run a merge that has conflicts. Open a file with conflicts. Each part of a conflict has its own row color.
2. Press `]x` to go to the next conflict and `[x` to go to the previous one. In default mode, press `F7` and `Shift+F7`.
3. Put the cursor in the conflict and choose what to keep:

| Vim key | Default key | Keeps |
|---|---|---|
| `g1` | `Alt+1` | Yours |
| `g2` | `Alt+2` | Theirs |
| `g3` | `Alt+3` | Both |
| `g0` | `Alt+0` | The base (needs `diff3` or `zdiff3`) |
| `g Enter` | `Alt+Enter` | The part the cursor is in |

Each choice is one undo step.

4. Save the file. In Source Control, stage it with `s`.
5. Press `c` to commit. The message starts with git's merge message.

CodeOS does not let you commit while files are still under MERGE CHANGES.

## Keys in this tutorial

| Vim key | Default key or command | Action |
|---|---|---|
| `]c` `[c` | "Git: Next Change", "Git: Previous Change" | Next or previous change |
| `Space i` | "Git: Preview Hunk" | Preview the hunk |
| `Space S` | "Git: Stage Hunk" | Stage the hunk |
| `Space U` | "Git: Reset Hunk" | Reset the hunk |
| `Space G` | `Ctrl+Shift+G` | Source Control |
| `Space o` | | Focus Source Control, or back to the file or diff |
| `s` `a` `d` `c` `p` `P` | same | In Source Control: stage, stage all, discard, commit, pull, push |
| `t` | "View: Diff Side by Side or One Column" | In a diff: switch the layout |
| `F7` / `Shift+F7` | | In a diff: next or previous change |
| `gb` | `Ctrl+Alt+B` / `Cmd+Alt+B` | Toggle Blame |
| `Space L` | "Git: File History" | The file's commits |
| | "Git: Log" | The repository's commits |
| `Space V` | "Git: Branches..." | Branches |
| | "Git: Worktrees..." | Worktrees |
| `]x` `[x` | `F7` / `Shift+F7` | Next or previous conflict |
| `g1` `g2` `g3` `g0` | `Alt+1` `Alt+2` `Alt+3` `Alt+0` | Keep yours, theirs, both, the base |

Next: [10. Agents: review and annotations](10-agents-review-and-annotations.md). See also [11. The CLI and MCP server for AI agents](11-ai-agent-cli-and-mcp.md).
