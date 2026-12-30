//! What a diff tab shows in place of git's own header lines: a file's path and what happened
//! to it in words, and between two changes how many lines are left out and where they are.

/// A file of a diff: the text lines its header covers and what they say.
#[derive(Clone, Debug, PartialEq)]
pub struct Head {
    pub path: String,
    pub status: String,
    /// The header's text lines, first and last.
    pub first: usize,
    pub last: usize,
    /// The first line of each change (a run of removed and added lines) in the file.
    pub changes: Vec<usize>,
}

/// A status letter of `git status` or `git diff --name-status` in words.
pub fn word(status: char) -> &'static str {
    match status {
        'A' => "Added",
        'U' | '?' => "New file",
        'D' => "Deleted",
        'R' => "Renamed",
        'C' => "Copied",
        'T' => "Type changed",
        '!' => "Conflict",
        _ => "Modified",
    }
}

/// Whether a line belongs to the header a `diff --git` line opens.
fn continues(line: &str) -> bool {
    ["index ", "--- ", "+++ ", "new file mode ", "deleted file mode ", "old mode ", "new mode ", "similarity index ", "dissimilarity index ", "rename ", "copy ", "Binary files "]
        .iter()
        .any(|p| line.starts_with(p))
}

/// The file header that starts at line `at`, if one does.
pub fn head(lines: &[String], at: usize) -> Option<Head> {
    let line = lines.get(at)?;
    // CodeOS's own header for a new, untracked file.
    if let Some(path) = line.strip_prefix("new file ").filter(|p| !p.starts_with("mode ")) {
        return Some(Head { path: path.into(), status: "New file".into(), first: at, last: at, changes: Vec::new() });
    }
    let path = line.strip_prefix("diff --git ")?.rsplit_once(" b/")?.1.to_string();
    let end = (at + 1..lines.len()).find(|&i| !continues(&lines[i])).unwrap_or(lines.len());
    let rest = &lines[at + 1..end];
    let after = |prefix: &str| rest.iter().find_map(|l| l.strip_prefix(prefix));
    let mut status = if after("new file mode ").is_some() {
        "New file".to_string()
    } else if after("deleted file mode ").is_some() {
        "Deleted".into()
    } else if let Some(from) = after("rename from ") {
        format!("Renamed from {from}")
    } else if let Some(from) = after("copy from ") {
        format!("Copied from {from}")
    } else if after("--- ").is_none() && after("new mode ").is_some() {
        "Permissions changed".into()
    } else {
        "Modified".into()
    };
    if after("Binary files ").is_some() {
        status.push_str(", not text");
    }
    Some(Head { path, status, first: at, last: end - 1, changes: Vec::new() })
}

/// The line between two changes: `count` lines left out, and the function the next one is in
/// (what git writes after the second `@@`). `known` is false when some of those lines may have
/// changes that are hidden (a review's accepted hunks).
pub fn between(count: usize, header: &str, known: bool) -> String {
    let what = match (count, known) {
        (0, _) => String::new(),
        (1, true) => "1 unchanged line".into(),
        (n, true) => format!("{n} unchanged lines"),
        (1, false) => "1 line not shown".into(),
        (n, false) => format!("{n} lines not shown"),
    };
    // git names the last line before that starts at the left edge: a statement is no place.
    let scope = header.splitn(3, "@@").nth(2).unwrap_or("").trim().trim_end_matches('{').trim_end();
    let scope = if scope.ends_with([';', ',', ')', ']', '}']) && !scope.contains('(') || scope.ends_with(';') { "" } else { scope };
    match (what.is_empty(), scope.is_empty()) {
        (_, true) => what,
        (true, false) => format!("in {scope}"),
        (false, false) => format!("{what}, in {scope}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(s: &str) -> Vec<String> {
        s.lines().map(String::from).collect()
    }

    #[test]
    fn a_header_is_a_path_and_a_word() {
        // spec: diff-view.AC-001
        let h = head(&lines("diff --git a/x.rs b/x.rs\nindex 1..2 100644\n--- a/x.rs\n+++ b/x.rs\n@@ -1 +1 @@\n-a\n+b"), 0).unwrap();
        assert_eq!((h.path.as_str(), h.status.as_str(), h.first, h.last), ("x.rs", "Modified", 0, 3));
        let status = |s: &str| head(&lines(s), 0).unwrap().status;
        assert_eq!(status("diff --git a/x b/x\nnew file mode 100644\nindex 0..1\n--- /dev/null\n+++ b/x"), "New file");
        assert_eq!(status("diff --git a/x b/x\ndeleted file mode 100644\n--- a/x\n+++ /dev/null"), "Deleted");
        assert_eq!(status("diff --git a/x b/y\nsimilarity index 100%\nrename from x\nrename to y"), "Renamed from x");
        assert_eq!(status("diff --git a/x b/x\nold mode 100644\nnew mode 100755"), "Permissions changed");
        assert_eq!(status("diff --git a/x.png b/x.png\nindex 1..2 100644\nBinary files a/x.png and b/x.png differ"), "Modified, not text");
        assert_eq!(status("new file src/new.rs\n@@ +1,3 @@"), "New file");
        assert_eq!(head(&lines("new file mode 100644"), 0), None);
    }

    #[test]
    fn the_lines_between_changes_are_counted_in_words() {
        // spec: diff-view.AC-002
        assert_eq!(between(2, "@@ -22,7 +23,6 @@ const fn icon(rgb: u32) -> Icon {", true), "2 unchanged lines, in const fn icon(rgb: u32) -> Icon");
        assert_eq!(between(7, "@@ -8,13 +8,14 @@ use ratatui::style::Color;", true), "7 unchanged lines");
        assert_eq!(between(7, "@@ -8,13 +8,14 @@ class Card:", true), "7 unchanged lines, in class Card:");
        assert_eq!(between(1, "@@ -9 +9 @@", true), "1 unchanged line");
        assert_eq!(between(4, "@@ -9 +9 @@", false), "4 lines not shown");
        assert_eq!(between(0, "@@ -9 +9 @@", true), "");
    }
}
