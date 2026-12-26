# Agentic workflow ideas

Ideas for making CodeOS better for agents and for the person watching them work, from a
brainstorm on 2026-12-03. Each one gives the agent something it cannot get from reading
code or from Claude Code's own diff view. Status says what was decided.

| Status | Meaning |
|---|---|
| Liked | Marked useful, to build |
| Open | Proposed, not decided |
| Dropped | Rejected, with the reason |

## Understanding failures

| # | Idea | What it does | Status |
|---|---|---|---|
| 1 | **why** | When a test or shape fails, rerun it under the debugger with breakpoints along its call path; the agent gets the path with real values and the first value that changed unexpectedly; the pane replays it with values beside each line | Liked |
| 2 | **Bug to shape** | A pasted bug report or log line becomes a shape that reproduces it (fails on purpose), then `why` finds the cause, and the shape stays as a regression check | Open |
| 3 | **Probe** | Attach to the running dev server and log values at a line from real traffic, without stopping it or adding log lines | Open |
| 4 | **Race finder** | Run tests with the race detector and random scheduling; report the two lines and goroutines that collide | Open |
| 5 | **Production marks** | Map production error logs (Sentry, Loki, files) to symbols and mark the lines: "312 errors yesterday: nil map write" | Open |

## Proving the work

| # | Idea | What it does | Status |
|---|---|---|---|
| 6 | **Claims vs evidence** | When the agent says fixed, tested or done, check the session: did tests and shapes run after the last edit? Stale evidence is flagged | Open |
| 7 | **Behavior diff** | Record functions' real inputs and outputs in test and shape runs; after an edit, show only calls whose result changed | In work: `codeos gate` (Go, Python) |
| 8 | **Mutation check** | Flip conditions in changed functions and rerun the tests that reach them; report the changes no test notices | Open |
| 9 | **Confidence gutter** | Color each changed function: green (shape and mutation pass), yellow (tested), orange (compiles only), red (errors) | Open |
| 10 | **Adversary** | A second agent writes shape cases aimed at breaking the finished work; breaks go back to the builder as failing shapes | Open |
| 11 | **Speed guard** | Time functions in test runs; flag a change that makes one much slower ("List 45x at 1,000 tasks") | Open |
| 12 | **Taint path** | Follow request fields through the call graph to SQL, shell, paths and HTML; flag unescaped ones | Open |
| 13 | **Trace check** | A new handler must produce its span and attributes in a local OpenTelemetry collector | Open |
| 14 | **Config drift** | A change that reads a new setting is checked against every environment's config | Open |
| 15 | **Living docs** | README and docs examples are checked as shapes, so docs fail when behavior changes | Open |

## Before writing code

| # | Idea | What it does | Status |
|---|---|---|---|
| 16 | **Show me first** | The agent drafts the shape (the output when done) from the request; the person edits it, then coding starts | Open |
| 17 | **Plan check** | Each plan step is matched to real symbols: missing callers, functions that do not exist | Open |
| 18 | **Precedent** | Find how the project made a similar change before (git history by symbol) and return its recipe: which files, which places | Open |
| 19 | **Cross-repo consumers** | Find code in other repos that reads an API field being changed (OpenAPI, proto, language server) | Open |
| 20 | **Upgrade pilot** | Bump a dependency in a scratch worktree; group compile errors by cause and link each to the changelog | Open |
| 21 | **Migration rehearsal** | Run a database migration on a data snapshot; report rows, time, failures and locks held | Open |
| 22 | **Rehearsal** | Replay recorded real requests against the new code; show the responses that differ | Open |
| 23 | **UI shapes** | A marked-up screenshot is the wanted result; compare the rendered page region by region | Open |

## Working together

| # | Idea | What it does | Status |
|---|---|---|---|
| 24 | **Handoff mid-task** | One key packs the person's state (open files, last edits, failing checks) so the agent continues exactly there | Open |
| 25 | **Point and ask** | Select code, press a key, type a line; the agent gets the symbol, types, callers and real values; its questions come back as marks in the code | Open |
| 26 | **Decide queue** | The agent's open choices collect in a pane, ranked, each with a default it takes; one key answers | Open |
| 27 | **Claim board** | Know which functions each agent is changing; warn before two collide or one breaks another's callers | Open |
| 28 | **Agent trail** | A live map of the codebase lights up what the agent reads and changes | Open |
| 29 | **Night shift** | Queue tasks with shapes; agents work overnight; one morning screen with shape, behavior diff and gutter per task | Open |
| 30 | **Undo by intent** | Revert the edits of one request across files, even after other work was mixed in | Open |
| 31 | **Next edit across files** | While the person types, prepare the edits that must follow in other files as one-key hints | Open |

## Memory of the codebase

| # | Idea | What it does | Status |
|---|---|---|---|
| 32 | **Taste** | Learn rules from how the person rewrites agent code ("early return instead of else") and give them to agents | Open |
| 33 | **Intent notes** | Save why a line exists, from the conversation, tied to its symbol; shown on hover | Open |
| 34 | **Ask the history** | One key on a line: blame, commit, PR, issue and intent note together | Open |
| 35 | **Dead ends** | Failed attempts and why they failed, tied to the symbol, shown to the next agent there | Open |
| 36 | **Real examples on hover** | Real calls from the last runs (inputs and outputs) shown with a function's docs | Open |
| 37 | **Token diet** | Remember what each agent session read; answer "unchanged since 10:31" instead of the whole file again | Open |

## Dropped

| Idea | Why |
|---|---|
| Try before write (check edits in memory, preview them in the editor) | Claude Code already shows each edit as a diff; what was left was only a small speed gain |
| Live shape pane (a progress bar filling as wanted lines match) | Not convincing |

# Neovim features CodeOS does not have yet

What LazyVim and AstroNvim commonly ship that CodeOS lacked on 2026-12-04 (checked by
searching the source). CodeOS already had folds, format on save, Find/Replace in Project,
surround, auto pairs, the jump list, marks, macros, multiple cursors, Expand Selection,
sticky scroll, Problems, blame and hunks. Status: Built, every one, on 2026-12-04 (branch
feat/shape, not released yet). The keys are in the README's Features section.

## Editing

| Feature | In Neovim | What it gives |
|---|---|---|
| Function, class and argument text objects (`daf`, `cif`, `via`) | mini.ai, treesitter-textobjects | Today only word, quote, bracket and paragraph |
| Jump labels: `s`, two letters, land anywhere on screen | flash.nvim | The fastest way to move |
| Undo tree, and undo that survives a restart | undotree, `undofile` | Undo is linear and lost on close |
| Spell check in comments and Markdown | built-in `spell` | |
| `.editorconfig` | built in since 0.9 | Indent and line endings per project |

## Finding

| Feature | In Neovim | What it gives |
|---|---|---|
| Quickfix list: `:copen`, `:cnext`, `:cdo` | built in | Step through results or errors and edit all of them |
| More pickers: git commits, branches, diagnostics, keymaps, registers, resume last | telescope, snacks.picker | Today: files, symbols, text |
| Pinned files on one key each | harpoon | |
| Symbol outline side panel | aerial, outline | |
| Breadcrumbs (`api › Handler › POST /tasks`) | navic, dropbar | |

## Code quality

| Feature | In Neovim | What it gives |
|---|---|---|
| External formatters (gofumpt, goimports, prettier, ruff) | conform.nvim | Today only the language server formats |
| Linters (golangci-lint, eslint, ruff) | nvim-lint | |
| AI inline completion (gray suggested text) | copilot, supermaven | |
| TODO / FIXME highlighted and listed | todo-comments | |
| Color swatches, rainbow brackets | colorizer, rainbow-delimiters | |

## Git

| Feature | In Neovim | What it gives |
|---|---|---|
| A file's history and commit diffs | diffview | |
| Switch branch, stash | fugitive, telescope git | |
| lazygit in a floating window | lazygit.nvim | |
| Pull request review in the editor | octo.nvim | |

## Tools

| Feature | In Neovim | What it gives |
|---|---|---|
| REST client for `.http` files | kulala.nvim | Send requests and see responses in the editor |
| Database UI: SQL and tables | vim-dadbod-ui | |
| Task runner: npm scripts, cargo, make | overseer.nvim | Today only Makefile targets |
| Zen mode, maximize a split | zen-mode | |
