# Diff view

Every diff in CodeOS reads like the one in JetBrains IDEs: colors and words instead of git's
symbols. The text of a diff tab stays git's own diff, so staging, accepting, comments and
opening a file work as before; only what is drawn changes.

## Decisions

```mermaid
flowchart TD
  A{"What is the line?"} -->|"file header"| H["One row: path, what happened, how many changes"]
  A -->|"between two changes"| F["N unchanged lines, in function. Enter opens them"]
  A -->|"removed or added"| P{"Has a partner?"}
  P -->|"yes, side by side"| B["Blue on both sides"]
  P -->|"yes, one column"| C["Old line gray, new line blue"]
  P -->|"no, added"| G["Green"]
  P -->|"no, removed"| D["Gray"]
```

## Requirements

- R-001: A diff shows no `diff --git`, `index`, `---`, `+++` or `@@` line, and no `+` or `-`
  before the code where the terminal shows true color.
  - AC-001: Given a file's header lines, when they are read, then they become the path and one
    of New file, Deleted, Renamed from, Copied from, Permissions changed or Modified.
  - AC-002: Given a gap between two changes, when it is drawn, then it says how many unchanged
    lines it holds and the function the next change is in.
  - AC-003: Given a diff tab in either layout, when it draws, then none of git's header lines
    and none of its signs are on the screen.
- R-002: Colors say what happened: green came, blue changed, gray went; changed words are
  brighter.
  - AC-004: Given a changed line, an added one and a deleted one, when they draw, then they
    have three different backgrounds, and the changed line's is the same on both sides.
- R-003: The cursor moves one row at a time in both layouts.
  - AC-005: Given either layout, when `j` is pressed to the end and `k` back, then every row
    with a line is visited once each way.
- R-004: Enter on a row of unchanged lines opens them in place. The diff stays a valid patch,
  and staging still takes one hunk.
  - AC-006: Given two hunks with lines between, when Enter opens the gap, then the lines show
    with their numbers and staging the second hunk leaves the first unstaged.
  - AC-007: Given a review, when Enter is pressed on such a row, then nothing changes and a
    message says why.
- R-005: `]c`, `[c`, `F7` and `Shift+F7` go to the next or previous change in a diff tab.
  - AC-008: Given one hunk with two changes, when `F7` is pressed twice, then the cursor is on
    the second change.
- R-006: Lists of files say what happened to each in words, not letters.
  - AC-009: Given a changed and a new file, when Source Control draws, then their rows say
    Modified and New file, and a row with too little room leaves the word out whole.
  - AC-010: Given a commit tab, when it draws, then its heading and files have no `#` and no
    status letters, and the cursor is drawn on the character it is on.
