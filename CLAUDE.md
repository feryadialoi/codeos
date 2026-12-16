# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

CodeOS is a terminal code editor in Rust (ratatui + crossterm, edition 2024), one binary `codeos`. The same binary is also a command-line and MCP tool for AI agents (`docs/agents.md`). Design decisions and naming live in `DESIGN.md`; user docs in `README.md` and `docs/tutorial/`.

## Commands

```sh
export PATH="$HOME/.cargo/bin:$PATH"      # rustup's cargo first: Homebrew's lacks the x86_64-apple-darwin target
cargo build
cargo test                                # unit tests live in #[cfg(test)] modules inside src/*.rs
cargo test <name_substring>               # one test, e.g. cargo test the_inbox_draws
cargo test --test skills                  # tests/skills.rs: every skills/*/SKILL.md is well formed
cargo clippy --all-targets                # keep it at 0 warnings
CODEOS_VERSION=0.4.N cargo build --release --bin codeos   # version string comes from CODEOS_VERSION at build time
```

UI is tested by drawing into `ratatui::backend::TestBackend` and asserting on the buffer (see the tests at the end of `src/ui.rs`, `src/zen.rs`, `src/vim.rs`). For anything visual, also run it live in a Rex pane and use it (select, scroll, resize) before calling it done.

**Clean `target/` regularly.** It grows to many GB. Run `cargo clean` after a release is installed, when a branch or worktree is finished (each worktree under `.claude/worktrees/` has its own `target/`), and before starting a large new piece of work. Build with `CARGO_INCREMENTAL=0` for one-off builds to keep it smaller.

## Release

Every push to `main` is a release: `.github/workflows/release.yml` picks the next `v0.4.N` tag, creates it, builds Linux musl binaries (and runs `cargo test --locked`), publishes the GitHub release, then adds the Mac binaries when the macOS runner finishes. Never tag locally. Bump `Cargo.toml`'s version only to start a new minor or major line. The release tarball also carries `skills/`, which `install.sh` installs for agents.

## Architecture

- **`src/main.rs`**: the first argument picks a subcommand (`lsp`, `edit`, `rename`, `refs`/`def`/`hover`/`calls`/`impact`/`context`/`symbols`/`diagnostics`, `mcp`, `verify`, `test`, `review`, `mv`, `shape`, `preview`, `debug`, `theme`, `config`, `update`, hidden `karate-server` and `bend-check-server`). Without one it starts the editor: one `App`, and a loop that calls every `*_sync` / `*_poll` method, then waits up to 50 ms for a key, and redraws only when something said it changed (`dirty`).
- **`src/app.rs`** (`App`): all editor state, `handle(Event)` for input, and the `*_poll` methods that drain background work. Background work (language servers, git jobs, tests, terminals, the file watcher) runs on threads and reports over mpsc channels; the main loop drains them. Live updates come from events (`src/watch.rs` file watcher, server messages), never from a timer: do not add polling.
- **`src/ui.rs`**: draws everything from `App` each frame. UI style: bordered cards with the title in the top border, colors from theme keys (`src/theme.rs`), no solid colored bars at row edges.
- **Text**: `src/file.rs` (`struct File`: a `ropey` rope, undo, save), `src/editor.rs` (cursors, selections, edits), `src/undo.rs`.
- **Keys**: `src/vim.rs` (vim mode, the default; the `Space` leader table `LEADER`), `src/keymap.rs` (`Action`s, default keys, `keybindings.toml`), `src/help.rs` (the `?` overlay, context aware). New commands get an `Action`, an entry in All Commands and a help label.
- **Language servers**: `src/lsp.rs` (own JSON-RPC client, one reader thread per server), `src/language.rs` (what the editor does with them). Agent queries go through `src/cli.rs` `Session` and a per-project background daemon (`src/daemon.rs`, socket in `~/.cache/codeos/daemons/`) that keeps servers warm; the daemon exits when the `codeos` binary is replaced. `src/karate_ls.rs` is a built-in Karate language server; Robot uses RobotCode.
- **Syntax**: tree-sitter grammars in `src/syntax.rs` / `src/highlight.rs`; Robot and Gherkin have hand-written lexers (`src/robot.rs`, `src/gherkin.rs`) because no grammar crate exists.
- **Agent tools**: `src/mcp.rs` (MCP server exposing the query/edit/verify tools), `src/symedit.rs` (symbol-targeted edits), `src/verify.rs` + `src/related.rs` + `src/testcli.rs` (verify a change: diagnostics plus related tests), `src/proctree.rs` (test runs are killed as a whole process tree).
- **Git and review**: `src/scm.rs` (Source Control), `src/gitview.rs`, `src/review.rs` (Review Agent Work, `Space A`: accept agent branches and worktrees hunk by hunk), `src/comments.rs` (review comments, `codeos review`), `src/lazygit.rs` (floating terminal).
- **Config**: `~/.config/codeos/` (`config.toml` written on first start with every setting commented, `keybindings.toml`, `init.lua` via `mlua` in `src/script.rs`, `themes/`).

## Conventions

- Names in UI and code follow VS Code / IntelliJ wording, not vim or editor internals (`DESIGN.md` section 2): File, Editor, Tabs, Explorer, All Commands, Problems, Copy/Paste.
- Extend an existing key to cover a new case rather than inventing a parallel key; never remove keys that were not named.
- When a feature changes keys or behavior, update `README.md`, the matching `docs/tutorial/` page, and the help labels in the same change.
- No em dashes anywhere (`tests/skills.rs` enforces it for skills).
