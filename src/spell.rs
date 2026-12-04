//! Spell check: words in Markdown text and git commit messages, and with `spell = "comments"`
//! also in comments and strings, never in code. Words split on camelCase, snake_case and
//! digits. Known words: /usr/share/dict/words (with plurals and other endings taken off),
//! every identifier in the open file, and the user's spell.txt (vim's format: a word per
//! line, `word/!` marks it wrong). Only the lines on screen are checked, and each line's
//! result is kept until its text changes.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use crate::app::App;
use crate::editor::Editor;
use crate::syntax::Language;

/// Where words are checked (the `spell` setting).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Scope {
    Off,
    /// Markdown and git commit messages.
    Markdown,
    /// Those, and comments and strings in code.
    Comments,
}

impl Scope {
    pub fn parse(s: &str) -> Option<Scope> {
        Some(match s {
            "off" => Scope::Off,
            "markdown" => Scope::Markdown,
            "comments" => Scope::Comments,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Scope::Off => "off",
            Scope::Markdown => "markdown",
            Scope::Comments => "comments",
        }
    }
}

/// Words a programmer writes that the system dictionary lacks.
const COMMON: &[&str] = &[
    "api", "apis", "app", "args", "async", "auth", "backend", "bool", "boolean", "browser", "builtin", "cli", "config", "configs", "css",
    "csv", "debug", "debugger", "dev", "dir", "doc", "docs", "email", "enum", "env", "frontend", "github", "gitignore", "html", "http",
    "https", "init", "inline", "io", "json", "lang", "linter", "localhost", "login", "lsp", "markdown", "metadata", "namespace", "online",
    "param", "params", "plugin", "plugins", "png", "regex", "repo", "repos", "runtime", "sdk", "signup", "stdin", "stdout", "stderr", "struct",
    "structs", "subcommand", "tcp", "timestamp", "todo", "toml", "tooltip", "tuple", "ui", "unicode", "url", "urls", "username", "utf",
    "vim", "website", "workflow", "yaml", "ok", "okay", "pre", "id", "ids", "eg", "ie", "etc", "vs",
];

/// File names of git's message files, which are checked as text.
const COMMIT_FILES: &[&str] = &["COMMIT_EDITMSG", "MERGE_MSG", "TAG_EDITMSG", "SQUASH_MSG", "EDIT_DESCRIPTION"];

/// z=: suggestions for the word at `start..end`.
pub struct Popup {
    pub start: usize,
    pub end: usize,
    pub word: String,
    pub items: Vec<String>,
    pub selected: usize,
}

pub struct Spell {
    pub scope: Scope,
    dict: Arc<OnceLock<HashSet<String>>>,
    loading: bool,
    good: HashSet<String>,
    bad: HashSet<String>,
    /// spell.txt, None in tests so they never write the user's file.
    file: Option<PathBuf>,
    /// The open file's identifiers: for which file and revision, and when they were read.
    idents: Option<(Option<PathBuf>, u64, Instant, HashSet<String>)>,
    /// Each checked line's misspellings (columns in characters), by its text and regions.
    cache: HashMap<u64, Vec<(usize, usize)>>,
    /// Changes when the known words change, so cached lines are checked again.
    generation: u64,
    pub popup: Option<Popup>,
}

impl Spell {
    pub fn new(scope: Scope) -> Spell {
        let file = (!cfg!(test)).then(|| crate::config::dir().join("spell.txt"));
        let mut spell = Spell {
            scope,
            dict: Arc::new(OnceLock::new()),
            loading: false,
            good: HashSet::new(),
            bad: HashSet::new(),
            file,
            idents: None,
            cache: HashMap::new(),
            generation: 0,
            popup: None,
        };
        if let Some(text) = spell.file.as_ref().and_then(|f| std::fs::read_to_string(f).ok()) {
            for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
                match line.strip_suffix("/!") {
                    Some(w) => spell.bad.insert(w.to_lowercase()),
                    None => spell.good.insert(line.split('/').next().unwrap_or(line).to_lowercase()),
                };
            }
        }
        spell
    }

    /// The `spell` setting changed.
    pub fn set_scope(&mut self, scope: Scope) {
        self.scope = scope;
        self.cache.clear();
    }

    /// A checker with its dictionary given, for tests.
    #[cfg(test)]
    pub fn with_words(scope: Scope, words: &[&str]) -> Spell {
        let spell = Spell::new(scope);
        let _ = spell.dict.set(words.iter().map(|w| w.to_lowercase()).collect());
        spell
    }

    /// The dictionary, once read. It is read on a thread the first time, so the editor never
    /// waits; until then nothing is marked.
    fn dict(&mut self) -> Option<Arc<OnceLock<HashSet<String>>>> {
        if self.dict.get().is_none() && !self.loading {
            self.loading = true;
            let slot = self.dict.clone();
            std::thread::spawn(move || {
                let words = std::fs::read_to_string("/usr/share/dict/words").unwrap_or_default();
                let _ = slot.set(words.lines().map(str::to_lowercase).collect());
            });
        }
        self.dict.get().filter(|d| !d.is_empty())?;
        Some(self.dict.clone())
    }

    /// Whether `word` is spelled right: in a word list as it is, or once an ending (s, ed,
    /// ing, ly, ...) or a prefix (re, un, ...) is taken off.
    fn known(&self, dict: &HashSet<String>, word: &str) -> bool {
        let w = word.to_lowercase().replace('\u{2019}', "'");
        if self.bad.contains(&w) {
            return false;
        }
        let ok = |s: &str| s.chars().count() >= 2 && (dict.contains(s) || self.good.contains(s) || COMMON.contains(&s));
        if ok(&w) || stems(&w).iter().any(|s| ok(s)) {
            return true;
        }
        for suffix in ["n't", "'s", "'re", "'ll", "'ve", "'d", "'m", "'"] {
            if let Some(base) = w.strip_suffix(suffix) {
                return ok(base) || matches!(w.as_str(), "can't" | "won't" | "shan't" | "ain't");
            }
        }
        ["re", "un", "pre", "non", "sub", "over", "multi", "de", "mis"].iter().any(|p| {
            w.strip_prefix(p).is_some_and(|rest| rest.len() >= 3 && (ok(rest) || stems(rest).iter().any(|s| ok(s))))
        })
    }

    /// Reads the open file's identifiers again after an edit, at most every two seconds, so
    /// typing in a big file stays fast. Words in comments and strings (and Markdown prose)
    /// are not identifiers, or a misspelling would make itself known.
    fn refresh_idents(&mut self, e: &mut Editor) {
        let key = (e.file.path.clone(), e.file.revision());
        if let Some((path, rev, at, _)) = &self.idents
            && *path == key.0
            && (*rev == key.1 || at.elapsed() < Duration::from_secs(2))
        {
            return;
        }
        let source = e.file.text.to_string();
        let mut code = vec![true; source.len()];
        let markdown = e.file.language == Some(Language::Markdown);
        if markdown {
            // Prose is not code: only code spans and code blocks are.
            code.fill(false);
            let literal = crate::syntax::highlight_id("text.literal");
            for s in e.file.highlights().unwrap_or_default().iter().filter(|s| Some(s.highlight) == literal) {
                code[s.start..s.end.min(source.len())].fill(true);
            }
            if let Some(tree) = e.file.tree() {
                let mut cursor = tree.walk();
                walk(&mut cursor, &mut |n| {
                    if is_code_block(n.kind()) {
                        code[n.start_byte()..n.end_byte().min(source.len())].fill(true);
                    }
                });
            }
        } else if let Some(spans) = e.file.highlights() {
            let skip = [crate::syntax::highlight_id("comment"), crate::syntax::highlight_id("string"), crate::syntax::highlight_id("string.special")];
            for s in spans.iter().filter(|s| skip.contains(&Some(s.highlight))) {
                code[s.start..s.end.min(source.len())].fill(false);
            }
        } else {
            // Without colors (a commit message, plain text) nothing is told apart as code.
            code.fill(false);
        }
        let mut idents = HashSet::new();
        let mut start = None;
        for (i, c) in source.char_indices().chain(std::iter::once((source.len(), ' '))) {
            let part = c.is_alphanumeric() || c == '_';
            match (part && code.get(i).copied().unwrap_or(false), start) {
                (true, None) => start = Some(i),
                (false, Some(s)) => {
                    let token = &source[s..i];
                    if token.chars().any(char::is_alphabetic) {
                        idents.insert(token.to_lowercase());
                        for (a, b) in words(&token.chars().collect::<Vec<_>>(), 0, token.chars().count()) {
                            idents.insert(token.chars().skip(a).take(b - a).collect::<String>().to_lowercase());
                        }
                    }
                    start = None;
                }
                _ => {}
            }
        }
        self.idents = Some((key.0, key.1, Instant::now(), idents));
        self.generation += 1;
        self.cache.clear();
    }

    /// The parts of a line to check, as columns (characters).
    fn regions(&self, e: &mut Editor, line: usize) -> Vec<(usize, usize)> {
        let (start, end) = (e.line_start(line), e.line_end(line));
        let whole = vec![(0, end - start)];
        let name = e.file.path.as_deref().and_then(|p| p.file_name()).and_then(|n| n.to_str()).unwrap_or("");
        if COMMIT_FILES.contains(&name) {
            return if e.line_text(line).starts_with('#') { Vec::new() } else { whole };
        }
        let text = e.file.text.clone();
        let (lb, le) = (text.char_to_byte(start), text.char_to_byte(end));
        let col = |b: usize| text.byte_to_char(b.clamp(lb, le)) - start;
        let on_line: Vec<crate::syntax::Span> = match e.file.highlights() {
            Some(spans) => {
                let first = spans.partition_point(|s| s.end <= lb);
                spans[first..].iter().take_while(|s| s.start < le).copied().collect()
            }
            None => Vec::new(),
        };
        let on_line = on_line.into_iter();
        match e.file.language {
            Some(Language::Markdown) => {
                let in_code = e.file.tree().and_then(|t| {
                    let p = tree_sitter::Point::new(line, 0);
                    let mut n = Some(t.root_node().descendant_for_point_range(p, p)?);
                    while let Some(node) = n {
                        if is_code_block(node.kind()) {
                            return Some(true);
                        }
                        n = node.parent();
                    }
                    None
                });
                if in_code == Some(true) {
                    return Vec::new();
                }
                // The line without its code spans and URLs.
                let skip = [crate::syntax::highlight_id("text.literal"), crate::syntax::highlight_id("text.uri")];
                let mut out = Vec::new();
                let mut at = 0;
                for s in on_line.filter(|s| skip.contains(&Some(s.highlight))) {
                    let (a, b) = (col(s.start), col(s.end));
                    if a > at {
                        out.push((at, a));
                    }
                    at = at.max(b);
                }
                if at < end - start {
                    out.push((at, end - start));
                }
                out
            }
            Some(_) if self.scope == Scope::Comments => {
                let want = [crate::syntax::highlight_id("comment"), crate::syntax::highlight_id("string"), crate::syntax::highlight_id("string.special")];
                on_line.filter(|s| want.contains(&Some(s.highlight))).map(|s| (col(s.start), col(s.end))).filter(|(a, b)| b > a).collect()
            }
            _ => Vec::new(),
        }
    }

    /// The misspelled words on `lines`, as character ranges.
    pub fn marks(&mut self, e: &mut Editor, lines: &[usize]) -> Vec<(usize, usize)> {
        if self.scope == Scope::Off {
            return Vec::new();
        }
        let Some(dict) = self.dict() else { return Vec::new() };
        let Some(dict) = dict.get() else { return Vec::new() };
        self.refresh_idents(e);
        if self.cache.len() > 20_000 {
            self.cache.clear();
        }
        let mut out = Vec::new();
        for &line in lines {
            let regions = self.regions(e, line);
            if regions.is_empty() {
                continue;
            }
            let text = e.line_text(line);
            let key = {
                use std::hash::{Hash, Hasher};
                let mut h = std::collections::hash_map::DefaultHasher::new();
                (&text, &regions, self.generation).hash(&mut h);
                h.finish()
            };
            let found = match self.cache.get(&key) {
                Some(f) => f.clone(),
                None => {
                    let f = self.check(dict, &text, &regions);
                    self.cache.insert(key, f.clone());
                    f
                }
            };
            let start = e.line_start(line);
            out.extend(found.into_iter().map(|(a, b)| (start + a, start + b)));
        }
        out
    }

    /// The misspelled words in the regions of one line's text.
    fn check(&self, dict: &HashSet<String>, text: &str, regions: &[(usize, usize)]) -> Vec<(usize, usize)> {
        let chars: Vec<char> = text.chars().collect();
        let idents = self.idents.as_ref().map(|i| &i.3);
        let is_ident = |s: &str| idents.is_some_and(|i| i.contains(&s.to_lowercase()));
        let mut out = Vec::new();
        for &(ra, rb) in regions {
            let rb = rb.min(chars.len());
            let mut i = ra;
            while i < rb {
                if chars[i].is_whitespace() {
                    i += 1;
                    continue;
                }
                let a = i;
                while i < rb && !chars[i].is_whitespace() {
                    i += 1;
                }
                let chunk: String = chars[a..i].iter().collect();
                // URLs, paths and addresses are not words.
                if chunk.contains("://") || chunk.contains(['@', '/', '\\']) {
                    continue;
                }
                let lead = chunk.chars().take_while(|c| !c.is_alphanumeric() && *c != '_').count();
                let core: String = chunk.chars().skip(lead).collect::<String>().trim_end_matches(|c: char| !c.is_alphanumeric() && c != '_').to_string();
                if core.is_empty() || is_ident(&core) {
                    continue;
                }
                for (wa, wb) in words(&chars, a + lead, a + lead + core.chars().count()) {
                    let word: String = chars[wa..wb].iter().collect();
                    let letters = word.chars().filter(|c| c.is_alphabetic()).count();
                    // Single letters and ALL-CAPS acronyms are left alone.
                    if letters < 2 || word.chars().all(|c| !c.is_lowercase()) || is_ident(&word) {
                        continue;
                    }
                    if !self.known(dict, &word) {
                        out.push((wa, wb));
                    }
                }
            }
        }
        out
    }

    /// Up to nine words from the dictionary close to `word` (at most two edits), closest
    /// first, in the word's own capitalization.
    pub fn suggest(&self, word: &str) -> Vec<String> {
        let Some(dict) = self.dict.get() else { return Vec::new() };
        let w: Vec<char> = word.to_lowercase().chars().collect();
        // Among equally close words, those using the same letters come first: a doubled or
        // swapped letter is a likelier slip than a new one (speling: spelling before spelding).
        let novelty = |cand: &[char]| cand.iter().filter(|c| !w.contains(c)).count() + w.iter().filter(|c| !cand.contains(c)).count();
        let mut found: Vec<(usize, bool, usize, &String)> = dict
            .iter()
            .chain(self.good.iter())
            .filter(|c| c.chars().count().abs_diff(w.len()) <= 2 && !self.bad.contains(*c))
            .filter_map(|c| {
                let cand: Vec<char> = c.chars().collect();
                let d = distance(&w, &cand, 2)?;
                Some((d, cand.first() != w.first(), novelty(&cand), c))
            })
            .collect();
        found.sort();
        found.dedup_by(|a, b| a.3 == b.3);
        let upper = word.chars().all(|c| !c.is_lowercase());
        let capital = word.chars().next().is_some_and(char::is_uppercase);
        found
            .into_iter()
            .take(9)
            .map(|(_, _, _, s)| {
                if upper && word.chars().count() > 1 {
                    s.to_uppercase()
                } else if capital {
                    let mut c = s.chars();
                    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
                } else {
                    s.clone()
                }
            })
            .collect()
    }

    /// zg (`good`) and zw: the word goes into spell.txt as right or wrong.
    pub fn mark(&mut self, word: &str, good: bool) -> std::io::Result<()> {
        let w = word.to_lowercase();
        if good {
            self.bad.remove(&w);
            self.good.insert(w.clone());
        } else {
            self.good.remove(&w);
            self.bad.insert(w.clone());
        }
        self.generation += 1;
        self.cache.clear();
        let Some(file) = &self.file else { return Ok(()) };
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(file)?;
        writeln!(f, "{w}{}", if good { "" } else { "/!" })
    }
}

/// Fenced, indented and HTML blocks in Markdown: code, not prose.
fn is_code_block(kind: &str) -> bool {
    matches!(kind, "fenced_code_block" | "indented_code_block" | "html_block")
}

/// Every node of a tree, depth first.
fn walk(cursor: &mut tree_sitter::TreeCursor, f: &mut impl FnMut(tree_sitter::Node)) {
    loop {
        f(cursor.node());
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return;
            }
        }
    }
}

/// The words in `chars[a..b]`: runs of letters (an apostrophe between letters stays), split
/// again where camelCase starts a new word (`parseHTTPRequest` is parse, HTTP, Request).
/// Digits, underscores and other characters split words.
fn words(chars: &[char], a: usize, b: usize) -> Vec<(usize, usize)> {
    let letter = |i: usize| chars[i].is_alphabetic() || (matches!(chars[i], '\'' | '\u{2019}') && i > a && i + 1 < b && chars[i - 1].is_alphabetic() && chars[i + 1].is_alphabetic());
    let mut out = Vec::new();
    let mut i = a;
    while i < b {
        if !letter(i) {
            i += 1;
            continue;
        }
        let mut start = i;
        i += 1;
        while i < b && letter(i) {
            let (prev, c) = (chars[i - 1], chars[i]);
            let next_lower = i + 1 < b && chars[i + 1].is_lowercase();
            if (prev.is_lowercase() && c.is_uppercase()) || (prev.is_uppercase() && c.is_uppercase() && next_lower) {
                out.push((start, i));
                start = i;
            }
            i += 1;
        }
        out.push((start, i));
    }
    out
}

/// The word with an ending taken off, the ways English adds one.
fn stems(w: &str) -> Vec<String> {
    let mut out = Vec::new();
    let undouble = |s: &str| {
        let c: Vec<char> = s.chars().collect();
        (c.len() >= 3 && c[c.len() - 1] == c[c.len() - 2]).then(|| c[..c.len() - 1].iter().collect::<String>())
    };
    for (suffix, adds) in [
        ("s", &[""][..]),
        ("es", &[""]),
        ("ies", &["y"]),
        ("ed", &["", "e"]),
        ("ied", &["y"]),
        ("ing", &["", "e"]),
        ("ly", &[""]),
        ("ily", &["y"]),
        ("er", &["", "e"]),
        ("ers", &["", "e"]),
        ("est", &["", "e"]),
        ("ness", &[""]),
        ("ment", &[""]),
        ("ments", &[""]),
        ("able", &["", "e"]),
        ("ability", &["", "e"]),
        ("ful", &[""]),
        ("less", &[""]),
        ("ize", &["", "e"]),
        ("ized", &["", "e"]),
        ("izes", &["", "e"]),
        ("ization", &["", "e"]),
        ("ation", &["", "e"]),
        ("al", &[""]),
        ("ally", &[""]),
    ] {
        if let Some(base) = w.strip_suffix(suffix).filter(|b| b.chars().count() >= 2) {
            for add in adds {
                out.push(format!("{base}{add}"));
            }
            if matches!(suffix, "ed" | "ing" | "er" | "est") && let Some(u) = undouble(base) {
                out.push(u);
            }
        }
    }
    out
}

/// Edits (insert, delete, change, swap two neighbours) from `a` to `b`, if at most `max`.
fn distance(a: &[char], b: &[char], max: usize) -> Option<usize> {
    let (n, m) = (a.len(), b.len());
    if n.abs_diff(m) > max {
        return None;
    }
    let mut d = vec![vec![0usize; m + 1]; n + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in d[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=n {
        let mut best = usize::MAX;
        for j in 1..=m {
            let cost = (a[i - 1] != b[j - 1]) as usize;
            let mut v = (d[i - 1][j] + 1).min(d[i][j - 1] + 1).min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                v = v.min(d[i - 2][j - 2] + 1);
            }
            d[i][j] = v;
            best = best.min(v);
        }
        if best > max {
            return None;
        }
    }
    (d[n][m] <= max).then_some(d[n][m])
}

impl App {
    /// The misspelled word at the cursor, else the word there: its range and text.
    fn spell_word_here(&mut self) -> Option<(usize, usize, String)> {
        let e = self.tabs.get_mut(self.active)?;
        let pos = e.cursor;
        let line = e.line_of(pos);
        let marks = self.spell.marks(e, &[line]);
        let (a, b) = match marks.into_iter().find(|&(a, b)| a <= pos && pos < b) {
            Some(r) => r,
            None => {
                let (a, b) = e.word_at(pos);
                let chars: Vec<char> = e.file.text.slice(a..b).chars().collect();
                // The camelCase part the cursor is on.
                let part = words(&chars, 0, chars.len()).into_iter().find(|&(x, y)| a + x <= pos && pos < a + y)?;
                (a + part.0, a + part.1)
            }
        };
        let word = e.file.text.slice(a..b).to_string();
        Some((a, b, word))
    }

    /// The Spell actions of the Command Palette.
    pub(crate) fn run_spell(&mut self, action: crate::keymap::Action) {
        use crate::keymap::Action;
        if self.tabs.is_empty() {
            return;
        }
        match action {
            Action::SpellNext | Action::SpellPrevious => self.spell_jump(action == Action::SpellNext, 1),
            Action::SpellSuggest => self.spell_suggest(),
            Action::SpellAddWord | Action::SpellMarkWrong => self.spell_mark(action == Action::SpellAddWord),
            _ => {}
        }
    }

    /// ]s and [s: the next or previous misspelled word, `n` times, wrapping around the file.
    pub(crate) fn spell_jump(&mut self, forward: bool, n: usize) {
        if self.spell.scope == Scope::Off {
            self.message = Some("Spell check is off (Preferences: Settings, Spell check)".into());
            return;
        }
        let Some(e) = self.tabs.get_mut(self.active) else { return };
        let count = e.line_count();
        let mut pos = e.cursor;
        for _ in 0..n.max(1) {
            let here = e.line_of(pos);
            let mut next = None;
            // This line first (after or before the cursor), then the others in turn, then
            // this line again from its other end.
            for k in 0..=count {
                let line = if forward { (here + k) % count } else { (here + count * 2 - k) % count };
                let marks = self.spell.marks(e, &[line]);
                let pick = if forward {
                    marks.iter().find(|m| k > 0 || m.0 > pos).or(if k == count { marks.first() } else { None })
                } else {
                    marks.iter().rev().find(|m| k > 0 || m.0 < pos).or(if k == count { marks.last() } else { None })
                };
                if let Some(m) = pick {
                    next = Some(m.0);
                    break;
                }
            }
            match next {
                Some(p) => pos = p,
                None => {
                    self.message = Some(if self.spell.dict.get().is_none() { "The dictionary is still loading" } else { "No misspelled words" }.into());
                    return;
                }
            }
        }
        if let Some(e) = self.editor() {
            e.set_cursor(pos);
        }
        self.follow_cursor = true;
    }

    /// z=: suggestions for the word at the cursor, in a small popup.
    pub(crate) fn spell_suggest(&mut self) {
        let Some((start, end, word)) = self.spell_word_here() else {
            self.message = Some("No word at the cursor".into());
            return;
        };
        self.spell.dict();
        let items = self.spell.suggest(&word);
        if items.is_empty() {
            self.message = Some(format!("No suggestions for {word}"));
            return;
        }
        self.spell.popup = Some(Popup { start, end, word, items, selected: 0 });
    }

    /// zg and zw: the word at the cursor is added to spell.txt as right, or as wrong.
    pub(crate) fn spell_mark(&mut self, good: bool) {
        let Some((_, _, word)) = self.spell_word_here() else {
            self.message = Some("No word at the cursor".into());
            return;
        };
        self.message = Some(match self.spell.mark(&word, good) {
            Ok(()) if good => format!("Added {word} to spell.txt"),
            Ok(()) => format!("Marked {word} as wrong in spell.txt"),
            Err(e) => format!("Can't write spell.txt: {e}"),
        });
    }

    /// Keys while the suggestions show: j k (or arrows) move, 1-9 or Enter replace the word,
    /// Esc closes. Returns false when no popup is open.
    pub(crate) fn spell_popup_key(&mut self, ev: ratatui::crossterm::event::KeyEvent) -> bool {
        use ratatui::crossterm::event::KeyCode;
        let Some(p) = self.spell.popup.as_mut() else { return false };
        let pick = match ev.code {
            KeyCode::Char('j') | KeyCode::Down => {
                p.selected = (p.selected + 1).min(p.items.len() - 1);
                None
            }
            KeyCode::Char('k') | KeyCode::Up => {
                p.selected = p.selected.saturating_sub(1);
                None
            }
            KeyCode::Enter => Some(p.selected),
            KeyCode::Char(c @ '1'..='9') => Some(c as usize - '1' as usize).filter(|&i| i < p.items.len()),
            _ => {
                self.spell.popup = None;
                return true;
            }
        };
        if let Some(i) = pick
            && let Some(p) = self.spell.popup.take()
            && let Some(e) = self.editor()
            && e.file.text.slice(p.start..p.end.min(e.len())) == p.word.as_str()
        {
            e.replace_range(p.start, p.end, &p.items[i]);
            e.set_cursor(p.start);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor(name: &str, text: &str) -> Editor {
        let mut file = crate::file::File::untitled();
        file.set_path(PathBuf::from(name));
        let mut e = Editor::new(file);
        e.insert_at(0, text);
        e.file.update_highlights();
        e
    }

    fn marked(spell: &mut Spell, e: &mut Editor) -> Vec<String> {
        let lines: Vec<usize> = (0..e.line_count()).collect();
        spell.marks(e, &lines).into_iter().map(|(a, b)| e.file.text.slice(a..b).to_string()).collect()
    }

    const WORDS: &[&str] = &["the", "parse", "word", "check", "comment", "string", "this", "is", "a", "quick", "test", "request", "name", "here", "fix", "lines", "with", "and"];

    #[test]
    fn markdown_prose_is_checked_but_not_its_code() {
        let mut s = Spell::with_words(Scope::Markdown, WORDS);
        let mut e = editor("a.md", "This is a qick tset.\n\n`parsr` here\n\n```rust\nfn mispeled() {}\n```\nhttps://exampel.com\n");
        assert_eq!(marked(&mut s, &mut e), ["qick", "tset"]);
    }

    #[test]
    fn code_is_checked_only_in_comments_and_strings_with_comments_on() {
        let src = "// parses the reqest with parseRequest and fix_lines\nfn parseRequest() { let s = \"a wrod\"; fix_lines(); }\n";
        let mut s = Spell::with_words(Scope::Markdown, WORDS);
        let mut e = editor("a.rs", src);
        assert!(marked(&mut s, &mut e).is_empty(), "markdown scope leaves code files alone");
        let mut s = Spell::with_words(Scope::Comments, WORDS);
        // Endings come off (parses), identifiers of the file are known (parseRequest, fix_lines).
        assert_eq!(marked(&mut s, &mut e), ["reqest", "wrod"]);
    }

    #[test]
    fn commit_messages_skip_their_comment_lines() {
        let mut s = Spell::with_words(Scope::Markdown, WORDS);
        let mut e = editor("COMMIT_EDITMSG", "Fix the chekc\n# Plese enter the message\n");
        assert_eq!(marked(&mut s, &mut e), ["chekc"]);
    }

    #[test]
    fn words_split_on_camel_snake_and_digits() {
        let chars: Vec<char> = "parseHTTPRequest snake_case v2word don't".chars().collect();
        let got: Vec<String> = words(&chars, 0, chars.len()).into_iter().map(|(a, b)| chars[a..b].iter().collect()).collect();
        assert_eq!(got, ["parse", "HTTP", "Request", "snake", "case", "v", "word", "don't"]);
    }

    #[test]
    fn suggestions_and_word_lists() {
        let mut s = Spell::with_words(Scope::Markdown, WORDS);
        assert_eq!(s.suggest("chekc").first().map(String::as_str), Some("check"));
        assert_eq!(s.suggest("Teh").first().map(String::as_str), Some("The"));
        let mut e = editor("a.md", "a qick zork\n");
        assert_eq!(marked(&mut s, &mut e), ["qick", "zork"]);
        s.mark("zork", true).unwrap();
        s.mark("quick", false).unwrap();
        let mut e = editor("a.md", "a qick zork quick\n");
        assert_eq!(marked(&mut s, &mut e), ["qick", "quick"]);
    }
}
