# Surfaces

CodeOS gets a second look, the rich UI, after AgentOS: panels are tinted surfaces without
borders. It is opt-in. The simple UI (bordered cards) stays the default and the lightweight one.

## Decisions

```mermaid
flowchart TD
  A{"ui = rich?"} -->|no| S["Bordered cards"]
  A -->|yes| B{"Background known?"}
  B -->|"theme has its own"| R["Surfaces"]
  B -->|"terminal told it"| R
  B -->|no| W["Bordered cards, and a message that says why"]
```

## Requirements

- R-001: `ui = "rich"` in `config.toml` chooses the rich UI. Without it, panels are the
  bordered cards of before and no screen changes.
  - AC-001: Given no `ui` setting, when CodeOS draws, then panels are bordered cards.
- R-002: View: Toggle Rich UI in All Commands and UI style in Settings switch it while running
  and save it.
  - AC-002: Given bordered cards, when the command runs twice, then the first run draws the rich
    UI and the second draws the screen as it was.
- R-003: In the rich UI the editor has no frame, side and bottom panels are surfaces, and
  panels that touch have a plain edge between them.
  - AC-003: Given an open file and the Explorer, when the rich UI draws, then no border is on
    screen, the Explorer has the surface color and the text the plain background.
- R-004: A pop-up is a surface that ends in the accent color, and its selected row is marked
  over its whole width in a color that differs from the surface.
  - AC-004: Given Go to File on a light background, when it draws, then the last cell of the
    selected row has the selected color.
- R-006: In the rich UI whatever touches stands apart: a pop-up has a shade past the panels'
  and a plain column at each side, the welcome screen has the plain background, two editor
  splits have a line between them, and a panel has a gap only beside another pane.
  - AC-006: Given no open file, when Keyboard Shortcuts opens over the Explorer, then it has
    another color than the Explorer and a plain column beside it, and the welcome screen is
    plain and has no title.
  - AC-007: Given two splits and the Explorer, when they draw, then a line stands between the
    splits and the Explorer reaches the status bar.
- R-005: Without a known background the cards stay and the message says why.
  - AC-005: Given a terminal that does not tell its background, when the rich UI is switched
    on, then cards are drawn and the message names a theme that works.
