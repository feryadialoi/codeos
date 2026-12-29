//! Git: Worktrees: the repository's worktrees in a picker. Enter opens one in place of the
//! folder open now, ⌃N makes one of the typed name, ⌃D (dd in Normal mode) deletes one after
//! asking. A worktree with anything git could not bring back is never deleted from here.

use std::path::{Path, PathBuf};

use crate::app::App;
use crate::branches::refusal;
use crate::gitview::{Branch, Done, Entry, git};
use crate::palette::{Item, Mode, Palette, Target};

/// A worktree, as `git worktree list` has it.
#[derive(Clone, Debug, PartialEq)]
pub struct Worktree {
    pub path: PathBuf,
    pub head: String,
    /// None when it has a commit checked out rather than a branch.
    pub branch: Option<String>,
    pub main: bool,
    /// The one open in this editor.
    pub here: bool,
    pub locked: bool,
}

/// What a worktree holds that others do not; read on a thread, since it takes a git status.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Work {
    /// Files with uncommitted changes, new ones too.
    pub changes: usize,
    /// Commits the main branch does not have, and that branch's name.
    pub ahead: usize,
    pub base: String,
    /// Commits no branch or tag has: deleting the worktree would lose them.
    pub stray: usize,
}

impl Worktree {
    fn folder(&self) -> String {
        self.path.file_name().unwrap_or_default().to_string_lossy().into_owned()
    }

    fn name(&self) -> String {
        self.branch.clone().unwrap_or_else(|| format!("commit {}", &self.head[..self.head.len().min(7)]))
    }

    /// The row's text after its branch: what it is and its state. Its folder is the title of
    /// the preview, so only a row without a branch needs it.
    pub fn detail(&self, work: Option<&Work>) -> String {
        let mut d = Vec::new();
        if self.branch.is_none() {
            d.push(self.folder());
        }
        if self.here {
            d.push("open here".into());
        }
        if self.main {
            d.push("main worktree".into());
        }
        if self.locked {
            d.push("locked".into());
        }
        if !self.path.is_dir() {
            d.push("its folder is gone".into());
        } else if let Some(w) = work {
            if w.changes > 0 {
                d.push(count(w.changes, "uncommitted change"));
            }
            if w.ahead > 0 {
                d.push(format!("{} ahead of {}", count(w.ahead, "commit"), w.base));
            }
            if w.changes == 0 && w.ahead == 0 && !self.main {
                d.push("no work of its own".into());
            }
        }
        d.join(" · ")
    }
}

fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// The worktrees of the repository `top` is in, the main one first (git's order).
pub fn list(top: &Path) -> Vec<Worktree> {
    let out = git(top, &["worktree", "list", "--porcelain"]).unwrap_or_default();
    let locked: Vec<&str> = out
        .split("\n\n")
        .filter(|b| b.lines().any(|l| l == "locked" || l.starts_with("locked ")))
        .filter_map(|b| b.lines().next()?.strip_prefix("worktree "))
        .collect();
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let here = canon(top);
    // git lists the main one first; a bare repository has none to work in.
    let main = out.lines().next().and_then(|l| l.strip_prefix("worktree ")).map(PathBuf::from);
    crate::review::parse_worktrees(&out)
        .into_iter()
        .map(|(path, head, branch)| Worktree {
            main: Some(&path) == main.as_ref(),
            here: canon(&path) == here,
            locked: locked.iter().any(|l| Path::new(l) == path),
            path,
            head,
            branch,
        })
        .collect()
}

/// The branch others are compared with: origin's default one, main, master, or the main
/// worktree's.
fn base(top: &Path, list: &[Worktree]) -> String {
    let exists = |b: &str| git(top, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{b}")]).is_ok();
    git(top, &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"])
        .ok()
        .and_then(|b| b.trim().strip_prefix("origin/").map(String::from))
        .into_iter()
        .chain(["main".into(), "master".into()])
        .find(|b| exists(b))
        .or_else(|| list.first().map(Worktree::name))
        .unwrap_or_default()
}

fn work(w: &Worktree, base: &str) -> Result<Work, String> {
    let lines = |args: &[&str]| git(&w.path, args).map(|o| o.lines().count());
    let number = |args: &[&str]| git(&w.path, args).ok().and_then(|o| o.trim().parse().ok());
    Ok(Work {
        changes: lines(&["--no-optional-locks", "status", "--porcelain"])?,
        ahead: number(&["rev-list", "--count", "HEAD", "--not", base]).unwrap_or(0),
        base: base.to_string(),
        stray: match w.branch {
            Some(_) => 0,
            None => number(&["rev-list", "--count", "HEAD", "--not", "--branches", "--remotes", "--tags"]).ok_or("Can't read its commits")?,
        },
    })
}

/// Where a new worktree goes: beside the main one, named after it and the branch.
fn place(main: &Path, name: &str) -> PathBuf {
    let repo = main.file_name().unwrap_or_default().to_string_lossy();
    main.with_file_name(format!("{repo}-{}", name.replace(['/', '\\', ' '], "-")))
}

/// A worktree's preview: its uncommitted files, then the commits its base does not have, or
/// its last ones.
pub fn preview(w: &Worktree) -> Option<(String, String)> {
    let title = format!(" {} ", w.folder());
    if !w.path.is_dir() {
        return Some((title, format!("{} is gone. Deleting this row tidies git's list.\n", w.path.display())));
    }
    let base = base(&w.path, &list(&w.path));
    let status = git(&w.path, &["--no-optional-locks", "status", "--porcelain"]).ok()?;
    let mut text = format!("{}\n\n", w.path.display());
    if !status.is_empty() {
        text.push_str("Uncommitted changes\n");
        for l in status.lines().filter(|l| l.len() > 3) {
            let letter = l[..2].trim().chars().next().unwrap_or('M');
            text.push_str(&format!("  {:<14}{}\n", crate::diffhead::word(letter), &l[3..]));
        }
        text.push('\n');
    }
    let log = |range: &[&str]| {
        let mut args = vec!["log", "--no-color", "-n", "40", "--format=  %h %as  %s"];
        args.extend(range);
        git(&w.path, &args).unwrap_or_default()
    };
    let ahead = log(&["HEAD", "--not", &base]);
    if ahead.is_empty() {
        text.push_str(&format!("Last commits\n{}", log(&["HEAD"])));
    } else {
        text.push_str(&format!("Commits {base} does not have\n{ahead}"));
    }
    Some((title, text))
}

impl App {
    /// Git: Worktrees.
    pub fn worktree_picker(&mut self) {
        if self.git.top.is_none() {
            self.message = Some("Not a Git repository".into());
            return;
        }
        self.list_worktrees(None);
    }

    /// The list with the worktree at `select` selected (the first other one without it). Its
    /// rows show at once; what each worktree holds follows from a thread.
    pub(crate) fn list_worktrees(&mut self, select: Option<&Path>) {
        let Some(top) = self.git.top.clone() else { return };
        let list = list(&top);
        let items = list.iter().enumerate().map(|(i, w)| Item { label: w.name(), detail: w.detail(None), target: Target::Git(i) }).collect();
        let at = match select {
            Some(p) => list.iter().position(|w| w.path == p),
            None => list.iter().position(|w| !w.here),
        };
        self.gitv.entries = list.iter().cloned().map(Entry::Worktree).collect();
        self.gitv.forget_preview();
        let mut p = Palette::new(Mode::Worktrees, items, String::new());
        p.selected = at.unwrap_or(0);
        self.palette = Some(p);
        self.spawn_git("worktrees", None, move || {
            let base = base(&top, &list);
            let found = std::thread::scope(|s| {
                let runs: Vec<_> = list.iter().filter(|w| w.path.is_dir()).map(|w| (w, s.spawn(|| work(w, &base)))).collect();
                runs.into_iter().filter_map(|(w, r)| Some((w.path.clone(), r.join().ok()?.ok()?))).collect()
            });
            Done::Work(found)
        });
    }

    /// What each worktree holds, onto the rows still shown.
    pub(crate) fn apply_work(&mut self, found: Vec<(PathBuf, Work)>) {
        let Some(p) = self.palette.as_mut().filter(|p| p.mode == Mode::Worktrees) else { return };
        for item in &mut p.items {
            if let Target::Git(i) = item.target
                && let Some(Entry::Worktree(w)) = self.gitv.entries.get(i)
                && let Some((_, work)) = found.iter().find(|(path, _)| *path == w.path)
            {
                item.detail = w.detail(Some(work));
            }
        }
    }

    /// Enter: CodeOS starts again in that folder, as quitting and opening it would. Its tabs
    /// are the ones it had there last.
    pub(crate) fn open_worktree(&mut self, w: &Worktree, armed: Option<String>) {
        if w.here {
            self.message = Some(format!("{} is the one open here", w.name()));
            return;
        }
        if !w.path.is_dir() {
            self.message = Some(format!("{} is gone", w.path.display()));
            return;
        }
        let dirty: Vec<String> = self.tabs.iter().filter(|e| e.file.is_dirty()).map(|e| e.file.name()).collect();
        if !dirty.is_empty() {
            self.message = Some(format!("{} has unsaved edits: save or close it before opening another worktree", dirty.join(", ")));
            return;
        }
        let ask = format!("open {}", w.path.display());
        if !self.terminals.is_empty() && armed.as_ref() != Some(&ask) {
            self.message = Some(format!("Opening {} ends {} here: Enter again opens it", w.name(), count(self.terminals.len(), "terminal")));
            self.gitv.armed = Some(ask);
            return;
        }
        self.reopen = Some(w.path.clone());
        self.quit = true;
    }

    /// ⌃R: Review Agent Work on that worktree: what it has that this checkout does not.
    pub(crate) fn review_worktree(&mut self, w: &Worktree) {
        let Some(top) = self.git.top.clone() else { return };
        if w.here {
            self.message = Some(format!("{} is open here: Source Control shows its changes", w.name()));
            return;
        }
        if !w.path.is_dir() {
            self.message = Some(format!("{} is gone", w.path.display()));
            return;
        }
        let mine = git(&top, &["rev-parse", "HEAD"]).unwrap_or_default();
        match work(w, mine.trim()) {
            Err(e) => self.message = Some(format!("Not reviewed: {e}")),
            Ok(k) if k.changes == 0 && k.ahead == 0 => self.message = Some(format!("{} has nothing to review: its commits are all here", w.name())),
            Ok(_) => {
                self.palette = None;
                self.open_review_of(&w.path);
            }
        }
    }

    /// ⌃N: a worktree of the typed name.
    pub(crate) fn create_worktree(&mut self) {
        let name = self.palette.as_ref().map(|p| p.input.trim().to_string()).unwrap_or_default();
        if name.is_empty() {
            self.message = Some("Type the new worktree's branch, then Ctrl+N".into());
            return;
        }
        self.add_worktree(name);
    }

    /// ⌃T in the branch picker: a worktree of that branch, or the one it has.
    pub(crate) fn worktree_of(&mut self, b: &Branch) {
        let local = if b.remote { b.name.split_once('/').map_or(b.name.as_str(), |(_, l)| l) } else { &b.name };
        if !self.show_worktree_of(local) {
            self.add_worktree(local.to_string());
        }
    }

    /// Shows the worktree that holds `branch`, if one does.
    pub(crate) fn show_worktree_of(&mut self, branch: &str) -> bool {
        let Some(top) = self.git.top.clone() else { return false };
        let Some(w) = list(&top).into_iter().find(|w| w.branch.as_deref() == Some(branch)) else { return false };
        self.list_worktrees(Some(&w.path));
        self.message = Some(if w.here { format!("{branch} is open here") } else { format!("{branch} is in this worktree: Enter opens it") });
        true
    }

    fn add_worktree(&mut self, name: String) {
        let Some(top) = self.git.top.clone() else { return };
        let Some(main) = list(&top).into_iter().next() else { return };
        let path = place(&main.path, &name);
        self.spawn_git("worktree", Some(format!("Making a worktree of {name}…")), move || {
            let is = |r: String| git(&top, &["rev-parse", "--verify", "--quiet", &r]).is_ok();
            let (dir, remote) = (path.to_string_lossy().into_owned(), format!("origin/{name}"));
            let (args, what) = if is(format!("refs/heads/{name}")) {
                (vec!["worktree", "add", &dir, &name], "with its branch")
            } else if is(format!("refs/remotes/{remote}")) {
                (vec!["worktree", "add", "--track", "-b", &name, &dir, &remote], "with a branch that tracks origin's")
            } else {
                (vec!["worktree", "add", "-b", &name, &dir], "with a new branch")
            };
            let folder = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            Done::Worktree(match git(&top, &args) {
                Ok(_) => Ok((Some(path), format!("Made {folder} {what}: Enter opens it"))),
                Err(e) => Err(refusal(&e, "made")),
            })
        });
    }

    /// ⌃D or dd: asks, then deletes the folder; its branch stays.
    pub(crate) fn delete_worktree(&mut self, w: &Worktree, armed: Option<String>) {
        let Some(top) = self.git.top.clone() else { return };
        let refuse = if w.main {
            Some(format!("{} is the main worktree: it holds the repository", w.folder()))
        } else if w.here {
            Some(format!("{} is open here: open another worktree first", w.folder()))
        } else if w.locked {
            Some(format!("{} is locked (git worktree unlock)", w.folder()))
        } else if w.path.is_dir() {
            match work(w, "HEAD") {
                Err(e) => Some(format!("Not deleted: {e}")),
                Ok(k) if k.changes > 0 => Some(format!("{} has {}: commit or discard first", w.folder(), count(k.changes, "uncommitted change"))),
                Ok(k) if k.stray > 0 => Some(format!("{} has {} on no branch: make a branch there first", w.folder(), count(k.stray, "commit"))),
                Ok(_) => None,
            }
        } else {
            None
        };
        if refuse.is_some() {
            self.message = refuse;
            return;
        }
        let ask = format!("remove {}", w.path.display());
        let keeps = w.branch.as_ref().map(|b| format!(" The branch {b} stays.")).unwrap_or_default();
        if armed.as_ref() != Some(&ask) {
            self.message = Some(format!("Delete the folder {}, ignored files too? Ctrl+D or dd again deletes it.{keeps}", w.folder()));
            self.gitv.armed = Some(ask);
            return;
        }
        let (path, folder) = (w.path.clone(), w.folder());
        self.spawn_git("worktree", Some(format!("Deleting {folder}…")), move || {
            // Without --force git itself refuses when something changed since the check.
            Done::Worktree(match git(&top, &["worktree", "remove", &path.to_string_lossy()]) {
                Ok(_) => Ok((None, format!("Deleted the folder {folder}.{keeps}"))),
                Err(e) => Err(refusal(&e, "deleted")),
            })
        });
    }

    /// A worktree was made or deleted, or was not.
    pub(crate) fn apply_worktree(&mut self, done: Result<(Option<PathBuf>, String), String>) {
        match done {
            Ok((select, said)) => {
                // The list again, unless the person went on to something else.
                if self.palette.as_ref().is_some_and(|p| matches!(p.mode, Mode::Worktrees | Mode::Branches)) {
                    self.list_worktrees(select.as_deref());
                }
                self.message = Some(said);
            }
            Err(e) => self.message = Some(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gitview::tests::{app_in, keys, preview, repo, settle};

    fn run(dir: &Path, args: &[&str]) -> String {
        git(dir, args).unwrap_or_else(|e| panic!("git {args:?}: {e}")).trim().to_string()
    }

    /// The repo of the git tests as `<folder>/shop`, so worktrees made beside it are inside
    /// the folder the test removes.
    fn shop() -> (PathBuf, PathBuf) {
        let from = repo();
        let all = from.with_extension("trees");
        std::fs::create_dir_all(&all).unwrap();
        let all = std::fs::canonicalize(all).unwrap();
        std::fs::rename(&from, all.join("shop")).unwrap();
        (all.clone(), all.join("shop"))
    }

    fn open_list(a: &mut App) {
        a.worktree_picker();
        settle(a);
    }

    fn rows(a: &App) -> Vec<String> {
        a.palette.as_ref().unwrap().items.iter().map(|i| format!("{} | {}", i.label, i.detail)).collect()
    }

    fn select(a: &mut App, branch: &str) {
        let p = a.palette.as_mut().unwrap();
        p.selected = p.items.iter().position(|i| i.label == branch).unwrap();
    }

    fn said(a: &App) -> String {
        a.message.clone().unwrap_or_default()
    }

    #[test]
    fn the_list_says_what_each_worktree_holds() {
        // spec: worktrees.AC-001
        let (all, dir) = shop();
        for b in ["ahead", "dirty", "same"] {
            run(&dir, &["worktree", "add", "-q", "-b", b, all.join(b).to_str().unwrap()]);
        }
        std::fs::write(all.join("ahead/n.txt"), "n\n").unwrap();
        run(&all.join("ahead"), &["add", "n.txt"]);
        run(&all.join("ahead"), &["commit", "-qm", "More"]);
        std::fs::write(all.join("dirty/a.txt"), "x\n").unwrap();
        let mut a = app_in(&dir, "a.txt");
        open_list(&mut a);
        assert_eq!(
            rows(&a),
            [
                "main | open here · main worktree",
                "ahead | 1 commit ahead of main",
                "dirty | 1 uncommitted change",
                "same | no work of its own",
            ]
        );
        // The first other one is selected, with its commits beside the list.
        let (title, shown) = preview(&mut a);
        assert_eq!(title, " ahead ");
        assert!(shown.iter().any(|l| l == "Commits main does not have") && shown.iter().any(|l| l.ends_with("More")), "{shown:?}");
        select(&mut a, "dirty");
        let (_, shown) = preview(&mut a);
        assert!(shown.iter().any(|l| l == "  Modified      a.txt"), "{shown:?}");
        std::fs::remove_dir_all(all).ok();
    }

    #[test]
    fn enter_leaves_for_the_worktree_unless_edits_would_be_lost() {
        // spec: worktrees.AC-002, worktrees.AC-003
        let (all, dir) = shop();
        run(&dir, &["worktree", "add", "-q", "-b", "feat", all.join("feat").to_str().unwrap()]);
        let mut a = app_in(&dir, "a.txt");
        open_list(&mut a);
        select(&mut a, "main");
        keys(&mut a, "<cr>");
        assert!(!a.quit && said(&a).contains("open here"), "{}", said(&a));
        a.editor().unwrap().type_char('x');
        select(&mut a, "feat");
        keys(&mut a, "<cr>");
        assert!(!a.quit && said(&a).contains("a.txt has unsaved edits"), "{}", said(&a));
        a.editor().unwrap().reload().unwrap();
        // A terminal here would end: asked first.
        a.toggle_terminal();
        assert_eq!(a.terminals.len(), 1);
        open_list(&mut a);
        keys(&mut a, "<cr>");
        assert!(!a.quit && said(&a).contains("ends 1 terminal here"), "{}", said(&a));
        keys(&mut a, "<cr>");
        assert!(a.quit);
        assert_eq!(a.reopen, Some(all.join("feat")));
        std::fs::remove_dir_all(all).ok();
    }

    #[test]
    fn a_worktree_is_made_of_a_new_name_or_a_branch_then_deleted() {
        // spec: worktrees.AC-004, worktrees.AC-005
        let (all, dir) = shop();
        run(&dir, &["branch", "old"]);
        let mut a = app_in(&dir, "a.txt");
        open_list(&mut a);
        keys(&mut a, "fix/tax<c-n>");
        settle(&mut a);
        let made = all.join("shop-fix-tax");
        assert!(made.join("a.txt").is_file(), "{}", said(&a));
        assert_eq!(run(&made, &["branch", "--show-current"]), "fix/tax");
        assert_eq!(a.palette.as_ref().unwrap().selected_item().unwrap().label, "fix/tax");
        keys(&mut a, "old<c-n>");
        settle(&mut a);
        assert_eq!(run(&all.join("shop-old"), &["branch", "--show-current"]), "old");
        // Asks, another key keeps it, then twice deletes the folder and keeps the branch.
        select(&mut a, "fix/tax");
        keys(&mut a, "<c-d>");
        assert!(said(&a).starts_with("Delete the folder shop-fix-tax"), "{}", said(&a));
        keys(&mut a, "x");
        assert!(made.is_dir());
        open_list(&mut a);
        select(&mut a, "fix/tax");
        keys(&mut a, "<c-d><c-d>");
        assert!(!made.exists(), "{}", said(&a));
        assert!(!run(&dir, &["branch", "--list", "fix/tax"]).is_empty());
        assert!(!rows(&a).iter().any(|r| r.starts_with("fix/tax")), "{:?}", rows(&a));
        std::fs::remove_dir_all(all).ok();
    }

    #[test]
    fn deleting_refuses_whatever_git_could_not_bring_back() {
        // spec: worktrees.AC-006
        let (all, dir) = shop();
        for b in ["new", "locked"] {
            run(&dir, &["worktree", "add", "-q", "-b", b, all.join(b).to_str().unwrap()]);
        }
        run(&dir, &["worktree", "lock", all.join("locked").to_str().unwrap()]);
        std::fs::write(all.join("new/n.txt"), "n\n").unwrap();
        let stray = all.join("stray");
        run(&dir, &["worktree", "add", "-q", "--detach", stray.to_str().unwrap()]);
        run(&stray, &["commit", "-q", "--allow-empty", "-m", "On no branch"]);
        let mut a = app_in(&dir, "a.txt");
        open_list(&mut a);
        let commit = a.palette.as_ref().unwrap().items.iter().map(|i| i.label.clone()).find(|l| l.starts_with("commit ")).unwrap();
        for (branch, why) in [("main", "main worktree"), ("new", "1 uncommitted change"), ("locked", "locked"), (commit.as_str(), "1 commit on no branch")] {
            select(&mut a, branch);
            keys(&mut a, "<c-d><c-d>");
            assert!(said(&a).contains(why), "{branch}: {}", said(&a));
        }
        assert!(dir.is_dir() && all.join("new/n.txt").is_file() && all.join("locked").is_dir() && stray.is_dir());
        // The open one, when it is not the main one.
        run(&dir, &["worktree", "add", "-q", "-b", "mine", all.join("mine").to_str().unwrap()]);
        let mut a = app_in(&all.join("mine"), "a.txt");
        open_list(&mut a);
        select(&mut a, "mine");
        keys(&mut a, "<c-d><c-d>");
        assert!(said(&a).contains("open here") && all.join("mine").is_dir(), "{}", said(&a));
        std::fs::remove_dir_all(all).ok();
    }

    #[test]
    fn ctrl_r_reviews_the_selected_worktree() {
        // spec: worktrees.AC-008
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let (all, dir) = shop();
        for b in ["feat", "same"] {
            run(&dir, &["worktree", "add", "-q", "-b", b, all.join(b).to_str().unwrap()]);
        }
        std::fs::write(all.join("feat/a.txt"), "changed there\n").unwrap();
        let mut a = app_in(&dir, "a.txt");
        for (branch, why) in [("main", "open here"), ("same", "nothing to review")] {
            open_list(&mut a);
            select(&mut a, branch);
            a.key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL));
            assert!(a.palette.is_some() && said(&a).contains(why), "{branch}: {}", said(&a));
        }
        select(&mut a, "feat");
        a.key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL));
        assert!(a.palette.is_none(), "{}", said(&a));
        assert_eq!(a.current().unwrap().file.review_of.as_deref(), Some("feat"));
        // a there accepts the change into this checkout, as from Space A.
        keys(&mut a, "a");
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "changed there\n");
        std::fs::remove_dir_all(all).ok();
    }

    #[test]
    fn the_branch_list_leads_to_worktrees() {
        // spec: worktrees.AC-007
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let (all, dir) = shop();
        run(&dir, &["branch", "feat"]);
        let mut a = app_in(&dir, "a.txt");
        a.branch_picker();
        select(&mut a, "feat");
        a.key(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL));
        settle(&mut a);
        assert!(all.join("shop-feat/a.txt").is_file(), "{}", said(&a));
        let on = |a: &App| (a.palette.as_ref().unwrap().mode, a.palette.as_ref().unwrap().selected_item().unwrap().label.clone());
        assert_eq!(on(&a), (Mode::Worktrees, "feat".into()));
        a.branch_picker();
        select(&mut a, "feat");
        keys(&mut a, "<cr>");
        assert_eq!(on(&a), (Mode::Worktrees, "feat".into()));
        assert!(said(&a).contains("Enter opens it") && !a.quit, "{}", said(&a));
        std::fs::remove_dir_all(all).ok();
    }
}
