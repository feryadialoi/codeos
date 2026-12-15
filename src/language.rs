//! What the editor does with language servers: keeping them in step with open files,
//! and Go to Definition, References, Hover, Rename Symbol and Problems.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender};

use serde_json::{Value, json};

use crate::app::App;
use crate::lsp::{self, Diagnostic, Incoming, Pending, Server};
use crate::palette::{Item, Mode, Palette, Target};

/// The language servers of a project, and what they reported.
/// One diagnostic on a line, for the diagnostics popup.
#[derive(Clone, Debug, PartialEq)]
pub struct LineDiagnostic {
    pub severity: u8,
    pub source: Option<String>,
    pub code: Option<String>,
    pub message: String,
}

/// The popup text for diagnostics: a heading per diagnostic (severity, source and code
/// when present), then its full message.
pub fn diagnostics_text(list: &[LineDiagnostic]) -> String {
    list.iter()
        .map(|d| {
            let severity = match d.severity {
                1 => "Error",
                2 => "Warning",
                3 => "Info",
                _ => "Hint",
            };
            let origin: Vec<&str> = d.source.as_deref().into_iter().chain(d.code.as_deref()).collect();
            let head = if origin.is_empty() { format!("**{severity}**") } else { format!("**{severity}** {}", origin.join(" ")) };
            format!("{head}\n{}", d.message.trim_end())
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Where ]d / [d land: the `count`th start in `starts` (sorted, unique) after or before
/// `cursor`, wrapping around the ends.
pub fn diagnostic_jump(starts: &[usize], cursor: usize, forward: bool, count: usize) -> Option<usize> {
    let len = starts.len();
    if len == 0 {
        return None;
    }
    let count = count.max(1);
    let at = if forward {
        (starts.partition_point(|s| *s <= cursor) + count - 1) % len
    } else {
        let before = starts.partition_point(|s| *s < cursor);
        (before + len - count % len) % len
    };
    starts.get(at).copied()
}

pub struct Lsp {
    pub servers: HashMap<&'static str, Server>,
    /// Servers that are missing or failed to start: not tried again.
    tried: HashSet<&'static str>,
    tx: Sender<Incoming>,
    rx: Receiver<Incoming>,
    pub diagnostics: HashMap<PathBuf, Vec<Diagnostic>>,
    pub overrides: HashMap<String, Vec<String>>,
    /// Off in tests and the headless CLI, which start servers themselves.
    pub enabled: bool,
    /// The code actions last offered, with the server that offered them.
    pub actions: Vec<(&'static str, Value)>,
    /// Inlay hints asked for: the file's revision, and when.
    pub inlay_asked: HashMap<PathBuf, (u64, std::time::Instant)>,
    /// Pull diagnostics (servers that answer textDocument/diagnostic instead of pushing):
    /// when each file was last asked, and what each way reported, merged in `diagnostics`.
    pub diag_asked: HashMap<PathBuf, (u64, std::time::Instant)>,
    pub pushed: HashMap<PathBuf, Vec<Diagnostic>>,
    pub pulled: HashMap<PathBuf, Vec<Diagnostic>>,
    /// What linters (lint.rs) found, shown with the servers' diagnostics.
    pub linted: HashMap<PathBuf, Vec<Diagnostic>>,
    /// Empty answers asked again (a server still indexing answers none): retries left.
    pub inlay_retries: HashMap<PathBuf, u8>,
    /// Inlay hints are drawn (View: Toggle Inlay Hints).
    pub inlay_on: bool,
    /// Semantic highlighting is on (`semantic_highlighting`); the revision and time each file was asked.
    pub semantic_on: bool,
    pub semantic_asked: HashMap<PathBuf, (u64, std::time::Instant)>,
    /// Highlights of the symbol under the cursor.
    pub refs: crate::highlight::State,
}

impl Lsp {
    /// A file's diagnostics: what its server pushed, what it answered when asked and what
    /// its linter found, each once (a server that does both reports some twice).
    pub fn merge_diagnostics(&mut self, path: &Path) {
        let mut all: Vec<Diagnostic> = Vec::new();
        for d in self.pushed.get(path).into_iter().chain(self.pulled.get(path)).chain(self.linted.get(path)).flatten() {
            if !all.iter().any(|a| a.start == d.start && a.end == d.end && a.message == d.message) {
                all.push(d.clone());
            }
        }
        if all.is_empty() {
            self.diagnostics.remove(path);
        } else {
            self.diagnostics.insert(path.to_path_buf(), all);
        }
    }

    pub fn new(overrides: HashMap<String, Vec<String>>) -> Lsp {
        let (tx, rx) = lsp::channel_pair();
        Lsp {
            servers: HashMap::new(),
            tried: HashSet::new(),
            tx,
            rx,
            diagnostics: HashMap::new(),
            overrides,
            enabled: true,
            actions: Vec::new(),
            inlay_asked: HashMap::new(),
            diag_asked: HashMap::new(),
            pushed: HashMap::new(),
            pulled: HashMap::new(),
            linted: HashMap::new(),
            inlay_retries: HashMap::new(),
            inlay_on: true,
            semantic_on: true,
            semantic_asked: HashMap::new(),
            refs: crate::highlight::State::new(),
        }
    }

    /// Errors and warnings in all files.
    pub fn counts(&self) -> (usize, usize) {
        let all = self.diagnostics.values().flatten();
        all.fold((0, 0), |(e, w), d| match d.severity {
            1 => (e + 1, w),
            2 => (e, w + 1),
            _ => (e, w),
        })
    }
}

/// A popup next to the cursor (Hover).
/// The call the cursor is in: its signature with the current parameter.
pub struct Signature {
    pub label: String,
    /// Byte range of the active parameter in `label`.
    pub active: Option<(usize, usize)>,
    /// The first line of its documentation.
    pub doc: String,
}

pub struct Popup {
    pub title: String,
    pub text: String,
    /// The text is a hunk (lines with - and +), drawn red and green.
    pub diff: bool,
    /// Rows scrolled down with the mouse wheel.
    pub scroll: usize,
}

impl App {
    /// Starts servers for open files and sends them every change. Called before each draw.
    pub fn lsp_sync(&mut self) {
        if !self.lsp.enabled {
            return;
        }
        for i in 0..self.tabs.len() {
            let (Some(path), Some(language)) = (self.tabs[i].file.path.clone(), self.tabs[i].file.language) else {
                continue;
            };
            let Some(spec) = lsp::spec_for(language) else { continue };
            if !self.lsp.servers.contains_key(spec.name) {
                if self.lsp.tried.contains(spec.name) {
                    continue;
                }
                self.lsp.tried.insert(spec.name);
                let Some(command) = lsp::command_for(spec, &self.lsp.overrides) else {
                    self.message = Some(format!(
                        "No {} language server. Install it: codeos lsp install {}   ({})",
                        language.name(),
                        spec.name,
                        spec.install
                    ));
                    continue;
                };
                match Server::start(spec, &command, &self.root, self.lsp.tx.clone()) {
                    Ok(server) => {
                        self.lsp.servers.insert(spec.name, server);
                    }
                    Err(e) => {
                        self.message = Some(format!("Can't start {}: {e}", command[0]));
                        continue;
                    }
                }
            }
            let server = self.lsp.servers.get_mut(spec.name).unwrap();
            let file = &self.tabs[i].file;
            let revision = file.revision();
            let uri = lsp::path_to_uri(&path);
            match server.versions.get(&path).copied() {
                None => {
                    server.versions.insert(path.clone(), (1, revision));
                    server.notify(
                        "textDocument/didOpen",
                        json!({ "textDocument": {
                            "uri": uri, "languageId": lsp::language_id(language), "version": 1, "text": file.text.to_string()
                        }}),
                    );
                }
                Some((version, sent)) if sent != revision => {
                    let version = version + 1;
                    server.versions.insert(path.clone(), (version, revision));
                    server.notify(
                        "textDocument/didChange",
                        json!({
                            "textDocument": { "uri": uri, "version": version },
                            "contentChanges": [{ "text": file.text.to_string() }]
                        }),
                    );
                }
                _ => {}
            }
        }
    }

    /// Stops the server of a language so `lsp_sync` starts it again (and opens its files),
    /// for a change it reads at start, such as the Python interpreter.
    pub fn restart_language_server(&mut self, language: crate::syntax::Language) {
        if let Some(spec) = lsp::spec_for(language) {
            self.lsp.servers.remove(spec.name);
            self.lsp.tried.remove(spec.name);
        }
    }

    pub fn lsp_saved(&mut self, path: &Path) {
        let uri = lsp::path_to_uri(path);
        for server in self.lsp.servers.values_mut() {
            if server.versions.contains_key(path) {
                server.notify("textDocument/didSave", json!({ "textDocument": { "uri": uri } }));
            }
        }
    }

    pub fn lsp_closed(&mut self, path: &Path) {
        let uri = lsp::path_to_uri(path);
        for server in self.lsp.servers.values_mut() {
            if server.versions.remove(path).is_some() {
                server.notify("textDocument/didClose", json!({ "textDocument": { "uri": uri } }));
            }
        }
    }

    /// Handles what servers sent. Returns whether anything changed on screen.
    pub fn lsp_poll(&mut self) -> bool {
        let mut changed = false;
        while let Ok(Incoming { server, message }) = self.lsp.rx.try_recv() {
            changed = true;
            let method = message["method"].as_str().map(String::from);
            match (message.get("id"), method) {
                // A request from the server: answer it.
                (Some(id), Some(method)) if method == "workspace/applyEdit" => {
                    let utf8 = self.lsp.servers.get(server).is_some_and(|s| s.utf8);
                    let applied = self.apply_server_edit(&message["params"]["edit"], utf8).is_ok();
                    if let Some(s) = self.lsp.servers.get_mut(server) {
                        s.respond(id, json!({ "applied": applied }));
                    }
                }
                // The server's hints changed (indexing finished, say): ask again.
                (Some(id), Some(method)) if method == "workspace/inlayHint/refresh" => {
                    self.lsp.inlay_asked.clear();
                    if let Some(s) = self.lsp.servers.get_mut(server) {
                        s.respond(id, Value::Null);
                    }
                }
                (Some(id), Some(method)) => {
                    if method == "workspace/semanticTokens/refresh" {
                        self.lsp.semantic_asked.clear();
                    }
                    if method == "workspace/diagnostic/refresh" {
                        self.lsp.diag_asked.clear();
                    }
                    if let Some(s) = self.lsp.servers.get_mut(server) {
                        s.reply(id, &method, &message["params"]);
                    }
                }
                // A notification.
                (None, Some(method)) => match method.as_str() {
                    "textDocument/publishDiagnostics" => {
                        if let Some((path, list)) = lsp::diagnostics(&message["params"]) {
                            self.lsp.pushed.insert(path.clone(), list);
                            self.lsp.merge_diagnostics(&path);
                        }
                    }
                    "window/showMessage" if message["params"]["type"].as_u64() == Some(1) => {
                        self.message = message["params"]["message"].as_str().map(|m| format!("{server}: {m}"));
                    }
                    _ => {}
                },
                // A response to our request.
                (Some(id), None) => {
                    let Some(id) = id.as_i64() else { continue };
                    let Some(s) = self.lsp.servers.get_mut(server) else { continue };
                    let Some(pending) = s.pending.remove(&id) else { continue };
                    if let Some(error) = message.get("error") {
                        // A failed format still saves.
                        if let Pending::Format { path, save: true, .. } = &pending {
                            let path = path.clone();
                            self.finish_save(&path);
                        }
                        // A server that can't update references does not stop the move.
                        if let Pending::WillRename { from, to, input } = pending {
                            self.finish_move(from, to, &input, None);
                            continue;
                        }
                        // A server busy loading (rust-analyzer: "content modified") still
                        // leaves CodeOS's own edits to choose from.
                        if matches!(pending, Pending::CodeActions) && !self.structural_pending.is_empty() {
                            self.on_code_actions(server, &Value::Null);
                            continue;
                        }
                        if !matches!(pending, Pending::Initialize) {
                            self.message = Some(format!(
                                "{}: {}",
                                server,
                                error["message"].as_str().unwrap_or("request failed")
                            ));
                        }
                        continue;
                    }
                    let utf8 = s.utf8;
                    let legend = s.legend.clone();
                    let result = &message["result"];
                    match pending {
                        Pending::Initialize => s.initialized(result),
                        Pending::Definition => self.on_definition(result, utf8),
                        Pending::References => self.on_references(result, utf8),
                        Pending::Hover => self.on_hover(result),
                        Pending::Rename { new_name } => self.on_rename(result, utf8, &new_name),
                        Pending::CodeActions => self.on_code_actions(server, result),
                        Pending::Resolve => self.apply_code_action(server, result, utf8),
                        Pending::Execute => {}
                        Pending::Completion { start } => self.on_completion(result, utf8, start),
                        Pending::Format { path, revision, save } => {
                            self.on_format(result, utf8, &path, revision);
                            if save {
                                self.finish_save(&path);
                            }
                        }
                        Pending::SignatureHelp => self.on_signature(result),
                        Pending::DocHighlight { key } => self.on_doc_highlight(result, utf8, &key),
                        Pending::WillRename { from, to, input } => {
                            match self.apply_server_edit(result, utf8) {
                                Ok(counts) => self.finish_move(from, to, &input, Some(counts)),
                                Err(e) => self.message = Some(format!("Not moved: updating references failed: {e}")),
                            }
                            changed = true;
                        }
                        Pending::CallHierarchy(ask) => self.on_call_hierarchy(server, ask, result, utf8),
                        Pending::Semantic { path, revision } => {
                            if let Some(legend) = legend {
                                self.on_semantic(result, utf8, &legend, &path, revision);
                            }
                        }
                        Pending::InlayHint { path, revision } => self.on_inlay(result, utf8, &path, revision),
                        Pending::DocumentSymbol { path, revision } => self.on_document_symbols(result, utf8, &path, revision),
                        Pending::Diagnostic { path } => {
                            // "unchanged" keeps the last list.
                            if result["kind"].as_str() == Some("full")
                                && let Some((_, list)) = lsp::diagnostics(&json!({ "uri": lsp::path_to_uri(&path), "diagnostics": result["items"] }))
                            {
                                self.lsp.pulled.insert(path.clone(), list);
                                self.lsp.merge_diagnostics(&path);
                                changed = true;
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        changed
    }

    /// Asks servers that only answer diagnostics on request (TypeScript 7's) about the
    /// files on screen: when one changed (at most every 400 ms), and every 3 s anyway, since
    /// an error can come from a change in another file.
    pub fn diagnostic_sync(&mut self) {
        if !self.lsp.enabled {
            return;
        }
        let shown: Vec<usize> = if self.panes.is_empty() { vec![self.active] } else { self.panes.clone() };
        for i in shown {
            let Some(e) = self.tabs.get(i) else { continue };
            let (Some(path), Some(language)) = (e.file.path.clone(), e.file.language) else { continue };
            let revision = e.file.revision();
            if let Some((r, at)) = self.lsp.diag_asked.get(&path) {
                let wait = if *r == revision { 3000 } else { 400 };
                if at.elapsed() < std::time::Duration::from_millis(wait) {
                    continue;
                }
            }
            let Some(spec) = lsp::spec_for(language) else { continue };
            let Some(server) = self.lsp.servers.get_mut(spec.name) else { continue };
            if !server.ready || server.capabilities["diagnosticProvider"].is_null() || server.versions.get(&path).map(|v| v.1) != Some(revision) {
                continue;
            }
            server.request("textDocument/diagnostic", json!({ "textDocument": { "uri": lsp::path_to_uri(&path) } }), Pending::Diagnostic { path: path.clone() });
            self.lsp.diag_asked.insert(path, (revision, std::time::Instant::now()));
        }
    }

    /// Asks for the inlay hints of the files on screen when they changed, at most every
    /// 400 ms per file.
    pub fn inlay_sync(&mut self) {
        if !self.lsp.enabled || !self.lsp.inlay_on {
            return;
        }
        let shown: Vec<usize> = if self.panes.is_empty() { vec![self.active] } else { self.panes.clone() };
        for i in shown {
            let Some(e) = self.tabs.get(i) else { continue };
            let (Some(path), Some(language)) = (e.file.path.clone(), e.file.language) else { continue };
            let revision = e.file.revision();
            if let Some((r, at)) = self.lsp.inlay_asked.get(&path) {
                let retry = *r == revision
                    && self.lsp.inlay_retries.get(&path).is_some_and(|n| *n > 0)
                    && at.elapsed() > std::time::Duration::from_secs(3);
                if (*r == revision && !retry) || at.elapsed() < std::time::Duration::from_millis(400) {
                    continue;
                }
                if retry && let Some(n) = self.lsp.inlay_retries.get_mut(&path) {
                    *n -= 1;
                } else if *r != revision {
                    // A new revision gets its own retries.
                    self.lsp.inlay_retries.remove(&path);
                }
            }
            let Some(spec) = lsp::spec_for(language) else { continue };
            let Some(server) = self.lsp.servers.get_mut(spec.name) else { continue };
            // The server must have this revision before it is asked about it.
            if !server.ready || server.capabilities["inlayHintProvider"].is_null() || server.versions.get(&path).map(|v| v.1) != Some(revision) {
                continue;
            }
            let end = lsp::to_position(&e.file.text, e.file.text.len_chars(), server.utf8);
            let params = json!({
                "textDocument": { "uri": lsp::path_to_uri(&path) },
                "range": { "start": { "line": 0, "character": 0 }, "end": end }
            });
            server.request("textDocument/inlayHint", params, Pending::InlayHint { path: path.clone(), revision });
            self.lsp.inlay_asked.insert(path, (revision, std::time::Instant::now()));
        }
    }

    fn on_inlay(&mut self, result: &Value, utf8: bool, path: &Path, revision: u64) {
        let Some(e) = self.tabs.iter_mut().find(|e| e.file.path.as_deref() == Some(path)) else { return };
        // Typed into meanwhile: the shifted old hints stay until the next answer.
        if e.file.revision() != revision {
            return;
        }
        // None yet: ask again a few times; some hints: settled for this revision.
        if result.as_array().is_none_or(|a| a.is_empty()) {
            self.lsp.inlay_retries.entry(path.to_path_buf()).or_insert(10);
        } else {
            self.lsp.inlay_retries.remove(path);
        }
        let Some(e) = self.tabs.iter_mut().find(|e| e.file.path.as_deref() == Some(path)) else { return };
        e.inlay = result
            .as_array()
            .into_iter()
            .flatten()
            .map(|h| {
                let label = match &h["label"] {
                    Value::String(s) => s.clone(),
                    Value::Array(parts) => parts.iter().filter_map(|p| p["value"].as_str()).collect(),
                    _ => String::new(),
                };
                let left = if h["paddingLeft"].as_bool() == Some(true) { " " } else { "" };
                let right = if h["paddingRight"].as_bool() == Some(true) { " " } else { "" };
                (lsp::from_position(&e.file.text, &h["position"], utf8), format!("{left}{label}{right}"))
            })
            .filter(|h| !h.1.trim().is_empty())
            .collect();
    }

    /// The server for the current file and the cursor's position for it.
    pub fn lsp_here(&mut self) -> Option<(&mut Server, Value)> {
        let e = self.tabs.get(self.active)?;
        let path = e.file.path.clone();
        let language = e.file.language;
        let Some(spec) = language.and_then(lsp::spec_for) else {
            self.message = Some("No language server for this file type".into());
            return None;
        };
        if path.is_none() {
            self.message = Some("Save the file first, so the language server can see it".into());
            return None;
        }
        self.lsp_sync();
        let e = self.tabs.get(self.active)?;
        let server = self.lsp.servers.get_mut(spec.name)?;
        let position = lsp::to_position(&e.file.text, e.cursor, server.utf8);
        let params = json!({
            "textDocument": { "uri": lsp::path_to_uri(path.as_deref()?) },
            "position": position
        });
        Some((server, params))
    }

    /// Go to Implementation and Go to Type Definition answer like Go to Definition.
    pub fn go_to(&mut self, method: &str, what: &str) {
        if let Some((server, params)) = self.lsp_here() {
            server.request(method, params, Pending::Definition);
            self.message = Some(format!("Finding the {what}..."));
        }
    }

    /// Asks for the signature of the call the cursor is in.
    pub fn request_signature(&mut self) {
        let has = self
            .current()
            .and_then(|e| e.file.language)
            .and_then(lsp::spec_for)
            .and_then(|s| self.lsp.servers.get(s.name))
            .is_some_and(|s| s.ready && !s.capabilities["signatureHelpProvider"].is_null());
        if has && let Some((server, params)) = self.lsp_here() {
            server.request("textDocument/signatureHelp", params, Pending::SignatureHelp);
        }
    }

    /// After a typed character: a trigger character asks, and an open signature follows
    /// along (the server answers null once the cursor leaves the call).
    pub fn signature_after_typed(&mut self, c: char) {
        let triggers: Vec<String> = self
            .current()
            .and_then(|e| e.file.language)
            .and_then(lsp::spec_for)
            .and_then(|s| self.lsp.servers.get(s.name))
            .map(|s| {
                let p = &s.capabilities["signatureHelpProvider"];
                ["triggerCharacters", "retriggerCharacters"]
                    .iter()
                    .flat_map(|k| p[k].as_array().cloned().unwrap_or_default())
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        if self.signature.is_some() || triggers.contains(&c.to_string()) {
            self.request_signature();
        }
    }

    pub(crate) fn on_signature(&mut self, result: &Value) {
        let Some(sig) = result["signatures"].as_array().and_then(|s| {
            let i = result["activeSignature"].as_u64().unwrap_or(0) as usize;
            s.get(i).or(s.first()).cloned()
        }) else {
            self.signature = None;
            return;
        };
        let label = sig["label"].as_str().unwrap_or("").to_string();
        let active = sig["activeParameter"].as_u64().or_else(|| result["activeParameter"].as_u64()).map(|a| a as usize);
        // The active parameter's place in the label: given as offsets, or as its text.
        let range = active.and_then(|a| sig["parameters"].get(a)).and_then(|p| match &p["label"] {
            Value::Array(o) => {
                let (s, e) = (o.first()?.as_u64()? as usize, o.get(1)?.as_u64()? as usize);
                // Offsets count UTF-16 units; labels are nearly always ASCII.
                Some((s.min(label.len()), e.min(label.len())))
            }
            Value::String(t) => label.find(t.as_str()).map(|s| (s, s + t.len())),
            _ => None,
        });
        let doc = match &sig["documentation"] {
            Value::String(s) => s.clone(),
            d => d["value"].as_str().unwrap_or("").to_string(),
        };
        let doc = doc.lines().find(|l| !l.trim().is_empty()).unwrap_or("").to_string();
        self.signature = Some(Signature { label, active: range, doc });
    }

    /// Formats the whole file: with its external formatters (format.rs) when one is
    /// installed, else by asking the language server.
    pub fn format_document(&mut self) {
        if self.format_external().is_none() {
            self.request_format(false);
        }
    }

    /// Format on save: asks the server and saves when the edits come back. False when the
    /// file's server can't format, so Save goes ahead at once. An external formatter runs
    /// at once and saves here, keeping its error in view when it failed.
    pub fn format_then_save(&mut self) -> bool {
        if let Some(formatted) = self.format_external() {
            let note = self.message.take();
            self.save_now();
            if !formatted {
                self.message = note;
            }
            return true;
        }
        let can = self
            .current()
            .and_then(|e| e.file.language)
            .and_then(lsp::spec_for)
            .and_then(|s| self.lsp.servers.get(s.name))
            .is_some_and(|s| s.ready && !s.capabilities["documentFormattingProvider"].is_null() && s.capabilities["documentFormattingProvider"] != false);
        if !can {
            return false;
        }
        // The server formats what it has: send the latest text first.
        self.lsp_sync();
        self.request_format(true)
    }

    /// Sends textDocument/formatting for the current file. Returns whether it was sent.
    fn request_format(&mut self, save: bool) -> bool {
        let Some(e) = self.current() else { return false };
        let (Some(path), revision) = (e.file.path.clone(), e.file.revision()) else { return false };
        let (tab_size, spaces) = match e.file.indent {
            crate::file::Indent::Spaces(n) => (n, true),
            crate::file::Indent::Tabs => (4, false),
        };
        let Some((server, params)) = self.lsp_here() else { return false };
        if server.capabilities["documentFormattingProvider"].is_null() || server.capabilities["documentFormattingProvider"] == false {
            self.message = Some("This language server does not format".into());
            return false;
        }
        server.request(
            "textDocument/formatting",
            json!({
                "textDocument": params["textDocument"],
                "options": { "tabSize": tab_size, "insertSpaces": spaces, "trimTrailingWhitespace": true, "insertFinalNewline": true }
            }),
            Pending::Format { path: path.clone(), revision, save },
        );
        self.message = Some("Formatting...".into());
        if save {
            self.saving = Some((path, std::time::Instant::now()));
        }
        true
    }

    /// The waiting save goes ahead: formatted, failed, or the server took too long.
    pub fn finish_save(&mut self, path: &Path) {
        if self.saving.as_ref().is_none_or(|s| s.0 != path) {
            return;
        }
        self.saving = None;
        let Some(i) = self.tabs.iter().position(|e| e.file.path.as_deref() == Some(path)) else { return };
        let active = std::mem::replace(&mut self.active, i);
        self.save_now();
        self.active = active;
    }

    /// Saves without formatting once the formatter has had 2 s.
    pub fn save_timeout(&mut self) -> bool {
        match &self.saving {
            Some((path, at)) if at.elapsed() > std::time::Duration::from_secs(2) => {
                let path = path.clone();
                self.finish_save(&path);
                true
            }
            _ => false,
        }
    }

    fn on_format(&mut self, result: &Value, utf8: bool, path: &Path, revision: u64) {
        let Some(e) = self.tabs.iter_mut().find(|e| e.file.path.as_deref() == Some(path)) else { return };
        // Typed into since it was asked: the edits no longer fit.
        if e.file.revision() != revision {
            self.message = Some("The file changed while formatting: format again".into());
            return;
        }
        let edits: Vec<lsp::TextEdit> = result
            .as_array()
            .into_iter()
            .flatten()
            .map(|t| lsp::TextEdit {
                start: t["range"]["start"].clone(),
                end: t["range"]["end"].clone(),
                text: t["newText"].as_str().unwrap_or("").to_string(),
            })
            .collect();
        let name = e.file.name();
        if edits.is_empty() {
            self.message = Some(format!("{name} is already formatted"));
            return;
        }
        e.apply_lsp_edits(&edits, utf8);
        self.message = Some(format!("Formatted {name}"));
    }

    pub fn go_to_definition(&mut self) {
        if let Some((server, params)) = self.lsp_here() {
            server.request("textDocument/definition", params, Pending::Definition);
            self.message = Some("Finding the definition...".into());
        }
    }

    pub fn find_references(&mut self) {
        if let Some((server, mut params)) = self.lsp_here() {
            params["context"] = json!({ "includeDeclaration": true });
            server.request("textDocument/references", params, Pending::References);
            self.message = Some("Finding references...".into());
        }
    }

    pub fn hover(&mut self) {
        if let Some((server, params)) = self.lsp_here() {
            server.request("textDocument/hover", params, Pending::Hover);
        }
    }

    /// Opens the Rename Symbol prompt with the word under the cursor.
    pub fn start_rename(&mut self) {
        let Some(e) = self.current() else { return };
        let (a, b) = e.word_at(e.cursor);
        if a == b {
            self.message = Some("Put the cursor on a name to rename it".into());
            return;
        }
        let word = e.file.text.slice(a..b).to_string();
        self.palette = Some(Palette::new(Mode::Rename, Vec::new(), word));
    }

    pub fn rename(&mut self, new_name: &str) {
        let new_name = new_name.trim().to_string();
        if new_name.is_empty() {
            return;
        }
        if let Some((server, mut params)) = self.lsp_here() {
            params["newName"] = json!(new_name);
            server.request("textDocument/rename", params, Pending::Rename { new_name });
            self.message = Some("Renaming...".into());
        }
    }

    /// Opens a file at an LSP position.
    pub fn open_at(&mut self, path: &Path, position: &Value, utf8: bool) {
        self.open(path);
        // open() keeps the canonical path (/var is /private/var on macOS).
        let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if let Some(e) = self.editor()
            && e.file.path.as_deref() == Some(path.as_path())
        {
            let pos = lsp::from_position(&e.file.text, position, utf8);
            e.place(pos, false);
        }
        self.focus = crate::app::Focus::Editor;
        self.follow_cursor = true;
    }

    fn on_definition(&mut self, result: &Value, utf8: bool) {
        let found = lsp::locations(result);
        match found.as_slice() {
            [] => self.message = Some("Nothing found here".into()),
            [(path, position)] => {
                self.message = None;
                self.open_at(&path.clone(), &position.clone(), utf8);
            }
            _ => {
                self.message = None;
                self.location_list(Mode::References, found, utf8);
            }
        }
    }

    fn on_references(&mut self, result: &Value, utf8: bool) {
        let found = lsp::locations(result);
        if found.is_empty() {
            self.message = Some("No references found".into());
            return;
        }
        self.message = Some(format!("{} references", found.len()));
        self.location_list(Mode::References, found, utf8);
    }

    /// A palette list of places, each with its line of code.
    fn location_list(&mut self, mode: Mode, found: Vec<(PathBuf, Value)>, utf8: bool) {
        let mut cache: HashMap<PathBuf, Vec<String>> = HashMap::new();
        let items = found
            .into_iter()
            .map(|(path, position)| {
                let line = position["line"].as_u64().unwrap_or(0) as usize;
                let lines = cache.entry(path.clone()).or_insert_with(|| self.file_lines(&path));
                let code = lines.get(line).map(|l| l.trim().to_string()).unwrap_or_default();
                Item {
                    label: code,
                    detail: format!("{}:{}", self.relative(&path), line + 1),
                    target: Target::Location(path, position, utf8),
                }
            })
            .collect();
        self.palette = Some(Palette::new(mode, items, String::new()));
    }

    /// A file's lines: the open text when it is open, else the saved file.
    fn file_lines(&self, path: &Path) -> Vec<String> {
        match self.tabs.iter().find(|e| e.file.path.as_deref() == Some(path)) {
            Some(e) => e.file.text.lines().map(|l| l.to_string().trim_end_matches(['\n', '\r']).to_string()).collect(),
            None => std::fs::read_to_string(path).unwrap_or_default().lines().map(String::from).collect(),
        }
    }

    fn on_hover(&mut self, result: &Value) {
        let text = lsp::hover_text(result);
        if text.is_empty() {
            // No hover text: the line's diagnostics still have something to say.
            if self.line_diagnostics().is_empty() {
                self.message = Some("Nothing to show here".into());
            } else {
                self.show_line_diagnostics();
            }
        } else {
            self.popup = Some(Popup { title: "Hover".into(), text: self.with_line_diagnostics(text), diff: false, scroll: 0 });
        }
    }

    fn on_rename(&mut self, result: &Value, utf8: bool, new_name: &str) {
        if lsp::workspace_edits(result).is_empty() && lsp::file_operations(result).is_empty() {
            self.message = Some("The language server found nothing to rename".into());
            return;
        }
        match self.apply_server_edit(result, utf8) {
            Ok((edits, files)) => {
                self.message = Some(format!("Renamed to {new_name}: {edits} edits in {files} files"));
            }
            Err(e) => self.message = Some(format!("Rename stopped: {e}")),
        }
    }

    /// Applies a workspace edit a server sent (a rename, a code action, workspace/applyEdit):
    /// the files it creates, its text edits, then the files it deletes. A file it renames
    /// moves as Move in the Explorer moves one: the server is asked for the edits that follow
    /// (rust-analyzer leaves a module's `mod` line and paths out of the rename for that), and
    /// open tabs follow it. Returns the number of edits and of files edited.
    pub fn apply_server_edit(&mut self, edit: &Value, utf8: bool) -> std::io::Result<(usize, usize)> {
        let changes = lsp::workspace_edits(edit);
        let ops = lsp::file_operations(edit);
        lsp::apply_file_operations(&ops, true)?;
        let edits = self.apply_workspace_edit(&changes, utf8)?;
        let (moves, rest): (Vec<lsp::FileOp>, Vec<lsp::FileOp>) = ops.into_iter().partition(|op| matches!(op, lsp::FileOp::Rename(..)));
        lsp::apply_file_operations(&rest, false)?;
        if !rest.is_empty() {
            self.explorer.refresh();
        }
        for op in moves {
            if let lsp::FileOp::Rename(from, to) = op {
                let input = to.strip_prefix(&self.root).unwrap_or(&to).display().to_string();
                self.moving = Some(from);
                self.move_path(&input);
            }
        }
        Ok((edits, changes.len()))
    }

    /// Applies edits to open files (one undo step each) and writes the others to disk.
    /// Returns the number of edits.
    pub fn apply_workspace_edit(&mut self, changes: &[(PathBuf, Vec<lsp::TextEdit>)], utf8: bool) -> std::io::Result<usize> {
        let mut count = 0;
        for (path, edits) in changes {
            count += edits.len();
            if let Some(e) = self.tabs.iter_mut().find(|e| e.file.path.as_deref() == Some(path.as_path())) {
                e.apply_lsp_edits(edits, utf8);
            } else {
                let mut file = crate::file::File::open(path)?;
                lsp::apply_edits(&mut file.text, edits, utf8);
                file.changed();
                file.save()?;
            }
        }
        self.follow_cursor = true;
        Ok(count)
    }

    /// Asks for the code actions at the cursor or selection.
    pub fn code_actions(&mut self) {
        // The structural edits CodeOS does itself come first, with or without a server.
        let built_in = self.structural_items();
        if self.lsp_here().is_none() {
            if built_in.is_empty() {
                self.message = Some("No refactors or fixes here".into());
            } else {
                self.palette = Some(Palette::new(Mode::CodeActions, built_in, String::new()));
            }
            return;
        }
        self.structural_pending = built_in;
        let Some(e) = self.current() else { return };
        let (a, b) = e.selection().unwrap_or((e.cursor, e.cursor));
        let path = e.file.path.clone();
        // The problems that touch the range go along, so the server can offer their fixes.
        let raw: Vec<Value> = self
            .file_diagnostics_raw()
            .into_iter()
            .filter(|(s, end, _)| *s <= b && *end >= a)
            .map(|(_, _, raw)| raw)
            .collect();
        let Some(utf8) = self.lsp_here().map(|(server, _)| server.utf8) else { return };
        let Some(path) = path else { return };
        let Some(e) = self.tabs.get(self.active) else { return };
        let range = json!({
            "start": lsp::to_position(&e.file.text, a, utf8),
            "end": lsp::to_position(&e.file.text, b, utf8)
        });
        let Some(spec) = e.file.language.and_then(lsp::spec_for) else { return };
        let Some(server) = self.lsp.servers.get_mut(spec.name) else { return };
        server.request(
            "textDocument/codeAction",
            json!({ "textDocument": { "uri": lsp::path_to_uri(&path) }, "range": range, "context": { "diagnostics": raw } }),
            Pending::CodeActions,
        );
        self.message = Some("Looking for refactors and fixes...".into());
    }

    fn on_code_actions(&mut self, server: &'static str, result: &Value) {
        let list = result.as_array().cloned().unwrap_or_default();
        // Disabled actions are shown by some servers with a reason; leave them out.
        let list: Vec<Value> = list.into_iter().filter(|a| a["disabled"].is_null()).collect();
        let built_in = std::mem::take(&mut self.structural_pending);
        if list.is_empty() {
            if built_in.is_empty() {
                self.message = Some("No refactors or fixes here".into());
            } else {
                self.message = None;
                self.palette = Some(Palette::new(Mode::CodeActions, built_in, String::new()));
            }
            return;
        }
        self.message = None;
        // Preferred fixes first, then quick fixes, then refactors, keeping the server's order.
        let mut list = list;
        list.sort_by_key(|a| {
            let kind = a["kind"].as_str().unwrap_or("");
            (!a["isPreferred"].as_bool().unwrap_or(false), !kind.starts_with("quickfix"))
        });
        let items = built_in
            .into_iter()
            .chain(list.iter().enumerate().map(|(i, a)| {
                let kind = a["kind"].as_str().unwrap_or("");
                let detail = match kind.split('.').next().unwrap_or("") {
                    "quickfix" => "Quick Fix",
                    "refactor" => "Refactor",
                    "source" => "Source",
                    _ => "",
                };
                Item { label: a["title"].as_str().unwrap_or("?").to_string(), detail: detail.into(), target: Target::CodeAction(i) }
            }))
            .collect();
        self.lsp.actions = list.into_iter().map(|a| (server, a)).collect();
        self.palette = Some(Palette::new(Mode::CodeActions, items, String::new()));
    }

    /// Runs the chosen code action: resolves its edit if the server sent none yet.
    pub fn run_code_action(&mut self, i: usize) {
        let Some((server, action)) = self.lsp.actions.get(i).cloned() else { return };
        let Some(s) = self.lsp.servers.get_mut(server) else { return };
        let utf8 = s.utf8;
        let is_command = action["command"].is_string();
        let needs_resolve = !is_command
            && action["edit"].is_null()
            && !action["data"].is_null()
            && !s.capabilities["codeActionProvider"]["resolveProvider"].is_null();
        if needs_resolve {
            s.request("codeAction/resolve", action, Pending::Resolve);
            return;
        }
        self.apply_code_action(server, &action, utf8);
    }

    /// Applies a code action's edit, then runs its command on the server.
    fn apply_code_action(&mut self, server: &'static str, action: &Value, utf8: bool) {
        let title = action["title"].as_str().unwrap_or("Refactor").to_string();
        if !action["edit"].is_null()
            && let Err(e) = self.apply_server_edit(&action["edit"], utf8)
        {
            self.message = Some(format!("{title}: {e}"));
            return;
        }
        // A bare Command, or a CodeAction's command.
        let command = if action["command"].is_string() { action.clone() } else { action["command"].clone() };
        if let Some(name) = command["command"].as_str()
            && let Some(s) = self.lsp.servers.get_mut(server)
        {
            s.request(
                "workspace/executeCommand",
                json!({ "command": name, "arguments": command["arguments"].clone() }),
                Pending::Execute,
            );
        }
        self.message = Some(title);
    }

    /// The current file's diagnostics as char ranges with the server's own object.
    fn file_diagnostics_raw(&self) -> Vec<(usize, usize, Value)> {
        let Some(e) = self.current() else { return Vec::new() };
        let Some(path) = e.file.path.as_ref() else { return Vec::new() };
        let Some(list) = self.lsp.diagnostics.get(path) else { return Vec::new() };
        let utf8 = self.lsp.servers.values().find(|s| s.versions.contains_key(path)).is_some_and(|s| s.utf8);
        list.iter()
            .map(|d| (lsp::from_position(&e.file.text, &d.start, utf8), lsp::from_position(&e.file.text, &d.end, utf8), d.raw.clone()))
            .collect()
    }

    /// The diagnostics whose range touches the cursor's line, most severe first.
    pub fn line_diagnostics(&self) -> Vec<LineDiagnostic> {
        let Some(e) = self.current() else { return Vec::new() };
        let line = e.line_of(e.cursor);
        let mut found: Vec<(u8, usize, LineDiagnostic)> = self
            .file_diagnostics_raw()
            .into_iter()
            .filter(|(a, b, _)| e.line_of(*a) <= line && line <= e.line_of(b.saturating_sub(1).max(*a)))
            .map(|(a, _, raw)| {
                let severity = raw["severity"].as_u64().unwrap_or(1) as u8;
                let code = match &raw["code"] {
                    Value::String(s) => Some(s.clone()),
                    Value::Number(n) => Some(n.to_string()),
                    _ => None,
                };
                let source = raw["source"].as_str().map(String::from);
                (severity, a, LineDiagnostic { severity, source, code, message: raw["message"].as_str().unwrap_or("").to_string() })
            })
            .collect();
        found.sort_by_key(|(s, a, _)| (*s, *a));
        found.into_iter().map(|f| f.2).collect()
    }

    /// Opens a popup with every diagnostic on the cursor's line.
    pub fn show_line_diagnostics(&mut self) {
        let found = self.line_diagnostics();
        if found.is_empty() {
            self.message = Some("No diagnostics on this line".into());
        } else {
            self.popup = Some(Popup { title: "Diagnostics".into(), text: diagnostics_text(&found), diff: false, scroll: 0 });
        }
    }

    /// Hover text with the cursor line's diagnostics above it.
    pub fn with_line_diagnostics(&self, hover: String) -> String {
        let found = self.line_diagnostics();
        if found.is_empty() {
            hover
        } else {
            format!("{}\n\n---\n\n{hover}", diagnostics_text(&found))
        }
    }

    /// ]d [d ]e [e: moves the cursor to the `count`th next or previous diagnostic of this
    /// file (errors only when asked), wrapping around, and shows its message.
    pub fn jump_diagnostic(&mut self, forward: bool, count: usize, errors_only: bool) {
        let mut all: Vec<(usize, u8, String)> =
            self.file_diagnostics().into_iter().filter(|d| !errors_only || d.2 == 1).map(|d| (d.0, d.2, d.3)).collect();
        if all.is_empty() {
            self.message = Some(if errors_only { "No errors in this file" } else { "No diagnostics in this file" }.into());
            return;
        }
        all.sort_by_key(|d| (d.0, d.1));
        let mut starts: Vec<usize> = all.iter().map(|d| d.0).collect();
        starts.dedup();
        let Some(e) = self.editor() else { return };
        let Some(target) = diagnostic_jump(&starts, e.cursor, forward, count) else { return };
        e.set_cursor(target);
        e.anchor = None;
        self.follow_cursor = true;
        if let Some((_, severity, message)) = all.iter().find(|d| d.0 == target) {
            let label = match severity {
                1 => "error",
                2 => "warning",
                3 => "info",
                _ => "hint",
            };
            self.message = Some(format!("{label}: {}", message.lines().next().unwrap_or("")));
        }
    }

    pub fn show_problems(&mut self) {
        let mut found: Vec<(PathBuf, &Diagnostic)> =
            self.lsp.diagnostics.iter().flat_map(|(p, list)| list.iter().map(move |d| (p.clone(), d))).collect();
        if found.is_empty() {
            self.message = Some("No problems".into());
            return;
        }
        found.sort_by_key(|(p, d)| (d.severity, p.clone(), d.start["line"].as_u64()));
        let items = found
            .into_iter()
            .map(|(path, d)| {
                let line = d.start["line"].as_u64().unwrap_or(0) + 1;
                let mark = match d.severity {
                    1 => "✖",
                    2 => "⚠",
                    _ => "ℹ",
                };
                let utf8 = self
                    .lsp
                    .servers
                    .values()
                    .find(|s| s.versions.contains_key(&path))
                    .is_some_and(|s| s.utf8);
                Item {
                    label: format!("{mark} {}", d.message.lines().next().unwrap_or("")),
                    detail: format!("{}:{line}", self.relative(&path)),
                    target: Target::Location(path, d.start.clone(), utf8),
                }
            })
            .collect();
        self.palette = Some(Palette::new(Mode::Problems, items, String::new()));
    }

    /// Diagnostics of the current file as char ranges with severity, for drawing.
    pub fn file_diagnostics(&self) -> Vec<(usize, usize, u8, String)> {
        self.tab_diagnostics(self.active)
    }

    /// Diagnostics of one tab's file, as char ranges with severity, for drawing.
    pub fn tab_diagnostics(&self, tab: usize) -> Vec<(usize, usize, u8, String)> {
        let Some(e) = self.tabs.get(tab) else { return Vec::new() };
        let Some(path) = e.file.path.as_ref() else { return Vec::new() };
        let Some(list) = self.lsp.diagnostics.get(path) else { return Vec::new() };
        let utf8 = self.lsp.servers.values().find(|s| s.versions.contains_key(path)).is_some_and(|s| s.utf8);
        list.iter()
            .map(|d| {
                let a = lsp::from_position(&e.file.text, &d.start, utf8);
                let b = lsp::from_position(&e.file.text, &d.end, utf8).max(a + 1).min(e.len().max(a));
                (a, b, d.severity, d.message.clone())
            })
            .collect()
    }
}

