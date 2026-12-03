//! `codeos uninstall`: takes away what install.sh set up (the binary, the MCP registrations,
//! the Claude Code plugin, the agent skills, the daemons' cache). The settings stay unless
//! --purge; language servers stay, since other editors may use them.

use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

pub const USAGE: &str = "\
Usage: codeos uninstall [--yes] [--purge]

Removes CodeOS from this machine: the codeos binary, its MCP server registration with each
agent (claude, codex, agy, opencode, pi), the Claude Code plugin codeos@codeos, the agent
skills it copied, and the daemons' cache (running daemons are stopped first). It lists what
it will remove and asks first.

Kept: your settings folder (config.toml, keybindings.toml, init.lua, themes, snippets), and
the language servers `codeos lsp install` installed, which other editors may use.

  --yes     Do not ask
  --purge   Remove the settings folder too";

/// The agent skills folders CodeOS copied: `codeos-*` folders whose SKILL.md names them.
fn skill_dirs(home: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for base in [home.join(".agents/skills"), home.join(".claude/skills")] {
        let Ok(entries) = std::fs::read_dir(&base) else { continue };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let ours = name.starts_with("codeos-")
                && std::fs::read_to_string(e.path().join("SKILL.md")).is_ok_and(|t| t.lines().any(|l| l.trim() == format!("name: {name}")));
            if ours {
                out.push(e.path());
            }
        }
    }
    out.sort();
    out
}

fn claude_plugin_installed() -> bool {
    Command::new("claude").args(["plugin", "list"]).output().is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).contains("codeos@codeos"))
}

fn run(program: &str, args: &[&str]) -> Result<(), String> {
    let out = Command::new(program).args(args).output().map_err(|e| format!("{program}: {e}"))?;
    if out.status.success() { Ok(()) } else { Err(format!("{program} {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim())) }
}

pub fn cli(args: &[String]) -> i32 {
    let mut yes = false;
    let mut purge = false;
    for a in args {
        match a.as_str() {
            "--yes" | "-y" => yes = true,
            "--purge" => purge = true,
            "-h" | "--help" => {
                println!("{USAGE}");
                return 0;
            }
            other => {
                eprintln!("codeos uninstall: unknown option {other}\n\n{USAGE}");
                return 2;
            }
        }
    }
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        eprintln!("codeos uninstall: HOME is not set");
        return 1;
    };
    let Some(exe) = std::env::current_exe().ok().and_then(|p| p.canonicalize().ok()) else {
        eprintln!("codeos uninstall: can't tell where this codeos is installed");
        return 1;
    };
    if exe.parent().is_some_and(|d| d.ends_with("target/debug") || d.ends_with("target/release")) {
        eprintln!("codeos uninstall: this codeos is a build in {}; run the installed codeos to uninstall it", exe.parent().unwrap().display());
        return 1;
    }

    let agents = crate::mcp::agents_found(&home);
    let plugin = agents.contains(&"claude") && claude_plugin_installed();
    let skills = skill_dirs(&home);
    let cache = crate::daemon::dir().parent().map(Path::to_path_buf).filter(|d| d.exists());
    let config = crate::config::dir();
    let config = (purge && config.exists()).then_some(config);

    println!("This removes:");
    println!("  {}", exe.display());
    if !agents.is_empty() {
        println!("  the codeos MCP server, where registered with: {}", agents.join(", "));
    }
    if plugin {
        println!("  the Claude Code plugin codeos@codeos and its marketplace");
    }
    for s in &skills {
        println!("  {}", s.display());
    }
    if let Some(c) = &cache {
        println!("  {} (running daemons are stopped)", c.display());
    }
    match &config {
        Some(c) => println!("  {} (your settings)", c.display()),
        None => println!("Kept: {} (your settings; --purge removes it)", crate::config::dir().display()),
    }
    println!("Kept: language servers installed with codeos lsp install");

    if !yes {
        if !std::io::stdin().is_terminal() {
            eprintln!("codeos uninstall: add --yes to remove without asking");
            return 1;
        }
        print!("Remove CodeOS? [y/N] ");
        let _ = std::io::stdout().flush();
        let mut answer = String::new();
        let _ = std::io::stdin().lock().read_line(&mut answer);
        if !matches!(answer.trim(), "y" | "Y" | "yes") {
            println!("Nothing removed");
            return 0;
        }
    }

    let mut failed = false;
    let mut report = |what: String, r: Result<(), String>| match r {
        Ok(()) => println!("removed {what}"),
        Err(e) => {
            eprintln!("could not remove {what}: {e}");
            failed = true;
        }
    };
    for agent in agents {
        match crate::mcp::uninstall_for(agent, &home) {
            Ok(Some(done)) => println!("MCP server, {agent}: {done}"),
            Ok(None) => {}
            Err(e) => report(format!("the MCP server from {agent}"), Err(e)),
        }
    }
    if plugin {
        report("the Claude Code plugin codeos@codeos".into(), run("claude", &["plugin", "uninstall", "codeos@codeos"]));
        // The marketplace only serves this plugin.
        let _ = run("claude", &["plugin", "marketplace", "remove", "codeos"]);
    }
    for s in skills {
        report(s.display().to_string(), std::fs::remove_dir_all(&s).map_err(|e| e.to_string()));
    }
    if let Some(c) = cache {
        crate::daemon::stop_all();
        report(c.display().to_string(), std::fs::remove_dir_all(&c).map_err(|e| e.to_string()));
    }
    if let Some(c) = config {
        report(c.display().to_string(), std::fs::remove_dir_all(&c).map_err(|e| e.to_string()));
    }
    // Last: a running binary's file can be removed on macOS and Linux.
    report(exe.display().to_string(), std::fs::remove_file(&exe).map_err(|e| e.to_string()));
    if failed {
        return 1;
    }
    println!("CodeOS is uninstalled");
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_codeos_skills_are_taken() {
        let home = std::env::temp_dir().join(format!("codeos-uninstall-{}", std::process::id()));
        let skill = |dir: &str, name: &str| {
            let d = home.join(dir).join(name);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("SKILL.md"), format!("---\nname: {name}\n---\n")).unwrap();
        };
        skill(".agents/skills", "codeos-code-intel");
        skill(".claude/skills", "codeos-review-handoff");
        skill(".agents/skills", "other-skill");
        // A codeos- folder whose SKILL.md is not ours.
        std::fs::create_dir_all(home.join(".agents/skills/codeos-mine")).unwrap();
        std::fs::write(home.join(".agents/skills/codeos-mine/SKILL.md"), "---\nname: something-else\n---\n").unwrap();
        let found = skill_dirs(&home);
        assert_eq!(found, vec![home.join(".agents/skills/codeos-code-intel"), home.join(".claude/skills/codeos-review-handoff")]);
        std::fs::remove_dir_all(home).ok();
    }
}
