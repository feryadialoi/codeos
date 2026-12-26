//! Joins what the probes recorded in the two versions and says what stops the merge. A record
//! is one call: function, input, answer. The old version runs twice, and an input it answers
//! differently by itself (a clock, a random number, an address) says nothing about the change.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use serde_json::Value;

use super::classify::Change;
use super::{Evidence, Reason};

#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    pub input: String,
    /// A hash of the whole answer; `out` may be cut.
    pub answer: String,
    pub out: String,
    pub source: Source,
    pub test: String,
    /// Lines that only this call, made by the gate, has run.
    pub ran: Vec<(String, usize)>,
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
    /// Test name: whether it passed, and why not.
    pub tests: BTreeMap<String, (bool, String)>,
    /// The lines that ran and the lines that can run, per file.
    pub ran: HashMap<String, BTreeSet<usize>>,
    pub code: HashMap<String, BTreeSet<usize>>,
    /// Whether the run came to its end.
    pub ended: bool,
    /// The end of its output, to say why nothing ran.
    pub tail: String,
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

#[derive(Debug, Clone, Default)]
pub struct Runs {
    pub old: Side,
    pub again: Side,
    pub new: Side,
    /// All tests once in the old and the new version, when only some of them were needed above,
    /// and the tests that were.
    pub all: Option<Box<(Side, Side)>>,
    pub needed: Vec<String>,
}

impl Side {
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
            // The first answer to an input counts; a real call wins over a generated one.
            let of = self.records.entry(f.to_string()).or_default();
            let r = Record { input: s("in"), answer: s("v"), out: s("out"), source, test: s("t"), ran: v["ran"].as_array().into_iter().flatten().filter_map(|x| Some((x[0].as_str()?.to_string(), x[1].as_u64()? as usize))).collect() };
            match of.get(v["k"].as_str().unwrap_or_default()) {
                Some(have) if have.source <= source => {}
                _ => {
                    of.insert(s("k"), r);
                }
            }
        } else if let Some(t) = v["test"].as_str() {
            let passed = v["outcome"] != "failed";
            let e = self.tests.entry(t.to_string()).or_insert((true, String::new()));
            if !passed {
                *e = (false, s("why"));
            }
        } else if let Some(all) = v["collected"].as_array() {
            self.collected = all.iter().filter_map(|t| t.as_str()).map(str::to_string).collect();
        } else if let Some(key) = v["reach"].as_str() {
            let list = |k: &str| v[k].as_array().into_iter().flatten().filter_map(|t| t.as_str()).map(str::to_string).collect();
            self.reach.push((key.to_string(), list("fns"), list("files")));
        } else if let Some(file) = v["loads"].as_str() {
            self.loads.entry(file.to_string()).or_insert_with(|| s("by"));
        } else if let Some(f) = v["no"].as_str() {
            self.no_call.insert(f.to_string(), s("why"));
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

/// Inputs a changed function must have been compared on, when it takes any.
const ENOUGH: usize = 3;

/// The same for calls the gate put together itself, which no test vouches for: they must have
/// come to a result, and not always the same one.
const ENOUGH_MADE: usize = 8;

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
            out.push(Reason::new("not-run", format!("{left} of {} tests of the {which} version did not finish in time (--timeout gives them more): {}", side.collected.len(), side.unfinished(&side.collected).next().unwrap())));
        } else if !side.ended {
            out.push(Reason::new("not-run", format!("the tests of the {which} version did not finish{}{why}", if why.is_empty() { "" } else { ": " })));
        }
    }
    if runs.all.is_some() {
        // A test that never enters what changed runs the same code in both versions. The ones
        // that do must all have been compared.
        if let Some((side, which)) = [(&runs.old, "old"), (&runs.again, "old"), (&runs.new, "new")].into_iter().max_by_key(|s| s.0.unfinished(&runs.needed).count())
            && let Some(test) = side.unfinished(&runs.needed).next()
        {
            out.push(Reason::new("not-run", format!("{} of {} tests that run what changed did not finish in the {which} version (--timeout gives them more): {test}", side.unfinished(&runs.needed).count(), runs.needed.len())));
        }
    }
    out
}

/// What stops the merge, the clearest first, and what was compared. No reasons: nothing did.
pub fn judge(files: &[&Change], runs: &Runs) -> (Vec<Reason>, Evidence) {
    let mut e = Evidence { tests: runs.all.as_deref().map_or(&runs.new, |a| &a.1).passed(), ..Evidence::default() };
    let mut differences = Vec::new();
    let mut unchecked = Vec::new();
    let is_new_api = |name: &str| !name.split("::").last().unwrap_or(name).split('.').any(|p| p.starts_with('_') && !p.starts_with("__"));

    unchecked.extend(not_run(runs));
    for (name, (passed, why)) in &runs.new.tests {
        let steady = runs.old.tests.get(name).map(|t| t.0) == runs.again.tests.get(name).map(|t| t.0);
        match runs.old.tests.get(name) {
            Some((before, was)) if before != passed && steady => {
                let say = |ok: bool, why: &str| if ok { "passes".to_string() } else { format!("fails: {why}") };
                differences.push((2, name.len(), Reason { kind: "test", text: format!("test {name} {}", if *passed { "passes only with the change" } else { "fails with the change" }), function: format!("test {name}"), input: String::new(), old: say(*before, was), new: say(*passed, why), ..Reason::default() }));
            }
            _ => {}
        }
    }

    let changed: BTreeMap<String, &super::classify::Function> = files.iter().flat_map(|c| c.functions.iter().filter(|f| f.changed).map(|f| (format!("{}::{}", c.path, f.name), f))).collect();
    let empty = HashMap::new();
    // The lines run by calls the gate made in both versions, with the same answer.
    let mut both_ran: BTreeSet<(bool, &(String, usize))> = BTreeSet::new();
    let names: BTreeSet<&String> = runs.old.records.keys().chain(runs.new.records.keys()).chain(changed.keys()).collect();
    for name in names {
        let (a, a2, b) = (runs.old.records.get(name).unwrap_or(&empty), runs.again.records.get(name).unwrap_or(&empty), runs.new.records.get(name).unwrap_or(&empty));
        let mut same = 0;
        let mut unsteady = 0;
        let mut made: Vec<&str> = Vec::new();
        let mut worst: Option<(Source, usize, &Record, &Record)> = None;
        for (k, x) in a {
            if a2.get(k).is_some_and(|y| y.answer != x.answer) {
                unsteady += 1;
                continue;
            }
            let Some(y) = b.get(k) else {
                if x.source == Source::Definition && !imported(&x.out, name) {
                    differences.push((1, 0, difference("definition", name, x, "removed")));
                }
                continue;
            };
            if x.source == Source::Made && ["raises TypeError(", "raises AttributeError("].iter().any(|r| x.out.starts_with(r)) {
                // The call was no good to begin with.
                continue;
            }
            if x.answer == y.answer {
                both_ran.extend(x.ran.iter().map(|l| (true, l)));
                both_ran.extend(y.ran.iter().map(|l| (false, l)));
                match x.source {
                    Source::Made => {
                        if !x.out.starts_with("raises ") {
                            made.push(&x.answer);
                            e.generated += 1;
                        }
                        continue;
                    }
                    Source::Real => e.real += 1,
                    Source::Generated => e.generated += 1,
                    Source::Definition => continue,
                }
                same += 1;
            } else if x.source == Source::Definition {
                differences.push((1, x.out.len(), difference("definition", name, x, &y.out)));
            } else if worst.as_ref().is_none_or(|w| (x.source, x.input.len()) < (w.0, w.1)) {
                worst = Some((x.source, x.input.len(), x, y));
            }
        }
        if same < ENOUGH && made.len() >= ENOUGH_MADE && made.iter().any(|m| *m != made[0]) {
            same = made.len();
        }
        e.unsteady += unsteady;
        e.functions += usize::from(same > 0);
        let here = changed.get(name);
        let is_different = worst.is_some();
        if let Some((_, len, x, y)) = worst {
            // The changed function itself says more than the ones that call it.
            differences.push((if here.is_some() { 0 } else { 3 }, len, difference("answer", name, x, &y.out)));
        }
        let was_defined = a.contains_key("def") || here.is_some_and(|f| f.old.is_some());
        if !was_defined && (b.contains_key("def") || here.is_some_and(|f| f.new.is_some())) && is_new_api(name) && !b.get("def").is_some_and(|d| imported(&d.out, name)) {
            unchecked.push(Reason::new("new", format!("{name} is new: there is no old answer to compare it with")));
        }
        if let Some(f) = here
            && f.old.is_some()
            && f.new.is_some()
            && !is_different
        {
            let inputs = same.max(usize::from(same > 0 && a.values().any(|r| r.input.is_empty())) * ENOUGH);
            if inputs == 0 && unsteady > 0 {
                unchecked.push(Reason::new("unsteady", format!("{name} answers differently each time it runs")));
            } else if inputs == 0 {
                let why = runs.new.no_call.get(name).map(|w| format!(" ({w})")).unwrap_or_default();
                unchecked.push(Reason::new("not-compared", format!("{name} changed and no input ran in both versions{why}")));
            } else if inputs < ENOUGH {
                unchecked.push(Reason::new("not-compared", format!("{name} changed and was compared on {same} input{} only", if same == 1 { "" } else { "s" })));
            }
        }
    }

    // Every changed line that can run has run.
    for c in files {
        for d in &c.declarations {
            unchecked.push(Reason::new("declaration", format!("{}: {d} is declared differently", c.path)));
        }
        for (side, ranges, which) in [(&runs.new, &c.new_lines, ""), (&runs.old, &c.old_lines, "old ")] {
            let (Some(code), ran) = (side.code.get(&c.path), side.ran.get(&c.path)) else {
                if which.is_empty() && !c.new_lines.is_empty() && side.passed() > 0 {
                    unchecked.push(Reason::new("not-compared", format!("no test loads {}", c.path)));
                }
                continue;
            };
            let made: BTreeSet<usize> = both_ran.iter().filter(|(old, l)| *old != which.is_empty() && l.0 == c.path).map(|(_, l)| l.1).collect();
            let has_run = |l: &usize| made.contains(l) || ran.is_some_and(|r| r.contains(l));
            let missed: Vec<usize> = ranges.iter().flat_map(|&(x, y)| x..=y).filter(|l| code.contains(l) && !has_run(l)).collect();
            if which.is_empty() {
                e.lines += ranges.iter().flat_map(|&(x, y)| x..=y).filter(has_run).count();
            }
            if let Some(first) = missed.first() {
                unchecked.push(Reason::new("not-run-line", format!("{which}{}:{first} changed and no test runs it{}", c.path, if missed.len() > 1 { format!(" (and {} more lines)", missed.len() - 1) } else { String::new() })));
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

fn difference(kind: &'static str, name: &str, old: &Record, new: &str) -> Reason {
    let mut r = Reason { kind, function: name.to_string(), input: old.input.clone(), old: old.out.clone(), new: new.to_string(), test: old.test.clone(), generated: old.source == Source::Generated, ..Reason::default() };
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
