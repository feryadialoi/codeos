//! The agent skills in skills/: what Claude Code (as a plugin) and install.sh (for the other
//! agents) install, so each must be a well-formed skill.

use std::path::Path;

#[test]
fn every_skill_has_front_matter_naming_its_folder() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("skills");
    let mut names = Vec::new();
    for entry in std::fs::read_dir(&dir).unwrap() {
        let folder = entry.unwrap().path();
        let name = folder.file_name().unwrap().to_string_lossy().into_owned();
        let text = std::fs::read_to_string(folder.join("SKILL.md")).unwrap_or_else(|_| panic!("{name} has no SKILL.md"));
        assert!(text.starts_with(&format!("---\nname: {name}\ndescription: ")), "{name}: front matter");
        let description = text.lines().find_map(|l| l.strip_prefix("description: ")).unwrap_or("");
        assert!(description.len() > 40, "{name}: description too short to trigger on");
        assert!(!text.contains('\u{2014}'), "{name} has an em dash");
        names.push(name);
    }
    names.sort();
    assert_eq!(names, ["codeos-code-intel", "codeos-review-handoff", "codeos-theme-creator"]);
}
