//! AI inline completion, as copilot and supermaven do it: a short pause in typing asks a
//! model for the text that continues at the cursor, shown dim after it. Tab takes it all,
//! Alt+Right (or Ctrl+Right) one word, Esc or any other key drops it. Off unless config.toml
//! says `ai_completion = "claude"`: nothing is sent anywhere otherwise.

use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use ratatui::crossterm::event::KeyCode;
use serde_json::{Value, json};

use crate::keymap::{ALT, CTRL, Chord};

/// The newest Haiku: fast and cheap enough to ask on every pause.
pub const DEFAULT_MODEL: &str = "claude-haiku-5-5";
/// How long typing must stop before asking.
const PAUSE: Duration = Duration::from_millis(400);
/// How much of the file goes around the cursor, in characters.
const BEFORE: usize = 6000;
const AFTER: usize = 2000;
/// The longest suggestion shown, in lines.
const MAX_LINES: usize = 12;

/// What the model is asked to continue.
#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub prefix: String,
    pub suffix: String,
    pub path: String,
    pub language: String,
}

/// A model that suggests text for the cursor. Another provider is one more of these.
pub trait Provider: Send + Sync {
    /// The text to insert at the cursor, empty for none. Returns early (any answer) once
    /// `cancel` is set.
    fn complete(&self, request: &Request, cancel: &AtomicBool) -> Result<String, String>;
}

/// The provider config.toml asks for, or None when completion is off. Err says why a
/// provider that was asked for can't be used.
pub fn provider(setting: &str, model: &str) -> Result<Option<Arc<dyn Provider>>, String> {
    match setting {
        "off" | "" => Ok(None),
        "claude" => {
            let key = std::env::var("ANTHROPIC_API_KEY").unwrap_or_default();
            if key.is_empty() {
                return Err("ai_completion = \"claude\" needs ANTHROPIC_API_KEY set".into());
            }
            let model = if model.is_empty() { DEFAULT_MODEL } else { model };
            Ok(Some(Arc::new(Claude { key, model: model.to_string() })))
        }
        other => Err(format!("ai_completion = {other:?}: use \"off\" or \"claude\"")),
    }
}

/// Claude through the Anthropic Messages API, sent with curl.
pub struct Claude {
    key: String,
    model: String,
}

const SYSTEM: &str = "You are a code completion engine inside a text editor. The user message holds a file with the marker <CURSOR> where the cursor is. Reply with only the text to insert at <CURSOR>: no explanation, no Markdown, no code fences, and none of the text already before or after the cursor. Continue the current line and, when it is clearly what comes next, a few more lines. Match the file's indentation. Reply with nothing at all when no insertion is likely.";

impl Claude {
    /// The Messages API request body.
    fn body(&self, r: &Request) -> Value {
        let user = format!("File: {} ({})\n\n{}<CURSOR>{}", r.path, r.language, r.prefix, r.suffix);
        json!({
            "model": self.model,
            "max_tokens": 256,
            "thinking": { "type": "disabled" },
            "output_config": { "effort": "low" },
            "system": SYSTEM,
            "messages": [{ "role": "user", "content": user }]
        })
    }
}

/// A value for a curl config file: quoted, with its backslashes and quotes escaped (curl
/// reads `\n` there as a line break, which would break the JSON).
fn curl_quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The text of a Messages API response. A refusal or an empty answer is no suggestion.
pub fn response_text(v: &Value) -> Result<String, String> {
    if v["type"] == "error" {
        return Err(format!("Claude: {}", v["error"]["message"].as_str().unwrap_or("request failed")));
    }
    if v["stop_reason"] == "refusal" {
        return Ok(String::new());
    }
    let blocks = v["content"].as_array().ok_or("Claude: no content in the answer")?;
    Ok(blocks.iter().filter(|b| b["type"] == "text").filter_map(|b| b["text"].as_str()).collect())
}

impl Provider for Claude {
    fn complete(&self, request: &Request, cancel: &AtomicBool) -> Result<String, String> {
        match send(&self.key, &self.body(request), 20, cancel)? {
            Some(v) => response_text(&v),
            None => Ok(String::new()),
        }
    }
}

/// Sends one Messages API request with curl and gives back the answer's JSON, or None once
/// `cancel` is set.
pub fn send(key: &str, body: &Value, seconds: u64, cancel: &AtomicBool) -> Result<Option<Value>, String> {
    // The key and body go in on stdin, so they never show in the process list.
    let config = format!(
        "url = \"https://api.anthropic.com/v1/messages\"\nheader = \"content-type: application/json\"\nheader = {}\nheader = \"anthropic-version: 2026-10-21\"\ndata-binary = {}\n",
        curl_quote(&format!("x-api-key: {key}")),
        curl_quote(&body.to_string())
    );
    let mut child = Command::new("curl")
        .args(["-sS", "--max-time", &seconds.to_string(), "-K", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("can't run curl: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(config.as_bytes());
    }
    let mut stdout = child.stdout.take();
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(o) = stdout.as_mut() {
            let _ = o.read_to_string(&mut s);
        }
        s
    });
    loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(None);
        }
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(e) => return Err(e.to_string()),
        }
    }
    let out = reader.join().unwrap_or_default();
    serde_json::from_str(&out).map(Some).map_err(|_| {
        let mut err = String::new();
        if let Some(mut e) = child.stderr.take() {
            let _ = e.read_to_string(&mut err);
        }
        format!("Claude: {}", err.trim().lines().next().unwrap_or("no answer"))
    })
}

/// The model's text made ready to show: no code fences, no text the file already has right
/// after the cursor, at most `MAX_LINES` lines.
pub fn clean(text: &str, suffix: &str) -> String {
    let mut t = text.to_string();
    if t.trim_start().starts_with("```") {
        let inner: Vec<&str> = t.trim().lines().skip(1).collect();
        let inner = inner.strip_suffix(&["```"]).unwrap_or(&inner);
        t = inner.join("\n");
    }
    // A model that repeats the rest of the line: the repeat goes.
    let rest = suffix.lines().next().unwrap_or("").trim_end();
    if !rest.trim().is_empty()
        && let Some(cut) = t.strip_suffix(rest)
    {
        t = cut.to_string();
    }
    let t: Vec<&str> = t.split('\n').take(MAX_LINES).collect();
    t.join("\n").trim_end().to_string()
}

/// The first word of a suggestion, for Alt+Right: spaces before it, then a run of word
/// characters (or of other characters), or a line break.
pub fn first_word(text: &str) -> &str {
    let lead = text.len() - text.trim_start_matches([' ', '\t']).len();
    let rest = &text[lead..];
    let Some(c) = rest.chars().next() else { return text };
    if c == '\n' {
        return &text[..lead + 1];
    }
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let end = rest.find(|x: char| word(x) != word(c) || x.is_whitespace()).unwrap_or(rest.len());
    &text[..lead + end.max(c.len_utf8())]
}

/// A suggestion on screen: where it belongs and its text.
#[derive(Clone, Debug, PartialEq)]
pub struct Ghost {
    pub tab: usize,
    pub revision: u64,
    pub cursor: usize,
    pub text: String,
}

/// Where the cursor is: the tab, its file's revision, the character index.
type Spot = (usize, u64, usize);

struct Answer {
    spot: Spot,
    result: Result<String, String>,
}

/// The state of inline completion.
pub struct Ai {
    pub provider: Option<Arc<dyn Provider>>,
    /// config.toml's `ai_completion` and `ai_model`, for Settings.
    pub setting: String,
    pub model: String,
    pub ghost: Option<Ghost>,
    /// Where the cursor was last seen, and when that changed.
    spot: Option<Spot>,
    changed_at: Instant,
    /// The text changed since the last request: only typing asks, not moving.
    edited: bool,
    /// The request on its way, with its cancel flag.
    pending: Option<(Spot, Arc<AtomicBool>)>,
    tx: Sender<Answer>,
    rx: Receiver<Answer>,
    pub pause: Duration,
}

impl Ai {
    pub fn new(provider: Option<Arc<dyn Provider>>) -> Ai {
        let (tx, rx) = channel();
        Ai { provider, setting: String::new(), model: String::new(), ghost: None, spot: None, changed_at: Instant::now(), edited: false, pending: None, tx, rx, pause: PAUSE }
    }

    fn cancel(&mut self) {
        if let Some((_, flag)) = self.pending.take() {
            flag.store(true, Ordering::Relaxed);
        }
    }
}

impl crate::app::App {
    /// Where the cursor is when a suggestion could be shown there: the Editor focused, in
    /// Insert mode (or without vim), no picker and no completion list open.
    fn ai_spot(&self) -> Option<Spot> {
        let typing = self.vim.as_ref().is_none_or(|v| v.mode.typing());
        if !typing || self.focus != crate::app::Focus::Editor || self.palette.is_some() || self.completion.is_some() {
            return None;
        }
        let e = self.current()?;
        if e.selection().is_some() || !e.extra.is_empty() {
            return None;
        }
        Some((self.active, e.file.revision(), e.cursor))
    }

    /// Follows the cursor: a move or an edit drops the suggestion and cancels a request; a
    /// pause after typing asks for one; an answer for where the cursor still is shows.
    /// Returns whether the screen changed.
    pub fn ai_poll(&mut self) -> bool {
        let Some(provider) = self.ai.provider.clone() else { return false };
        let mut changed = false;
        let spot = self.ai_spot();
        if spot != self.ai.spot {
            if let (Some((t, r, _)), Some((t0, r0, _))) = (spot, self.ai.spot)
                && (t, r) != (t0, r0)
            {
                self.ai.edited = true;
            }
            self.ai.spot = spot;
            self.ai.changed_at = Instant::now();
            self.ai.cancel();
            if self.ai.ghost.take().is_some() {
                changed = true;
            }
        }
        while let Ok(answer) = self.ai.rx.try_recv() {
            if self.ai.pending.as_ref().is_some_and(|(s, _)| *s == answer.spot) {
                self.ai.pending = None;
            }
            match answer.result {
                Ok(text) if Some(answer.spot) == spot && !text.is_empty() => {
                    let (tab, revision, cursor) = answer.spot;
                    self.ai.ghost = Some(Ghost { tab, revision, cursor, text });
                    changed = true;
                }
                Ok(_) => {}
                Err(e) => {
                    self.message = Some(e);
                    changed = true;
                }
            }
        }
        let Some(spot) = spot else { return changed };
        if self.ai.edited && self.ai.pending.is_none() && self.ai.ghost.is_none() && self.ai.changed_at.elapsed() >= self.ai.pause {
            self.ai.edited = false;
            let Some(e) = self.current() else { return changed };
            let text = &e.file.text;
            let at = spot.2.min(text.len_chars());
            let request = Request {
                prefix: text.slice(at.saturating_sub(BEFORE)..at).to_string(),
                suffix: text.slice(at..(at + AFTER).min(text.len_chars())).to_string(),
                path: e.file.path.as_ref().map(|p| self.relative(p)).unwrap_or_else(|| e.file.name()),
                language: e.file.language.map_or("plain text", |l| l.name()).to_string(),
            };
            let flag = Arc::new(AtomicBool::new(false));
            self.ai.pending = Some((spot, flag.clone()));
            let tx = self.ai.tx.clone();
            std::thread::spawn(move || {
                let result = provider.complete(&request, &flag).map(|t| clean(&t, &request.suffix));
                if !flag.load(Ordering::Relaxed) {
                    let _ = tx.send(Answer { spot, result });
                }
            });
        }
        changed
    }

    /// Tab takes the suggestion, Alt+Right or Ctrl+Right its next word, Esc drops it (and
    /// still leaves Insert mode). Returns whether the key was used up.
    pub fn ai_key(&mut self, chord: Chord) -> bool {
        let Some(ghost) = self.ai.ghost.clone() else { return false };
        if self.ai_spot() != Some((ghost.tab, ghost.revision, ghost.cursor)) {
            self.ai.ghost = None;
            return false;
        }
        let take = match (chord.mods, chord.key) {
            (0, KeyCode::Tab) => ghost.text.clone(),
            (ALT, KeyCode::Right) | (CTRL, KeyCode::Right) => first_word(&ghost.text).to_string(),
            (0, KeyCode::Esc) => {
                self.ai.ghost = None;
                return false;
            }
            _ => return false,
        };
        let rest = ghost.text[take.len()..].to_string();
        let Some(e) = self.editor() else { return false };
        e.insert_text(&take);
        let (revision, cursor) = (e.file.revision(), e.cursor);
        self.follow_cursor = true;
        // Part taken: the rest stays shown where the cursor is now.
        self.ai.ghost = (!rest.is_empty()).then_some(Ghost { tab: ghost.tab, revision, cursor, text: rest });
        self.ai.spot = self.ai_spot();
        self.ai.edited = false;
        true
    }

    /// The suggestion to draw in tab `tab`, at its character index.
    pub fn ai_ghost(&self, tab: usize) -> Option<(usize, &str)> {
        let g = self.ai.ghost.as_ref()?;
        let e = self.tabs.get(tab)?;
        (g.tab == tab && e.file.revision() == g.revision && e.cursor == g.cursor).then_some((g.cursor, g.text.as_str()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Answers with a fixed text, and remembers what it was asked.
    struct Fake {
        answer: String,
        asked: std::sync::Mutex<Vec<Request>>,
    }

    impl Provider for Fake {
        fn complete(&self, request: &Request, _cancel: &AtomicBool) -> Result<String, String> {
            self.asked.lock().unwrap().push(request.clone());
            Ok(self.answer.clone())
        }
    }

    #[test]
    fn suggestions_are_cleaned_and_split_into_words() {
        assert_eq!(clean("```go\nreturn x\n```", ""), "return x");
        assert_eq!(clean("a + b)", ")\n}"), "a + b");
        assert_eq!(clean("x\n", ""), "x");
        assert_eq!(first_word("  foo.bar()"), "  foo");
        assert_eq!(first_word(".bar()"), ".");
        assert_eq!(first_word("\n\treturn"), "\n");
        assert_eq!(first_word("x"), "x");
    }

    #[test]
    fn claude_requests_and_answers() {
        let c = Claude { key: "k".into(), model: DEFAULT_MODEL.into() };
        let r = Request { prefix: "fn main() {\n    let x = ".into(), suffix: "\n}\n".into(), path: "src/main.rs".into(), language: "Rust".into() };
        let body = c.body(&r);
        assert_eq!(body["model"], "claude-haiku-5-5");
        let user = body["messages"][0]["content"].as_str().unwrap();
        assert!(user.contains("let x = <CURSOR>\n}") && user.contains("src/main.rs (Rust)"));
        // The body survives curl's config quoting: \n stays two characters.
        assert_eq!(curl_quote("a\\nb\"c"), "\"a\\\\nb\\\"c\"");
        let ok = json!({ "content": [{ "type": "text", "text": "42;" }], "stop_reason": "end_turn" });
        assert_eq!(response_text(&ok).unwrap(), "42;");
        assert_eq!(response_text(&json!({ "content": [], "stop_reason": "refusal" })).unwrap(), "");
        assert!(response_text(&json!({ "type": "error", "error": { "message": "bad key" } })).unwrap_err().contains("bad key"));
        // Off by default: no provider, nothing sent.
        assert!(provider("off", "").unwrap().is_none());
        assert!(provider("gpt", "").is_err());
    }

    fn app(text: &str) -> crate::app::App {
        use crate::config::Config;
        let dir = std::env::temp_dir().join(format!("codeos-ai-{}-{}", std::process::id(), text.len()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.rs");
        std::fs::write(&path, text).unwrap();
        let config = Config::from_text("", "");
        let mut a = crate::app::App::new(dir, Some(path), crate::keymap::Keymap::defaults(), Vec::new(), config);
        a.lsp.enabled = false;
        a
    }

    fn key(a: &mut crate::app::App, code: KeyCode, mods: ratatui::crossterm::event::KeyModifiers) {
        use ratatui::crossterm::event::{Event, KeyEvent, KeyEventKind};
        a.handle(Event::Key(KeyEvent::new_with_kind(code, mods, KeyEventKind::Press)));
    }

    /// Polls until the fake's answer is in.
    fn settle(a: &mut crate::app::App) {
        for _ in 0..200 {
            a.ai_poll();
            if a.ai.ghost.is_some() {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn typing_asks_tab_accepts_and_moving_dismisses() {
        use ratatui::crossterm::event::KeyModifiers as M;
        let mut a = app("fn main() {\n    \n}\n");
        let fake = Arc::new(Fake { answer: "let x = 1;\nlet y = 2;".into(), asked: Default::default() });
        a.ai = Ai::new(Some(fake.clone()));
        a.ai.pause = Duration::ZERO;
        // Insert mode on line 2, then a key typed.
        for c in ['j', 'A'] {
            key(&mut a, KeyCode::Char(c), M::NONE);
        }
        a.ai_poll();
        assert!(fake.asked.lock().unwrap().is_empty(), "moving alone does not ask");
        key(&mut a, KeyCode::Char('l'), M::NONE);
        settle(&mut a);
        let asked = fake.asked.lock().unwrap().clone();
        assert_eq!(asked.len(), 1);
        assert!(asked[0].prefix.ends_with("    l") && asked[0].suffix == "\n}\n");
        assert_eq!(a.ai_ghost(a.active).map(|g| g.1), Some("let x = 1;\nlet y = 2;"));
        // Alt+Right takes a word, Tab the rest.
        key(&mut a, KeyCode::Right, M::ALT);
        assert_eq!(a.current().unwrap().file.text.line(1).to_string(), "    llet\n");
        assert_eq!(a.ai_ghost(a.active).map(|g| g.1), Some(" x = 1;\nlet y = 2;"));
        key(&mut a, KeyCode::Tab, M::NONE);
        assert_eq!(a.current().unwrap().file.text.to_string(), "fn main() {\n    llet x = 1;\nlet y = 2;\n}\n");
        assert!(a.ai.ghost.is_none());
        // Another suggestion, dropped by Esc, which still leaves Insert mode.
        key(&mut a, KeyCode::Char(' '), M::NONE);
        settle(&mut a);
        assert!(a.ai.ghost.is_some());
        key(&mut a, KeyCode::Esc, M::NONE);
        a.ai_poll();
        assert!(a.ai.ghost.is_none());
        assert_eq!(a.vim.as_ref().unwrap().mode, crate::vim::Mode::Normal);
    }

    #[test]
    fn tab_keeps_its_meaning_without_a_suggestion() {
        use ratatui::crossterm::event::KeyModifiers as M;
        let mut a = app("x\n");
        key(&mut a, KeyCode::Char('i'), M::NONE);
        key(&mut a, KeyCode::Tab, M::NONE);
        assert_ne!(a.current().unwrap().file.text.to_string(), "x\n");
    }
}
