//! An open file: its text with unsaved edits, undo history, language and colors.

use std::io::{self, BufWriter};
use std::path::{Path, PathBuf};

use ropey::Rope;
use tree_sitter::Tree;

use crate::syntax::{self, Language, Span};

/// How lines are indented.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Indent {
    Spaces(usize),
    Tabs,
}

impl Indent {
    pub fn width(self) -> usize {
        match self {
            Indent::Spaces(n) => n,
            Indent::Tabs => crate::editor::TAB_WIDTH,
        }
    }

    pub fn unit(self) -> String {
        match self {
            Indent::Spaces(n) => " ".repeat(n),
            Indent::Tabs => "\t".into(),
        }
    }

    pub fn label(self) -> String {
        match self {
            Indent::Spaces(n) => format!("Spaces: {n}"),
            Indent::Tabs => "Tabs".into(),
        }
    }
}

/// The text and cursor at one point in history.
#[derive(Clone)]
pub struct Snapshot {
    pub text: Rope,
    pub cursor: usize,
    pub anchor: Option<usize>,
    revision: u64,
}

pub struct File {
    pub path: Option<PathBuf>,
    pub text: Rope,
    pub language: Option<Language>,
    pub indent: Indent,
    /// Changes with every edit; undo restores an earlier value, so undoing back to the saved
    /// text makes the file clean again.
    revision: u64,
    next_revision: u64,
    saved_revision: u64,
    /// Every state the text has been in, as a tree (undo.rs).
    pub history: crate::undo::Tree,
    highlights: Option<(u64, Option<Vec<Span>>)>,
    tree: Option<(u64, Option<Tree>)>,
    /// The language server's semantic tokens, for the revision they were asked at.
    semantic: Option<(u64, Vec<crate::semantic::Sem>)>,
    /// Modification time and size of the copy on disk when last read or written.
    pub disk: Option<(std::time::SystemTime, u64)>,
    /// A view that is not a file on disk (a diff): its tab's name. Never unsaved.
    pub title: Option<String>,
    /// A diff view's file (relative to the repository) and whether it shows staged changes.
    pub diff_of: Option<(String, bool)>,
    /// A review tab's source (Review Agent Work), by its label.
    pub review_of: Option<String>,
    /// A Markdown Preview tab: the file it shows and what it last drew.
    pub preview: Option<Box<crate::preview::Shown>>,
    /// What the nearest .editorconfig files say about this path.
    pub editorconfig: crate::editorconfig::Rules,
}

/// A file's modification time and size on disk.
pub fn stamp(path: &Path) -> Option<(std::time::SystemTime, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

impl File {
    pub fn untitled() -> File {
        File::with_text(None, Rope::new())
    }

    pub fn open(path: &Path) -> io::Result<File> {
        let bytes = std::fs::read(path)?;
        let text = String::from_utf8(bytes)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "not a UTF-8 text file"))?;
        let mut file = File::with_text(Some(path.to_path_buf()), Rope::from_str(&text));
        file.disk = stamp(path);
        file.read_editorconfig();
        Ok(file)
    }

    /// Whether the copy on disk changed since it was read or written here.
    pub fn changed_on_disk(&self) -> bool {
        let Some(path) = &self.path else { return false };
        self.disk.is_some() && stamp(path) != self.disk
    }

    /// The text as it is now marked saved: after a reload from disk.
    pub fn mark_saved(&mut self) {
        self.saved_revision = self.revision;
        self.disk = self.path.as_deref().and_then(stamp);
    }

    /// Where this file's undo history is kept in `dir`: one file per path.
    fn undo_file(&self, dir: &Path) -> Option<PathBuf> {
        let path = self.path.as_ref()?;
        Some(dir.join(format!("{}.json", crate::undo::hash(&Rope::from_str(&path.to_string_lossy())))))
    }

    /// Saves the undo history into `dir` (persistent undo). A file never edited has none.
    pub fn save_undo(&mut self, dir: &Path) -> io::Result<()> {
        let Some(out) = self.undo_file(dir) else { return Ok(()) };
        if self.history.nodes.len() == 1 {
            return Ok(());
        }
        let json = self.history.save_json(&self.text);
        std::fs::create_dir_all(dir)?;
        std::fs::write(out, serde_json::to_string(&json).map_err(io::Error::other)?)
    }

    /// Reads the undo history saved in `dir`, if it ends with the text the file has now.
    pub fn load_undo(&mut self, dir: &Path) -> bool {
        let Some(saved) = self.undo_file(dir).and_then(|f| std::fs::read_to_string(f).ok()) else { return false };
        let Ok(v) = serde_json::from_str(&saved) else { return false };
        let next = &mut self.next_revision;
        let Some(tree) = crate::undo::Tree::from_json(&v, &self.text, || {
            *next += 1;
            *next
        }) else {
            return false;
        };
        self.revision = tree.nodes[tree.current].revision;
        self.saved_revision = self.revision;
        self.next_revision += 1;
        self.history = tree;
        true
    }

    fn with_text(path: Option<PathBuf>, text: Rope) -> File {
        let language = path.as_deref().and_then(Language::detect);
        let indent = detect_indent(&text, language);
        let history = crate::undo::Tree::new(text.clone(), 0);
        File {
            path,
            text,
            language,
            indent,
            revision: 0,
            next_revision: 1,
            saved_revision: 0,
            history,
            highlights: None,
            tree: None,
            semantic: None,
            disk: None,
            title: None,
            diff_of: None,
            review_of: None,
            preview: None,
            editorconfig: Default::default(),
        }
    }

    /// Reads .editorconfig for the file's path; its indent wins over the one detected.
    fn read_editorconfig(&mut self) {
        let Some(path) = &self.path else { return };
        self.editorconfig = crate::editorconfig::rules(path);
        if let Some(indent) = self.editorconfig.indent {
            self.indent = indent;
        }
    }

    /// A read-only view with a name instead of a path, such as a diff.
    pub fn view(title: String, text: Rope, language: Option<Language>) -> File {
        let mut file = File::with_text(None, text);
        file.title = Some(title);
        file.language = language;
        file
    }

    /// Writes the text through a temporary file and a rename, so a crash never leaves half a
    /// file. The file keeps its permissions.
    pub fn save(&mut self) -> io::Result<()> {
        let path = self.path.clone().ok_or_else(|| io::Error::other("the file has no name yet"))?;
        let tmp = path.with_file_name(format!(
            ".{}.codeos-save",
            path.file_name().and_then(|n| n.to_str()).unwrap_or("file")
        ));
        let result = (|| {
            let mut out = BufWriter::new(std::fs::File::create(&tmp)?);
            self.text.write_to(&mut out)?;
            out.into_inner().map_err(|e| e.into_error())?.sync_all()?;
            if let Ok(meta) = std::fs::metadata(&path) {
                std::fs::set_permissions(&tmp, meta.permissions())?;
            }
            std::fs::rename(&tmp, &path)
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        result?;
        self.saved_revision = self.revision;
        self.disk = stamp(&path);
        Ok(())
    }

    /// Gives the file a new path, as Save As does.
    pub fn set_path(&mut self, path: PathBuf) {
        self.language = Language::detect(&path);
        if self.text.len_chars() == 0 {
            self.indent = detect_indent(&self.text, self.language);
        }
        self.path = Some(path);
        self.read_editorconfig();
        self.highlights = None;
        self.tree = None;
        self.semantic = None;
    }

    pub fn name(&self) -> String {
        if let Some(t) = &self.title {
            return t.clone();
        }
        self.path
            .as_deref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Untitled".into())
    }

    /// Changes with every edit, so a language server can be sent only new text.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn is_dirty(&self) -> bool {
        self.title.is_none() && self.revision != self.saved_revision
    }

    /// Records the state before an edit, so undo can return to it.
    pub fn checkpoint(&mut self, cursor: usize, anchor: Option<usize>) {
        self.history.checkpoint(&self.text, cursor, anchor, self.revision);
    }

    /// How many undo steps there are.
    pub fn undo_depth(&self) -> usize {
        self.history.depth()
    }

    /// Folds every step recorded after `depth` into one (the state before the first).
    pub fn collapse_undo(&mut self, depth: usize) {
        self.history.collapse(depth);
    }

    /// Marks the text as changed.
    pub fn changed(&mut self) {
        self.revision = self.next_revision;
        self.next_revision += 1;
    }

    pub fn undo(&mut self, cursor: usize, anchor: Option<usize>) -> Option<Snapshot> {
        let to = self.history.undo_target()?;
        self.go_to_state(to, cursor, anchor)
    }

    /// Redo goes down the branch last visited.
    pub fn redo(&mut self, cursor: usize, anchor: Option<usize>) -> Option<Snapshot> {
        let to = self.history.redo_target()?;
        self.go_to_state(to, cursor, anchor)
    }

    /// Puts the text in the state `to` of the undo tree (g-, g+, the Undo Tree panel).
    pub fn go_to_state(&mut self, to: usize, cursor: usize, anchor: Option<usize>) -> Option<Snapshot> {
        let node = self.history.go(to, &self.text, cursor, anchor, self.revision)?;
        // A rope clone shares its nodes, so this is cheap.
        let snapshot = Snapshot { text: node.text.clone(), cursor: node.cursor, anchor: node.anchor, revision: node.revision };
        self.restore(&snapshot);
        Some(snapshot)
    }

    fn restore(&mut self, snapshot: &Snapshot) {
        self.text = snapshot.text.clone();
        self.revision = snapshot.revision;
    }

    /// Works out the colored runs again if the text changed since the last time.
    pub fn update_highlights(&mut self) {
        let Some(language) = self.language else { return };
        if matches!(&self.highlights, Some((rev, _)) if *rev == self.revision) {
            return;
        }
        let source = self.text.to_string();
        self.highlights = Some((self.revision, syntax::highlight(language, source.as_bytes())));
    }

    pub fn set_semantic(&mut self, revision: u64, tokens: Vec<crate::semantic::Sem>) {
        self.semantic = Some((revision, tokens));
    }

    pub fn clear_semantic(&mut self) {
        self.semantic = None;
    }

    /// The semantic tokens, if they were asked for the current text.
    pub fn semantic(&self) -> Option<&[crate::semantic::Sem]> {
        match &self.semantic {
            Some((rev, tokens)) if *rev == self.revision => Some(tokens),
            _ => None,
        }
    }

    /// The syntax tree of the current text, parsed again only after a change.
    pub fn tree(&mut self) -> Option<&Tree> {
        let language = self.language?;
        if !matches!(&self.tree, Some((rev, _)) if *rev == self.revision) {
            let source = self.text.to_string();
            self.tree = Some((self.revision, syntax::parse(language, source.as_bytes())));
        }
        self.tree.as_ref().and_then(|(_, tree)| tree.as_ref())
    }

    /// The definitions in the file, for Go to Symbol.
    pub fn symbols(&mut self) -> Vec<syntax::Symbol> {
        let Some(language) = self.language else { return Vec::new() };
        let source = self.text.to_string();
        if let Some(found) = syntax::lexed_definitions(language, source.as_bytes()) {
            return found.into_iter().map(|(name, kind, _, byte)| syntax::Symbol { name, kind, byte }).collect();
        }
        match self.tree() {
            Some(tree) => syntax::symbols(language, tree, source.as_bytes()),
            None => Vec::new(),
        }
    }

    /// The colored runs of the current text, if they are up to date.
    pub fn highlights(&self) -> Option<&[Span]> {
        match &self.highlights {
            Some((rev, spans)) if *rev == self.revision => spans.as_deref(),
            _ => None,
        }
    }
}

/// Guesses the indentation from how much each line indents past the one before it, taking
/// the most common step, so a few odd lines (text inside a string) do not decide it.
/// Without indented lines it goes by the language.
fn detect_indent(text: &Rope, language: Option<Language>) -> Indent {
    let (mut tabs, mut spaces) = (0, 0);
    // Votes for a step of 2, 4 and 8 spaces.
    let mut steps = [0usize; 3];
    let mut previous = 0;
    for line in text.lines().take(2000) {
        let n = line.chars().take_while(|c| *c == ' ').count();
        if line.chars().nth(n).is_none_or(|c| c == '\n' || c == '\r') {
            continue; // blank lines say nothing
        }
        if line.chars().next() == Some('\t') {
            tabs += 1;
            previous = 0;
            continue;
        }
        if n > 0 {
            spaces += 1;
        }
        if n > previous {
            match n - previous {
                2 => steps[0] += 1,
                4 => steps[1] += 1,
                8 => steps[2] += 1,
                _ => {}
            }
        }
        previous = n;
    }
    let best = (0..3).max_by_key(|&i| (steps[i], i == 1)).filter(|&i| steps[i] > 0);
    if tabs > spaces {
        Indent::Tabs
    } else if let Some(i) = best {
        Indent::Spaces([2, 4, 8][i])
    } else if language.is_some_and(Language::uses_tabs) {
        Indent::Tabs
    } else {
        Indent::Spaces(4)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indent_detection() {
        assert_eq!(detect_indent(&Rope::from_str("a\n  b\n    c\n"), None), Indent::Spaces(2));
        assert_eq!(detect_indent(&Rope::from_str("a\n\tb\n"), None), Indent::Tabs);
        // Mostly 4-space code with a 2-space block of text inside a string.
        let code = "fn a() {\n    let s = \"\n  -h help\n  -V version\";\n    if x {\n        y();\n    }\n}\n";
        assert_eq!(detect_indent(&Rope::from_str(code), None), Indent::Spaces(4));
        assert_eq!(detect_indent(&Rope::from_str(""), Some(Language::Go)), Indent::Tabs);
        assert_eq!(detect_indent(&Rope::from_str(""), Some(Language::Rust)), Indent::Spaces(4));
    }

    #[test]
    fn undo_to_saved_text_is_clean() {
        let mut f = File::untitled();
        f.checkpoint(0, None);
        f.text.insert(0, "x");
        f.changed();
        assert!(f.is_dirty());
        f.undo(1, None);
        assert!(!f.is_dirty());
        f.redo(0, None);
        assert!(f.is_dirty());
    }

    #[test]
    fn save_round_trip() {
        let dir = std::env::temp_dir().join(format!("codeos-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.rs");
        std::fs::write(&path, "fn a() {}\n").unwrap();
        let mut f = File::open(&path).unwrap();
        f.text.insert(0, "// hi\n");
        f.changed();
        f.save().unwrap();
        assert!(!f.is_dirty());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "// hi\nfn a() {}\n");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
