//! Runs the Python tests of both versions with the probe (`gate_pyprobe.py`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::json;

use super::{Evidence, Options, Reason};
use super::classify::Change;
use super::compare::{Runs, Side};

const PROBE: &str = include_str!("gate_pyprobe.py");

/// The test files that name a changed function or a changed module, the most telling first.
pub fn related(new: &Path, files: &[&Change]) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    for c in files {
        let stem = c.path.rsplit('/').next().unwrap_or("").trim_end_matches(".py");
        if !matches!(stem, "__init__" | "utils" | "base" | "core" | "main") {
            words.push(stem.to_string());
        }
        words.extend(c.functions.iter().filter(|f| f.changed).filter_map(|f| f.name.rsplit('.').next()).filter(|n| n.len() > 3 && !n.starts_with("__")).map(str::to_string));
    }
    let mut found = Vec::new();
    for e in ignore::WalkBuilder::new(new).standard_filters(false).build().flatten() {
        let Ok(rel) = e.path().strip_prefix(new) else { continue };
        let rel = rel.display().to_string();
        if !crate::testcli::is_test_file(crate::syntax::Language::Python, &rel) || !e.path().is_file() {
            continue;
        }
        let text = std::fs::read_to_string(e.path()).unwrap_or_default();
        let hits: usize = words.iter().map(|w| text.matches(w.as_str()).count()).sum();
        if hits > 0 {
            found.push((hits, rel));
        }
    }
    found.sort_by(|a, b| b.cmp(a));
    found.into_iter().map(|f| f.1).collect()
}

/// Test files run at once, before anything is known of the others.
const QUICK: usize = 8;

/// A copy of a tree beside it, in a folder whose name is as long.
pub fn twin(tree: &Path, name: &str) -> Result<PathBuf, String> {
    let to = tree.parent().and_then(Path::parent).ok_or("no folder")?.join(name).join(tree.file_name().unwrap_or_default());
    if !to.exists() {
        std::fs::create_dir_all(to.parent().unwrap_or(&to)).map_err(|e| e.to_string())?;
        let out = Command::new("cp").arg("-a").arg(tree).arg(&to).output().map_err(|e| format!("cp: {e}"))?;
        if !out.status.success() {
            return Err(format!("cp: {}", String::from_utf8_lossy(&out.stderr).trim()));
        }
    }
    Ok(to)
}

/// The interpreter with the project's packages, and the folder with the probe.
fn prepare(o: &Options, top: &Path, work: &Path) -> Result<(PathBuf, PathBuf, bool), String> {
    let python = match &o.python {
        Some(p) => p.clone(),
        None => {
            let env = crate::python::project_env(top);
            if !env.exists() {
                return Err(format!("{} does not exist: create the project's environment, or give --python", env.python.display()));
            }
            env.python
        }
    };
    let probe = work.join("probe");
    std::fs::create_dir_all(&probe).and_then(|()| std::fs::write(probe.join("gate_pyprobe.py"), PROBE)).map_err(|e| e.to_string())?;
    // Before 3.3 pytest had no --rootdir; it finds the folder by itself then.
    let mut c = Command::new(&python);
    c.args(["-c", "import sys, pytest; sys.exit(tuple(int(n) for n in pytest.__version__.split('.')[:2]) < (3, 3))"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    let rootdir = c.status().is_ok_and(|s| s.success());
    Ok((python, probe, rootdir))
}

/// Runs test files or folders three times at once, recording only how the tests end.
pub fn alone(o: &Options, top: &Path, work: &Path, tree: &Path, tests: &[String]) -> Result<(Vec<Side>, Vec<Reason>), String> {
    let (python, probe, rootdir) = prepare(o, top, work)?;
    let r = &Runner { o, python, probe, rootdir, old: tree, new: tree, files: &[] };
    let trees = super::alone::three(tree)?;
    let sides: Vec<Side> = std::thread::scope(|s| {
        let runs: Vec<_> = trees.iter().map(|t| s.spawn(move || r.side(t, true, &Pass::Files(tests)))).collect();
        runs.into_iter().map(|r| r.join().map_err(|_| "a run stopped unexpectedly".to_string())?).collect::<Result<_, String>>()
    })?;
    let lacks = missing(&sides[0], &r.python);
    Ok((sides, lacks))
}

/// Runs the tests of two versions, each with its own files, and counts what they check.
pub fn counted(o: &Options, top: &Path, work: &Path, versions: [(&Path, &[String]); 2]) -> Result<[Side; 2], String> {
    let (python, probe, rootdir) = prepare(o, top, work)?;
    let r = &Runner { o, python, probe, rootdir, old: versions[0].0, new: versions[1].0, files: &[] };
    let [old, new] = std::thread::scope(|s| versions.map(|(tree, tests)| s.spawn(move || r.side(tree, true, &Pass::Checks(tests)))).map(|t| t.join().unwrap_or_else(|_| Err("a run stopped unexpectedly".into()))));
    Ok([old?, new?])
}

/// What one run of pytest is for.
enum Pass<'a> {
    /// Record what the changed files answer, in these test files.
    Files(&'a [String]),
    /// The same in these tests.
    Tests(&'a [String]),
    /// Only look which tests enter what changed, in all tests, these files first.
    Reach(&'a [String]),
    /// Only count what the tests in these files and folders check.
    Checks(&'a [String]),
}

struct Runner<'a> {
    o: &'a Options,
    python: PathBuf,
    probe: PathBuf,
    rootdir: bool,
    old: &'a Path,
    new: &'a Path,
    files: &'a [&'a Change],
}

/// The changed test files, and the version they were in before.
pub struct Tests<'a> {
    pub base: &'a str,
    pub changed: Vec<&'a str>,
}

/// New tests are inputs for both versions, but one that imports what the change adds does not
/// load with the old version, and neither does anything else in its file. There the old version
/// gets the file as it was: what the old tests call is compared all the same. When that is not
/// enough (what the test files share does not load), it gets all of them. Says which.
fn mend(top: &Path, t: &Tests, trees: &[&Path], old: &Side, new: &Side) -> Vec<(String, String)> {
    let broken: Vec<(&str, &str)> = old.tests.iter().filter(|(f, r)| !r.0 && !f.contains("::") && new.tests.get(*f).is_none_or(|n| n.0)).map(|(f, r)| (f.as_str(), r.1.as_str())).collect();
    let nothing = old.passed() == 0 && new.passed() > 0;
    if broken.is_empty() && !nothing {
        return Vec::new();
    }
    let all = nothing || broken.iter().any(|b| !t.changed.contains(&b.0));
    let line = |w: &str| w.lines().rev().map(|l| l.trim_start_matches('E').trim()).find(|l| !l.is_empty()).unwrap_or("no test of it ran").to_string();
    let why = |f: &str| line(broken.iter().find(|b| b.0 == f).or(broken.first()).map_or(old.tail.as_str(), |b| b.1));
    let mut out = Vec::new();
    for f in t.changed.iter().filter(|f| all || broken.iter().any(|b| b.0 == **f)) {
        // One that is new has nothing to be compared with, and would not load any better.
        let text = super::trees::git(top, &["show", &format!("{}:{f}", t.base)]).ok();
        for tree in trees {
            let at = tree.join(f);
            let _ = match &text {
                Some(text) => std::fs::write(at, text),
                None => std::fs::remove_file(at),
            };
        }
        if f.ends_with(".py") {
            out.push((f.to_string(), why(f)));
        }
    }
    out
}

/// Runs both versions, the old one twice, and compares. First the test files that name what
/// changed: most differences show there, in seconds. Only when they show none are all tests run
/// once in both versions, looking only which of them enter what changed; those are then
/// recorded and compared. A test that enters none of it runs the same code in both versions.
/// Also says whether all tests ran.
pub fn check(o: &Options, top: &Path, work: &Path, old: &Path, new: &Path, files: &[&Change], tests: &Tests) -> Result<(Vec<Reason>, Evidence, Runs, bool), String> {
    let (python, probe, rootdir) = prepare(o, top, work)?;
    let r = Runner { o, python, probe, rootdir, old, new, files };
    let named = related(new, files);
    // A difference that the request may have asked for does not end the run: a merge needs all tests.
    let is_shown = |found: &[Reason]| found.iter().any(|x| !x.function.is_empty()) && !super::request::can_ask(found);
    let again = twin(old, "ol2")?;
    let mut runs = Runs::default();
    let mut as_before: Vec<(String, String)> = Vec::new();
    if !named.is_empty() {
        let quick = Pass::Files(&named[..named.len().min(QUICK)]);
        runs = r.record(&quick)?;
        for _ in 0..2 {
            let more: Vec<_> = mend(top, tests, &[old, &again], &runs.old, &runs.new).into_iter().filter(|m| !as_before.iter().any(|b| b.0 == m.0)).collect();
            if more.is_empty() {
                break;
            }
            as_before.extend(more);
            runs = r.record(&quick)?;
        }
        runs.as_before.clone_from(&as_before);
        let (reasons, evidence) = super::compare::judge(files, &runs);
        if is_shown(&reasons) {
            return Ok((reasons, evidence, runs, false));
        }
    }
    let (first, second) = std::thread::scope(|s| {
        let a = s.spawn(|| r.side(old, false, &Pass::Reach(&named)));
        let b = r.side(new, true, &Pass::Reach(&named));
        (a.join().unwrap_or_else(|_| Err("a run stopped unexpectedly".into())), b)
    });
    let (mut first, second) = (first?, second?);
    for _ in 0..2 {
        let more: Vec<_> = mend(top, tests, &[old, &again], &first, &second).into_iter().filter(|m| !as_before.iter().any(|b| b.0 == m.0)).collect();
        if more.is_empty() {
            break;
        }
        as_before.extend(more);
        runs = Runs::default();
        first = r.side(old, false, &Pass::Reach(&named))?;
    }
    let needed = needed(files, &first, &second);
    let of_old: Vec<String> = needed.iter().filter(|t| first.collected.contains(t) || !as_before.iter().any(|(f, _)| t.starts_with(&format!("{f}::")))).cloned().collect();
    let has = |s: &Side| s.unfinished(if std::ptr::eq(s, &runs.new) { &needed } else { &of_old }).next().is_none();
    if !needed.is_empty() && !(has(&runs.old) && has(&runs.again) && has(&runs.new)) {
        runs = r.record(&Pass::Tests(&needed))?;
    }
    runs.needed = needed;
    runs.as_before = as_before;
    runs.all = Some(Box::new((first, second)));
    let (mut reasons, evidence) = super::compare::judge(files, &runs);
    if reasons.iter().any(|x| matches!(x.kind, "not-run" | "not-compared" | "not-run-line")) {
        reasons.extend(missing(runs.all.as_deref().map_or(&runs.new, |a| &a.1), &r.python));
    }
    Ok((reasons, evidence, runs, true))
}

/// Tests that a model wrote, put into both trees after `check`.
pub struct Written<'a> {
    runner: Runner<'a>,
    /// Their paths.
    tests: Vec<String>,
}

impl<'a> Written<'a> {
    pub fn new(o: &'a Options, top: &Path, work: &Path, old: &'a Path, new: &'a Path, files: &'a [&'a Change], tests: &[String]) -> Result<Written<'a>, String> {
        let (python, probe, rootdir) = prepare(o, top, work)?;
        Ok(Written { runner: Runner { o, python, probe, rootdir, old, new, files }, tests: tests.to_vec() })
    }

    /// Both versions, the old one twice, with some of the tests; none: all.
    pub fn runs(&self, tests: &[String]) -> Result<Runs, String> {
        self.runner.record(&if tests.is_empty() { Pass::Files(&self.tests) } else { Pass::Tests(tests) })
    }

    /// The new version alone.
    pub fn alone(&self, tests: &[String]) -> Result<Side, String> {
        self.runner.side(self.runner.new, true, &Pass::Tests(tests))
    }
}

/// The tests that enter what changed in either version, those that do not end alike in both,
/// and one that loads each changed file.
fn needed(files: &[&Change], old: &Side, new: &Side) -> Vec<String> {
    let changed: BTreeSet<String> = files.iter().flat_map(|c| c.functions.iter().filter(|f| f.changed).map(|f| format!("{}::{}", c.path, f.name))).collect();
    // A changed line outside functions (a constant, a base class) can matter to any function
    // of its file.
    let outside: BTreeSet<&str> = files.iter().filter(|c| c.outside).map(|c| c.path.as_str()).collect();
    let mut keys: BTreeSet<&str> = BTreeSet::new();
    let mut entered: BTreeSet<&str> = BTreeSet::new();
    for (key, functions, of) in old.reach.iter().chain(&new.reach) {
        if functions.iter().any(|f| changed.contains(f)) || of.iter().any(|f| outside.contains(f.as_str())) {
            keys.insert(if key == "." { "" } else { key });
            entered.extend(of.iter().map(String::as_str));
        }
    }
    let covers = |key: &str, test: &str| key.is_empty() || test.strip_prefix(key).is_some_and(|rest| rest.is_empty() || rest.starts_with([':', '[', '/']));
    let mut prefixes: Vec<&str> = keys.iter().copied().filter(|k| !new.tests.contains_key(*k)).collect();
    prefixes.dedup();
    let mut out: Vec<String> = Vec::new();
    for t in &new.collected {
        let ends = |s: &Side| s.tests.get(t).map(|x| x.0);
        if keys.contains(t.as_str()) || prefixes.iter().any(|k| covers(k, t)) || (old.tests.contains_key(t) && ends(old) != ends(new)) {
            out.push(t.clone());
        }
    }
    let have: BTreeSet<String> = out.iter().cloned().collect();
    for c in files.iter().filter(|c| !entered.contains(c.path.as_str())) {
        let by = new.loads.get(&c.path).or_else(|| old.loads.get(&c.path)).map(String::as_str);
        if let Some(t) = by.and_then(|by| new.collected.iter().find(|t| covers(if by == "." { "" } else { by }, t)))
            && !have.contains(t)
        {
            out.push(t.clone());
        }
    }
    out
}

/// What the tests' environment lacks, with the command that adds it.
fn missing(side: &Side, python: &Path) -> Vec<Reason> {
    let mut lacks: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    let failed = side.tests.iter().filter(|(_, t)| !t.0).map(|(name, t)| (name.as_str(), t.1.as_str()));
    for (test, why) in failed {
        if let Some(p) = lacking(why) {
            lacks.entry(p).or_default().push(test);
        }
    }
    if let Some(p) = lacking(&side.tail) {
        lacks.entry(p).or_default();
    }
    let say = |(package, tests): (String, Vec<&str>)| {
        let who = match tests[..] {
            [] => "the test run".to_string(),
            [t] => t.to_string(),
            [t, ..] => format!("{t} and {} more", tests.len() - 1),
        };
        Reason::new("missing", format!("{package} is not installed (needed by {who}): {} -m pip install {package}", python.display()))
    };
    lacks.into_iter().map(say).collect()
}

/// The package an error says is not there, by the name it is installed under.
fn lacking(why: &str) -> Option<String> {
    let after = |mark: &str| why.split_once(mark).map(|x| x.1);
    let word = |s: &str| s.chars().take_while(|c| c.is_alphanumeric() || "_-".contains(*c)).collect::<String>();
    let module = after("No module named '").or_else(|| after("No module named ")).map(word);
    let named = || after("requires the ").and_then(|r| r.split_once(" package")).map(|x| x.0.to_string()).filter(|p| !p.contains(' '));
    let fixture = || {
        Some(match word(after("fixture '")?).as_str() {
            "mocker" => "pytest-mock",
            "benchmark" => "pytest-benchmark",
            "httpx_mock" => "pytest-httpx",
            "requests_mock" => "requests-mock",
            "event_loop" => "pytest-asyncio",
            "aiohttp_client" => "pytest-aiohttp",
            "freezer" => "pytest-freezer",
            "snapshot" => "syrupy",
            _ => return None,
        }.to_string())
    };
    let plugin = || why.contains("async def functions are not natively supported").then(|| "pytest-asyncio".to_string());
    let name = module.or_else(named).or_else(fixture).or_else(plugin).filter(|n| !n.is_empty())?;
    Some(match name.as_str() {
        "yaml" => "pyyaml",
        "dateutil" => "python-dateutil",
        "attr" => "attrs",
        "PIL" => "pillow",
        "bs4" => "beautifulsoup4",
        "pkg_resources" => "setuptools",
        "dotenv" => "python-dotenv",
        "sklearn" => "scikit-learn",
        other => other,
    }.to_string())
}

impl Runner<'_> {
    /// Runs the old version twice and the new one once, then what differs again.
    fn record(&self, pass: &Pass) -> Result<Runs, String> {
        // The second run has a folder of its own: what tests write into the project would meet.
        let again = twin(self.old, "ol2")?;
        // Side by side also in time: a busy machine is the same for all.
        let three = |pass: &Pass| {
            let (a, b, c) = std::thread::scope(|s| {
                let a = s.spawn(|| self.side(self.old, false, pass));
                let b = s.spawn(|| self.side(&again, false, pass));
                let c = self.side(self.new, true, pass);
                (a.join(), b.join(), c)
            });
            let lost = |_| "a run stopped unexpectedly".to_string();
            Ok::<_, String>((a.map_err(lost)??, b.map_err(lost)??, c?))
        };
        let (a, a2, b) = three(pass)?;
        let mut runs = Runs { old: a, again: a2, new: b, ..Runs::default() };
        let mut new_again = None;
        // Runs that are out of time stop the merge already: once more is enough for what they show.
        let rounds = if runs.finished() { 3 } else { 1 };
        runs.settle(rounds, |only| {
            let twice = match &new_again {
                Some(t) => t,
                None => new_again.insert(twin(self.new, "ne2")?),
            };
            // Both versions twice: a test can go another way when it runs without the others, so
            // only runs of the same tests say whether a version differs from itself. A call the
            // gate made up has no test, and needs all of them for the same values.
            let some = Pass::Tests(only);
            let pass = if only.is_empty() { pass } else { &some };
            let (a, a2, b) = three(pass)?;
            Ok((only.is_empty(), vec![(a, b), (a2, self.side(twice, true, pass)?)]))
        });
        Ok(runs)
    }

    /// One run in a tree.
    fn side(&self, tree: &Path, is_new: bool, pass: &Pass) -> Result<Side, String> {
        let paths: Vec<&str> = self.files.iter().map(|c| c.path.as_str()).collect();
        let functions = |both: bool| -> Vec<String> { self.files.iter().flat_map(|c| c.functions.iter().filter(move |f| f.changed && (!both || f.old.is_some() && f.new.is_some())).map(|f| format!("{}::{}", c.path, f.name))).collect() };
        // Everything a run writes is beside its tree and new for each run. The folders of the two
        // versions differ in one name of the same length, which the probe takes out of the answers.
        let own = tree.parent().ok_or("no folder")?.join("run");
        let _ = std::fs::remove_dir_all(&own);
        let (home, tmp, out) = (own.join("home"), own.join("tmp"), own.join("out"));
        for d in [&home, &tmp] {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        let mut path = vec![self.probe.clone(), tree.join("src"), tree.to_path_buf()];
        path.retain(|p| p.is_dir());
        let mut c = Command::new(&self.python);
        // The project's own options stay out (coverage, parallel runs): the probe needs one process.
        // Nor does a warning fail a test: both versions would be stopped by what a newer library says.
        c.args(["-m", "pytest", "-q", "-p", "gate_pyprobe", "-p", "no:cacheprovider", "-o", "addopts=", "-W", "default", "--continue-on-collection-errors"])
            .args(self.rootdir.then(|| format!("--rootdir={}", tree.display())))
            .current_dir(tree)
            .env_clear()
            .envs(std::env::vars_os().filter(|(k, _)| ["PATH", "LANG", "LC_ALL", "LD_LIBRARY_PATH", "VIRTUAL_ENV"].iter().any(|n| k == n)))
            .env("HOME", &home)
            .env("TMPDIR", &tmp)
            .env("GATE_NOW", super::trees::now().to_string())
            .env("PYTHONPATH", std::env::join_paths(path).map_err(|e| e.to_string())?)
            .env("PYTHONHASHSEED", if self.files.is_empty() && !matches!(pass, Pass::Checks(_)) { "random" } else { "0" })
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .env("GATE_ROOT", tree)
            .env("GATE_FILES", json!(paths).to_string())
            .env("GATE_FOCUS", json!(functions(false)).to_string())
            .env("GATE_MAKE", json!(functions(true)).to_string())
            .env("GATE_LINES", json!(self.files.iter().map(|c| (c.path.as_str(), if is_new { &c.new_lines } else { &c.old_lines })).collect::<BTreeMap<_, _>>()).to_string())
            .env("GATE_GEN", self.o.generate.to_string())
            // The run ends by itself before it is stopped, and what it has is written.
            .env("GATE_DEADLINE", (self.o.timeout.as_secs_f64() * 0.8).to_string())
            .env("GATE_OUT", &out);
        match pass {
            Pass::Files(files) => {
                c.args(*files);
            }
            Pass::Tests(tests) => {
                let select = own.join("select");
                std::fs::write(&select, json!(tests).to_string()).map_err(|e| e.to_string())?;
                let mut seen = BTreeSet::new();
                c.env("GATE_SELECT", select).args(tests.iter().map(|t| t.split("::").next().unwrap_or(t)).filter(|f| seen.insert(*f)));
            }
            Pass::Checks(files) => {
                c.env("GATE_MODE", "checks").args(*files);
            }
            Pass::Reach(first) => {
                c.env("GATE_MODE", "reach").env("GATE_FIRST", json!(first).to_string());
            }
        }
        // `python -m pytest` starts in the tree: a package folder there is found before the
        // installed one.
        let tail = wait(c, &own.join("log"), self.o.timeout)?;
        let mut s = Side { tail, ..Side::default() };
        s.read(&out);
        Ok(s)
    }
}

/// Runs a command in its own process group with its output in `log`, stops the whole tree at
/// the limit, and gives back the last lines that say something.
pub fn wait(mut c: Command, log: &PathBuf, limit: Duration) -> Result<String, String> {
    use std::os::unix::process::CommandExt;
    let file = std::fs::File::create(log).map_err(|e| e.to_string())?;
    let err = file.try_clone().map_err(|e| e.to_string())?;
    let _running = crate::proctree::Running::start();
    let mut child = c.stdin(Stdio::null()).stdout(file).stderr(err).process_group(0).spawn().map_err(|e| format!("{}: {e}", c.get_program().to_string_lossy()))?;
    let until = Instant::now() + limit;
    let mut late = false;
    while matches!(child.try_wait(), Ok(None)) {
        if crate::proctree::signaled().is_some() {
            crate::proctree::stop(&mut child);
            return Err("stopped".into());
        }
        if Instant::now() > until {
            crate::proctree::stop(&mut child);
            late = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    if late {
        return Ok(format!("stopped after {} s (--timeout)", limit.as_secs()));
    }
    let text = String::from_utf8_lossy(&std::fs::read(log).unwrap_or_default()).into_owned();
    // The first error of a file that does not load says more than the summary.
    let errors = || text.lines().filter(|l| l.starts_with("E   "));
    if let Some(e) = errors().find(|e| lacking(e).is_some()).or_else(|| errors().next()) {
        return Ok(e[1..].trim().to_string());
    }
    let last: Vec<&str> = text.lines().rev().filter(|l| l.chars().any(char::is_alphanumeric)).take(3).collect();
    Ok(last.into_iter().rev().map(str::trim).collect::<Vec<_>>().join("; "))
}
