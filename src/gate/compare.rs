//! Joins what the probes recorded in the two versions and says what stops the merge. A record
//! is one call: function, input, answer. The old version runs twice, and an input it answers
//! differently by itself (a clock, a random number, an address) says nothing about the change.
//! Two runs can agree by luck, so `settle` runs what differed again before it is reported.
//!
//! Only the old version can clear a difference, by being seen to differ from itself. When the
//! new version alone is unsteady, the change may have made it so, and it stops as `unsteady`.
//! What was cleared is never counted as the same.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use serde_json::Value;

use super::classify::Change;
use super::{Evidence, Reason};

#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    pub input: String,
    /// Every answer this input got in the run, by the hash of the whole answer: a function with
    /// state behind it (a cache, a pool) gives several. What is shown may be cut.
    pub answers: BTreeMap<String, String>,
    pub source: Source,
    /// The state of the shared random numbers before the call, when the call drew some.
    pub random: String,
    pub test: String,
    /// Lines that only this call, made by the gate, has run.
    pub ran: Vec<(String, usize)>,
    /// Whether it came with a test that a model wrote.
    pub written: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Source {
    Real,
    Generated,
    /// Put together by the gate from values seen elsewhere and from type hints.
    Made,
    /// Not a call: what a module defines (a constant, a signature).
    Definition,
}

/// One run of the tests in one version.
#[derive(Debug, Clone, Default)]
pub struct Side {
    /// Function, then input hash.
    pub records: BTreeMap<String, HashMap<String, Record>>,
    /// The names a module only imports, and whether from outside the project.
    pub imports: BTreeMap<String, bool>,
    /// Definitions whose value is not wholly in the record.
    pub cut: BTreeSet<String>,
    /// Test name: whether it passed, and why not.
    pub tests: BTreeMap<String, (bool, String)>,
    /// The lines that ran and the lines that can run, per file.
    pub ran: HashMap<String, BTreeSet<usize>>,
    pub code: HashMap<String, BTreeSet<usize>>,
    /// The tests that passed and how much each checked, when that was asked for.
    pub checks: BTreeMap<String, usize>,
    /// The parts of changed lines that run or not by themselves (`b` in `a or b`), numbered from
    /// `PART` on in the two above, with a hash of the function and the code each is in.
    pub parts: HashMap<String, BTreeMap<usize, String>>,
    /// Whether the run came to its end.
    pub ended: bool,
    /// The end of its output, to say why nothing ran.
    pub tail: String,
    /// How many times a test itself passed; a skipped one does not.
    pub passes: usize,
    /// The tests this run was to run, in order.
    pub collected: Vec<String>,
    /// A pass that only looks which tests reach what: a test (or what several tests share, the
    /// start of their names), the changed functions it entered, and the changed files.
    pub reach: Vec<(String, BTreeSet<String>, BTreeSet<String>)>,
    /// A changed file, and the test or test file that loaded it first.
    pub loads: BTreeMap<String, String>,
    /// Why the gate could make no call of a changed function.
    pub no_call: BTreeMap<String, String>,
}

const PART: usize = 1_000_000;

#[derive(Debug, Clone, Default)]
pub struct Runs {
    pub old: Side,
    pub again: Side,
    pub new: Side,
    /// All tests once in the old and the new version, when only some of them were needed above,
    /// and the tests that were.
    pub all: Option<Box<(Side, Side)>>,
    pub needed: Vec<String>,
    /// Later runs of what differed, old and new. Those with one number ran the same tests;
    /// 0 is what the first runs ran.
    pub more: Vec<(usize, Side, Side)>,
    /// Changed test files that do not load with the old version, and why. There the old version
    /// runs them as they were.
    pub as_before: Vec<(String, String)>,
}

/// What the later runs say about a difference, the most certain first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Fate {
    Repeats,
    /// Not run again, or not seen again.
    Open,
    /// The old version is steady and the new one is not, or the difference did not come back.
    Sometimes,
    /// The old version differs from itself.
    Noise,
}

impl Runs {
    pub fn finished(&self) -> bool {
        self.old.ended && self.again.ended && self.new.ended
    }

    /// `get` finds the answer in a run, if it has one.
    fn fate<'a, T: PartialEq + 'a>(&'a self, get: impl Fn(&'a Side) -> Option<T>) -> Fate {
        let mut old = vec![(0, get(&self.old)), (0, get(&self.again))];
        let mut new = vec![(0, get(&self.new))];
        for (n, a, b) in &self.more {
            old.push((*n, get(a)));
            new.push((*n, get(b)));
        }
        // Compared within runs of the same tests only: a test can go another way when it runs alone.
        let varies = |runs: &[(usize, Option<T>)]| runs.iter().enumerate().any(|(i, x)| x.1.is_some() && runs[..i].iter().any(|y| x.0 == y.0 && y.1.is_some() && x.1 != y.1));
        let again: Vec<_> = old[2..].iter().zip(&new[1..]).filter(|(a, b)| a.1.is_some() && b.1.is_some()).collect();
        if varies(&old) {
            Fate::Noise
        } else if varies(&new) || again.iter().any(|(a, b)| a.1 == b.1) {
            Fate::Sometimes
        } else if again.is_empty() && !self.more.is_empty() && old[1..].iter().all(|a| a.1.is_none()) {
            // Not even the old version comes to this input twice (a counter, a goroutine's turn).
            Fate::Sometimes
        } else if again.is_empty() {
            Fate::Open
        } else {
            Fate::Repeats
        }
    }

    /// Whether a test is in a file that the old version runs as it was.
    fn is_as_before(&self, test: &str) -> bool {
        self.as_before.iter().any(|(f, _)| test.strip_prefix(f.as_str()).is_some_and(|rest| rest.starts_with("::")))
    }

    fn fate_of(&self, name: &str, key: &str) -> Fate {
        self.fate(|s| Some(&s.records.get(name)?.get(key)?.answers))
    }

    /// Whether an input that got the same answers in the first runs got them every time.
    pub fn steady(&self, name: &str, key: &str) -> bool {
        let get = |s: &Side| s.records.get(name).and_then(|r| r.get(key)).map(|r| r.answers.clone());
        let same = |a: &Side, b: &Side| matches!((get(a), get(b)), (Some(a), Some(b)) if a == b);
        same(&self.old, &self.again) && self.more.iter().all(|(_, a, b)| get(a).is_none() || get(b).is_none() || same(a, b)) && self.fate_of(name, key) != Fate::Noise
    }

    /// The inputs of each function that differ, the clearest first.
    fn differing(&self) -> BTreeMap<&String, Vec<(Fate, &String, &Record, &Record)>> {
        let mut all = BTreeMap::new();
        for (name, a) in &self.old.records {
            let Some(b) = self.new.records.get(name) else { continue };
            let mut of: Vec<_> = a.iter().filter_map(|(k, x)| Some((k, x, b.get(k)?))).filter(|(_, x, y)| x.differs(y)).map(|(k, x, y)| (self.fate_of(name, k), k, x, y)).collect();
            of.sort_by_key(|(fate, k, x, _)| (*fate, x.source, x.input.len(), *k));
            if !of.is_empty() {
                all.insert(name, of);
            }
        }
        all
    }

    fn differing_tests(&self) -> Vec<(Fate, &String)> {
        let outcome = |s: &Side, t: &str| s.tests.get(t).map(|t| t.0);
        self.new.tests.keys().filter(|t| self.old.tests.contains_key(*t)).filter(|t| outcome(&self.old, t) != outcome(&self.new, t) || self.more.iter().any(|(_, a, b)| outcome(a, t).is_some() && outcome(b, t).is_some() && outcome(a, t) != outcome(b, t))).map(|t| (self.fate(|s| outcome(s, t)), t)).collect()
    }

    /// Runs what differed again until each difference has come back or turned out to be noise.
    /// `run` gets the tests that showed them, none when the probe does not say which, and gives
    /// back pairs of runs, old and new, and whether they ran the same tests as the first runs.
    pub fn settle(&mut self, rounds: usize, mut run: impl FnMut(&[String]) -> Result<(bool, Vec<(Side, Side)>), String>) {
        let mut tried: BTreeSet<(String, String)> = BTreeSet::new();
        for round in 1..=rounds {
            let mut tests = BTreeSet::new();
            let mut unnamed = false;
            for (name, inputs) in self.differing() {
                // One that came back is enough to stop on, and is the one that is shown.
                if inputs[0].0 == Fate::Repeats {
                    continue;
                }
                let open: Vec<_> = inputs.iter().filter(|(fate, k, x, _)| x.source != Source::Definition && (*fate == Fate::Sometimes || *fate == Fate::Open && !tried.contains(&(name.clone(), k.to_string())))).take(3).collect();
                for (_, k, x, _) in open {
                    tried.insert((name.clone(), k.to_string()));
                    if x.test.is_empty() { unnamed = true } else { _ = tests.insert(x.test.clone()) }
                }
            }
            tests.extend(self.differing_tests().into_iter().filter(|t| matches!(t.0, Fate::Open | Fate::Sometimes)).map(|t| t.1.clone()));
            let tests: Vec<String> = tests.into_iter().take(40).collect();
            if tests.is_empty() && !unnamed {
                return;
            }
            let Ok((same, pairs)) = run(&tests) else { return };
            self.more.extend(pairs.into_iter().map(|(a, b)| (if same { 0 } else { round }, a, b)));
        }
    }
}

impl Record {
    /// Other random numbers are another input: whoever drew more or fewer of them before is
    /// where the difference is.
    fn differs(&self, new: &Record) -> bool {
        // A call the gate made up that was no good to begin with.
        let bad = self.source == Source::Made && ["raises TypeError(", "raises AttributeError("].iter().any(|r| self.shown().starts_with(r));
        !bad && self.answers != new.answers && (self.random.is_empty() || new.random.is_empty() || self.random == new.random)
    }

    fn shown(&self) -> &str {
        self.answers.values().next().map_or("", String::as_str)
    }

    /// An answer that `other` does not have.
    fn unlike<'a>(&'a self, other: &Record) -> &'a str {
        self.answers.iter().find(|(k, _)| !other.answers.contains_key(*k)).map_or(self.shown(), |(_, out)| out)
    }
}

impl Side {
    pub fn passed_calls(&self) -> usize {
        self.passes
    }

    /// The tests that were to run and came to no end.
    pub fn unfinished<'a>(&'a self, of: &'a [String]) -> impl Iterator<Item = &'a String> {
        of.iter().filter(|t| !self.tests.contains_key(*t))
    }

    /// Adds the probe's files `<prefix>.<pid>`, one JSON object per line. A line cut short by
    /// a killed run is skipped.
    pub fn read(&mut self, prefix: &Path) {
        let (Some(dir), Some(name)) = (prefix.parent(), prefix.file_name().map(|n| format!("{}.", n.to_string_lossy()))) else { return };
        let mut files: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(&name))).collect();
        files.sort();
        for f in files {
            let bytes = std::fs::read(&f).unwrap_or_default();
            for line in String::from_utf8_lossy(&bytes).lines() {
                if let Ok(v) = serde_json::from_str::<Value>(line) {
                    self.add(&v);
                }
            }
        }
    }

    pub fn add(&mut self, v: &Value) {
        let s = |k: &str| v[k].as_str().unwrap_or_default().to_string();
        if let Some(f) = v["fn"].as_str() {
            let source = match v["src"].as_str() {
                Some("gen") => Source::Generated,
                Some("made") => Source::Made,
                Some("def") => Source::Definition,
                _ => Source::Real,
            };
            if v["cut"] == true {
                self.cut.insert(f.to_string());
            }
            if let Some(from @ 1..) = v["imp"].as_u64() {
                self.imports.insert(f.to_string(), from == 2);
            }
            // A real call wins over a generated one.
            let of = self.records.entry(f.to_string()).or_default();
            let r = Record { input: s("in"), answers: BTreeMap::from([(s("v"), s("out"))]), source, random: s("s"), test: s("t"), ran: v["ran"].as_array().into_iter().flatten().filter_map(|x| Some((x[0].as_str()?.to_string(), x[1].as_u64()? as usize))).collect(), written: false };
            match of.get_mut(v["k"].as_str().unwrap_or_default()) {
                Some(have) if have.source < source => {}
                Some(have) if have.source == source => {
                    have.answers.extend(r.answers);
                    have.ran.extend(r.ran);
                }
                _ => {
                    of.insert(s("k"), r);
                }
            }
        } else if let Some(t) = v["test"].as_str() {
            let passed = v["outcome"] != "failed";
            self.passes += usize::from(v["outcome"] == "passed" && v["when"] != "collect");
            let e = self.tests.entry(t.to_string()).or_insert((true, String::new()));
            if !passed {
                *e = (false, s("why"));
            }
        } else if let Some(t) = v["checks"].as_str() {
            self.checks.insert(t.to_string(), v["n"].as_u64().unwrap_or(0) as usize);
        } else if let Some(all) = v["collected"].as_array() {
            self.collected = all.iter().filter_map(|t| t.as_str()).map(str::to_string).collect();
        } else if let Some(key) = v["reach"].as_str() {
            let list = |k: &str| v[k].as_array().into_iter().flatten().filter_map(|t| t.as_str()).map(str::to_string).collect();
            self.reach.push((key.to_string(), list("fns"), list("files")));
        } else if let Some(file) = v["loads"].as_str() {
            self.loads.entry(file.to_string()).or_insert_with(|| s("by"));
        } else if let Some(file) = v["parts"].as_str() {
            let of = v["of"].as_object().into_iter().flatten().filter_map(|(n, h)| Some((n.parse().ok()?, h.as_str()?.to_string())));
            self.parts.entry(file.to_string()).or_default().extend(of);
        } else if let Some(f) = v["no"].as_str() {
            self.no_call.entry(f.to_string()).or_insert_with(|| s("why"));
        } else if v.get("end").is_some() || v.get("lines").is_some() {
            self.ended |= v.get("end").is_some();
            for (key, into) in [("lines", &mut self.ran), ("code", &mut self.code)] {
                for (file, lines) in v[key].as_object().into_iter().flatten() {
                    into.entry(file.clone()).or_default().extend(lines.as_array().into_iter().flatten().filter_map(|n| n.as_u64()).map(|n| n as usize));
                }
            }
        }
    }

    pub fn passed(&self) -> usize {
        self.tests.values().filter(|t| t.0).count()
    }
}

pub const UNFINISHED: &str = "did not finish";

/// How the probe says of a function that no call of it can be compared.
const NOT_RECORDED: &str = "are not recorded";

/// Inputs a changed function must have been compared on, when it takes any.
const ENOUGH: usize = 3;

/// The same for calls the gate put together itself, which no test vouches for: they must have
/// come to a result, and not always the same one.
const ENOUGH_MADE: usize = 8;

/// Whether calls from written tests, with `same` from the project's own, are enough: as many
/// inputs as for calls the gate made itself, and not always the same answer.
fn enough_written(same: usize, written: &[&BTreeMap<String, String>]) -> bool {
    match written {
        [] => false,
        _ => same + written.len() >= ENOUGH_MADE && written.iter().any(|w| *w != written[0]),
    }
}

/// Adds what tests written by a model ran to the runs of the project's own tests. All of `w`'s
/// tests must have passed in every run. Nothing that is there is replaced: an input that the
/// project's tests have keeps their answers, and how the written tests ended is left out.
///
/// A changed line of a function counts only when written calls of that function were compared,
/// and each came out the same or as a difference that is reported. That it ran says nothing by
/// itself.
pub fn with_written(files: &[&Change], first: &Runs, w: &Runs) -> Runs {
    let mut out = first.clone();
    let has = |f: &str, k: &str| [&first.old, &first.again, &first.new].into_iter().chain(first.more.iter().flat_map(|(_, a, b)| [a, b])).any(|s| s.records.get(f).is_some_and(|r| r.contains_key(k)));
    let records = |from: &Side, to: &mut Side| {
        for (f, of) in &from.records {
            let fresh: Vec<_> = of.iter().filter(|(k, _)| !has(f, k)).map(|(k, r)| (k.clone(), Record { written: true, ..r.clone() })).collect();
            to.records.entry(f.clone()).or_default().extend(fresh);
        }
        to.imports.extend(from.imports.iter().filter(|i| !first.new.imports.contains_key(i.0) && !first.old.imports.contains_key(i.0)).map(|(k, v)| (k.clone(), *v)));
        to.cut.extend(from.cut.iter().cloned());
        for (f, lines) in &from.code {
            to.code.entry(f.clone()).or_default().extend(lines);
        }
        for (f, parts) in &from.parts {
            to.parts.entry(f.clone()).or_default().extend(parts.clone());
        }
    };
    let empty = HashMap::new();
    // The changed functions that both versions have, and whether their written calls say something.
    let mut agree: BTreeMap<String, bool> = BTreeMap::new();
    for c in files {
        for f in c.functions.iter().filter(|f| f.changed && f.old.is_some() && f.new.is_some()) {
            let name = format!("{}::{}", c.path, f.name);
            let (a, b) = (w.old.records.get(&name).unwrap_or(&empty), w.new.records.get(&name).unwrap_or(&empty));
            // An input that only one version gets comes from another function that changed.
            let mut calls = a.iter().filter(|(_, x)| x.source == Source::Real).filter_map(|(k, x)| Some((k, x, b.get(k)?))).peekable();
            let agrees = calls.peek().is_some() && calls.all(|(k, x, y)| if x.answers == y.answers { w.steady(&name, k) } else { x.differs(y) && w.fate_of(&name, k) == Fate::Repeats });
            agree.insert(name, agrees);
        }
    }
    let any = agree.values().any(|a| *a);
    for (from, to, is_new) in [(&w.old, &mut out.old, false), (&w.again, &mut out.again, false), (&w.new, &mut out.new, true)] {
        records(from, to);
        for c in files {
            let around = |l: usize| c.functions.iter().filter(move |f| if is_new { f.new } else { f.old }.is_some_and(|(a, b)| (a..=b).contains(&(l % PART))));
            let counts = |l: usize| {
                // In a function that only one version has: something in both must have led there.
                let mut of = around(l).peekable();
                of.peek().is_none() || of.any(|f| agree.get(&format!("{}::{}", c.path, f.name)).copied().unwrap_or(any && (f.old.is_none() || f.new.is_none())))
            };
            let lines: Vec<usize> = from.ran.get(&c.path).into_iter().flatten().copied().filter(|l| counts(*l)).collect();
            to.ran.entry(c.path.clone()).or_default().extend(lines);
        }
    }
    // The numbers of later runs of the same tests must not meet those of other tests.
    let above = first.more.iter().map(|m| m.0).max().unwrap_or(0) + 1;
    for (n, a, b) in &w.more {
        let (mut x, mut y) = (Side::default(), Side::default());
        records(a, &mut x);
        records(b, &mut y);
        out.more.push((if *n == 0 { 0 } else { n + above }, x, y));
    }
    out
}

/// Adds the lines that written tests ran in what only the new version has, for tests that can
/// pass only there. There is no old answer, so this is for a change that has a new public name:
/// that one stops until its request was compared.
pub fn with_new_only(files: &[&Change], runs: &mut Runs, alone: &Side) {
    let both = files.iter().flat_map(|c| &c.functions).any(|f| f.changed && f.old.is_some() && f.new.is_some());
    for c in files {
        let is_new = |l: usize| {
            let mut of = c.functions.iter().filter(|f| f.new.is_some_and(|(a, b)| (a..=b).contains(&(l % PART)))).peekable();
            // A private function next to a changed one can be reached from it in ways that
            // these tests, which call it from elsewhere, say nothing about.
            if of.peek().is_none() { c.is_new } else { of.all(|f| f.old.is_none() && (!both || is_open(&c.path, &f.name))) }
        };
        let lines = |of: &HashMap<String, BTreeSet<usize>>| of.get(&c.path).into_iter().flatten().copied().collect::<Vec<_>>();
        if let Some(code) = alone.code.get(&c.path) {
            runs.new.code.entry(c.path.clone()).or_default().extend(code);
            runs.new.parts.entry(c.path.clone()).or_default().extend(alone.parts.get(&c.path).into_iter().flatten().map(|(n, h)| (*n, h.clone())));
            runs.new.ran.entry(c.path.clone()).or_default().extend(lines(&alone.ran).into_iter().filter(|l| is_new(*l)));
        }
    }
}

fn is_open(path: &str, name: &str) -> bool {
    if path.ends_with(".go") { name.rsplit('.').next().is_some_and(|n| n.starts_with(char::is_uppercase)) } else { is_public(name) }
}

fn is_go(name: &str) -> bool {
    name.split_once("::").is_some_and(|(p, _)| p.ends_with(".go"))
}

/// A Go name for its own package only is seen through what uses it, as a Python `_name` is.
fn is_go_public(name: &str) -> bool {
    name.rsplit(['.', ':']).next().unwrap_or(name).starts_with(char::is_uppercase)
}

/// Whether a function's name is one that others may use.
fn is_public(name: &str) -> bool {
    if is_go(name) {
        return is_go_public(name);
    }
    !name.split("::").last().unwrap_or(name).split('.').any(|p| p.starts_with('_') && !p.starts_with("__"))
}

/// The runs that did not come to an end, or in which nothing passed.
fn not_run(runs: &Runs) -> Vec<Reason> {
    let mut out = Vec::new();
    let (first, second) = runs.all.as_deref().map_or((&runs.old, &runs.new), |a| (&a.0, &a.1));
    for (side, which) in [(first, "old"), (second, "new")] {
        let left = side.unfinished(&side.collected).count();
        let why = side.tail.trim();
        if side.passed() == 0 {
            out.push(Reason::new("not-run", format!("no test passed in the {which} version{}{why}", if why.is_empty() { "" } else { ": " })));
        } else if left > 0 {
            out.push(Reason::new("not-run", format!("{left} of {} tests of the {which} version {UNFINISHED} in time (--timeout gives them more): {}", side.collected.len(), side.unfinished(&side.collected).next().unwrap())));
        } else if !side.ended {
            out.push(Reason::new("not-run", format!("the tests of the {which} version {UNFINISHED}{}{why}", if why.is_empty() { "" } else { ": " })));
        }
    }
    if runs.all.is_some() {
        // A test that never enters what changed runs the same code in both versions. The ones
        // that do must all have been compared.
        let old_has: Vec<String> = runs.needed.iter().filter(|t| !runs.is_as_before(t) || first.collected.contains(t)).cloned().collect();
        if let Some((side, which, of)) = [(&runs.old, "old", &old_has), (&runs.again, "old", &old_has), (&runs.new, "new", &runs.needed)].into_iter().max_by_key(|s| s.0.unfinished(s.2).count())
            && let Some(test) = side.unfinished(of).next()
        {
            out.push(Reason::new("not-run", format!("{} of {} tests that run what changed {UNFINISHED} in the {which} version (--timeout gives them more): {test}", side.unfinished(of).count(), of.len())));
        }
    }
    out
}

/// What stops the merge, the clearest first, and what was compared. No reasons: nothing did.
pub fn judge(files: &[&Change], runs: &Runs) -> (Vec<Reason>, Evidence) {
    let mut e = Evidence { tests: runs.all.as_deref().map_or(&runs.new, |a| &a.1).passed(), ..Evidence::default() };
    let last = runs.all.as_deref().map_or((&runs.old, &runs.new), |a| (&a.0, &a.1));
    e.failing = last.1.tests.iter().filter(|(t, r)| !r.0 && last.0.tests.get(*t).is_none_or(|o| !o.0)).map(|(t, _)| t.clone()).collect();
    let mut differences = Vec::new();
    let mut unchecked = Vec::new();

    unchecked.extend(not_run(runs));
    for (fate, name) in runs.differing_tests() {
        let ((before, was), (passed, why)) = (&runs.old.tests[name], &runs.new.tests[name]);
        let say = |ok: bool, why: &str| if ok { "passes".to_string() } else { format!("fails: {why}") };
        match fate {
            Fate::Noise => {}
            Fate::Sometimes => unchecked.push(Reason::new("unsteady", format!("test {name} {} with the change, but that was not seen in every run", if *passed { "passes" } else { "fails" }))),
            Fate::Repeats | Fate::Open => differences.push((2, name.len(), Reason { kind: "test", text: format!("test {name} {}", if *passed { "passes only with the change" } else { "fails with the change" }), function: format!("test {name}"), input: String::new(), old: say(*before, was), new: say(*passed, why), ..Reason::default() })),
        }
    }

    for (file, why) in &runs.as_before {
        let own = |s: &Side| s.tests.iter().filter(|(t, r)| r.0 && t.starts_with(&format!("{file}::"))).map(|t| t.0.clone()).collect::<BTreeSet<_>>();
        let fresh = own(last.1).difference(&own(last.0)).count();
        let mut r = Reason::new("test", format!("{file} loads only with the change ({fresh} of its tests are new), so the old version ran its old tests"));
        (r.function, r.old, r.new) = (format!("test {file}"), format!("does not load: {why}"), "passes".into());
        differences.push((4, 0, r));
    }

    let changed: BTreeMap<String, &super::classify::Function> = files.iter().flat_map(|c| c.functions.iter().filter(|f| f.changed).map(|f| (format!("{}::{}", c.path, f.name), f))).collect();
    let empty = HashMap::new();
    // The lines run by calls the gate made in both versions, with the same answer.
    let mut both_ran: BTreeSet<(bool, &(String, usize))> = BTreeSet::new();
    let differing = runs.differing();
    let names: BTreeSet<&String> = runs.old.records.keys().chain(runs.new.records.keys()).chain(changed.keys()).collect();
    for name in names {
        let (a, b) = (runs.old.records.get(name).unwrap_or(&empty), runs.new.records.get(name).unwrap_or(&empty));
        let mut same = 0;
        let mut unsteady = 0;
        let mut made: Vec<&BTreeMap<String, String>> = Vec::new();
        // Equal inputs from tests that a model wrote.
        let mut written: Vec<&BTreeMap<String, String>> = Vec::new();
        for (k, x) in a {
            let Some(y) = b.get(k) else {
                if x.source == Source::Definition && !imported(x.shown(), name) && runs.old.imports.get(name) != Some(&true) {
                    differences.push((1, 0, difference("definition", name, x, None)));
                }
                continue;
            };
            if x.answers != y.answers {
                continue;
            }
            // Unsteady is no evidence of being the same either.
            if !runs.steady(name, k) {
                // In a run that was cut short, one that is not there says nothing at all.
                unsteady += usize::from(runs.finished() || runs.again.records.get(name).is_some_and(|r| r.contains_key(k)));
                continue;
            }
            both_ran.extend(x.ran.iter().map(|l| (true, l)));
            both_ran.extend(y.ran.iter().map(|l| (false, l)));
            match x.source {
                Source::Made => {
                    if !x.shown().starts_with("raises ") {
                        made.push(&x.answers);
                        e.generated += 1;
                    }
                    continue;
                }
                Source::Real | Source::Generated if x.written => {
                    written.push(&x.answers);
                    e.written += 1;
                    continue;
                }
                Source::Real => e.real += 1,
                Source::Generated => e.generated += 1,
                Source::Definition => continue,
            }
            same += 1;
        }
        let mut worst = None;
        let mut sometimes = None;
        // Where the old version differs from itself, a difference that was not seen again is
        // most likely more of that. It still stops, and does not claim to know why.
        let doubtful = unsteady > 0 || differing.get(name).is_some_and(|d| d.iter().any(|d| d.0 == Fate::Noise));
        for (fate, _, x, y) in differing.get(name).into_iter().flatten() {
            match fate {
                Fate::Noise => unsteady += 1,
                _ if x.source == Source::Definition => differences.push((1, x.shown().len(), difference("definition", name, x, Some(y)))),
                Fate::Sometimes => sometimes = sometimes.or(Some((x, y))),
                Fate::Open if doubtful => sometimes = sometimes.or(Some((x, y))),
                Fate::Repeats | Fate::Open => worst = worst.or(Some((x, y))),
            }
        }
        if same < ENOUGH && made.len() >= ENOUGH_MADE && made.iter().any(|m| *m != made[0]) {
            same = made.len();
        }
        // No person vouches for a written test either, so it takes as many inputs.
        let takes_nothing = !written.is_empty() && a.values().any(|r| r.source == Source::Real && r.input.is_empty());
        if same < ENOUGH && (takes_nothing || enough_written(same, &written)) {
            same += written.len();
        }
        e.unsteady += unsteady;
        e.functions += usize::from(same > 0);
        let here = changed.get(name);
        let is_different = worst.is_some();
        if let Some((x, y)) = worst {
            // The changed function itself says more than the ones that call it.
            differences.push((if here.is_some() { 0 } else { 3 }, x.input.len(), difference("answer", name, x, Some(y))));
        } else if let Some((x, y)) = sometimes {
            // The change may have made it so: a race, or an answer that now depends on chance.
            unchecked.push(Reason::new("unsteady", format!("{}, but that was not seen in every run", difference("answer", name, x, Some(y)).text)));
        }
        let was_defined = a.contains_key("def") || here.is_some_and(|f| f.old.is_some());
        if !was_defined && (b.contains_key("def") || here.is_some_and(|f| f.new.is_some())) && is_public(name) && !b.get("def").is_some_and(|d| imported(d.shown(), name)) && !runs.new.imports.contains_key(name) {
            unchecked.push(Reason::new("new", format!("{name} is new: there is no old answer to compare it with")));
        }
        if is_go(name) && is_go_public(name) && here.is_some_and(|f| f.old.is_some() && f.new.is_none()) {
            // Python says this itself, by what its modules define.
            let of = Record { input: String::new(), answers: BTreeMap::from([(String::new(), "a public function".into())]), source: Source::Definition, random: String::new(), test: String::new(), ran: Vec::new(), written: false };
            differences.push((1, 0, difference("definition", name, &of, None)));
        }
        if let Some(f) = here
            && f.old.is_some()
            && f.new.is_some()
            && !is_different
        {
            let inputs = same.max(usize::from(same > 0 && a.values().any(|r| r.source != Source::Definition && r.input.is_empty())) * ENOUGH);
            if inputs == 0 && unsteady > 0 {
                unchecked.push(Reason::new("unsteady", format!("{name} answers differently each time it runs")));
            } else if inputs < ENOUGH && !written.is_empty() {
                let text = format!("{name} changed and was compared on {} inputs, {} of them from written tests: too few, or always the same answer", same + written.len(), written.len());
                unchecked.push(Reason::gap("not-compared", text, format!("call {name} with more inputs")));
            } else if inputs == 0 {
                let why = runs.new.no_call.get(name).map(|w| format!(" ({w})")).unwrap_or_default();
                let mut r = Reason::gap("not-compared", format!("{name} changed and no input ran in both versions{why}"), format!("call {name}"));
                if why.contains(NOT_RECORDED) {
                    r.gap = None;
                }
                unchecked.push(r);
            } else if inputs < ENOUGH {
                unchecked.push(Reason::gap("not-compared", format!("{name} changed and was compared on {same} input{} only", if same == 1 { "" } else { "s" }), format!("call {name} with more inputs")));
            }
        }
    }

    // Every changed line that can run has run.
    for c in files {
        for n in &c.assigned {
            let name = format!("{}::{n}", c.path);
            let there = |s: &Side| s.records.get(&name).is_some_and(|r| r.contains_key("def")) && !s.cut.contains(&name);
            if !(there(&runs.old) && there(&runs.new)) {
                unchecked.push(Reason::new("not-compared", if let Some(i) = n.strip_prefix("import ") { format!("{}: {i} is imported from somewhere else", c.path) } else { format!("{}: {n} is set differently, and its value could not be compared", c.path) }));
            }
        }
        if let Some(t) = c.loose.first() {
            let more = if c.loose.len() > 1 { format!(" (and {} more)", c.loose.len() - 1) } else { String::new() };
            let t = if t.chars().count() > 80 { format!("{}...", t.chars().take(77).collect::<String>()) } else { t.clone() };
            unchecked.push(Reason::new("not-compared", format!("{}: code outside functions is different: {t}{more}", c.path)));
        }
        for d in &c.declarations {
            unchecked.push(Reason::new("declaration", format!("{}: {d} is declared differently", c.path)));
        }
        for d in &c.new_declarations {
            unchecked.push(Reason::new("new", format!("{}: {d} is new", c.path)));
        }
        if let Some(h) = c.hints.first() {
            let more = if c.hints.len() > 1 { format!(" (and of {} more)", c.hints.len() - 1) } else { String::new() };
            unchecked.push(Reason::new("hint", format!("{}: the type hints of {h}{more} are different, which the users' type checkers see", c.path)));
        }
        // Go counts lines only in functions. A file without any has run when its package has,
        // and what it declares is said above.
        let folder = |p: &str| p.rsplit_once('/').map_or("", |x| x.0).to_string();
        let only_declares = c.path.ends_with(".go") && c.functions.iter().all(|f| f.new.is_none()) && runs.new.code.keys().any(|f| folder(f) == folder(&c.path));
        for (side, ranges, which) in [(&runs.new, &c.new_lines, ""), (&runs.old, &c.old_lines, "old ")] {
            let (Some(code), ran) = (side.code.get(&c.path), side.ran.get(&c.path)) else {
                if which.is_empty() && !c.new_lines.is_empty() && side.passed() > 0 && !only_declares {
                    let mut r = Reason::new("not-compared", format!("no test loads {}", c.path));
                    r.gap = c.functions.iter().any(|f| f.changed).then(|| format!("use {}", c.path));
                    unchecked.push(r);
                }
                continue;
            };
            let made: BTreeSet<usize> = both_ran.iter().filter(|(old, l)| *old != which.is_empty() && l.0 == c.path).map(|(_, l)| l.1).collect();
            let has_run = |l: &usize| made.contains(l) || ran.is_some_and(|r| r.contains(l));
            // A part that is in the other version too, in the same code, did not change.
            let other = if which.is_empty() { &runs.old } else { &runs.new };
            let is_same = |l: &usize| *l >= PART && side.parts.get(&c.path).and_then(|p| p.get(l)).is_some_and(|h| other.parts.get(&c.path).is_some_and(|p| p.values().any(|o| o == h)));
            let mut missed: Vec<usize> = code.iter().filter(|l| ranges.iter().any(|&(x, y)| (x..=y).contains(&(*l % PART))) && !has_run(l) && !is_same(l)).copied().collect();
            missed.sort_by_key(|l| (l % PART, *l));
            missed.dedup_by_key(|l| *l % PART);
            if which.is_empty() {
                e.lines += ranges.iter().flat_map(|&(x, y)| x..=y).filter(has_run).count();
            }
            if let Some(first) = missed.first() {
                let all: Vec<String> = missed.iter().map(|l| (l % PART).to_string()).collect();
                let text = format!("{which}{}:{} changed and no test runs {}{}", c.path, first % PART, if *first < PART { "it" } else { "all of it" }, if missed.len() > 1 { format!(" (and {} more lines)", missed.len() - 1) } else { String::new() });
                unchecked.push(Reason::gap("not-run-line", text, format!("run {}{} {} of the {} version", if missed.iter().any(|l| *l >= PART) { "all parts of " } else { "" }, c.path, all.join(", "), if which.is_empty() { "new" } else { "old" })));
            }
        }
    }

    differences.sort_by_key(|d| (d.0, d.1));
    let mut reasons: Vec<Reason> = differences.into_iter().map(|d| d.2).collect();
    reasons.extend(unchecked);
    (reasons, e)
}

/// A module's name for something it only imports; dropping an unused import is no change,
/// except in a package's `__init__.py`, which is what others import from.
fn imported(shown: &str, name: &str) -> bool {
    let path = name.split("::").next().unwrap_or("");
    !path.ends_with("__init__.py") && (shown.starts_with("<module ") || shown.starts_with("<class ") || shown.starts_with("__future__."))
}

fn difference(kind: &'static str, name: &str, old: &Record, new: Option<&Record>) -> Reason {
    let (was, now) = new.map_or((old.shown(), "removed"), |new| (old.unlike(new), new.unlike(old)));
    let mut r = Reason { kind, function: name.to_string(), input: old.input.clone(), old: was.to_string(), new: now.to_string(), test: old.test.clone(), generated: old.source == Source::Generated, written: old.written, ..Reason::default() };
    if r.old == r.new {
        // Both are cut for display, and the difference is further on.
        r.new.push_str(" (different further on)");
    }
    let short = |s: &str| {
        let one = s.replace('\n', " ");
        if one.chars().count() > 60 { format!("{}...", one.chars().take(57).collect::<String>()) } else { one }
    };
    let function = name.rsplit("::").next().unwrap_or(name);
    r.text = match kind {
        "definition" => format!("{function} was {}, now {}", short(&r.old), short(&r.new)),
        _ => format!("{function}({}) {}, now {}", short(&r.input), short(&r.old), short(&r.new)),
    };
    r
}
