//! The agent skills CodeOS carries (skills/*/SKILL.md, built into the binary), and
//! `codeos skill install|show|list` to put them where agents read skills: Claude Code reads
//! ~/.claude/skills, and Codex, agy, opencode and pi read ~/.agents/skills.

use std::path::{Path, PathBuf};

pub const SKILLS: &[(&str, &str)] = &[
    ("codeos-code-intel", include_str!("../skills/codeos-code-intel/SKILL.md")),
    ("codeos-review-handoff", include_str!("../skills/codeos-review-handoff/SKILL.md")),
    ("codeos-theme-creator", include_str!("../skills/codeos-theme-creator/SKILL.md")),
];

const USAGE: &str = "\
Usage:
  codeos skill install [--dir DIR]   Install the skills into ~/.claude/skills and ~/.agents/skills
                                     (each where ~/.claude or ~/.agents exists), or into DIR
  codeos skill list                  The skills and what they teach
  codeos skill show <name>           Print a skill";

/// The skills folders to install into: those whose agent folder exists.
fn default_dirs(home: &Path) -> Vec<PathBuf> {
    [".claude", ".agents"].iter().map(|d| home.join(d)).filter(|d| d.is_dir()).map(|d| d.join("skills")).collect()
}

/// Writes every skill as `<dir>/<name>/SKILL.md`; the files written.
pub fn install_into(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut written = Vec::new();
    for (name, text) in SKILLS {
        let path = dir.join(name).join("SKILL.md");
        std::fs::create_dir_all(path.parent().unwrap_or(dir))?;
        std::fs::write(&path, text)?;
        written.push(path);
    }
    Ok(written)
}

/// The description line of a skill's front matter.
fn description(text: &str) -> &str {
    text.lines().find_map(|l| l.strip_prefix("description: ")).unwrap_or("")
}

pub fn run(args: &[String]) -> i32 {
    match args.first().map(String::as_str) {
        Some("install") => {
            let dirs = match args.get(1).map(String::as_str) {
                Some("--dir") => match args.get(2) {
                    Some(d) => vec![PathBuf::from(d)],
                    None => {
                        eprintln!("{USAGE}");
                        return 2;
                    }
                },
                Some(other) => {
                    eprintln!("codeos skill install: unknown option {other}\n\n{USAGE}");
                    return 2;
                }
                None => {
                    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
                        eprintln!("codeos skill install: HOME is not set; use --dir");
                        return 1;
                    };
                    default_dirs(&home)
                }
            };
            if dirs.is_empty() {
                println!("No ~/.claude or ~/.agents folder: no agent to install for (use --dir DIR)");
                return 0;
            }
            for d in dirs {
                match install_into(&d) {
                    Ok(files) => files.iter().for_each(|f| println!("skill: {}", f.display())),
                    Err(e) => {
                        eprintln!("codeos skill install: {}: {e}", d.display());
                        return 1;
                    }
                }
            }
            0
        }
        Some("list") => {
            for (name, text) in SKILLS {
                println!("{name}\n  {}\n", description(text));
            }
            0
        }
        Some("show") => match args.get(1).and_then(|n| SKILLS.iter().find(|(name, _)| name == n)) {
            Some((_, text)) => {
                print!("{text}");
                0
            }
            None => {
                eprintln!("codeos skill show: name one of: {}", SKILLS.iter().map(|(n, _)| *n).collect::<Vec<_>>().join(", "));
                2
            }
        },
        Some("-h" | "--help") | None => {
            println!("{USAGE}");
            0
        }
        Some(other) => {
            eprintln!("codeos skill: unknown command {other:?}\n\n{USAGE}");
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skills_have_front_matter_and_install_as_folders() {
        for (name, text) in SKILLS {
            assert!(text.starts_with(&format!("---\nname: {name}\ndescription: ")), "{name}");
            assert!(!description(text).is_empty());
            assert!(!text.contains('\u{2014}'), "{name} has an em dash");
        }
        let dir = std::env::temp_dir().join(format!("codeos-skills-{}", std::process::id()));
        let files = install_into(&dir).unwrap();
        assert_eq!(files.len(), SKILLS.len());
        assert_eq!(std::fs::read_to_string(dir.join("codeos-code-intel/SKILL.md")).unwrap(), SKILLS[0].1);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn installs_only_for_agents_that_are_there() {
        let home = std::env::temp_dir().join(format!("codeos-home-{}", std::process::id()));
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        assert_eq!(default_dirs(&home), vec![home.join(".claude/skills")]);
        std::fs::remove_dir_all(home).ok();
    }
}
