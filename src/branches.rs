//! Branches and stashes in the picker. Space V lists the branches (local, then remote):
//! Enter switches, ⌃N makes a branch of the typed name, ⌃D (dd in Normal mode) deletes one
//! after asking. Git: Stash Changes stashes with a message; Git: Stash List previews each
//! stash, Enter applies it, p pops it, dd drops it after asking.
//!
//! Nothing is stashed or thrown away behind the user's back: a switch that would overwrite
//! uncommitted changes is refused with the files git names, and files open with unsaved
//! edits stop anything that rewrites files on disk.

use ratatui::crossterm::event::{KeyCode, KeyEvent};

use crate::app::App;
use crate::gitview::{Branch, Entry, branch_detail, branches, git};
use crate::keymap::{CTRL, Chord};
use crate::palette::{Item, Mode, Palette, Target};

/// A stash from `git stash list`.
#[derive(Clone, Debug, PartialEq)]
pub struct Stash {
    /// stash@{0}
    pub name: String,
    pub when: String,
    /// "On main: the message".
    pub subject: String,
}

pub fn parse_stashes(out: &str) -> Vec<Stash> {
    out.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\x1f').collect();
            (f.len() == 3).then(|| Stash { name: f[0].to_string(), when: f[1].to_string(), subject: f[2].to_string() })
        })
        .collect()
}

/// Why git refused to switch (or check out, or apply), said plainly: the files that stand in
/// the way when git names them.
pub fn refusal(err: &str, what: &str) -> String {
    let files: Vec<&str> = err.lines().filter(|l| l.starts_with('\t')).map(str::trim).collect();
    if err.contains("would be overwritten") {
        let kind = if err.contains("untracked working tree files") { "untracked files" } else { "uncommitted changes to" };
        return format!("Not {what}: {kind} {} would be overwritten. Commit or stash them first (Git: Stash Changes)", files.join(", "));
    }
    let last = err
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with("hint:") && *l != "Aborting")
        .unwrap_or("git failed");
    format!("Not {what}: {}", last.trim_start_matches("error: ").trim_start_matches("fatal: "))
}

impl App {
    /// Files open with unsaved edits would no longer match the disk once git rewrites it:
    /// they are saved or closed first. True when there are none.
    pub(crate) fn unsaved_guard(&mut self, what: &str) -> bool {
        let dirty: Vec<String> = self.tabs.iter().filter(|e| e.file.is_dirty() && e.file.path.is_some()).map(|e| e.file.name()).collect();
        if dirty.is_empty() {
            return true;
        }
        self.message = Some(format!("{} has unsaved edits: save or close it before {what}", dirty.join(", ")));
        false
    }

    /// After git changed the checkout: its state is read again, and open files that changed
    /// on disk reload (a file the branch does not have stays open, marked deleted).
    pub(crate) fn after_checkout(&mut self) {
        self.git.refresh();
        if self.show_scm {
            self.scm_refresh();
        }
        self.branch = crate::app::git_branch(&self.root);
        self.disk_dirty = true;
        self.check_disk();
        self.explorer.refresh();
    }

    /// Says what was done, followed by what reloaded because of it.
    pub(crate) fn tell(&mut self, what: String) {
        self.message = Some(match self.message.take() {
            Some(reloaded) => format!("{what} · {reloaded}"),
            None => what,
        });
    }

    /// Space V: the branches, local ones first, the current one marked.
    pub fn branch_picker(&mut self) {
        if self.git.top.is_none() {
            self.message = Some("Not a Git repository".into());
            return;
        }
        self.list_branches(String::new(), 0);
    }

    fn list_branches(&mut self, input: String, selected: usize) {
        let Some(top) = self.git.top.clone() else { return };
        let list = branches(&top);
        let items = list.iter().enumerate().map(|(i, b)| Item { label: b.name.clone(), detail: branch_detail(b), target: Target::Git(i) }).collect();
        self.gitv.entries = list.into_iter().map(Entry::Ref).collect();
        self.gitv.forget_preview();
        let mut p = Palette::new(Mode::Branches, items, input);
        p.selected = selected.min(p.matches.len().saturating_sub(1));
        self.palette = Some(p);
    }

    fn selected_entry(&self) -> Option<Entry> {
        let Target::Git(i) = self.palette.as_ref()?.selected_item()?.target else { return None };
        self.gitv.entries.get(i).cloned()
    }

    /// Enter in the branch picker: switches, refusing rather than overwriting changes.
    pub fn switch_branch(&mut self, b: &Branch) {
        let Some(top) = self.git.top.clone() else { return };
        if b.current {
            self.message = Some(format!("Already on {}", b.name));
            return;
        }
        // git has a branch in one worktree at a time: where it is, instead of an error.
        let local = if b.remote { b.name.split_once('/').map_or(b.name.as_str(), |(_, l)| l) } else { &b.name };
        if self.show_worktree_of(local) {
            return;
        }
        if !self.unsaved_guard("switching branches") {
            return;
        }
        // A remote branch: its local branch, made to track it when there is none yet.
        let args: Vec<String> = match b.name.split_once('/').filter(|_| b.remote) {
            Some((_, local)) if git(&top, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{local}")]).is_ok() => {
                vec!["switch".into(), local.into()]
            }
            Some(_) => vec!["switch".into(), "--track".into(), b.name.clone()],
            None => vec!["switch".into(), b.name.clone()],
        };
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        match git(&top, &args) {
            Ok(_) => {
                self.palette = None;
                self.after_checkout();
                let carried = git(&top, &["status", "--porcelain", "--untracked-files=no"]).map(|o| o.lines().count()).unwrap_or(0);
                let now = self.branch.clone().unwrap_or_else(|| b.name.clone());
                self.tell(if carried > 0 {
                    format!("Switched to {now}; {carried} uncommitted changes came along")
                } else {
                    format!("Switched to {now}")
                });
            }
            Err(e) => self.message = Some(refusal(&e, "switched")),
        }
    }

    /// ⌃N in the branch picker: a new branch from HEAD, named by the input, switched to.
    fn create_branch(&mut self) {
        let Some(top) = self.git.top.clone() else { return };
        let name = self.palette.as_ref().map(|p| p.input.trim().to_string()).unwrap_or_default();
        if name.is_empty() {
            self.message = Some("Type the new branch's name, then Ctrl+N".into());
            return;
        }
        match git(&top, &["switch", "-c", &name]) {
            Ok(_) => {
                self.palette = None;
                self.after_checkout();
                self.message = Some(format!("Created {name} and switched to it"));
            }
            Err(e) => self.message = Some(refusal(&e, "created")),
        }
    }

    /// ⌃D or dd in the branch picker: asks, then deletes; an unmerged branch asks once more.
    fn delete_branch(&mut self, armed: Option<String>) {
        let Some(top) = self.git.top.clone() else { return };
        let Some(Entry::Ref(b)) = self.selected_entry() else { return };
        if b.remote {
            self.message = Some(format!("{} is a remote branch: it is not deleted from here", b.name));
            return;
        }
        if b.current {
            self.message = Some(format!("{} is checked out: switch to another branch first", b.name));
            return;
        }
        let (ask, force) = (format!("delete {}", b.name), format!("force {}", b.name));
        let result = if armed.as_ref() == Some(&force) {
            git(&top, &["branch", "-D", &b.name])
        } else if armed.as_ref() == Some(&ask) {
            git(&top, &["branch", "-d", &b.name])
        } else {
            self.message = Some(format!("Delete branch {}? Ctrl+D again (dd in Normal mode); any other key keeps it", b.name));
            self.gitv.armed = Some(ask);
            return;
        };
        match result {
            Ok(out) => {
                let input = self.palette.as_ref().map(|p| p.input.clone()).unwrap_or_default();
                let at = self.palette.as_ref().map_or(0, |p| p.selected);
                self.list_branches(input, at);
                self.message = Some(out.trim().to_string());
            }
            Err(e) if e.contains("not fully merged") => {
                self.message = Some(format!("{} is not merged into HEAD: Ctrl+D again deletes it anyway, with its commits", b.name));
                self.gitv.armed = Some(force);
            }
            Err(e) => self.message = Some(refusal(&e, "deleted")),
        }
    }

    /// Git: Stash Changes: asks for the message.
    pub fn stash_prompt(&mut self) {
        if self.git.top.is_none() {
            self.message = Some("Not a Git repository".into());
            return;
        }
        self.palette = Some(Palette::new(Mode::StashMessage, Vec::new(), String::new()));
    }

    /// Enter in the stash prompt: every change, new files too, goes into a stash.
    pub fn stash_push(&mut self, message: &str) {
        let Some(top) = self.git.top.clone() else { return };
        if !self.unsaved_guard("stashing") {
            return;
        }
        let mut args = vec!["stash", "push", "--include-untracked"];
        let message = message.trim();
        if !message.is_empty() {
            args.extend(["-m", message]);
        }
        match git(&top, &args) {
            Ok(out) if out.contains("No local changes") => self.message = Some("No changes to stash".into()),
            Ok(_) => {
                self.after_checkout();
                self.tell("Stashed: Git: Stash List brings it back".into());
            }
            Err(e) => self.message = Some(refusal(&e, "stashed")),
        }
    }

    /// Git: Stash List.
    pub fn stash_list(&mut self) {
        let Some(top) = self.git.top.clone() else {
            self.message = Some("Not a Git repository".into());
            return;
        };
        let list = parse_stashes(&git(&top, &["stash", "list", "--format=%gd%x1f%cr%x1f%gs"]).unwrap_or_default());
        if list.is_empty() {
            self.palette = None;
            self.message = Some("No stashes".into());
            return;
        }
        let at = self.palette.as_ref().filter(|p| p.mode == Mode::Stashes).map_or(0, |p| p.selected);
        let items = list.iter().enumerate().map(|(i, s)| Item { label: s.subject.clone(), detail: format!("{} · {}", s.name, s.when), target: Target::Git(i) }).collect();
        self.gitv.entries = list.into_iter().map(Entry::Stash).collect();
        self.gitv.forget_preview();
        let mut p = Palette::new(Mode::Stashes, items, String::new());
        p.selected = at.min(p.matches.len().saturating_sub(1));
        self.palette = Some(p);
    }

    /// Enter (apply) or p (pop) in the stash list.
    fn stash_apply(&mut self, pop: bool) {
        let Some(top) = self.git.top.clone() else { return };
        let Some(Entry::Stash(s)) = self.selected_entry() else { return };
        if !self.unsaved_guard(if pop { "popping a stash" } else { "applying a stash" }) {
            return;
        }
        let result = git(&top, &["stash", if pop { "pop" } else { "apply" }, &s.name]);
        self.palette = None;
        self.after_checkout();
        self.tell(match result {
            Ok(_) if pop => format!("Popped {}: {}", s.name, s.subject),
            Ok(_) => format!("Applied {} (it stays in the list): {}", s.name, s.subject),
            Err(e) if e.contains("CONFLICT") => format!("{} applied with conflicts: resolve them (Source Control); the stash is kept", s.name),
            Err(e) => refusal(&e, "applied"),
        });
    }

    /// dd in the stash list: asks, then drops.
    fn stash_drop(&mut self, armed: Option<String>) {
        let Some(top) = self.git.top.clone() else { return };
        let Some(Entry::Stash(s)) = self.selected_entry() else { return };
        let ask = format!("drop {}", s.name);
        if armed.as_ref() != Some(&ask) {
            self.message = Some(format!("Drop {} ({})? dd again; any other key keeps it", s.name, s.subject));
            self.gitv.armed = Some(ask);
            return;
        }
        match git(&top, &["stash", "drop", &s.name]) {
            Ok(_) => {
                self.stash_list();
                self.message = Some(format!("Dropped {}: {}", s.name, s.subject));
            }
            Err(e) => self.message = Some(refusal(&e, "dropped")),
        }
    }

    /// Keys of the branch and stash pickers that are not the picker's own. True when used.
    pub fn git_palette_key(&mut self, chord: Chord, ev: &KeyEvent) -> bool {
        let Some(p) = self.palette.as_ref() else { return false };
        let (mode, normal) = (p.mode, p.normal);
        let armed = self.gitv.armed.take();
        let pending_d = std::mem::take(&mut self.gitv.pending_d);
        let typed = match ev.code {
            KeyCode::Char(c) if chord.mods & !crate::keymap::SHIFT == 0 => Some(c),
            _ => None,
        };
        match mode {
            Mode::Branches => match (chord.mods, chord.key, typed) {
                (CTRL, KeyCode::Char('n'), _) => self.create_branch(),
                (CTRL, KeyCode::Char('d'), _) => self.delete_branch(armed),
                (CTRL, KeyCode::Char('t'), _) => {
                    if let Some(Entry::Ref(b)) = self.selected_entry() {
                        self.worktree_of(&b);
                    }
                }
                (_, _, Some('d')) if normal && pending_d => self.delete_branch(armed),
                (_, _, Some('d')) if normal => {
                    self.gitv.armed = armed;
                    self.gitv.pending_d = true;
                }
                _ => return false,
            },
            Mode::Worktrees => {
                let selected = self.selected_entry().and_then(|e| if let Entry::Worktree(w) = e { Some(w) } else { None });
                match (chord.mods, chord.key, typed, selected) {
                    (CTRL, KeyCode::Char('n'), ..) => self.create_worktree(),
                    (0, KeyCode::Enter, _, Some(w)) => self.open_worktree(&w, armed),
                    (CTRL, KeyCode::Char('r'), _, Some(w)) => self.review_worktree(&w),
                    (CTRL, KeyCode::Char('d'), _, Some(w)) => self.delete_worktree(&w, armed),
                    (_, _, Some('d'), Some(w)) if normal && pending_d => self.delete_worktree(&w, armed),
                    (_, _, Some('d'), _) if normal => {
                        self.gitv.armed = armed;
                        self.gitv.pending_d = true;
                    }
                    _ => return false,
                }
            }
            Mode::Stashes => {
                let Some(p) = self.palette.as_mut() else { return false };
                match (chord.mods, chord.key, typed) {
                    (_, KeyCode::Esc, _) | (_, _, Some('q')) => self.palette = None,
                    (_, KeyCode::Enter, _) => self.stash_apply(false),
                    (_, _, Some('p')) => self.stash_apply(true),
                    (_, _, Some('d')) if pending_d => self.stash_drop(armed),
                    (_, _, Some('d')) => {
                        self.gitv.armed = armed;
                        self.gitv.pending_d = true;
                    }
                    (_, KeyCode::Down, _) | (_, _, Some('j')) | (CTRL, KeyCode::Char('n' | 'j'), _) => p.down(),
                    (_, KeyCode::Up, _) | (_, _, Some('k')) | (CTRL, KeyCode::Char('p' | 'k'), _) => p.up(),
                    (_, _, Some('G')) => p.bottom(),
                    (_, _, Some('g')) => p.top(),
                    _ => {}
                }
            }
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gitview::tests::{app_in, keys, preview, repo, settle, text};
    use std::process::Command;

    fn run(dir: &std::path::Path, args: &[&str]) -> String {
        let out = Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    #[test]
    fn refusals_name_the_files_in_the_way() {
        let err = "error: Your local changes to the following files would be overwritten by checkout:\n\ta.txt\n\tb.txt\nPlease commit your changes or stash them before you switch branches.\nAborting";
        assert_eq!(refusal(err, "switched"), "Not switched: uncommitted changes to a.txt, b.txt would be overwritten. Commit or stash them first (Git: Stash Changes)");
        let err = "error: The following untracked working tree files would be overwritten by checkout:\n\tn.txt\nPlease move or remove them before you switch branches.\nAborting";
        assert!(refusal(err, "switched").starts_with("Not switched: untracked files n.txt would be"));
        assert_eq!(refusal("fatal: invalid reference: nope", "switched"), "Not switched: invalid reference: nope");
        let s = parse_stashes("stash@{0}\x1f2 hours ago\x1fOn main: wip\n");
        assert_eq!(s, vec![Stash { name: "stash@{0}".into(), when: "2 hours ago".into(), subject: "On main: wip".into() }]);
    }

    #[test]
    fn switching_refuses_to_overwrite_then_switches_and_reloads_tabs() {
        let dir = repo();
        run(&dir, &["switch", "-qc", "feat"]);
        std::fs::write(dir.join("a.txt"), "feat\n").unwrap();
        run(&dir, &["commit", "-qam", "feat a"]);
        run(&dir, &["switch", "-q", "main"]);
        let mut a = app_in(&dir, "a.txt");
        // An uncommitted change the switch would overwrite: refused, nothing touched.
        std::fs::write(dir.join("a.txt"), "mine\n").unwrap();
        keys(&mut a, " V");
        let p = a.palette.as_ref().expect("branch picker");
        assert_eq!(p.mode, Mode::Branches);
        assert_eq!(p.items.iter().map(|i| i.label.as_str()).collect::<Vec<_>>(), vec!["feat", "main"]);
        assert!(p.items[1].detail.starts_with("current"), "{}", p.items[1].detail);
        keys(&mut a, "<cr>");
        assert!(a.message.as_deref().unwrap_or("").contains("uncommitted changes to a.txt would be overwritten"), "{:?}", a.message);
        assert_eq!(run(&dir, &["branch", "--show-current"]), "main");
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "mine\n");
        // Unsaved edits in a tab stop it before git runs.
        run(&dir, &["checkout", "--", "a.txt"]);
        a.disk_dirty = true;
        a.check_disk();
        a.editor().unwrap().type_char('x');
        a.branch_picker();
        keys(&mut a, "<cr>");
        assert!(a.message.as_deref().unwrap_or("").contains("unsaved edits"), "{:?}", a.message);
        // Clean: it switches, and the open tab shows the branch's file.
        a.editor().unwrap().reload().unwrap();
        a.branch_picker();
        keys(&mut a, "<cr>");
        assert_eq!(a.message.as_deref(), Some("Switched to feat · Reloaded a.txt: it changed on disk"));
        assert_eq!(run(&dir, &["branch", "--show-current"]), "feat");
        assert_eq!(text(&a), "feat\n");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn branches_are_made_from_the_input_and_deleted_after_asking() {
        let dir = repo();
        let mut a = app_in(&dir, "a.txt");
        keys(&mut a, " Vtopic<c-n>");
        assert!(a.palette.is_none());
        assert_eq!(run(&dir, &["branch", "--show-current"]), "topic");
        std::fs::write(dir.join("t.txt"), "t\n").unwrap();
        run(&dir, &["add", "t.txt"]);
        run(&dir, &["commit", "-qm", "topic work"]);
        run(&dir, &["switch", "-q", "main"]);
        a.branch_picker();
        keys(&mut a, "topic");
        // Asks; another key cancels; asked again, the unmerged branch asks once more.
        keys(&mut a, "<c-d>");
        assert!(a.message.as_deref().unwrap().starts_with("Delete branch topic?"));
        keys(&mut a, "<c-d>");
        assert!(a.message.as_deref().unwrap().contains("not merged"), "{:?}", a.message);
        keys(&mut a, "<c-d>");
        assert!(a.message.as_deref().unwrap().starts_with("Deleted branch topic"), "{:?}", a.message);
        assert!(run(&dir, &["branch", "--list", "topic"]).is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn stash_with_a_message_then_preview_pop_and_drop() {
        let dir = repo();
        let mut a = app_in(&dir, "a.txt");
        std::fs::write(dir.join("a.txt"), "changed\n").unwrap();
        std::fs::write(dir.join("new.txt"), "new\n").unwrap();
        a.run(crate::keymap::Action::StashChanges);
        settle(&mut a);
        keys(&mut a, "first wip<cr>");
        assert!(a.message.as_deref().unwrap().starts_with("Stashed"), "{:?}", a.message);
        assert!(!dir.join("new.txt").exists());
        std::fs::write(dir.join("b.txt"), "B\n").unwrap();
        a.stash_push("second");
        settle(&mut a);
        a.run(crate::keymap::Action::StashList);
        let p = a.palette.as_ref().unwrap();
        assert_eq!(p.items.iter().map(|i| i.label.as_str()).collect::<Vec<_>>(), vec!["On main: second", "On main: first wip"]);
        keys(&mut a, "j");
        let (_, shown) = preview(&mut a);
        assert!(crate::gitview::tests::shows_added(&shown, "changed") && crate::gitview::tests::shows_added(&shown, "new"), "{shown:?}");
        // dd asks, dd again drops the selected one (first wip).
        keys(&mut a, "dd");
        assert!(a.message.as_deref().unwrap().starts_with("Drop stash@{1}"), "{:?}", a.message);
        keys(&mut a, "dd");
        assert_eq!(run(&dir, &["stash", "list", "--format=%gs"]), "On main: second");
        // p pops the one left.
        keys(&mut a, "kp");
        assert!(a.palette.is_none());
        assert_eq!(std::fs::read_to_string(dir.join("b.txt")).unwrap(), "B\n");
        assert_eq!(run(&dir, &["stash", "list"]), "");
        std::fs::remove_dir_all(&dir).ok();
    }
}
