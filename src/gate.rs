//! `codeos gate`: may this branch be merged without a person reading it? The old version (the
//! base branch) and the new one (the branch merged into it) are written to two folders and run
//! side by side on the same inputs: every call the project's own tests make to the changed
//! files, and the same calls again with one argument changed. The answer is MERGE only when
//! nothing the gate looked at came out different and everything that changed was run.
//! Otherwise it is STOP, with the function, the input, the old answer and the new one.
//!
//! `classify` sorts the changed files and finds the changed functions, `python` and `golang`
//! run both versions with the probes in `src/gate/`, `compare` joins what they recorded, and
//! `decide` is the one place that says MERGE. What could not be run counts as stopped.
//!
//! Nothing is merged unless `--merge` is given.

mod alone;
mod classify;
mod compare;
mod golang;
mod python;
mod request;
mod trees;
mod weaker;
mod written;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use classify::{Change, Kind};

pub const USAGE: &str = "\
Usage:
  codeos gate [--base <ref>] [--head <ref>] [--request <text> | --request-file <file>]
              [--generate <n>] [--timeout <seconds>] [--python <interpreter>]
              [--write-tests] [--tests-question <file>] [--tests-answer <file>]
              [--question <file>] [--merge] [--json]

May this branch be merged without a person reading it? The gate writes the base branch and the
branch merged into it to two temporary folders, runs both on the same inputs (every call the
project's tests make to the changed files, and those calls again with one argument changed),
and compares what each function returned, raised or changed. The first line is one of

  WOULD MERGE   nothing that was compared came out different, and all that changed was run
  MERGED        the same, and --merge was given
  STOPPED       a function answered differently, or something could not be checked

A stopped change shows the function, the input, the old answer and the new one. A change the
gate could not run is stopped, never skipped. An equal answer means equal on the inputs that
were run; it is not a proof.

  --base <ref>           The branch to merge into (default: main, else master)
  --head <ref>           The change (default: HEAD; uncommitted work is not looked at)
  --request <text>       What was asked for (default: the branch's commit messages). With an
                         ANTHROPIC_API_KEY set, a change in behavior is compared with it
  --generate <n>         Changed calls made for each recorded one (default 6, 0 for none)
  --timeout <seconds>    Limit of each test run (default 600)
  --python <path>        The interpreter with the project's dependencies installed
  --question <file>      Write what the model would be asked to a file, and send nothing
  --write-tests          Let a model write tests, with an ANTHROPIC_API_KEY set: for changed code
                         that did not run, and to look for a difference before a change to code
                         merges. When none looked, the change stops. This runs code from a model
                         on this machine, with your rights (off by default)
  --tests-question <file>  The same, but write that question to a file and send nothing
  --tests-answer <file>  The same, but run the tests in this answer (the API's, or its JSON) and
                         send nothing
  --merge                Merge into the base branch when the answer is MERGE
  --json                 One JSON object

Compared: Go and Python. A change in another language's code is stopped.
Exit code 0 for merge, 1 for stopped, 2 for bad usage.";

#[derive(Debug, Clone)]
pub struct Options {
    pub root: PathBuf,
    pub base: Option<String>,
    pub head: String,
    pub request: Option<String>,
    pub generate: usize,
    pub timeout: Duration,
    pub python: Option<PathBuf>,
    pub merge: bool,
    /// Where to write what a model would be asked, instead of asking it.
    pub question: Option<PathBuf>,
    /// Whether tests that a model wrote may run here. The two below say so too.
    pub write_tests: bool,
    /// Where to write the question for tests instead of asking it, and a file with an answer.
    pub tests_question: Option<PathBuf>,
    pub tests_answer: Option<PathBuf>,
}

impl Options {
    pub fn new(root: PathBuf) -> Options {
        Options { root, base: None, head: "HEAD".into(), request: None, generate: 6, timeout: Duration::from_secs(600), python: None, merge: false, question: None, write_tests: false, tests_question: None, tests_answer: None }
    }

    fn writes_tests(&self) -> bool {
        self.write_tests || self.tests_question.is_some() || self.tests_answer.is_some()
    }
}

/// Why a change was stopped. `kind` is a fixed word for scripts; the rest is for people.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Reason {
    pub kind: &'static str,
    pub text: String,
    /// For a difference: the function (`path::Class.method`), the input and both answers.
    pub function: String,
    pub input: String,
    pub old: String,
    pub new: String,
    /// The test that made the call, and whether the gate changed its argument.
    pub test: String,
    pub generated: bool,
    /// Whether a model wrote that test.
    pub written: bool,
    /// What a test would have to do for this reason to go away, when one could.
    pub gap: Option<String>,
}

impl Reason {
    pub fn new(kind: &'static str, text: impl Into<String>) -> Reason {
        Reason { kind, text: text.into(), ..Reason::default() }
    }

    /// A reason that more tests could settle, and what they would have to do.
    pub fn gap(kind: &'static str, text: impl Into<String>, what: impl Into<String>) -> Reason {
        Reason { gap: Some(what.into()), ..Reason::new(kind, text) }
    }

    fn to_json(&self) -> Value {
        let mut v = json!({ "kind": self.kind, "text": self.text });
        if !self.function.is_empty() {
            v["function"] = json!(self.function);
            v["input"] = json!(self.input);
            v["old"] = json!(self.old);
            v["new"] = json!(self.new);
            v["test"] = json!(self.test);
            v["generated"] = json!(self.generated);
            v["written"] = json!(self.written);
        }
        v
    }
}

/// What was run and compared, for the evidence lines.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Evidence {
    pub functions: usize,
    pub real: usize,
    pub generated: usize,
    /// Inputs that came with tests a model wrote.
    pub written: usize,
    pub tests: usize,
    /// Inputs left out because the old version itself answers them differently each time.
    pub unsteady: usize,
    pub lines: usize,
    /// Tests that fail in both versions.
    pub failing: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Report {
    pub base: String,
    pub head: String,
    pub request: String,
    /// The changed files by what they are: `docs`, `tests`, `same code`, `code`, `version`, `other`.
    pub files: Vec<(String, &'static str)>,
    pub reasons: Vec<Reason>,
    pub evidence: Evidence,
    /// The differences a model found to be what was requested, and its one sentence.
    pub requested: Vec<Reason>,
    pub judged: Option<String>,
    /// The tests a model wrote, and what came of them, or why there are none.
    pub written: Option<written::Told>,
    pub merged: Option<String>,
    pub seconds: f64,
}

impl Report {
    pub fn merge(&self) -> bool {
        self.reasons.is_empty()
    }
}

/// Runs the gate on a branch.
pub fn run(o: &Options) -> Result<Report, String> {
    let started = Instant::now();
    let top = PathBuf::from(trees::git(&o.root, &["rev-parse", "--show-toplevel"]).or_else(|_| trees::git(&o.root, &["rev-parse", "--absolute-git-dir"]))?.trim());
    let base_ref = match &o.base {
        Some(b) => b.clone(),
        None => trees::default_base(&top)?,
    };
    let base = trees::commit(&top, &base_ref)?;
    let head = trees::commit(&top, &o.head)?;
    let mut report = Report { base: base.clone(), head: head.clone(), request: o.request.clone().unwrap_or_else(|| trees::messages(&top, &base, &head)), ..Report::default() };
    // What would be on the base branch afterwards is what gets run, not the branch alone.
    let merged = match trees::merge_tree(&top, &base, &head)? {
        Some(tree) => tree,
        None => {
            report.reasons.push(Reason::new("conflict", format!("the branch does not merge into {base_ref} without conflicts")));
            report.seconds = started.elapsed().as_secs_f64();
            return Ok(report);
        }
    };
    let changes = classify::changes(&top, &base, &merged)?;
    report.files = changes.iter().map(|c| (c.path.clone(), c.kind.word())).collect();
    if !changes.is_empty() {
        check(o, &top, &base, &merged, &changes, &mut report)?;
    }
    if request::can_ask(&report.reasons) {
        let diff = trees::git(&top, &["diff", "--no-color", "--no-ext-diff", &base, &merged])?;
        match request::ask(&report.request, &diff, &report.reasons, report.written.as_ref().map_or(&[], |w| w.files.as_slice()), o.question.as_deref()) {
            None => {}
            Some(Ok(v)) => {
                if v.as_requested {
                    report.requested = std::mem::take(&mut report.reasons);
                }
                report.judged = Some(v.why);
            }
            Some(Err(e)) => report.judged = Some(format!("not compared with the request: {e}")),
        }
    }
    if report.merge() && o.merge {
        report.merged = Some(trees::merge(&top, &base_ref, &base, &head, &merged)?);
    }
    report.seconds = started.elapsed().as_secs_f64();
    Ok(report)
}

fn check(o: &Options, top: &Path, base: &str, merged: &str, changes: &[Change], report: &mut Report) -> Result<(), String> {
    // One reason for each why, however many files share it.
    let mut others: Vec<(&str, Vec<&str>)> = Vec::new();
    for c in changes {
        if let Kind::Other(why) = &c.kind {
            match others.iter_mut().find(|(w, _)| w == why) {
                Some((_, paths)) => paths.push(&c.path),
                None => others.push((why, vec![&c.path])),
            }
        }
    }
    for (why, paths) in others {
        let more = if paths.len() > 1 { format!(" (and {} more)", paths.len() - 1) } else { String::new() };
        report.reasons.push(Reason::new("not-code", format!("{}{more}: {why}", paths[0])));
    }
    report.reasons.extend(changes.iter().filter_map(|c| if let Kind::Version(how) = &c.kind { Some(Reason::new("definition", how.clone())) } else { None }));
    report.reasons.extend(weaker::check(top, base, merged, changes));
    let code: Vec<&Change> = changes.iter().filter(|c| matches!(c.kind, Kind::Code(_))).collect();
    if code.is_empty() {
        if may_merge(&report.reasons) {
            let (found, tests) = alone::check(o, top, merged, changes)?;
            report.reasons.extend(found);
            report.evidence.tests = tests;
        }
        if may_merge(&report.reasons) {
            report.reasons.extend(less(o, top, base, merged, changes)?);
        }
        return Ok(());
    }
    // Even when a file above already stops the merge, the difference in behavior is what a
    // person wants to see first, so the code is run all the same.
    let dir = trees::Temp::new()?;
    // The last name is the same in both: some programs name things after their folder.
    let (old, new) = (dir.path().join("old").join("project"), dir.path().join("new").join("project"));
    trees::write(top, base, &old)?;
    trees::write(top, merged, &new)?;
    if code.iter().any(|c| c.kind == Kind::Code(crate::syntax::Language::Python)) {
        trees::built(top, &old);
        trees::built(top, &new);
    }
    // The new tests are inputs for both versions.
    for c in changes.iter().filter(|c| c.kind == Kind::Tests) {
        trees::copy(&new, &old, &c.path);
    }
    trees::same_age(&old);
    trees::same_age(&new);
    let mut found = Vec::new();
    let mut parts: Vec<written::Part> = Vec::new();
    for language in [crate::syntax::Language::Python, crate::syntax::Language::Go] {
        let files: Vec<&Change> = code.iter().copied().filter(|c| c.kind == Kind::Code(language)).collect();
        if files.is_empty() {
            continue;
        }
        let answer = match language {
            crate::syntax::Language::Python => python::check(o, top, dir.path(), &old, &new, &files, &python::Tests { base, changed: changes.iter().filter(|c| c.kind == Kind::Tests).map(|c| c.path.as_str()).collect() }),
            _ => {
                // First the tests of the changed packages: most differences show there, in
                // seconds. The whole suite is run when they show none, or only what the request
                // may have asked for: only its answer can be a merge. Nor does the whole suite
                // finish when a part did not.
                let runs = |all: bool| golang::run(o, dir.path(), &old, &new, &files, all).map(|r| {
                    let (reasons, evidence) = compare::judge(&files, &r);
                    (reasons, evidence, r, all)
                });
                let quick = runs(false);
                if matches!(&quick, Ok((reasons, ..)) if reasons.iter().any(|r| !r.function.is_empty() || r.text.contains(compare::UNFINISHED)) && !request::can_ask(reasons)) { quick } else { runs(true) }
            }
        };
        match answer {
            Ok((reasons, evidence, runs, whole)) => {
                for t in weaker::still_failing(top, base, merged, changes, &evidence.failing) {
                    found.push(Reason::new("not-run", format!("the test {t} is part of the change and fails with it")));
                }
                report.evidence.functions += evidence.functions;
                report.evidence.real += evidence.real;
                report.evidence.generated += evidence.generated;
                report.evidence.tests += evidence.tests;
                report.evidence.unsteady += evidence.unsteady;
                report.evidence.lines += evidence.lines;
                parts.push(written::Part { language, files, reasons, runs, whole });
            }
            Err(e) => found.push(Reason::new("not-run", format!("{} could not be run: {e}", language.name()))),
        }
    }
    found.extend(std::mem::take(&mut report.reasons));
    let all: Vec<Reason> = parts.iter().flat_map(|p| p.reasons.iter().cloned()).chain(found.iter().cloned()).collect();
    let has_gap = all.iter().any(|r| r.gap.is_some());
    let diff = if parts.is_empty() || !has_gap && !o.writes_tests() { String::new() } else { trees::git(top, &["diff", "--no-color", "--no-ext-diff", base, merged])? };
    // Nothing is asked of a model before all tests ran.
    let can_help = !diff.is_empty() && has_gap && parts.iter().all(|p| p.whole) && written::can_help(&all, &report.request, &diff);
    // What the tests check is looked at first, in trees of its own that no written test is ever
    // put into: when they check less, nobody has to be asked.
    if may_merge(&all) || can_help && o.writes_tests() {
        found.extend(less(o, top, base, merged, changes)?);
    }
    let told = |text: &str| Some(written::Told { text: text.into(), ..Default::default() });
    if can_help && !o.writes_tests() {
        report.written = told("not asked for. With --write-tests one writes tests for what did not run, and they run on this machine");
    } else if o.writes_tests() && !diff.is_empty() {
        let all: Vec<Reason> = parts.iter().flat_map(|p| p.reasons.iter().cloned()).chain(found.iter().cloned()).collect();
        if has_gap && can_help && written::can_help(&all, &report.request, &diff) {
            report.written = Some(written::check(o, top, merged, &diff, dir.path(), &mut parts, &mut report.evidence));
        } else if !has_gap && parts.iter().all(|p| p.whole) && written::may_merge(&all, &report.request, &diff) {
            // The last look before a merge.
            report.written = if written::can_attack(&parts) {
                Some(written::check(o, top, merged, &diff, dir.path(), &mut parts, &mut report.evidence))
            } else {
                told("not asked for: no changed file has a function that both versions have")
            };
        }
    }
    report.reasons = parts.into_iter().flat_map(|p| p.reasons).chain(found).collect();
    Ok(())
}

/// Whether nothing stops the merge for good yet.
fn may_merge(reasons: &[Reason]) -> bool {
    reasons.is_empty() || request::can_ask(reasons)
}

/// Only for what would merge without it: whether the project's tests still check as much.
fn less(o: &Options, top: &Path, base: &str, merged: &str, changes: &[Change]) -> Result<Vec<Reason>, String> {
    if changes.iter().any(|c| c.kind == Kind::Tests) { alone::less(o, top, base, merged, changes) } else { Ok(Vec::new()) }
}

// ---- output ----

pub fn headline(r: &Report) -> String {
    match (&r.merged, r.merge()) {
        (Some(commit), _) => format!("MERGED as {}", &commit[..commit.len().min(10)]),
        (None, true) => "WOULD MERGE".into(),
        (None, false) => format!("STOPPED: {}", r.reasons[0].text),
    }
}

/// How many reasons are written out; the rest are counted.
const SHOWN: usize = 12;

pub fn text(r: &Report) -> String {
    let mut out = format!("{}\n", headline(r));
    let e = &r.evidence;
    if e.functions > 0 {
        out.push_str(&format!(
            "\nCompared: {} functions on {} inputs from {} tests and {} generated ones; {} changed lines run\n",
            e.functions, e.real, e.tests, e.generated, e.lines
        ));
        if e.written > 0 {
            out.push_str(&format!("And on {} more inputs from tests a model wrote\n", e.written));
        }
        if e.unsteady > 0 {
            out.push_str(&format!("Left out: {} inputs that got different answers in runs of the same version\n", e.unsteady));
        }
        if r.merge() && r.requested.is_empty() {
            out.push_str("Every answer was the same. That covers these inputs; it is not a proof.\n");
        }
    } else if r.merge() && !r.files.is_empty() {
        match e.tests {
            0 => out.push_str("\nNo code that runs changed.\n"),
            n => out.push_str(&format!("\nOnly tests changed: {n} passed in each of 3 runs.\n")),
        }
    }
    if let Some(w) = &r.written {
        out.push_str(&format!("Tests by a model: {}\n", w.text));
    }
    if let Some(why) = &r.judged {
        out.push_str(&format!("Request: {why}\n"));
    }
    if !r.requested.is_empty() {
        out.push_str("\nDifferent, as a model reads the request:\n");
    }
    for x in r.reasons.iter().chain(&r.requested).take(SHOWN) {
        out.push('\n');
        if x.function.is_empty() {
            out.push_str(&format!("  {}\n", x.text));
            continue;
        }
        out.push_str(&format!("  {}\n    input  {}\n    old    {}\n    new    {}\n", x.function, if x.input.is_empty() { "(none)" } else { &x.input }, x.old, x.new));
        if !x.test.is_empty() {
            let by = if x.written { ", written by a model" } else { "" };
            out.push_str(&format!("    from   {}{by}{}\n", x.test, if x.generated { ", one argument changed by the gate" } else { "" }));
        }
    }
    if r.reasons.len() + r.requested.len() > SHOWN {
        out.push_str(&format!("\n  and {} more (--json lists them)\n", r.reasons.len() + r.requested.len() - SHOWN));
    }
    if !r.files.is_empty() {
        out.push_str("\nFiles\n");
        for (path, kind) in &r.files {
            out.push_str(&format!("  {kind:<10} {path}\n"));
        }
    }
    out
}

pub fn to_json(r: &Report) -> Value {
    json!({
        "ok": true,
        "answer": if r.merge() { "merge" } else { "stop" },
        "merged": r.merged,
        "base": r.base,
        "head": r.head,
        "request": r.request,
        "reasons": r.reasons.iter().map(Reason::to_json).collect::<Vec<_>>(),
        "requested": r.requested.iter().map(Reason::to_json).collect::<Vec<_>>(),
        "judged": r.judged,
        "written": r.written.as_ref().map(|w| json!({ "result": w.text, "files": w.files.iter().map(|(p, t)| json!({ "path": p, "text": t })).collect::<Vec<_>>() })),
        "evidence": { "functions": r.evidence.functions, "real_inputs": r.evidence.real, "generated_inputs": r.evidence.generated, "written_inputs": r.evidence.written, "tests": r.evidence.tests, "unsteady_inputs": r.evidence.unsteady, "changed_lines_run": r.evidence.lines },
        "files": r.files.iter().map(|(p, k)| json!({ "path": p, "kind": k })).collect::<Vec<_>>(),
        "seconds": (r.seconds * 10.0).round() / 10.0,
    })
}

fn options(args: &[String]) -> Result<(Options, bool), String> {
    let mut o = Options::new(std::env::current_dir().map_err(|e| e.to_string())?);
    let mut as_json = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = || it.next().cloned().ok_or_else(|| format!("{a} needs a value"));
        match a.as_str() {
            "--json" => as_json = true,
            "--merge" => o.merge = true,
            "--base" => o.base = Some(value()?),
            "--head" => o.head = value()?,
            "--request" => o.request = Some(value()?),
            "--request-file" => {
                let f = value()?;
                o.request = Some(std::fs::read_to_string(&f).map_err(|e| format!("{f}: {e}"))?);
            }
            "--question" => o.question = Some(std::path::absolute(value()?).map_err(|e| e.to_string())?),
            "--write-tests" => o.write_tests = true,
            "--tests-question" => o.tests_question = Some(std::path::absolute(value()?).map_err(|e| e.to_string())?),
            "--tests-answer" => o.tests_answer = Some(std::path::absolute(value()?).map_err(|e| e.to_string())?),
            "--generate" => o.generate = value()?.parse().map_err(|_| "--generate needs a number")?,
            "--timeout" => o.timeout = Duration::from_secs(value()?.parse().map_err(|_| "--timeout needs seconds")?),
            "--python" => o.python = Some(std::path::absolute(value()?).map_err(|e| e.to_string())?),
            other => return Err(format!("unexpected {other}")),
        }
    }
    Ok((o, as_json))
}

pub fn cli(args: &[String]) -> i32 {
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return 0;
    }
    let (o, as_json) = match options(args) {
        Ok(x) => x,
        Err(e) => {
            eprintln!("codeos gate: {e}\n\n{USAGE}");
            return 2;
        }
    };
    match run(&o) {
        Ok(r) => {
            if as_json {
                println!("{}", to_json(&r));
            } else {
                print!("{}", text(&r));
            }
            i32::from(!r.merge())
        }
        Err(e) => {
            if as_json {
                println!("{}", json!({ "ok": false, "answer": "stop", "error": e }));
            } else {
                eprintln!("STOPPED: {e}");
            }
            1
        }
    }
}

#[cfg(test)]
mod tests;
