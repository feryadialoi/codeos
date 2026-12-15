//! Language server code actions without the editor: ask a server for the actions of a kind
//! over a range, resolve one when it came without an edit, run its command, and apply the
//! edits to the files. `codeos imports` uses it for `source.organizeImports`; the editor's
//! Refactor / Quick Fix (src/language.rs) shares `needs_resolve` and `command_of`.

use std::path::{Path, PathBuf};

use ropey::Rope;
use serde_json::{Value, json};

use crate::cli::Session;
use crate::file::File;
use crate::lsp::{self, Pending};

/// A file an action changed: its text before the first edit and after the last.
pub struct Changed {
    pub path: PathBuf,
    pub before: Rope,
    pub after: Rope,
}

/// Whether a kind of action is one of `kind`: the kind itself or a sub kind of it.
pub fn is_kind(action_kind: &str, kind: &str) -> bool {
    action_kind == kind || action_kind.strip_prefix(kind).is_some_and(|rest| rest.starts_with('.'))
}

/// Whether a server's capabilities allow asking for actions of `kind`. A server that lists no
/// kinds may offer any, so it is asked.
pub fn supports(capabilities: &Value, kind: &str) -> bool {
    let provider = &capabilities["codeActionProvider"];
    if provider.is_null() || provider == &json!(false) {
        return false;
    }
    match provider["codeActionKinds"].as_array() {
        Some(kinds) => kinds.iter().filter_map(Value::as_str).any(|k| is_kind(kind, k) || is_kind(k, kind)),
        None => true,
    }
}

/// Whether the action must be resolved to get its edit: a code action with data, no edit and
/// no command, from a server that resolves.
pub fn needs_resolve(action: &Value, capabilities: &Value) -> bool {
    !action["command"].is_string()
        && action["edit"].is_null()
        && !action["data"].is_null()
        && !capabilities["codeActionProvider"]["resolveProvider"].is_null()
}

/// The command to run on the server after the action's edit: the action itself when it is a
/// bare Command, else its `command` field.
pub fn command_of(action: &Value) -> Option<(String, Value)> {
    let command = if action["command"].is_string() { action } else { &action["command"] };
    Some((command["command"].as_str()?.to_string(), command["arguments"].clone()))
}

/// The server's answer to `textDocument/codeAction` for a range of `text`: the actions of one
/// kind when `only` is given, else all of them, with the `diagnostics` that touch the range as
/// the context the server offers their fixes from. `codeos fix` lists with this.
pub fn request(session: &mut Session, path: &Path, text: &Rope, range: (usize, usize), diagnostics: &[Value], only: Option<&str>) -> Result<Value, String> {
    let utf8 = session.utf8();
    let mut context = json!({ "diagnostics": diagnostics, "triggerKind": 1 });
    if let Some(kind) = only {
        context["only"] = json!([kind]);
    }
    let params = json!({
        "textDocument": { "uri": lsp::path_to_uri(path) },
        "range": { "start": lsp::to_position(text, range.0, utf8), "end": lsp::to_position(text, range.1, utf8) },
        "context": context,
    });
    session.call("textDocument/codeAction", params, Pending::CodeActions)
}

/// The actions of `kind` (or a sub kind) for a range of `text`, whole file when `range` is
/// None, as the server lists them. Disabled actions are left out.
pub fn list(session: &mut Session, path: &Path, text: &Rope, range: Option<(usize, usize)>, kind: &str) -> Result<Vec<Value>, String> {
    let result = request(session, path, text, range.unwrap_or((0, text.len_chars())), &[], Some(kind))?;
    Ok(result
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|a| a["disabled"].is_null() && a["kind"].as_str().is_some_and(|k| is_kind(k, kind)))
        .collect())
}

/// Applies one action: resolves it if the server sent no edit yet, applies its edit, runs its
/// command, and applies the edits the command makes (the server sends them as
/// workspace/applyEdit). Returns the files it changed, in the order they were first edited.
pub fn run(session: &mut Session, action: &Value) -> Result<Vec<Changed>, String> {
    let mut action = action.clone();
    if needs_resolve(&action, session.capabilities()) {
        action = session.call("codeAction/resolve", action, Pending::Resolve)?;
    }
    let mut edits: Vec<Value> = Vec::new();
    if !action["edit"].is_null() {
        edits.push(action["edit"].clone());
    }
    if let Some((command, arguments)) = command_of(&action) {
        session.applied.clear();
        session.call("workspace/executeCommand", json!({ "command": command, "arguments": arguments }), Pending::Execute)?;
        edits.append(&mut session.applied);
    }
    let utf8 = session.utf8();
    let mut changed: Vec<Changed> = Vec::new();
    for edit in &edits {
        apply_edit(edit, utf8, &mut changed)?;
    }
    changed.retain(|c| c.before != c.after);
    Ok(changed)
}

/// Writes a WorkspaceEdit to disk: the files it creates, its text edits (each file saved),
/// then the files it deletes or renames.
fn apply_edit(edit: &Value, utf8: bool, changed: &mut Vec<Changed>) -> Result<(), String> {
    let ops = lsp::file_operations(edit);
    lsp::apply_file_operations(&ops, true).map_err(|e| e.to_string())?;
    for (path, list) in lsp::workspace_edits(edit) {
        let mut file = File::open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let before = file.text.clone();
        lsp::apply_edits(&mut file.text, &list, utf8);
        if file.text == before {
            continue;
        }
        file.changed();
        file.save().map_err(|e| format!("{}: {e}", path.display()))?;
        match changed.iter_mut().find(|c| c.path == path) {
            Some(c) => c.after = file.text.clone(),
            None => changed.push(Changed { path, before, after: file.text.clone() }),
        }
    }
    lsp::apply_file_operations(&ops, false).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_without_the_kind_is_not_asked() {
        // spec: organize-imports.AC-003
        let rust = json!({ "codeActionProvider": { "codeActionKinds": ["", "quickfix", "refactor", "refactor.extract"] } });
        assert!(!supports(&rust, "source.organizeImports"));
        let go = json!({ "codeActionProvider": { "codeActionKinds": ["quickfix", "source.organizeImports"] } });
        assert!(supports(&go, "source.organizeImports"));
        let any_source = json!({ "codeActionProvider": { "codeActionKinds": ["source"] } });
        assert!(supports(&any_source, "source.organizeImports"));
        assert!(supports(&json!({ "codeActionProvider": true }), "source.organizeImports"));
        assert!(supports(&json!({ "codeActionProvider": { "resolveProvider": true } }), "source.organizeImports"));
        assert!(!supports(&json!({}), "source.organizeImports"));
        assert!(!supports(&json!({ "codeActionProvider": false }), "source.organizeImports"));
    }

    #[test]
    fn an_action_is_applied_resolved_or_run_by_what_it_carries() {
        // spec: organize-imports.AC-004
        let resolver = json!({ "codeActionProvider": { "resolveProvider": true } });
        let plain = json!({ "codeActionProvider": true });
        let with_edit = json!({ "title": "Organize", "kind": "source.organizeImports", "edit": { "changes": {} } });
        let lazy = json!({ "title": "Organize", "kind": "source.organizeImports", "data": { "id": 1 } });
        let with_command = json!({ "title": "Organize", "kind": "source.organizeImports", "command": { "title": "Organize", "command": "java.edit.organizeImports", "arguments": ["file:///A.java"] } });
        let bare = json!({ "title": "Organize", "command": "organize", "arguments": [1] });
        assert!(!needs_resolve(&with_edit, &resolver));
        assert!(needs_resolve(&lazy, &resolver));
        assert!(!needs_resolve(&lazy, &plain));
        assert!(!needs_resolve(&with_command, &resolver));
        assert_eq!(command_of(&with_edit), None);
        assert_eq!(command_of(&with_command), Some(("java.edit.organizeImports".to_string(), json!(["file:///A.java"]))));
        assert_eq!(command_of(&bare), Some(("organize".to_string(), json!([1]))));
    }

    #[test]
    fn a_sub_kind_is_of_its_kind() {
        assert!(is_kind("source.organizeImports", "source"));
        assert!(is_kind("source.organizeImports.biome", "source.organizeImports"));
        assert!(!is_kind("source.organizeImportsX", "source.organizeImports"));
        assert!(!is_kind("quickfix", "source"));
    }
}
