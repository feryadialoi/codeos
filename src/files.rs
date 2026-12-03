//! File actions: New File or Folder, Rename / Move and Delete (to the Trash), on the
//! Explorer's selected row, or on the current file when the Editor has focus.

use std::path::{Path, PathBuf};

use crate::app::{App, Focus};
use crate::keymap::Action;
use crate::palette::{Mode, Palette};

impl App {
    /// What the action works on: the Explorer row, or the current file.
    fn path_target(&self) -> Option<PathBuf> {
        if self.focus == Focus::Explorer {
            self.explorer.rows.get(self.explorer.selected).map(|r| r.path.clone())
        } else {
            self.current().and_then(|e| e.file.path.clone())
        }
    }

    /// The input's text for a path: relative to the project folder.
    fn rel(&self, path: &Path) -> String {
        // Open files have canonical paths; the root may not be (/var is /private/var).
        let canon = std::fs::canonicalize(&self.root).unwrap_or(self.root.clone());
        path.strip_prefix(&self.root).or_else(|_| path.strip_prefix(&canon)).unwrap_or(path).to_string_lossy().into_owned()
    }

    pub fn new_path(&mut self) {
        // In the selected folder, or next to the selected file.
        let dir = match self.path_target() {
            Some(p) if p.is_dir() => p,
            Some(p) => p.parent().map(Path::to_path_buf).unwrap_or(self.root.clone()),
            None => self.root.clone(),
        };
        let mut input = self.rel(&dir);
        if !input.is_empty() {
            input.push('/');
        }
        self.palette = Some(Palette::new(Mode::NewPath, Vec::new(), input));
    }

    pub fn rename_path(&mut self) {
        let Some(path) = self.path_target() else { return };
        if path == self.root {
            return;
        }
        let input = self.rel(&path);
        self.moving = Some(path);
        self.palette = Some(Palette::new(Mode::RenamePath, Vec::new(), input));
    }

    /// Creates the file (and its folders), or a folder when the input ends with `/`.
    pub fn create_path(&mut self, input: &str) {
        let input = input.trim();
        if input.is_empty() {
            return;
        }
        let path = self.root.join(input);
        let result = if input.ends_with('/') {
            std::fs::create_dir_all(&path)
        } else if path.exists() {
            Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "it already exists"))
        } else {
            path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(&path, ""))
        };
        match result {
            Ok(()) => {
                self.explorer.refresh();
                if input.ends_with('/') {
                    self.explorer.reveal(&path);
                    self.message = Some(format!("Created folder {input}"));
                } else {
                    self.open(&path);
                }
            }
            Err(e) => self.message = Some(format!("Can't create {input}: {e}")),
        }
    }

    /// Renames or moves a file or folder; open tabs follow it.
    pub fn move_path(&mut self, input: &str) {
        let Some(from) = self.moving.take() else { return };
        let input = input.trim().trim_end_matches('/');
        if input.is_empty() {
            return;
        }
        let to = self.root.join(input);
        if to == from {
            return;
        }
        if to.exists() {
            self.message = Some(format!("Can't move to {input}: it already exists"));
            return;
        }
        // A language server that updates references (mod lines, import paths) is asked
        // first; the move happens when it answers (finish_move).
        let is_dir = from.is_dir();
        let asked = self.lsp.servers.values_mut().find(|s| {
            s.ready && crate::mv::wants(&s.capabilities["workspace"]["fileOperations"]["willRename"], &from, is_dir)
        });
        if let Some(server) = asked {
            let pending = crate::lsp::Pending::WillRename { from: from.clone(), to: to.clone(), input: input.to_string() };
            server.request("workspace/willRenameFiles", crate::mv::params(&from, &to), pending);
            self.message = Some(format!("Updating references to {}...", self.rel(&from)));
            return;
        }
        self.finish_move(from, to, input, None);
    }

    /// Moves the file or folder, after the server's edits (if any) are applied: open tabs
    /// follow it, and servers that want to know are told.
    pub fn finish_move(&mut self, from: PathBuf, to: PathBuf, input: &str, updated: Option<(usize, usize)>) {
        let result = crate::mv::move_on_disk(&from, &to);
        if let Err(e) = result {
            self.message = Some(format!("Can't move {}: {e}", self.rel(&from)));
            return;
        }
        // Tabs on the file, or on files inside the folder, now point at the new place.
        let from = std::fs::canonicalize(from.parent().unwrap_or(&from)).map(|p| p.join(from.file_name().unwrap_or_default())).unwrap_or(from);
        let to_canon = std::fs::canonicalize(&to).unwrap_or(to.clone());
        let mut moved = Vec::new();
        for e in self.tabs.iter_mut() {
            if let Some(p) = e.file.path.clone()
                && let Ok(rest) = p.strip_prefix(&from)
            {
                let new = if rest.as_os_str().is_empty() { to_canon.clone() } else { to_canon.join(rest) };
                e.file.set_path(new);
                moved.push(p);
            }
        }
        for p in moved {
            self.lsp_closed(&p);
        }
        let is_dir = to.is_dir();
        for server in self.lsp.servers.values_mut() {
            if server.ready && crate::mv::wants(&server.capabilities["workspace"]["fileOperations"]["didRename"], &to, is_dir) {
                server.notify("workspace/didRenameFiles", crate::mv::params(&from, &to_canon));
            }
        }
        self.explorer.refresh();
        self.explorer.reveal(&to);
        self.message = Some(match updated {
            Some((0, _)) | None => format!("Moved to {input}"),
            Some((edits, files)) => {
                let s = |n: usize, w: &str| if n == 1 { format!("{n} {w}") } else { format!("{n} {w}s") };
                format!("Moved to {input}, updated {} in {}", s(edits, "reference"), s(files, "file"))
            }
        });
    }

    /// Moves the file or folder to the Trash after a second press.
    pub fn delete_path(&mut self, confirmed: bool) {
        let Some(path) = self.path_target() else { return };
        if path == self.root {
            return;
        }
        let rel = self.rel(&path);
        let canon = std::fs::canonicalize(&path).unwrap_or(path.clone());
        let inside = |p: &Path| p.starts_with(&canon);
        if self.tabs.iter().any(|e| e.file.is_dirty() && e.file.path.as_deref().is_some_and(inside)) {
            self.message = Some(format!("{rel} has unsaved changes open: save or close them first"));
            return;
        }
        if !confirmed {
            let key = if self.focus == Focus::Explorer { "d".to_string() } else { "Delete again".to_string() };
            self.message = Some(format!("Move {rel} to the Trash? Press {key} again to confirm."));
            self.confirm_delete();
            return;
        }
        if let Err(e) = trash::delete(&path) {
            self.message = Some(format!("Can't move {rel} to the Trash: {e}"));
            return;
        }
        // Its tabs close.
        let gone: Vec<PathBuf> = self.tabs.iter().filter_map(|e| e.file.path.clone()).filter(|p| inside(p)).collect();
        for p in &gone {
            if let Some(i) = self.tabs.iter().position(|e| e.file.path.as_ref() == Some(p)) {
                self.active = i;
                self.run(Action::CloseEditor);
            }
        }
        self.explorer.refresh();
        self.message = Some(format!("Moved {rel} to the Trash"));
    }
}
