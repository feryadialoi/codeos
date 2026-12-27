//! Runs the Go tests of both versions with the probe: `instrument.go` puts a wrapper around
//! each function of the changed files in the two temporary folders, `runtime.go` records what
//! the wrappers see.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

use super::Options;
use super::classify::Change;
use super::compare::{Record, Runs, Side, Source};
use super::python::wait;

const INSTRUMENT: &str = include_str!("goprobe/instrument.go");
const RUNTIME: &str = include_str!("goprobe/runtime.go");

/// Runs both versions, the old one twice. `all` runs every package of the modules that
/// changed, else only the packages of the changed files.
pub fn run(o: &Options, work: &Path, old: &Path, new: &Path, files: &[&Change], all: bool) -> Result<Runs, String> {
    runs(o, work, old, new, files, all, &[])
}

/// The same with only some tests, by their names with the package in front.
fn runs(o: &Options, work: &Path, old: &Path, new: &Path, files: &[&Change], all: bool, only: &[String]) -> Result<Runs, String> {
    let probe = work.join("goprobe");
    if !probe.join("instrument").exists() {
        std::fs::create_dir_all(&probe).map_err(|e| e.to_string())?;
        std::fs::write(probe.join("instrument.go"), INSTRUMENT).map_err(|e| e.to_string())?;
        std::fs::write(probe.join("runtime.go"), RUNTIME).map_err(|e| e.to_string())?;
        // Built outside any module, whatever the project's go.mod and flags say.
        let mut c = Command::new("go");
        c.args(["build", "-o", "instrument", "instrument.go"]).current_dir(&probe).env("GO111MODULE", "on").env("GOFLAGS", "").env("GOWORK", "off");
        let said = wait(c, &work.join("instrument.log"), o.timeout)?;
        if !probe.join("instrument").exists() {
            return Err(format!("the probe does not build: {said}"));
        }
        without_module(o, work, old, new, files);
        for (tree, name) in [(old, "old"), (new, "new")] {
            swap(files, tree, &probe.join(name))?;
            instrument(&probe, tree, &seen(tree)?, files)?;
        }
        for tree in [old, new] {
            show(&probe, tree, new, files)?;
        }
    }
    if all && let Some(runs) = SAME.with(|l| l.borrow_mut().take()).filter(|l| l.0 == work).map(|l| l.1) {
        return Ok(runs);
    }
    // First only the tests' own calls: they decide, and nothing disturbs them.
    let stage = |how: How, skip: &[BTreeSet<String>; 2]| Stage { o, work, files, all, how, only, skip: skip.clone() };
    let mut skip: [BTreeSet<String>; 2] = Default::default();
    let mut watch = stage(How::Watch, &skip);
    let mut first = watch.three(old, new)?;
    if first[..2].iter().any(|r| r.stale) && mend(o, work, old, files, all)? {
        first = watch.three(old, new)?;
    }
    // A test that ends the whole process takes the ones after it along, often in every version
    // (a panic for want of a network), or in the old one alone, when it was written for this
    // change. The others run without it, and it runs alone.
    let mut short: Vec<[Run; 3]> = Vec::new();
    for _ in 0..6 {
        let name = |t: &str| split_test(t).map(|x| x.1.to_string());
        // Tests are left out by name: another package can have one of the same name.
        let is_only = |t: &str| !first.iter().any(|r| r.side.tests.keys().any(|u| !same_test(u, t) && name(u) == name(t)));
        let found: Vec<(usize, String)> = first.iter().enumerate().flat_map(|(i, r)| r.ends.iter().map(move |t| (i / 2, t.clone()))).filter(|(v, t)| !skip[*v].contains(t) && is_only(t)).collect();
        if found.is_empty() {
            break;
        }
        for (version, t) in found {
            skip[version].insert(t);
        }
        watch = stage(How::Watch, &skip);
        let next = watch.three(old, new)?;
        short.push(std::mem::replace(&mut first, next));
    }
    if first.iter().any(|r| r.map_race) {
        // Reading a map while the program writes it can end the process: once more, with less
        // of that.
        let shallow = stage(How::Shallow, &skip).three(old, new)?;
        if !shallow.iter().any(|r| r.map_race) {
            (first, watch) = (shallow, stage(How::Shallow, &skip));
        }
    }
    // Tests that failed or ended their process in one run and not in another left calls
    // unrecorded that may be the difference. Most often two runs wanted the same port or file:
    // once more, one after the other. What is still incomplete is no evidence.
    let failed = |r: &Run| r.side.tests.iter().filter(|t| !t.1.0).map(|t| t.0.clone()).collect::<Vec<_>>();
    if first.iter().all(|r| r.side.ended) && (first.iter().any(|r| r.partial) || first[1..].iter().any(|r| failed(r) != failed(&first[0]))) {
        let second = [watch.side(old, "old", &[])?, watch.side(old, "again", &[])?, watch.side(new, "new", &[])?];
        if second.iter().filter(|r| r.partial).count() <= first.iter().filter(|r| r.partial).count() {
            first = second;
        }
    }
    let mut runs = watch.compare(first, &short, old, new)?;
    for (side, skip) in [(&mut runs.old, &skip[0]), (&mut runs.new, &skip[1])] {
        if let Some(t) = skip.iter().find(|t| side.tests.get(*t).is_some_and(|x| x.0)) {
            // Nobody knows what it called.
            side.ended = false;
            side.tail = format!("{t} passes alone and ends the process when the others run with it");
        }
    }
    all_imports(work, files, &mut runs);
    // Then changed inputs, when nothing stops the merge yet but too few inputs. They can leave
    // the program in a state in which its tests hang or fail, so only the calls count.
    let is_open = |r: &super::Reason| if only.is_empty() { r.kind == "not-compared" } else { r.function.is_empty() };
    if o.generate > 0 && super::compare::judge(files, &runs).0.iter().all(is_open) {
        let made = stage(How::Generate, &skip);
        let first = made.three(old, new)?;
        // Calls that end the new version and not the old one are a difference by themselves.
        let ends = first[2].partial && !first[0].partial && !first[1].partial;
        let mut made = made.compare(first, &[], old, new)?;
        runs.new.ended &= !ends;
        // An input that one of the tests uses as well has its answer already.
        let real: BTreeSet<(String, String)> = runs.old.records.iter().flat_map(|(f, of)| of.keys().map(|k| (f.clone(), k.clone()))).collect();
        let only_new = |s: &mut Side| s.records.iter_mut().for_each(|(f, of)| of.retain(|k, _| !real.contains(&(f.clone(), k.clone()))));
        for (to, mut from) in [(&mut runs.old, made.old), (&mut runs.again, made.again), (&mut runs.new, made.new)] {
            only_new(&mut from);
            for (f, of) in from.records {
                to.records.entry(f).or_default().extend(of);
            }
        }
        made.more.iter_mut().for_each(|(_, a, b)| {
            only_new(a);
            only_new(b);
        });
        runs.more.extend(made.more);
    }
    if !all && only.is_empty() && covers_all(old, files) && covers_all(new, files) {
        SAME.with(|l| *l.borrow_mut() = Some((work.to_path_buf(), runs.clone())));
    }
    Ok(runs)
}

/// Marks the imports that ran, once all runs are together.
pub fn all_imports(work: &Path, files: &[&Change], runs: &mut Runs) {
    for c in files {
        let text = |tree: &str| std::fs::read_to_string(work.join("goprobe").join(tree).join(&c.path)).unwrap_or_default();
        let (before, after) = (text("old"), text("new"));
        run_imports(&mut runs.old, &c.path, &before, &after);
        run_imports(&mut runs.new, &c.path, &after, &before);
    }
}

/// Tests that a model wrote, put into both trees after `run`: `files` are the changed files,
/// `tests` the paths of the new ones.
pub struct Written<'a> {
    pub o: &'a Options,
    pub work: &'a Path,
    pub old: &'a Path,
    pub new: &'a Path,
    pub files: &'a [&'a Change],
    /// Their names, with the package in front.
    names: Vec<String>,
}

impl<'a> Written<'a> {
    pub fn new(o: &'a Options, work: &'a Path, old: &'a Path, new: &'a Path, files: &'a [&'a Change], tests: &[String]) -> Result<Written<'a>, String> {
        let mut names = Vec::new();
        for t in tests {
            let (dir, module) = module(new, t).ok_or_else(|| format!("{t} is in no Go module"))?;
            let package = Path::new(t).parent().and_then(|p| p.strip_prefix(&dir).ok()).unwrap_or(Path::new("")).display().to_string();
            let package = if package.is_empty() { module } else { format!("{module}/{package}") };
            let text = std::fs::read_to_string(new.join(t)).map_err(|e| format!("{t}: {e}"))?;
            names.extend(test_functions(&text).into_iter().map(|f| format!("{package}.{f}")));
        }
        // What does not compile, in the old version what uses something new, is taken out, so
        // that the rest of the package still runs. These trees run nothing else after this.
        let as_changes: Vec<Change> = tests.iter().map(|t| Change { path: t.clone(), ..files[0].clone() }).collect();
        let as_changes: Vec<&Change> = as_changes.iter().collect();
        for (tree, name) in [(old, "old"), (new, "new")] {
            let there: Vec<&Change> = as_changes.iter().copied().filter(|c| tree.join(&c.path).is_file()).collect();
            instrument(&work.join("goprobe"), tree, &seen(tree)?, files)?;
            mend(o, work, tree, &there, false).map_err(|e| format!("{name}: {e}"))?;
        }
        Ok(Written { o, work, old, new, files, names })
    }

    /// Every test in the files, also those that do not compile and so never run.
    pub fn names(&self) -> &[String] {
        &self.names
    }

    /// Both versions, the old one twice, with some of the tests; none: all.
    pub fn runs(&self, tests: &[String]) -> Result<Runs, String> {
        let tests = if tests.is_empty() { &self.names } else { tests };
        if tests.is_empty() {
            return Err("no test function in them".into());
        }
        runs(self.o, self.work, self.old, self.new, self.files, false, tests)
    }

    /// The new version alone.
    pub fn alone(&self, tests: &[String]) -> Result<Side, String> {
        let stage = Stage { o: self.o, work: self.work, files: self.files, all: false, how: How::Watch, only: tests, skip: Default::default() };
        let run = stage.side(self.new, "new", tests)?;
        Ok(stage.compared(&run, &Cut::of(&[&run])))
    }
}

/// The test functions of a file.
fn test_functions(text: &str) -> Vec<String> {
    let name = |l: &str| Some(l.strip_prefix("func ")?.split('(').next()?.trim().to_string());
    text.lines().filter_map(name).filter(|n| ["Test", "Example", "Fuzz"].iter().any(|w| n.strip_prefix(w).is_some_and(|r| !r.starts_with(char::is_lowercase))) && n != "TestMain").collect()
}

thread_local! {
    /// What the first stage found, when its packages are the only ones with tests: running
    /// all packages would do the same once more.
    static SAME: std::cell::RefCell<Option<(PathBuf, Runs)>> = const { std::cell::RefCell::new(None) };
}

/// The imports of a file: the line, the name it is used by if that can be told, and its text.
fn imports(text: &str) -> Vec<(usize, Option<String>, String)> {
    let mut out = Vec::new();
    let mut block = false;
    let mut comment = false;
    for (i, l) in text.lines().enumerate() {
        let l = l.trim();
        if comment || l.starts_with("/*") {
            comment = !l.contains("*/");
            continue;
        }
        if ["func ", "var ", "const ", "type "].iter().any(|w| l.starts_with(w)) {
            break;
        }
        let spec = match l.strip_prefix("import") {
            Some(rest) if rest.trim_start().starts_with('(') => {
                block = true;
                rest.trim_start()[1..].trim()
            }
            Some(rest) => rest.trim(),
            None if block => l,
            None => continue,
        };
        block &= !spec.starts_with(')');
        let mut parts = spec.split(['"', '`']);
        let (Some(alias), Some(path)) = (parts.next().map(str::trim), parts.next()) else { continue };
        if alias.starts_with("//") {
            continue;
        }
        let name = match alias {
            // Runs by being there, or without its name being seen.
            "_" | "." => None,
            "" => {
                let version = |p: &&str| p.len() > 1 && p.starts_with('v') && p[1..].chars().all(|c| c.is_ascii_digit());
                path.split('/').rev().find(|p| !version(p)).map(|p| p.split(".v").next().unwrap_or(p).to_string())
            }
            a => Some(a.to_string()),
        };
        out.push((i + 1, name, format!("{alias} {path}")));
    }
    out
}

/// An import that the other version does not have changes every line that uses it, though
/// those lines look the same. Its own line counts as run when all of them have run.
fn run_imports(s: &mut Side, file: &str, text: &str, other: &str) {
    let have: BTreeSet<String> = imports(other).into_iter().map(|i| i.2).collect();
    let Some(code) = s.code.get(file).cloned() else { return };
    let ran = s.ran.get(file).cloned().unwrap_or_default();
    for (line, name, _) in imports(text).into_iter().filter(|i| !have.contains(&i.2)) {
        let uses = |l: &str| name.as_ref().is_some_and(|n| l.match_indices(&format!("{n}.")).any(|(at, _)| !l[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_' || c == '.')));
        let used: Vec<usize> = text.lines().enumerate().filter(|(i, l)| code.contains(&(i + 1)) && uses(l)).map(|(i, _)| i + 1).collect();
        s.code.entry(file.to_string()).or_default().insert(line);
        if !used.is_empty() && used.iter().all(|l| ran.contains(l)) {
            s.ran.entry(file.to_string()).or_default().insert(line);
        }
    }
}

fn covers_all(tree: &Path, files: &[&Change]) -> bool {
    packages(tree, files).iter().all(|(dir, (_, packages))| {
        let root = tree.join(dir);
        ignore::WalkBuilder::new(&root).standard_filters(false).build().flatten().filter(|e| e.file_name().to_string_lossy().ends_with("_test.go")).all(|e| {
            let at = e.path().parent().and_then(|p| p.strip_prefix(&root).ok()).unwrap_or(Path::new(""));
            packages.contains(&format!("./{}", at.display()))
        })
    })
}

/// What stays the same in all runs of one kind.
struct Stage<'a> {
    o: &'a Options,
    work: &'a Path,
    files: &'a [&'a Change],
    all: bool,
    how: How,
    /// The only tests to run, or none for all.
    only: &'a [String],
    /// Tests that end their process in the old and in the new version, by their names with the
    /// package in front.
    skip: [BTreeSet<String>; 2],
}

const LOST: &str = "a run stopped unexpectedly";

impl Stage<'_> {
    /// Runs the old version twice and the new one, side by side.
    fn three(&self, old: &Path, new: &Path) -> Result<[Run; 3], String> {
        let (a, a2, b) = std::thread::scope(|s| {
            let a = s.spawn(|| self.side(old, "old", &[]));
            let a2 = s.spawn(|| self.side(old, "again", &[]));
            let b = self.side(new, "new", &[]);
            (a.join(), a2.join(), b)
        });
        Ok([a.map_err(|_| LOST)??, a2.map_err(|_| LOST)??, b?])
    }

    fn skipped(&self, tree: &Path) -> &BTreeSet<String> {
        &self.skip[usize::from(!is_old(tree))]
    }

    /// What the changed functions answered differently before a test ended the process: often
    /// the very call that ended it.
    fn add_differences(&self, runs: &mut Runs, short: &[Run; 3]) {
        let cut = Cut { all: true, functions: BTreeSet::new() };
        let [a, a2, b] = [0, 1, 2].map(|i| self.compared(&short[i], &cut));
        for c in self.files {
            for f in c.functions.iter().filter(|f| f.changed).map(|f| format!("{}::{}", c.path, f.name)) {
                let (Some(x), Some(x2), Some(y)) = (a.records.get(&f), a2.records.get(&f), b.records.get(&f)) else { continue };
                let keys: Vec<String> = x.iter().filter(|(k, r)| x2.get(*k).is_some_and(|s| s.answers == r.answers) && y.get(*k).is_some_and(|s| s.answers != r.answers) && !runs.old.records.get(&f).is_some_and(|of| of.contains_key(*k))).map(|(k, _)| k.clone()).collect();
                for k in keys {
                    for (side, of) in [(&mut runs.old, x), (&mut runs.again, x2), (&mut runs.new, y)] {
                        side.records.entry(f.clone()).or_default().insert(k.clone(), of[&k].clone());
                    }
                }
            }
        }
    }

    /// Turns the first runs into what is compared, and runs again what differs.
    /// `short` are runs that a test cut short, from before it was left out.
    fn compare(&self, first: [Run; 3], short: &[[Run; 3]], old: &Path, new: &Path) -> Result<Runs, String> {
        let [mut a, mut a2, mut b] = first;
        // Tests whose result with the probe says nothing.
        let mut plain: BTreeSet<String> = BTreeSet::new();
        let ended = [&a, &a2, &b].map(|r| !r.partial);
        self.without_probe(old, new, &mut plain, &mut [(&mut a, false), (&mut a2, false), (&mut b, true)])?;
        for (r, ended) in [&mut a, &mut a2, &mut b].into_iter().zip(ended) {
            // Its tests may all pass without the probe; what they called is not known.
            r.side.ended &= ended;
        }
        let cut = Cut::of(&[&a, &a2, &b]);
        let mut runs = Runs { old: self.compared(&a, &cut), again: self.compared(&a2, &cut), new: self.compared(&b, &cut), ..Runs::default() };
        let mut olds = vec![a, a2];
        let mut round = 0;
        let rounds = if runs.finished() { 2 } else { 1 };
        runs.settle(rounds, |only| {
            round += 1;
            let names: Vec<String> = ["old", "new", "old-2", "new-2"].iter().map(|n| format!("{n}-{round}")).collect();
            let two = |i: usize| -> Result<(Run, Run), String> {
                let (a, b) = std::thread::scope(|s| {
                    let a = s.spawn(|| self.side(old, &names[i], only));
                    (a.join(), self.side(new, &names[i + 1], only))
                });
                Ok((a.map_err(|_| LOST)??, b?))
            };
            let mut pairs = vec![two(0)?];
            if !only.is_empty() {
                // A test can go another way when it runs without the others, so only runs of
                // the same tests say whether a version differs from itself.
                pairs.push(two(2)?);
            }
            let mut of: Vec<(&mut Run, bool)> = pairs.iter_mut().flat_map(|(a, b)| [(a, false), (b, true)]).collect();
            self.without_probe(old, new, &mut plain, &mut of)?;
            let mut out = Vec::new();
            for (a, b) in pairs {
                out.push((self.compared(&a, &cut), self.compared(&b, &cut)));
                olds.push(a);
            }
            Ok((only.is_empty(), out))
        });
        forget_shared_state(&mut runs, &olds, &b, self.files);
        for short in short {
            self.add_differences(&mut runs, short);
        }
        point_out(&mut runs);
        Ok(runs)
    }

    /// The answers of a run in the form that is compared. A function whose recording ended
    /// early may lack some of the answers to an input, so there only inputs with one count.
    fn compared(&self, run: &Run, first: &Cut) -> Side {
        let mut side = if self.how == How::Generate { Side { ended: run.side.ended, ..Side::default() } } else { run.side.clone() };
        let own = Cut::of(&[run]);
        for (f, of) in &run.calls {
            let cut = first.has(f);
            if own.has(f) && !cut {
                continue;
            }
            for (k, source) in of.keys() {
                // The tests' own calls count before generated ones, which may have run with
                // other state.
                let real = of.contains_key(&(k.clone(), Source::Real));
                if (self.how == How::Generate) != (*source == Source::Generated) || self.how == How::Generate && real {
                    continue;
                }
                let answers = &of[&(k.clone(), *source)];
                if cut && answers.len() > 1 {
                    continue;
                }
                let r = Record { input: excerpt(&answers[0].input, None), answers: answers.iter().map(|a| (a.all.clone(), a.out.clone())).collect(), source: *source, random: String::new(), test: answers[0].test.clone(), ran: Vec::new(), written: false };
                side.records.entry(f.clone()).or_default().insert(k.clone(), r);
            }
        }
        side
    }
}

/// Functions with answers that may be missing.
struct Cut {
    all: bool,
    functions: BTreeSet<String>,
}

impl Cut {
    fn of(runs: &[&Run]) -> Cut {
        Cut { all: runs.iter().any(|r| r.partial), functions: runs.iter().flat_map(|r| r.cut.iter().cloned()).collect() }
    }

    fn has(&self, function: &str) -> bool {
        self.all || self.functions.contains(function)
    }
}

/// What a function leaves in a value that other goroutines use as well depends on them. Once
/// the old version alone showed that for a function that did not change itself, inputs where
/// only that state differs are not compared: neither a difference nor evidence.
fn forget_shared_state(runs: &mut Runs, olds: &[Run], new: &Run, files: &[&Change]) {
    let changed: BTreeSet<String> = files.iter().flat_map(|c| c.functions.iter().filter(|f| f.changed).map(|f| format!("{}::{}", c.path, f.name))).collect();
    // Every result came with the same results in both, and something else is not the same.
    let only_state = |x: &[Answer], y: &[Answer]| {
        let set = |a: &[Answer], results: bool| a.iter().map(|a| if results { a.results.clone() } else { a.all.clone() }).collect::<BTreeSet<_>>();
        set(x, true) == set(y, true) && set(x, false) != set(y, false)
    };
    for (f, of) in &olds[0].calls {
        if changed.contains(f) || !olds.iter().chain([new]).any(|r| r.shared.contains(f)) {
            continue;
        }
        let moves = olds[1..].iter().filter_map(|o| o.calls.get(f)).any(|o| of.iter().any(|(k, x)| o.get(k).is_some_and(|y| only_state(x, y))));
        if let (true, Some(b), Some(shown)) = (moves, new.calls.get(f), runs.new.records.get_mut(f)) {
            shown.retain(|k, _| [Source::Real, Source::Generated].into_iter().all(|s| !matches!((of.get(&(k.clone(), s)), b.get(&(k.clone(), s))), (Some(x), Some(y)) if only_state(x, y))));
        }
    }
}

/// Cuts long answers down to the place where the two versions differ.
fn point_out(runs: &mut Runs) {
    let mut shown: HashMap<(String, String), BTreeMap<String, String>> = HashMap::new();
    for (f, of) in &runs.old.records {
        for (k, x) in of {
            let Some(y) = runs.new.records.get(f).and_then(|b| b.get(k)) else { continue };
            let alone = |x: &Record, y: &Record| x.answers.iter().find(|a| !y.answers.contains_key(a.0)).or(x.answers.iter().next()).map(|(v, out)| (v.clone(), out.clone()));
            if let (true, Some((v, out)), Some((w, now))) = (x.answers != y.answers, alone(x, y), alone(y, x)) {
                shown.insert((f.clone(), k.clone()), BTreeMap::from([(v, excerpt(&out, Some(&now))), (w, excerpt(&now, Some(&out)))]));
            }
        }
    }
    // In every run alike: runs are compared with each other by what they say.
    let more = runs.more.iter_mut().flat_map(|(_, a, b)| [a, b]);
    for side in [&mut runs.old, &mut runs.again, &mut runs.new].into_iter().chain(more) {
        for (f, of) in &mut side.records {
            for (k, r) in of {
                let short = shown.get(&(f.clone(), k.clone()));
                for (v, out) in &mut r.answers {
                    *out = short.and_then(|s| s.get(v)).cloned().unwrap_or_else(|| excerpt(out, None));
                }
            }
        }
    }
}

/// How much the probe does besides recording the tests' own calls.
#[derive(Clone, Copy, PartialEq)]
enum How {
    Watch,
    /// With values rendered less deep.
    Shallow,
    /// And calls each function with changed inputs.
    Generate,
}

/// One run, with every answer to every input.
#[derive(Default)]
struct Run {
    side: Side,
    calls: BTreeMap<String, BTreeMap<(String, Source), Vec<Answer>>>,
    /// Functions that work on a value with a lock that several goroutines use.
    shared: BTreeSet<String>,
    /// Functions that reached the probe's limits, so that later calls were not recorded.
    cut: BTreeSet<String>,
    /// The tests did not all run: answers can be missing.
    partial: bool,
    /// The Go runtime ended the tests because a map was read while it was written.
    map_race: bool,
    /// A test file does not compile.
    stale: bool,
    /// The tests that ended their process.
    ends: BTreeSet<String>,
    /// Packages (folder of the module, import path) whose tests did not all come to an end.
    crashed: BTreeSet<(PathBuf, String)>,
}

#[derive(Clone, PartialEq)]
struct Answer {
    /// Hash of everything, and of the results alone.
    all: String,
    results: String,
    test: String,
    input: String,
    out: String,
}

impl Run {
    /// Reads the probe's files `<prefix>.<pid>`. A line cut short by a killed run is skipped.
    fn read(&mut self, prefix: &Path) {
        let (Some(dir), Some(name)) = (prefix.parent(), prefix.file_name().map(|n| format!("{}.", n.to_string_lossy()))) else { return };
        let mut files: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(&name)) && p.extension().is_some_and(|e| e.to_string_lossy().chars().all(|c| c.is_ascii_digit()))).collect();
        files.sort();
        for f in files {
            for line in String::from_utf8_lossy(&std::fs::read(&f).unwrap_or_default()).lines() {
                if let Ok(v) = serde_json::from_str::<Value>(line) {
                    self.add(&v);
                }
            }
        }
    }

    fn add(&mut self, v: &Value) {
        let s = |k: &str| v[k].as_str().unwrap_or_default().to_string();
        let name = s("fn");
        if v.get("off").is_some() {
            self.cut.insert(name);
            return;
        }
        if v["shared"] == true {
            self.shared.insert(name.clone());
        }
        let source = if v["src"] == "gen" { Source::Generated } else { Source::Real };
        let all = s("v");
        let results = v["rv"].as_str().unwrap_or(&all).to_string();
        let answers = self.calls.entry(name).or_default().entry((s("k"), source)).or_default();
        if answers.iter().all(|a| a.all != all) {
            answers.push(Answer { all, results, test: s("t"), input: s("in"), out: s("out") });
        }
    }
}

/// A long answer from a little before the place where it differs from the other version's.
fn excerpt(out: &str, other: Option<&str>) -> String {
    let chars: Vec<char> = out.chars().collect();
    let same = other.map_or(0, |o| chars.iter().zip(o.chars()).take_while(|(a, b)| **a == *b).count());
    let from = if same > 60 && other != Some(out) { same - 25 } else { 0 };
    let shown: String = chars[from..].iter().take(400).collect();
    if from > 0 { format!("...{shown}") } else { shown }
}

/// Copies the listed files of a tree into a folder.
fn swap(files: &[&Change], from: &Path, to: &Path) -> Result<(), String> {
    for c in files {
        if from.join(&c.path).is_file() {
            let at = to.join(&c.path);
            std::fs::create_dir_all(at.parent().unwrap_or(to)).and_then(|()| std::fs::copy(from.join(&c.path), &at)).map_err(|e| format!("{}: {e}", c.path))?;
        }
    }
    Ok(())
}

impl Stage<'_> {
    /// A test that fails or never ends with the probe says nothing yet: it may count allocations
    /// or stack frames. Such tests run again on the code as it is, and that result counts.
    fn without_probe(&self, old: &Path, new: &Path, known: &mut BTreeSet<String>, runs: &mut [(&mut Run, bool)]) -> Result<(), String> {
        if self.how == How::Generate {
            return Ok(());
        }
        let mut whole: BTreeSet<(PathBuf, String)> = BTreeSet::new();
        for (r, _) in runs.iter() {
            known.extend(r.side.tests.iter().filter(|t| !t.1.0).map(|t| t.0.clone()));
            whole.extend(r.crashed.iter().cloned());
        }
        let wanted: BTreeSet<&String> = runs.iter().flat_map(|r| r.0.side.tests.keys()).filter(|t| known.contains(*t)).collect();
        let wanted: BTreeSet<String> = wanted.into_iter().cloned().collect();
        if wanted.is_empty() && whole.is_empty() {
            return Ok(());
        }
        let probe = self.work.join("goprobe");
        for (tree, name) in [(old, "old"), (new, "new")] {
            swap(self.files, tree, &probe.join(format!("{name}-wrapped")))?;
            swap(self.files, &probe.join(name), tree)?;
        }
        // One after the other: what failed may have wanted the same port or file as its twin.
        let results: Vec<_> = runs.iter().map(|(_, is_new)| if *is_new { self.plain(new, "new", &wanted, &whole) } else { self.plain(old, "old", &wanted, &whole) }).collect();
        for (tree, name) in [(old, "old"), (new, "new")] {
            swap(self.files, &probe.join(format!("{name}-wrapped")), tree)?;
        }
        for ((r, _), p) in runs.iter_mut().zip(results) {
            let p = p?;
            // Subtests too: with the probe a test may stop before its last ones.
            r.side.tests.retain(|t, _| !wanted.contains(t));
            r.side.tests.extend(p.side.tests);
            r.side.ended = p.side.ended && (r.side.ended || p.crashed.is_empty());
        }
        Ok(())
    }
}

fn instrument(probe: &Path, tree: &Path, seen: &Path, files: &[&Change]) -> Result<(), String> {
    let here: Vec<&str> = files.iter().map(|c| c.path.as_str()).filter(|f| tree.join(f).is_file()).collect();
    if here.is_empty() {
        return Ok(());
    }
    let list = probe.join("files");
    std::fs::write(&list, here.join("\n")).map_err(|e| e.to_string())?;
    let out = Command::new(probe.join("instrument")).arg("-root").arg(tree).arg("-files").arg(format!("@{}", list.display())).arg("-also").arg(seen).arg("-gen").arg("-tests").arg("-runtime").arg(probe.join("runtime.go")).output().map_err(|e| e.to_string())?;
    if out.status.success() { Ok(()) } else { Err(format!("the probe: {}", String::from_utf8_lossy(&out.stderr).trim())) }
}

fn is_old(tree: &Path) -> bool {
    tree.parent().is_some_and(|p| p.ends_with("old"))
}

/// The folder that the tests of a tree see instead of it.
fn seen(tree: &Path) -> Result<PathBuf, String> {
    let name = if is_old(tree) { "ol4" } else { "ne4" };
    Ok(tree.parent().and_then(Path::parent).ok_or("no folder")?.join(name).join(tree.file_name().unwrap_or_default()))
}

/// Some tests read the project's own source files, to serve them or to print a line of them, and
/// would see the change there. So the tests run in a copy of the tree, where both versions have
/// the changed files as the new version has them. A test that fails there, one that checks the
/// source say, runs again in the tree as it really is, and that result counts.
fn show(probe: &Path, tree: &Path, new: &Path, files: &[&Change]) -> Result<(), String> {
    let copy = seen(tree)?;
    super::python::twin(tree, &copy.parent().and_then(Path::file_name).unwrap_or_default().to_string_lossy())?;
    let both: Vec<&Change> = files.iter().copied().filter(|c| tree.join(&c.path).is_file() && new.join(&c.path).is_file()).collect();
    swap(&both, &probe.join("new"), &copy)?;
    super::trees::same_age(&copy);
    use std::os::unix::fs::PermissionsExt;
    let run = probe.join("there");
    std::fs::write(&run, "#!/bin/sh\nhere=$(pwd)\ncase \"$here\" in \"$GATE_TREE\"*) cd \"$GATE_SEEN${here#\"$GATE_TREE\"}\" || exit 1 ;; esac\nunset GATE_TREE GATE_SEEN\nexec \"$@\"\n").and_then(|()| std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o755))).map_err(|e| e.to_string())
}

/// The folder of the go.mod a file belongs to, relative to the tree, and the module's path.
fn module(tree: &Path, file: &str) -> Option<(PathBuf, String)> {
    let mut dir = Path::new(file).parent()?;
    loop {
        if let Ok(text) = std::fs::read_to_string(tree.join(dir).join("go.mod")) {
            let name = text.lines().find_map(|l| l.trim().strip_prefix("module ")).map(|m| m.split("//").next().unwrap_or("").trim().trim_matches('"').to_string())?;
            return Some((dir.to_path_buf(), name));
        }
        dir = dir.parent()?;
    }
}

/// The packages whose tests can reach the changed ones. The others cannot behave differently.
fn dependents(o: &Options, work: &Path, tree: &Path, name: &str, dir: &Path, module: &str, changed: &[String]) -> Vec<String> {
    let every = vec!["./...".to_string()];
    let changed: BTreeSet<String> = changed.iter().map(|p| format!("{module}/{}", p.trim_start_matches("./")).trim_end_matches('/').to_string()).collect();
    let Ok(mut c) = go(work, name) else { return every };
    c.args(["list", "-e", "-test", "-f", "{{.ImportPath}}|{{join .Deps \"|\"}}", "./..."]).current_dir(tree.join(dir));
    let log = work.join(format!("go-list-{name}.log"));
    if wait(c, &log, o.timeout).is_err() {
        return every;
    }
    let text = std::fs::read(&log).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    let found = reaching(&text, &changed);
    if found.is_empty() { every } else { found }
}

/// Reads `import path|dependency|...` of each test program, `a/b.test`.
fn reaching(list: &str, changed: &BTreeSet<String>) -> Vec<String> {
    list.lines()
        .filter_map(|l| {
            let (program, deps) = l.split_once('|')?;
            let package = program.strip_suffix(".test")?;
            // `a/b [a/c.test]` is a/b, compiled for the tests of a/c.
            deps.split('|').any(|d| changed.contains(d.split(' ').next().unwrap_or(d))).then(|| package.to_string())
        })
        .collect()
}

/// The packages of the changed files, by the folder of their module, with the module's path.
/// A package that is only in the other version has nothing to run here.
fn packages(tree: &Path, files: &[&Change]) -> BTreeMap<PathBuf, (String, BTreeSet<String>)> {
    let mut modules: BTreeMap<PathBuf, (String, BTreeSet<String>)> = BTreeMap::new();
    for c in files {
        let Some((dir, module)) = module(tree, &c.path) else { continue };
        let package = Path::new(&c.path).parent().unwrap_or(Path::new("")).strip_prefix(&dir).unwrap_or(Path::new("")).display().to_string();
        if tree.join(&c.path).parent().is_some_and(Path::is_dir) {
            modules.entry(dir).or_insert_with(|| (module, BTreeSet::new())).1.insert(format!("./{package}"));
        }
    }
    modules
}

/// Both versions run the new tests, and those can use what the old version does not have yet.
/// Such declarations are taken out of the old version's tests, until the rest compiles: the
/// other tests still are inputs for both. Says whether anything was taken out.
fn mend(o: &Options, work: &Path, tree: &Path, files: &[&Change], all: bool) -> Result<bool, String> {
    let mut mended = false;
    for (dir, (_, packages)) in packages(tree, files) {
        for _ in 0..8 {
            let mut c = go(work, "old")?;
            c.args(["test", "-run=^$", "-vet=off", "-buildvcs=false", "-gcflags=-e"]).args(if all { vec!["./...".to_string()] } else { packages.iter().cloned().collect() }).current_dir(tree.join(&dir));
            let log = work.join("go-mend.log");
            wait(c, &log, o.timeout)?;
            let said = std::fs::read(&log).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
            let mut errors: BTreeMap<PathBuf, Vec<(usize, bool)>> = BTreeMap::new();
            for l in said.lines() {
                let mut it = l.splitn(4, ':');
                if let (Some(file), Some(Ok(n)), Some(_), Some(what)) = (it.next(), it.next().map(str::parse::<usize>), it.next(), it.next())
                    && file.ends_with("_test.go")
                {
                    errors.entry(tree.join(&dir).join(file)).or_default().push((n, what.contains("imported and not used")));
                }
            }
            if errors.is_empty() {
                break;
            }
            for (file, at) in errors {
                let text = std::fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
                std::fs::write(&file, take_out(&text, &at)).map_err(|e| format!("{}: {e}", file.display()))?;
                mended = true;
            }
        }
    }
    Ok(mended)
}

/// Blanks the top-level declarations around these lines (from 1), or makes an import that is
/// not used any more a blank one. No line moves.
fn take_out(text: &str, at: &[(usize, bool)]) -> String {
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    for &(n, import) in at {
        let Some(line) = n.checked_sub(1).filter(|&i| i < lines.len()) else { continue };
        if import {
            if let Some(q) = lines[line].find('"') {
                let start = lines[line].find("import").map_or(0, |i| i + 6);
                let path = lines[line][q..].to_string();
                lines[line].truncate(start);
                lines[line].push_str(&format!(" _ {path}"));
            }
            continue;
        }
        let opens = |l: &str| ["func ", "var ", "const ", "type "].iter().any(|w| l.starts_with(w));
        let Some(first) = (0..=line).rev().find(|&i| opens(&lines[i])) else { continue };
        let end = lines[first].trim_end();
        let last = if end.ends_with(['{', '(', ',', '`']) { (first + 1..lines.len()).find(|&i| lines[i].starts_with(['}', ')'])).unwrap_or(first) } else { first };
        if last >= line {
            lines[first..=last].iter_mut().for_each(String::clear);
        }
    }
    lines.join("\n") + "\n"
}

/// A project from before Go modules gets a go.mod in both folders, the same one, with today's
/// versions of what it imports. When they do not fit the old code, nothing builds and the
/// merge stops, as it would without.
fn without_module(o: &Options, work: &Path, old: &Path, new: &Path, files: &[&Change]) {
    if files.iter().any(|c| [old, new].iter().any(|t| module(t, &c.path).is_some())) {
        return;
    }
    let text = format!("module {}\n\ngo 1.16\n", module_path(new));
    for tree in [new, old] {
        if std::fs::write(tree.join("go.mod"), &text).is_err() {
            return;
        }
    }
    for tree in [new, old] {
        // From before modules, so without the list that Go now wants in it.
        if !tree.join("vendor/modules.txt").exists() {
            let _ = std::fs::remove_dir_all(tree.join("vendor"));
        }
    }
    for tree in [new, old] {
        for _ in 0..5 {
            let Ok(mut c) = go(work, "new") else { return };
            c.args(["mod", "tidy", "-e"]).env("GOFLAGS", "-mod=mod").current_dir(tree);
            let log = work.join("go-tidy.log");
            let _ = wait(c, &log, o.timeout);
            // A project that was renamed since is found under its new name.
            let mut mod_file = std::fs::read_to_string(tree.join("go.mod")).unwrap_or_default();
            let renamed: Vec<String> = renamed(&std::fs::read_to_string(&log).unwrap_or_default()).into_iter().filter(|r| !mod_file.contains(r.as_str())).collect();
            if renamed.is_empty() {
                break;
            }
            for r in renamed {
                mod_file.push_str(&format!("\n{r}\n"));
            }
            if std::fs::write(tree.join("go.mod"), mod_file).is_err() {
                return;
            }
        }
        if old == new {
            return; // Copied onto itself a file is empty.
        }
        if tree == new {
            // The old version keeps these versions, and adds only what the new one dropped.
            for f in ["go.mod", "go.sum"] {
                let _ = std::fs::copy(new.join(f), old.join(f));
            }
        }
    }
}

/// The replace lines for `a@v1.2.0: parsing go.mod: module declares its path as: A but was
/// required as: a`, which stops the search for every other module too.
fn renamed(log: &str) -> Vec<String> {
    let lines: Vec<&str> = log.lines().map(str::trim).collect();
    let mut out: Vec<String> = Vec::new();
    for w in lines.windows(3) {
        let (Some(now), Some(before)) = (w[1].strip_prefix("module declares its path as:"), w[2].strip_prefix("but was required as:")) else { continue };
        let Some(version) = w[0].split_whitespace().find_map(|x| x.trim_end_matches(':').rsplit_once('@').map(|p| p.1)).filter(|v| v.starts_with('v')) else { continue };
        let line = format!("replace {} => {} {version}", before.trim(), now.trim());
        if !out.contains(&line) {
            out.push(line);
        }
    }
    out
}

/// The import path of a project without go.mod: its files import each other by it, or its
/// readme says how to get it.
fn module_path(tree: &Path) -> String {
    let mut votes: BTreeMap<String, usize> = BTreeMap::new();
    let mut others: BTreeSet<String> = BTreeSet::new();
    let word = |c: char| c.is_ascii_alphanumeric() || "._-/".contains(c);
    for e in ignore::WalkBuilder::new(tree).standard_filters(false).build().flatten() {
        let Ok(rel) = e.path().strip_prefix(tree) else { continue };
        let name = e.file_name().to_string_lossy().to_lowercase();
        if !(name.ends_with(".go") || name.starts_with("readme")) || rel.starts_with("vendor") || rel.starts_with("Godeps") || !e.path().is_file() {
            continue;
        }
        let text = std::fs::read_to_string(e.path()).unwrap_or_default();
        if !rel.to_string_lossy().contains('/') && name.ends_with(".go") && !name.ends_with("_test.go") && !text.lines().any(|l| l.starts_with("package main")) {
            // A package cannot import itself. What comes before the package clause is its
            // documentation, which shows how to import it.
            others.extend(text.lines().skip_while(|l| !l.starts_with("package ")).filter(|l| l.starts_with("import") || l.starts_with(['\t', ' '])).filter_map(|l| l.split('"').nth(1)).map(str::to_string));
        }
        for path in text.split(|c| !word(c)) {
            let path = path.trim_end_matches(['.', '/']);
            let parts: Vec<&str> = path.split('/').collect();
            if !parts[0].contains('.') || parts[0].starts_with('.') || parts.len() < 2 || parts.iter().any(|p| p.is_empty()) || ["godoc.org", "travis-ci.org", "goreportcard.com", "coveralls.io", "pkg.go.dev"].contains(&parts[0]) {
                continue;
            }
            // `host/a/b/sub` where sub is a folder with Go files here: host/a/b is this project.
            for n in 2..parts.len() {
                let sub = tree.join(parts[n..].join("/"));
                if std::fs::read_dir(&sub).is_ok_and(|d| d.flatten().any(|f| f.file_name().to_string_lossy().ends_with(".go"))) {
                    *votes.entry(parts[..n].join("/")).or_default() += 10;
                }
            }
            let whole = if ["github.com", "gitlab.com", "bitbucket.org"].contains(&parts[0]) { 3 } else { 2 };
            if parts.len() == whole {
                *votes.entry(path.to_string()).or_default() += if name.starts_with("readme") { 3 } else { 1 };
            }
        }
    }
    votes.into_iter().filter(|v| !others.contains(&v.0)).max_by_key(|v| v.1).map_or("gate.invalid/project".into(), |v| v.0)
}

impl Stage<'_> {
/// One run of the tests, or of `only` some by their names with the package in front.
fn side(&self, tree: &Path, name: &str, only: &[String]) -> Result<Run, String> {
    let Stage { o, work, files, all, how, .. } = *self;
    // None of them stands for all, which here can be only some.
    let is_first = only.is_empty();
    let only = if is_first { self.only } else { only };
    let stage = if all { "all" } else { "near" };
    let mut outs = Vec::new();
    let mut run = Run { side: Side { ended: true, ..Side::default() }, ..Run::default() };
    let s = &mut run.side;
    let mut cut_short = false;
    let modules = packages(tree, files);
    if modules.is_empty() {
        s.tail = "no go.mod: only Go modules are run".into();
    }
    for (i, (dir, (module, packages))) in modules.into_iter().enumerate() {
        let id = format!("go-{stage}-{name}-{}{i}", match how { How::Watch => "", How::Shallow => "shallow-", How::Generate => "made-" });
        let (out, cover, log) = (work.join(&id), work.join(format!("{id}.cover")), work.join(format!("{id}.log")));
        let packages: Vec<String> = packages.into_iter().collect();
        for f in std::fs::read_dir(work).into_iter().flatten().flatten().filter(|f| f.file_name().to_string_lossy().starts_with(&format!("{id}."))) {
            let _ = std::fs::remove_file(f.path());
        }
        let run_these = if only.is_empty() {
            if all { dependents(o, work, tree, name, &dir, &module, &packages) } else { packages.clone() }
        } else {
            // Only what is in this module.
            only.iter().filter_map(|t| split_test(t)).map(|t| t.0).filter(|p| *p == module || p.starts_with(&format!("{module}/"))).map(str::to_string).collect::<BTreeSet<_>>().into_iter().collect()
        };
        if run_these.is_empty() {
            continue;
        }
        let mut c = go(work, name)?;
        c.args(["test", "-json", "-vet=off", "-count=1", "-buildvcs=false", "-p=2", "-covermode=set"])
            .arg(format!("-timeout={}s", o.timeout.as_secs().max(2) - 1))
            .arg(format!("-coverpkg={}", packages.join(",")))
            .arg(format!("-coverprofile={}", cover.display()))
            .arg(format!("-exec='{}'", work.join("goprobe/there").display()))
            .env("GATE_TREE", tree)
            .env("GATE_SEEN", seen(tree)?)
            .args(if only.is_empty() { None } else { Some(format!("-run={}", pattern(only))) })
            .args(if self.skipped(tree).is_empty() || !is_first { None } else { Some(format!("-skip={}", pattern(&self.skipped(tree).iter().cloned().collect::<Vec<_>>()))) })
            .args(run_these)
            .current_dir(tree.join(&dir))
            // Collecting garbage empties the pools of the program at a moment that differs from
            // run to run, and with them what a reused value still holds.
            .env("GOGC", "off")
            .env("GOMEMLIMIT", "400MiB")
            .env("GODEBUG", "randautoseed=0,randseednop=1")
            .env("GATE_SEED", "1")
            .env("GATE_CUT", "4000")
            .env("GATE_GEN", if how == How::Generate { o.generate } else { 0 }.to_string())
            .env("GATE_DEPTH", if how == How::Shallow { "3" } else { "6" })
            .env("GATE_OUT", &out);
        let tail = wait(c, &log, o.timeout + std::time::Duration::from_secs(60))?;
        let text = std::fs::read(&log).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
        let mut crashed = BTreeSet::new();
        let failed_to_build = read_tests(&text, &dir, s, &mut crashed);
        cut_short |= !crashed.is_empty();
        for (dir, package) in crashed {
            let by = ended_by(&text, &package);
            // One that is known to do that runs alone afterwards, and nothing else with it.
            if is_first || !by.as_ref().is_some_and(|t| self.skipped(tree).contains(t)) {
                run.crashed.insert((dir, package));
            }
            run.ends.extend(by);
        }
        if tail.contains("--timeout") || text.contains("panic: test timed out") {
            s.ended = false;
        }
        run.map_race |= text.contains("fatal error: concurrent map");
        run.stale |= failed_to_build.as_ref().is_some_and(|e| e.contains("_test.go:"));
        if s.tests.is_empty() {
            s.tail = failed_to_build.unwrap_or(if text.contains("\"Action\":\"pass\"") { "no test reaches the changed packages".into() } else { tail });
        }
        outs.push(out);
        read_cover(&std::fs::read_to_string(&cover).unwrap_or_default(), &module, &dir, s, |f| std::fs::read_to_string(tree.join(f)).ok());
    }
    if is_first {
        run.side.tests.extend(self.skipped(tree).iter().map(|t| (t.clone(), (false, ENDS.to_string()))));
    }
    run.partial = !run.side.ended || cut_short;
    for out in outs {
        run.read(&out);
    }
    Ok(run)
}

/// Some tests, by their names with the package in front, and some whole packages, without the probe.
fn plain(&self, tree: &Path, name: &str, tests: &BTreeSet<String>, whole: &BTreeSet<(PathBuf, String)>) -> Result<Run, String> {
    let Stage { o, work, files, .. } = *self;
    let mut run = Run { side: Side { ended: true, ..Side::default() }, ..Run::default() };
    let modules: BTreeMap<PathBuf, String> = files.iter().filter_map(|c| module(tree, &c.path)).collect();
    // Package, and its tests to run; no tests: all.
    let mut alone: Vec<((PathBuf, String), BTreeSet<String>)> = Vec::new();
    let mut packages: BTreeMap<(PathBuf, String), BTreeSet<String>> = whole.iter().map(|w| (w.clone(), BTreeSet::new())).collect();
    for t in tests {
        let Some((package, test)) = split_test(t) else { continue };
        let Some(dir) = modules.iter().filter(|(_, m)| package == **m || package.starts_with(&format!("{m}/"))).max_by_key(|(_, m)| m.len()).map(|(d, _)| d.clone()) else { continue };
        if self.skipped(tree).contains(t) {
            alone.push(((dir, package.to_string()), BTreeSet::from([test.to_string()])));
        } else if !whole.contains(&(dir.clone(), package.to_string())) {
            packages.entry((dir, package.to_string())).or_default().insert(test.to_string());
        }
    }
    for (i, ((dir, package), tests)) in packages.into_iter().chain(alone).enumerate() {
        let mut c = go(work, name)?;
        c.args(["test", "-json", "-vet=off", "-count=1", "-buildvcs=false"]).arg(format!("-timeout={}s", o.timeout.as_secs().max(2) - 1));
        if !tests.is_empty() {
            c.arg(format!("-run=^({})$", tests.iter().cloned().collect::<Vec<_>>().join("|")));
        } else if !self.skipped(tree).is_empty() {
            c.arg(format!("-skip={}", pattern(&self.skipped(tree).iter().cloned().collect::<Vec<_>>())));
        }
        c.arg(&package).current_dir(tree.join(&dir));
        let log = work.join(format!("go-plain-{name}-{i}.log"));
        let tail = wait(c, &log, o.timeout + std::time::Duration::from_secs(60))?;
        let text = std::fs::read(&log).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
        let mut crashed = BTreeSet::new();
        read_tests(&text, &dir, &mut run.side, &mut crashed);
        let one = tests.first().map(|t| format!("{package}.{t}")).filter(|t| self.skipped(tree).contains(t));
        match one {
            Some(t) if !crashed.is_empty() => _ = run.side.tests.insert(t, (false, last_words(&text))),
            _ => run.crashed.extend(crashed),
        }
        if tail.contains("--timeout") || text.contains("panic: test timed out") {
            run.side.ended = false;
        }
    }
    Ok(run)
}

}

/// Runs the packages of these test files three times, without the probe.
pub fn alone(o: &Options, work: &Path, tree: &Path, files: &[&Change]) -> Result<Vec<Side>, String> {
    without_module(o, work, tree, tree, files);
    let trees = super::alone::three(tree)?;
    // One after the other: Go tests often listen on a fixed port.
    trees.iter().enumerate().map(|(i, t)| packages_of(o, work, t, &format!("alone{i}"), files)).collect()
}

/// Runs the tests of two versions, each with its own files, and says which passed.
pub fn counted(o: &Options, work: &Path, versions: [(&Path, &[&Change]); 2]) -> Result<[Side; 2], String> {
    without_module(o, work, versions[0].0, versions[1].0, versions[1].1);
    let one = |i: usize| {
        let mut s = packages_of(o, work, versions[i].0, &format!("counted{i}"), versions[i].1)?;
        s.checks = s.tests.iter().filter(|t| t.1.0).map(|t| (t.0.clone(), 0)).collect();
        Ok::<_, String>(s)
    };
    Ok([one(0)?, one(1)?])
}

/// Runs the packages of these test files.
fn packages_of(o: &Options, work: &Path, tree: &Path, name: &str, files: &[&Change]) -> Result<Side, String> {
    let mut modules: BTreeMap<PathBuf, BTreeSet<String>> = BTreeMap::new();
    for f in files {
        let (dir, _) = module(tree, &f.path).ok_or_else(|| format!("{} is in no Go module", f.path))?;
        let package = Path::new(&f.path).parent().and_then(|p| p.strip_prefix(&dir).ok()).unwrap_or(Path::new(""));
        modules.entry(dir).or_default().insert(format!("./{}", package.display()));
    }
    let mut s = Side { ended: true, ..Side::default() };
    for (i, (dir, packages)) in modules.iter().enumerate() {
        let mut c = go(work, name)?;
        c.args(["test", "-json", "-vet=off", "-count=1", "-buildvcs=false"]).arg(format!("-timeout={}s", o.timeout.as_secs().max(2) - 1)).args(packages).current_dir(tree.join(dir));
        let log = work.join(format!("go-alone-{name}-{i}.log"));
        let tail = wait(c, &log, o.timeout + std::time::Duration::from_secs(60))?;
        let text = std::fs::read(&log).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
        let mut crashed = BTreeSet::new();
        let complaint = read_tests(&text, dir, &mut s, &mut crashed);
        // A package can fail without a test that does: it does not build, or it exits.
        let failed = text.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).any(|v| v["Action"] == "fail" && v["Test"].is_null());
        if tail.contains("--timeout") || text.contains("panic: test timed out") || failed && s.tests.values().all(|t| t.0) {
            s.ended = false;
        }
        s.tail = complaint.unwrap_or(tail);
    }
    s.passes = s.tests.values().filter(|t| t.0).count();
    Ok(s)
}

/// Matches the test functions of these tests.
fn pattern(tests: &[String]) -> String {
    let names: BTreeSet<&str> = tests.iter().filter_map(|t| split_test(t)).map(|t| t.1).collect();
    format!("^({})$", names.into_iter().collect::<Vec<_>>().join("|"))
}

/// `example.com/a/b.TestX/case 1.5` is TestX of package example.com/a/b.
pub fn split_test(t: &str) -> Option<(&str, &str)> {
    let at = ["Test", "Example", "Fuzz", "Benchmark"].iter().filter_map(|w| t.find(&format!(".{w}"))).min()?;
    Some((&t[..at], t[at + 1..].split('/').next().unwrap_or_default()))
}

/// The go command with an environment that is the same for every run.
fn go(work: &Path, name: &str) -> Result<Command, String> {
    let home = work.join(format!("home-{name}"));
    std::fs::create_dir_all(&home).map_err(|e| e.to_string())?;
    let mut c = Command::new("go");
    c.env_clear()
        .envs(std::env::vars_os().filter(|(k, _)| {
            let k = k.to_string_lossy();
            k.starts_with("GO") || k.starts_with("CGO") || ["PATH", "LANG", "TMPDIR", "CC", "HTTPS_PROXY", "HTTP_PROXY", "NO_PROXY", "SSL_CERT_FILE"].contains(&k.as_ref())
        }))
        .envs(caches())
        .env("HOME", &home);
    Ok(c)
}

/// Where Go keeps its build and module caches, asked before HOME is changed.
fn caches() -> &'static HashMap<String, String> {
    static CACHES: std::sync::OnceLock<HashMap<String, String>> = std::sync::OnceLock::new();
    CACHES.get_or_init(|| {
        let names = ["GOCACHE", "GOMODCACHE", "GOPATH", "GOPROXY", "GOFLAGS", "GONOSUMDB", "GONOSUMCHECK", "GOSUMDB", "GOPRIVATE"];
        let out = Command::new("go").arg("env").arg("-json").args(names).current_dir(std::env::temp_dir()).output();
        let v: Value = out.ok().and_then(|o| serde_json::from_slice(&o.stdout).ok()).unwrap_or_default();
        v.as_object().into_iter().flatten().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).filter(|(_, v)| !v.is_empty()).collect()
    })
}

/// Reads `go test -json`; gives back the first complaint of the compiler, if any.
/// Notes the packages whose tests a crash cut short.
fn read_tests(text: &str, dir: &Path, s: &mut Side, crashed: &mut BTreeSet<(PathBuf, String)>) -> Option<String> {
    let mut complaint = None;
    let mut said: HashMap<String, String> = HashMap::new();
    // Packages with tests that ran, and those that said FAIL themselves at the end.
    let mut started: BTreeSet<String> = BTreeSet::new();
    let mut ended: BTreeSet<String> = BTreeSet::new();
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            if complaint.is_none() && line.contains(".go:") {
                complaint = Some(line.trim().to_string());
            }
            continue;
        };
        let output = v["Output"].as_str().unwrap_or("").trim();
        if v["Action"] == "build-output" && complaint.is_none() && output.contains(".go:") {
            complaint = Some(output.to_string());
        }
        let package = v["Package"].as_str().unwrap_or("");
        if output == "FAIL" {
            ended.insert(package.to_string());
        }
        let Some(test) = v["Test"].as_str() else {
            // A crash or an exit leaves that word out.
            if v["Action"] == "fail" && started.contains(package) && !ended.contains(package) {
                crashed.insert((dir.to_path_buf(), package.to_string()));
            }
            continue;
        };
        started.insert(package.to_string());
        let name = format!("{package}.{test}");
        match v["Action"].as_str() {
            Some("output") if output.contains(".go:") && !said.contains_key(&name) => {
                said.insert(name, output.chars().take(200).collect());
            }
            Some("pass") => {
                s.tests.insert(name, (true, String::new()));
            }
            Some("fail") => {
                let why = said.remove(&name).unwrap_or_default();
                s.tests.insert(name, (false, why));
            }
            _ => {}
        }
    }
    complaint
}

const ENDS: &str = "ends the process of the tests";

/// Why the process of some tests ended.
fn last_words(text: &str) -> String {
    let said = text.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).filter_map(|v| v["Output"].as_str().map(|o| o.trim().to_string())).find(|o| o.starts_with("panic: ") || o.starts_with("fatal error: "));
    said.map_or(ENDS.to_string(), |s| format!("{ENDS}: {s}"))
}

/// Whether two names are of one test or its parts.
fn same_test(a: &str, b: &str) -> bool {
    split_test(a) == split_test(b)
}

/// The test that ended the process of a package's tests: the one whose code panicked, else the
/// only one that was running.
fn ended_by(text: &str, package: &str) -> Option<String> {
    let events: Vec<Value> = text.lines().filter_map(|l| serde_json::from_str(l).ok()).filter(|v: &Value| v["Package"] == package).collect();
    let said: Vec<&str> = events.iter().filter_map(|v| v["Output"].as_str()).collect();
    if said.iter().any(|o| o.starts_with("panic: test timed out")) {
        return None;
    }
    // The first goroutine shown is the one that failed.
    let of_test = |o: &&str| {
        let rest = o.trim_start_matches("created by ").rsplit('/').next()?.split_once('.')?.1;
        let name: String = rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
        (!o.starts_with('\t') && ["Test", "Example", "Fuzz"].iter().any(|w| name.starts_with(w))).then_some(name)
    };
    let at = said.iter().position(|o| o.starts_with("panic: ") || o.starts_with("fatal error: "));
    let known = |name: &String| events.iter().any(|v| v["Test"] == name.as_str());
    let named = at.and_then(|i| said[i..].iter().skip_while(|o| !o.starts_with("goroutine ")).skip(1).take_while(|o| !o.trim().is_empty() && !o.starts_with("goroutine ")).find_map(of_test)).filter(known);
    let mut running: BTreeSet<&str> = BTreeSet::new();
    for v in &events {
        let Some(t) = v["Test"].as_str().filter(|t| !t.contains('/')) else { continue };
        match v["Action"].as_str() {
            Some("run" | "cont") => _ = running.insert(t),
            Some("pass" | "skip" | "pause") => _ = running.remove(t),
            _ => {}
        }
    }
    named.or_else(|| (running.len() == 1).then(|| running.first().map(|t| t.to_string()))?).map(|t| format!("{package}.{t}"))
}

/// Reads a cover profile: `path/file.go:3.20,5.2 2 1` is a block of code and whether it ran. Each
/// package's tests say it again for all blocks. `source` gives the text of a file as it was
/// compiled.
fn read_cover(text: &str, module: &str, dir: &Path, s: &mut Side, source: impl Fn(&str) -> Option<String>) {
    let mut texts: HashMap<String, Option<Vec<String>>> = HashMap::new();
    let mut blocks: BTreeMap<(&str, &str), bool> = BTreeMap::new();
    for l in text.lines().skip(1) {
        let Some((file, rest)) = l.rsplit_once(':') else { continue };
        let Some(at) = rest.split(' ').next() else { continue };
        *blocks.entry((file, at)).or_default() |= !rest.ends_with(" 0");
    }
    // One that is all on a line, beside others there, that did not run (`if a { return b }`).
    let mut never: Vec<(String, usize)> = Vec::new();
    for ((file, at), ran) in blocks {
        let Some(rel) = file.strip_prefix(module).map(|f| f.trim_start_matches('/')) else { continue };
        let mut it = at.split(',');
        let mut place = || it.next().and_then(|p| p.split_once('.')).and_then(|(l, c)| Some((l.parse::<usize>().ok()?, c.parse::<usize>().ok()?)));
        let (Some((from, _)), Some((to, column))) = (place(), place()) else { continue };
        let file = dir.join(rel).display().to_string();
        let text = texts.entry(file.clone()).or_insert_with(|| source(&file).map(|t| t.lines().map(str::to_string).collect()));
        // Up to where the block ends, its last line is often only its brace, which the next
        // block shares. In `if x {` it is the condition, which runs with this block.
        let brace = text.as_ref().and_then(|t| t.get(to - 1)?.get(..column - 1)).is_none_or(|t| matches!(t.trim(), "" | "}"));
        let lines = from..=if brace { to.saturating_sub(1).max(from) } else { to };
        s.code.entry(file.clone()).or_default().extend(lines.clone());
        if from == to && !ran {
            never.push((file.clone(), from));
        }
        let hit = s.ran.entry(file).or_default();
        if ran {
            hit.extend(lines);
        }
    }
    for (file, line) in never {
        s.ran.entry(file).or_default().remove(&line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_test_that_ended_the_process_is_found() {
        let line = |action: &str, test: &str, output: &str| format!("{}\n", serde_json::json!({ "Action": action, "Package": "a/b", "Test": test, "Output": output }));
        let start = line("run", "TestA", "") + &line("pause", "TestA", "") + &line("run", "TestB", "") + &line("run", "TestB/x", "");
        let by = |rest: String| ended_by(&(start.clone() + &rest), "a/b");
        // Only TestB was running.
        assert_eq!(by(String::new()).as_deref(), Some("a/b.TestB"));
        // A goroutine that TestA left behind.
        let panic = ["panic: no\n", "\n", "goroutine 9 [running]:\n", "a/b.F()\n", "\t/a/b.go:3 +0x1\n", "created by a/b.TestA.func1 in goroutine 7\n"].map(|o| line("output", "TestB", o)).concat();
        assert_eq!(by(panic).as_deref(), Some("a/b.TestA"));
        // Two at once, and nothing says which.
        assert_eq!(by(line("cont", "TestA", "")), None);
        assert_eq!(by(line("output", "TestB", "panic: test timed out after 1m0s\n")), None);
    }

    #[test]
    fn reads_tests_and_the_lines_that_ran() {
        let mut s = Side::default();
        let log = "{\"Action\":\"output\",\"Package\":\"a\",\"Test\":\"TestB\",\"Output\":\"    a_test.go:9: got 2\\n\"}\n{\"Action\":\"pass\",\"Package\":\"a\",\"Test\":\"TestA\"}\n{\"Action\":\"fail\",\"Package\":\"a\",\"Test\":\"TestB\"}\n";
        let mut crashed = BTreeSet::new();
        assert_eq!(read_tests(log, Path::new(""), &mut s, &mut crashed), None);
        assert!(crashed.is_empty());
        assert_eq!(s.tests["a.TestA"], (true, String::new()));
        assert_eq!(s.tests["a.TestB"], (false, "a_test.go:9: got 2".to_string()));
        assert_eq!(read_tests("# a\n./a.go:3:1: undefined: x\n", Path::new(""), &mut s, &mut crashed).as_deref(), Some("./a.go:3:1: undefined: x"));
        read_cover("mode: set\nexample.com/a/b/c.go:3.20,5.2 2 1\nexample.com/a/b/c.go:7.2,9.3 1 0\n", "example.com/a", Path::new("x"), &mut s, |_| None);
        assert_eq!(s.ran["x/b/c.go"].iter().copied().collect::<Vec<_>>(), [3, 4]);
        // Line 1 has a block of its own that never ran; line 2 ran in the second package's tests.
        let mut one = Side::default();
        read_cover("mode: set\na/c.go:1.2,1.9 1 1\na/c.go:1.10,1.20 1 0\na/c.go:2.2,2.9 1 0\na/c.go:2.2,2.9 1 1\n", "a", Path::new(""), &mut one, |_| None);
        assert_eq!(one.ran["c.go"].iter().copied().collect::<Vec<_>>(), [2]);
        assert!(s.code["x/b/c.go"].contains(&8));
        let log = "{\"Action\":\"output\",\"Package\":\"a\",\"Test\":\"TestC\",\"Output\":\"fatal error: stack overflow\\n\"}\n{\"Action\":\"fail\",\"Package\":\"a\",\"Test\":\"TestC\"}\n{\"Action\":\"fail\",\"Package\":\"a\"}\n";
        read_tests(log, Path::new("m"), &mut s, &mut crashed);
        assert_eq!(crashed, BTreeSet::from([(PathBuf::from("m"), "a".to_string())]));
    }

    #[test]
    fn a_condition_at_the_end_of_a_block_has_to_run() {
        let text = "package c\n\nfunc F(a int) int {\n\tb := a\n\tif b > 10 {\n\t\treturn 1\n\t} else if b > 9 {\n\t\treturn 2\n\t}\n\treturn b\n}\n";
        let cover = "mode: set\nm/c.go:4.2,5.12 2 1\nm/c.go:6.3,7.1 1 1\nm/c.go:7.9,7.18 1 0\nm/c.go:8.3,9.1 1 0\nm/c.go:10.2,10.10 1 0\n";
        let mut s = Side::default();
        read_cover(cover, "m", Path::new(""), &mut s, |f| (f == "c.go").then(|| text.to_string()));
        assert_eq!(s.code["c.go"], BTreeSet::from([4, 5, 6, 7, 8, 10]));
        assert_eq!(s.ran["c.go"], BTreeSet::from([4, 5, 6]));
    }

    #[test]
    fn only_packages_that_reach_the_change_are_run() {
        let list = "m/a|fmt\nm/a.test|fmt|m/a [m/a.test]|os\nm/b.test|m/c|os\nm/c.test|m/a|fmt\n";
        assert_eq!(reaching(list, &BTreeSet::from(["m/a".to_string()])), ["m/a", "m/c"]);
    }

    #[test]
    fn a_long_answer_is_shown_where_it_differs() {
        let long = "x".repeat(500);
        assert_eq!(excerpt(&format!("{long}old"), Some(&format!("{long}new"))), format!("...{}old", "x".repeat(25)));
        assert_eq!(excerpt("old", Some("new")), "old");
        assert_eq!(excerpt(&long, None).len(), 400);
    }

    #[test]
    fn follows_a_renamed_module() {
        let log = "go: found x in x v1\ngo: m/x imports\n\tb.c/D: b.c/D@v1.10.2: parsing go.mod:\n\tmodule declares its path as: b.c/d\n\t        but was required as: b.c/D\n";
        assert_eq!(renamed(log), ["replace b.c/D => b.c/d v1.10.2"]);
    }

    #[test]
    fn splits_a_test_name_after_its_package() {
        assert_eq!(split_test("example.com/a/b.TestX/case 1.5"), Some(("example.com/a/b", "TestX")));
        assert_eq!(split_test("gopkg.in/yaml.v3.ExampleNode"), Some(("gopkg.in/yaml.v3", "ExampleNode")));
    }

    #[test]
    fn a_test_of_something_new_is_taken_out_of_the_old_version() {
        let text = "package a\n\nimport \"fmt\"\nimport (\n\tx \"os\"\n)\n\nfunc TestNew(t *T) {\n\tNew()\n}\n\nvar one = New\n\nfunc TestOld(t *T) {\n}\n";
        let out = take_out(text, &[(9, false), (12, false), (3, true), (5, true)]);
        assert_eq!(out, "package a\n\nimport _ \"fmt\"\nimport (\n _ \"os\"\n)\n\n\n\n\n\n\n\nfunc TestOld(t *T) {\n}\n");
    }

    #[test]
    fn finds_the_path_of_a_project_without_a_module() {
        let dir = super::super::trees::Temp::new().unwrap();
        let t = dir.path();
        std::fs::create_dir(t.join("sub")).unwrap();
        std::fs::write(t.join("sub/s.go"), "package sub\n").unwrap();
        std::fs::write(t.join("a.go"), "package a\nimport (\n\"github.com/x/other\"\n\"github.com/me/a/sub\"\n)\n").unwrap();
        assert_eq!(module_path(t), "github.com/me/a");
        std::fs::remove_file(t.join("a.go")).unwrap();
        std::fs::write(t.join("README.md"), "    go get github.com/me/b\n").unwrap();
        assert_eq!(module_path(t), "github.com/me/b");
        std::fs::write(t.join("README.md"), "github.com/x/fast github.com/x/fast github.com/me/b").unwrap();
        std::fs::write(t.join("b.go"), "/*\n\timport \"github.com/me/b\"\n*/\npackage b\nimport \"github.com/x/fast\"\n").unwrap();
        assert_eq!(module_path(t), "github.com/me/b");
    }

    fn recorded(lines: &[&str]) -> Run {
        let mut r = Run::default();
        for l in lines {
            r.add(&serde_json::from_str(l).unwrap());
        }
        r
    }

    fn change(function: &str) -> Change {
        let f = super::super::classify::Function { name: function.into(), old: Some((1, 2)), new: Some((1, 2)), changed: true };
        Change { path: "a.go".into(), kind: super::super::classify::Kind::Code(crate::syntax::Language::Go), functions: vec![f], ..Change::default() }
    }

    /// The kinds of reasons, with the old version run twice and later runs of both.
    fn judged(old: &[&str], again: &[&str], new: &[&str], more: &[(&[&str], &[&str])], c: &Change) -> Vec<&'static str> {
        let o = Options::new(PathBuf::new());
        let files = [c];
        let stage = Stage { o: &o, work: Path::new(""), files: &files, all: false, how: How::Watch, only: &[], skip: Default::default() };
        let (a, a2, b) = (recorded(old), recorded(again), recorded(new));
        let cut = Cut::of(&[&a, &a2, &b]);
        let mut runs = Runs { old: stage.compared(&a, &cut), again: stage.compared(&a2, &cut), new: stage.compared(&b, &cut), ..Runs::default() };
        let mut olds = vec![a, a2];
        for (x, y) in more {
            let (x, y) = (recorded(x), recorded(y));
            runs.more.push((0, stage.compared(&x, &cut), stage.compared(&y, &cut)));
            olds.push(x);
        }
        forget_shared_state(&mut runs, &olds, &b, &files);
        point_out(&mut runs);
        super::super::compare::judge(&files, &runs).0.into_iter().map(|r| r.kind).filter(|k| !matches!(*k, "not-run" | "not-compared")).collect()
    }

    const X: &str = r#"{"fn":"a.go::F","k":"1","in":"i","v":"x","out":"X","src":"real"}"#;
    const Y: &str = r#"{"fn":"a.go::F","k":"1","in":"i","v":"y","out":"Y","src":"real"}"#;

    #[test]
    fn compares_all_answers_to_an_input() {
        let c = change("G");
        // The order of the calls is no difference, a missing answer is one.
        assert!(judged(&[X, Y], &[Y, X], &[Y, X], &[], &c).is_empty());
        assert_eq!(judged(&[X, Y], &[X, Y], &[X], &[], &c), ["answer"]);
        // Unless the probe stopped recording early: then it is not known.
        assert!(judged(&[X, Y], &[X, Y], &[X, r#"{"fn":"a.go::F","off":"real"}"#], &[], &c).is_empty());
        assert_eq!(judged(&[X], &[X], &[Y, r#"{"fn":"a.go::F","off":"real"}"#], &[], &c), ["answer"]);
        // Nor can a later run that stopped early show that the old version moves.
        assert_eq!(judged(&[X], &[X], &[Y], &[(&[X, Y, r#"{"fn":"a.go::F","off":"real"}"#], &[Y])], &c), ["answer"]);
    }

    #[test]
    fn a_run_that_was_cut_short_is_no_evidence() {
        let c = change("G");
        let o = Options::new(PathBuf::new());
        let files = [&c];
        let stage = Stage { o: &o, work: Path::new(""), files: &files, all: false, how: How::Watch, only: &[], skip: Default::default() };
        let run = |partial| Run { partial, side: Side { ended: true, ..Side::default() }, ..recorded(&[X]) };
        let finished = |runs: [Run; 3]| stage.compare(runs, &[], Path::new(""), Path::new("")).unwrap().finished();
        assert!(finished([run(false), run(false), run(false)]));
        assert!(!finished([run(true), run(false), run(false)]));
        assert!(!finished([run(false), run(false), run(true)]));
    }

    #[test]
    fn an_import_that_changes_has_run_when_all_its_uses_have() {
        let old = "// Doc\npackage a\n\nimport (\n\t\"fmt\"\n\t\"x.y/rand/v2\"\n)\n\nfunc F() {\n\trand.A()\n}\nfunc G() {\n\tfmt.B(brand.C)\n\tfmt.D(rand.E)\n}\n";
        let new = old.replace("x.y/rand/v2", "math/rand");
        assert_eq!(imports(old).into_iter().map(|i| (i.0, i.1.unwrap())).collect::<Vec<_>>(), [(5, "fmt".to_string()), (6, "rand".to_string())]);
        let run = |ran: &[usize], new: &str| {
            let mut s = Side { code: HashMap::from([("a.go".to_string(), BTreeSet::from([10, 13, 14]))]), ran: HashMap::from([("a.go".to_string(), ran.iter().copied().collect())]), ..Side::default() };
            run_imports(&mut s, "a.go", new, old);
            (s.code["a.go"].contains(&6), s.ran["a.go"].contains(&6))
        };
        assert_eq!(run(&[10, 14], &new), (true, true));
        assert_eq!(run(&[10, 13], &new), (true, false));
        assert_eq!(run(&[10, 13, 14], old), (false, false));
        assert_eq!(run(&[10, 13, 14], &old.replace("\"x.y", "_ \"x.y")), (true, false));
    }

    #[test]
    fn state_shared_by_goroutines_is_noise_only_when_the_old_version_shows_it() {
        let state = |k: &str, v: &str| format!(r#"{{"fn":"a.go::F","k":"{k}","in":"i","v":"{v}","out":"","src":"real","rv":"r","shared":true}}"#);
        let (one, two, moved, still) = (state("1", "p"), state("1", "q"), state("2", "m"), state("2", "n"));
        let g = change("G");
        // Input 2 moves in the old version, so the state after input 1 is not compared either.
        assert!(judged(&[&one, &moved], &[&one, &still], &[&two, &moved], &[], &g).is_empty());
        // Without that, or in a changed function, it is a difference.
        assert_eq!(judged(&[&one, &moved], &[&one, &moved], &[&two, &moved], &[], &g), ["answer"]);
        assert!(!judged(&[&one, &moved], &[&one, &still], &[&two, &moved], &[], &change("F")).is_empty());
    }
}
