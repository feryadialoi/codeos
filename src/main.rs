//! CodeOS: a code editor for the terminal.

mod actions;
mod annotate;
mod annotate_diag;
mod app;
mod cliout;
mod codemode;
mod imports;
mod bend2;
mod batch;
mod bendcheck;
mod calls;
mod codeaction;
mod pyenv;
mod python;
mod quickfix;
mod pickers;
mod pins;
mod proctree;
mod outline;
mod impact;
mod graph;
mod symedit;
mod signature;
mod movesym;
mod safedelete;
mod cli;
mod clipboard;
mod context;
mod completion;
mod comments;
mod config;
mod daemon;
mod deps;
mod dap;
mod db;
mod diffhead;
mod diffview;
mod debug;
mod docs;
mod editor;
mod editorconfig;
mod ex;
mod explorer;
mod files;
mod flash;
mod git;
mod hunk;
mod conflict;
mod replace;
mod review;
mod scm;
mod semantic;
mod script;
mod shape;
mod session;
mod substitute;
mod settings;
mod snapshot;
mod sticky;
mod snippet;
mod spell;
mod structfind;
mod structural;
mod structcli;
mod terminal;
mod mcp;
mod csv;
mod gowork;
mod gherkin;
mod robot;
mod gitview;
mod branches;
mod lazygit;
mod pr;
mod http;
mod markdown;
mod diacritics;
mod graphics;
mod pictures;
mod preview;
mod mv;
mod uninstall;
mod undo;
mod undotree;
mod update;
mod watch;
mod zen;
mod theme;
mod tools;
mod format;
mod format_changed;
mod lint;
mod ai;
mod todo;
mod decorate;
mod themefile;
mod file;
mod help;
mod highlight;
mod icons;
mod karate_ls;
mod keymap;
mod lens;
mod language;
mod lsp;
mod palette;
mod problems;
mod query;
mod syntax;
mod testcli;
mod testrun;
mod jsrunner;
mod related;
mod tasks;
mod toolbox;
mod textobj;
mod ui;
mod verify;
mod vim;
mod worktrees;

use std::io::{self, Write};
use std::path::PathBuf;

use ratatui::crossterm::cursor::SetCursorStyle;
use ratatui::crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use ratatui::crossterm::{execute, terminal as tty};

use crate::app::App;
use crate::config::Config;
use crate::keymap::Keymap;

const VERSION: &str = match option_env!("CODEOS_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};

const USAGE: &str = "\
CodeOS, a code editor for the terminal

Usage: codeos [PATH]
       codeos rename <file>:<line>:<column> <new-name> [--dry-run] [--json]
       codeos refs | def | hover <file>:<line>:<column> [--json]
       codeos fix <file>:<line>:<column> [--end <line>:<column>] [--apply <number|title>] [--json]
       codeos calls <file>:<line>:<column> [--outgoing] [--depth N] [--json]
       codeos impact <file>:<line>:<column> [--depth N] [--json]
       codeos graph <file>:<line>:<column> [--depth N] [--format text|mermaid|json]
       codeos context <file>:<line>:<column> [--budget <tokens>] [--json]
       codeos symbols <file> [--all] [--query <text>] [--json]
       codeos diagnostics <file>... [--json]
       codeos problems [<dir>] [--severity error|warning] [--json]
       codeos find [<path>...] <pattern> [--lang <lang>] [--json]
       codeos syntax <file>:<line>:<column> [--json]
       codeos imports <file>... [--json]
       codeos edit replace | insert-after | insert-before | rename-param | add-param | remove-param <file> <symbol> ...
       codeos edit files [--dry-run] [--check] [--json] < edits.json   (many edits over many files, all or none)
       codeos edit structural <action> <file>:<line>:<column> [--with <template>] [--json]
       codeos format <file>... [--changed] [--base <ref>] [--json]
       codeos lsp status | install <name>...
       codeos config check [FILE] | default | update
       codeos lsp warm [PATH] | stop
       codeos theme list | new <name> [--from <base>] | check <name> | path
       codeos mcp [install [--agents LIST] | tools]
       codeos debug --break <file>:<line> [--when EXPR] [--run <file>:<line>] [--hits N]
       codeos review comments [--all] | done <id> [reply]
       codeos test <file>[:<line>] | --changed [--base <ref>] [--json]
       codeos verify [--base <ref>] [--timeout <secs>] [--json]
       codeos shape new <name> -- <command> | check [<name>...] [--json] | list
       codeos mv <from> <to> [--dry-run] [--json]
       codeos deps <file> [--json]
       codeos preview <file.md> [--width N] [--plain]
       codeos update [--check] [--force]
       codeos uninstall [--yes] [--purge]

For AI agents (the CLI queries, Review Agent Work, the skills): docs/agents.md

PATH is a folder to open as the project, or a file to open in it.
Without PATH, the current folder is the project.

Settings live in ~/.config/codeos: config.toml, keybindings.toml and init.lua.
Press ? (or F10) in CodeOS for every key.

Options:
  -h, --help       Show this help
  -V, --version    Show the version";

fn main() -> io::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    config::apply_python();
    match args.first().map(String::as_str) {
        Some("lsp") => std::process::exit(cli::lsp(&args[1..])),
        Some("edit") => std::process::exit(symedit::run(&args[1..])),
        Some("rename") => std::process::exit(cli::rename(&args[1..])),
        Some("fix") => std::process::exit(codeaction::run(&args[1..])),
        Some(c @ ("refs" | "def" | "typedef" | "impl" | "hover" | "calls" | "impact" | "graph" | "context" | "symbols" | "diagnostics" | "problems" | "format" | "imports")) => std::process::exit(query::run(c, &args[1..])),
        Some("config") => std::process::exit(script::config_cli(&args[1..])),
        Some("theme") => std::process::exit(themefile::cli(&args[1..])),
        Some("mcp") => std::process::exit(mcp::cli(&args[1..])),
        Some("debug") => std::process::exit(snapshot::cli(&args[1..])),
        Some("review") => std::process::exit(comments::cli(&args[1..])),
        Some("test") => std::process::exit(testcli::cli(&args[1..])),
        Some("verify") => std::process::exit(verify::cli(&args[1..])),
        Some("find") => std::process::exit(structfind::find_cli(&args[1..])),
        Some("syntax") => std::process::exit(structfind::syntax_cli(&args[1..])),
        Some("shape") => std::process::exit(shape::cli(&args[1..])),
        Some("mv") => std::process::exit(mv::cli(&args[1..])),
        Some("deps") => std::process::exit(deps::cli(&args[1..])),
        Some("preview") => std::process::exit(preview::cli(&args[1..])),
        // The Bend 2 checker CodeOS starts as Bend's language server (not in the usage).
        Some("bend-check-server") => std::process::exit(bendcheck::serve()),
        Some("karate-server") => std::process::exit(karate_ls::serve()),
        Some("update") => std::process::exit(update::cli(&args[1..], VERSION)),
        Some("uninstall") => std::process::exit(uninstall::cli(&args[1..])),
        _ => {}
    }
    let mut path = None;
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(());
            }
            "-V" | "--version" => {
                println!("codeos {VERSION}");
                return Ok(());
            }
            a if a.starts_with('-') => {
                eprintln!("codeos: unknown option {a}\n\n{USAGE}");
                std::process::exit(2);
            }
            a => path = Some(PathBuf::from(a)),
        }
    }

    let cwd = std::env::current_dir()?;
    let (root, open) = match path {
        None => (cwd, None),
        Some(p) => {
            let p = if p.is_absolute() { p } else { cwd.join(p) };
            if p.is_dir() {
                (std::fs::canonicalize(&p)?, None)
            } else {
                // A file opens in its project: the current folder when the file is inside it.
                let file = std::fs::canonicalize(&p).unwrap_or(p.clone());
                let root = if file.starts_with(&cwd) { cwd } else { file.parent().unwrap_or(&cwd).to_path_buf() };
                (root, Some(file))
            }
        }
    };

    let (keymap, mut problems) = Keymap::load(&config::dir().join("keybindings.toml"));
    // Theme files in themes/: read before config.toml names one of them.
    problems.extend(theme::reload_user().into_iter().map(|e| format!("theme {e}")));
    // The first start writes config.toml with every setting commented out, to read and change;
    // an older config.toml is brought up to it, its settings kept.
    let upgraded = config::prepare();
    let config = Config::load();

    // Before the screen is taken over: the terminal answers on stdin.
    let asks = config::flag("pictures", true) && graphics::may_ask();
    let answer = theme::choose(&config.theme, if asks { graphics::QUERY } else { "" });
    let cell = graphics::cell_from(&answer);
    theme::set_transparent(config.transparent);
    theme::set_rich(config::rich_ui());
    let mut term = ratatui::init();
    save_panics();
    let mut out = io::stdout();
    // ⌘ keys reach a terminal app only through the kitty keyboard protocol.
    let enhanced = tty::supports_keyboard_enhancement().unwrap_or(false);
    if enhanced {
        execute!(out, PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES))?;
    }
    execute!(out, EnableMouseCapture, EnableBracketedPaste, SetCursorStyle::SteadyBar)?;

    let arg = open.clone();
    let mut app = App::new(root, open, keymap, problems, config);
    app.pictures = pictures::Pictures::new(cell);
    app.breadcrumbs = config::flag("breadcrumbs", true);
    app.blame_on = config::flag("blame", true);
    app.script_init(&config::dir().join("init.lua"));
    // Last time's tabs, then the file asked for in front.
    app.restore_session();
    if let Some(f) = arg {
        app.open(&f);
    }
    if upgraded == config::Prepared::Upgraded {
        app.message = Some("config.toml now lists every setting with its default; yours are kept (the old file is config.toml.bak)".into());
    }
    app.keymap.cmd_works = enhanced;
    app.script_event("start", None);

    let result = (|| -> io::Result<()> {
        let mut block = false;
        let mut dirty = true;
        while !app.quit {
            app.lsp_sync();
            app.inlay_sync();
            app.highlight_sync();
            app.semantic_sync();
            app.diagnostic_sync();
            app.symbols_sync();
            if app.lsp_poll() | app.lint_poll() | app.ai_poll() | app.pictures_poll() {
                dirty = true;
            }
            if app.test_poll() || app.debug_poll() || app.flash_ended() || app.watch_poll() || app.terminal_poll() || app.save_timeout() || app.blame_poll() || app.git_job_poll() || app.float_poll() || app.git_jobs_poll() || app.tools_poll() {
                dirty = true;
            }
            if !dirty {
                // Wait for a key, a little at a time, so language server replies show up.
                if event::poll(std::time::Duration::from_millis(50))? {
                    app.handle(event::read()?);
                    // Take every event already waiting before drawing again: a fast wheel or
                    // trackpad sends more scroll events than frames can be drawn, and drawing
                    // after each one left a queue that kept scrolling after the wheel stopped.
                    let start = std::time::Instant::now();
                    while start.elapsed() < std::time::Duration::from_millis(30) && event::poll(std::time::Duration::ZERO)? {
                        app.handle(event::read()?);
                    }
                    dirty = true;
                }
                continue;
            }
            dirty = false;
            if let Some(command) = app.run_outside.take() {
                if enhanced {
                    execute!(out, PopKeyboardEnhancementFlags)?;
                }
                execute!(out, DisableMouseCapture, DisableBracketedPaste, SetCursorStyle::DefaultUserShape)?;
                ratatui::restore();
                let said = run_outside(&command, &app.root);
                term = ratatui::init();
                if enhanced {
                    execute!(out, PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES))?;
                }
                execute!(out, EnableMouseCapture, EnableBracketedPaste, SetCursorStyle::SteadyBar)?;
                block = false;
                // The program may have deleted the pictures: they are sent again.
                app.pictures_clear(&mut out)?;
                term.clear()?;
                if said.is_some() {
                    app.message = said;
                }
            }
            app.pictures_before(&mut out)?;
            ui::draw_at_once(&mut term, |frame| ui::draw(frame, &mut app))?;
            app.pictures_after(&mut out)?;
            // A block cursor in vim Normal and Visual modes, a bar while typing.
            if app.block_cursor() != block {
                block = app.block_cursor();
                let style = if block { SetCursorStyle::SteadyBlock } else { SetCursorStyle::SteadyBar };
                execute!(out, style)?;
            }
        }
        Ok(())
    })();

    app.save_session();
    app.save_undo_all();
    let _ = app.pictures_clear(&mut out);
    if enhanced {
        let _ = execute!(out, PopKeyboardEnhancementFlags);
    }
    let _ = execute!(out, DisableMouseCapture, DisableBracketedPaste, SetCursorStyle::DefaultUserShape);
    let _ = out.flush();
    ratatui::restore();
    if let Some(folder) = app.reopen.take() {
        // Language servers, terminals and the debugger end with the editor, then the same
        // program starts in the other folder, in this process's place.
        drop(app);
        let this = std::env::current_exe()?;
        return Err(std::os::unix::process::CommandExt::exec(std::process::Command::new(this).arg(&folder).current_dir(&folder)));
    }
    result
}

/// Runs `command` on the terminal itself, the editor's screen put away, until it quits: a
/// terminal viewer (glow, mdos --term) draws as it would in a shell, kitty images included.
/// What to tell when it could not run or failed.
fn run_outside(command: &[String], cwd: &std::path::Path) -> Option<String> {
    let (program, args) = command.split_first()?;
    match std::process::Command::new(program).args(args).current_dir(cwd).status() {
        Ok(status) if status.success() => None,
        Ok(status) => Some(format!("{program} exited with {status}")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Some(format!("{program} is not installed")),
        Err(e) => Some(format!("Can't run {program}: {e}")),
    }
}

/// Where a crash's message is kept: the screen it was printed on is gone after the restart.
pub fn panic_log() -> std::path::PathBuf {
    daemon::dir().with_file_name("panic.log")
}

/// On a panic, writes what panicked, where, and a backtrace to `panic_log()` before ratatui's
/// own hook gives the terminal back, then says where the file is.
fn save_panics() {
    let restore = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let path = panic_log();
        let when = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let text = format!(
            "--- codeos {VERSION} panicked (unix time {when})\n{info}\n{}\n",
            std::backtrace::Backtrace::force_capture()
        );
        let saved = path.parent().is_some_and(|d| std::fs::create_dir_all(d).is_ok())
            && std::fs::OpenOptions::new().create(true).append(true).open(&path).and_then(|mut f| std::io::Write::write_all(&mut f, text.as_bytes())).is_ok();
        // A picture that cannot be drawn is not the editor's end: its text stays.
        if pictures::drawing() {
            return;
        }
        restore(info);
        if saved {
            eprintln!("\nCodeOS crashed. The details are saved in {}", path.display());
        }
    }));
}
