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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Source {
    Real,
    Generated,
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
}

#[derive(Debug, Clone, Default)]
pub struct Runs {
    pub old: Side,
    pub again: Side,
    pub new: Side,
}

impl Side {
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
                Some("def") => Source::Definition,
                _ => Source::Real,
            };
            // The first answer to an input counts; a real call wins over a generated one.
            let of = self.records.entry(f.to_string()).or_default();
            let r = Record { input: s("in"), answer: s("v"), out: s("out"), source, test: s("t") };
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
        } else if v.get("end").is_some() {
            self.ended = true;
            for (key, into) in [("lines", &mut self.ran), ("code", &mut self.code)] {
                for (file, lines) in v[key].as_object().into_iter().flatten() {
                    into.entry(file.clone()).or_default().extend(lines.as_array().into_iter().flatten().filter_map(|n| n.as_u64()).map(|n| n as usize));
                }
            }
        }
    }

    fn passed(&self) -> usize {
        self.tests.values().filter(|t| t.0).count()
    }
}

/// Inputs a changed function must have been compared on, when it takes any.
const ENOUGH: usize = 3;

/// What stops the merge, the clearest first, and what was compared. No reasons: nothing did.
pub fn judge(files: &[&Change], runs: &Runs) -> (Vec<Reason>, Evidence) {
    let mut e = Evidence { tests: runs.new.passed(), ..Evidence::default() };
    let mut differences = Vec::new();
    let mut unchecked = Vec::new();
    let is_new_api = |name: &str| !name.split("::").last().unwrap_or(name).split('.').any(|p| p.starts_with('_') && !p.starts_with("__"));

    for (side, which) in [(&runs.old, "old"), (&runs.new, "new")] {
        if side.passed() == 0 {
            let why = side.tail.trim();
            unchecked.push(Reason::new("not-run", format!("no test passed in the {which} version{}{why}", if why.is_empty() { "" } else { ": " })));
        } else if !side.ended {
            unchecked.push(Reason::new("not-run", format!("the tests of the {which} version did not finish")));
        }
    }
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
    let names: BTreeSet<&String> = runs.old.records.keys().chain(runs.new.records.keys()).chain(changed.keys()).collect();
    for name in names {
        let (a, a2, b) = (runs.old.records.get(name).unwrap_or(&empty), runs.again.records.get(name).unwrap_or(&empty), runs.new.records.get(name).unwrap_or(&empty));
        let mut same = 0;
        let mut unsteady = 0;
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
            if x.answer == y.answer {
                match x.source {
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
                unchecked.push(Reason::new("not-compared", format!("{name} changed and no input ran in both versions")));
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
            let missed: Vec<usize> = ranges.iter().flat_map(|&(x, y)| x..=y).filter(|l| code.contains(l) && ran.is_none_or(|r| !r.contains(l))).collect();
            if which.is_empty() {
                e.lines += ranges.iter().flat_map(|&(x, y)| x..=y).filter(|l| ran.is_some_and(|r| r.contains(l))).count();
            }
            if let Some(first) = missed.first() {
                unchecked.push(Reason::new("not-run-line", format!("{which}{}:{first} changed and no test runs it{}", c.path, if missed.len() > 1 { format!(" (and {} more lines)", missed.len() - 1) } else { String::new() })));
            }
        }
    }

    differences.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)));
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
