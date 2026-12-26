//! Runs the Python tests of both versions with the probe (`gate_pyprobe.py`).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::Options;
use super::classify::Change;
use super::compare::{Runs, Side};

const PROBE: &str = include_str!("gate_pyprobe.py");

/// The test files that name a changed function or a changed module, for a first quick run.
/// Empty when none does or most of them do: then only the whole suite is worth running.
pub fn related(new: &Path, files: &[&Change]) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    for c in files {
        let stem = c.path.rsplit('/').next().unwrap_or("").trim_end_matches(".py");
        if !matches!(stem, "__init__" | "utils" | "base" | "core" | "main") {
            words.push(stem.to_string());
        }
        words.extend(c.functions.iter().filter(|f| f.changed).filter_map(|f| f.name.rsplit('.').next()).filter(|n| n.len() > 3 && !n.starts_with("__")).map(str::to_string));
    }
    let mut tests = Vec::new();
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
            found.push((hits, rel.clone()));
        }
        tests.push(rel);
    }
    if found.len() * 3 > tests.len() * 2 || tests.len() < 4 {
        return Vec::new();
    }
    found.sort_by(|a, b| b.cmp(a));
    found.into_iter().take(12).map(|f| f.1).collect()
}

/// Runs both versions, the old one twice; `tests` empty runs the whole suite.
pub fn run(o: &Options, top: &Path, work: &Path, old: &Path, new: &Path, files: &[&Change], tests: &[String]) -> Result<Runs, String> {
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
    // The second run has a folder of its own: what tests write into the project would meet.
    let again = twin(old, "ol2")?;
    let one = |tree: &Path, only: &[String]| side(o, &python, &probe, tree, files, tests, only);
    // Side by side also in time: a busy machine is the same for both.
    let three = |only: &[String], trees: [&Path; 3]| {
        let (a, b, c) = std::thread::scope(|s| {
            let a = s.spawn(|| one(trees[0], only));
            let b = s.spawn(|| one(trees[1], only));
            let c = one(trees[2], only);
            (a.join(), b.join(), c)
        });
        let lost = |_| "a run stopped unexpectedly".to_string();
        Ok::<_, String>((a.map_err(lost)??, b.map_err(lost)??, c?))
    };
    let (a, a2, b) = three(&[], [old, &again, new])?;
    let mut runs = Runs { old: a, again: a2, new: b, more: Vec::new() };
    let mut new_again = None;
    runs.settle(3, |only| {
        let twice = match &new_again {
            Some(t) => t,
            None => new_again.insert(twin(new, "ne2")?),
        };
        // Both versions twice: a test can go another way when it runs without the others, so
        // only runs of the same tests say whether a version differs from itself.
        let (a, a2, b) = three(only, [old, &again, new])?;
        Ok((false, vec![(a, b), (a2, one(twice, only)?)]))
    });
    Ok(runs)
}

/// A copy of a tree beside it, in a folder whose name is as long.
fn twin(tree: &Path, name: &str) -> Result<PathBuf, String> {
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

/// One run of `tests` in a tree, or of `only` some tests by their full names.
fn side(o: &Options, python: &Path, probe: &Path, tree: &Path, files: &[&Change], tests: &[String], only: &[String]) -> Result<Side, String> {
    let paths: Vec<&str> = files.iter().map(|c| c.path.as_str()).collect();
    let focus: Vec<String> = files.iter().flat_map(|c| c.functions.iter().filter(|f| f.changed).map(|f| format!("{}::{}", c.path, f.name))).collect();
    // Everything a run writes is beside its tree and new for each run. The folders of the two
    // versions differ in one name of the same length, which the probe takes out of the answers.
    let own = tree.parent().ok_or("no folder")?.join("run");
    let _ = std::fs::remove_dir_all(&own);
    let (home, tmp, out) = (own.join("home"), own.join("tmp"), own.join("out"));
    for d in [&home, &tmp] {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    let mut picked: Vec<String> = only.iter().map(|t| t.split("::").next().unwrap_or(t).to_string()).filter(|f| tree.join(f).is_file()).collect();
    picked.sort();
    picked.dedup();
    let mut path = vec![probe.to_path_buf(), tree.join("src"), tree.to_path_buf()];
    path.retain(|p| p.is_dir());
    let mut c = Command::new(python);
    // The project's own options stay out (coverage, parallel runs): the probe needs one process.
    // Nor does a warning fail a test: both versions would be stopped by what a newer library says.
    c.args(["-m", "pytest", "-q", "-p", "gate_pyprobe", "-p", "no:cacheprovider", "-o", "addopts=", "-W", "default", "--continue-on-collection-errors"])
        .args(if picked.is_empty() { tests } else { &picked })
        .current_dir(tree)
        .env_clear()
        .envs(std::env::vars_os().filter(|(k, _)| ["PATH", "LANG", "LC_ALL", "LD_LIBRARY_PATH", "VIRTUAL_ENV"].iter().any(|n| k == n)))
        .env("HOME", &home)
        .env("TMPDIR", &tmp)
        .env("GATE_NOW", super::trees::now().to_string())
        .env("GATE_ONLY", serde_json::json!(only).to_string())
        .env("PYTHONPATH", std::env::join_paths(path).map_err(|e| e.to_string())?)
        .env("PYTHONHASHSEED", "0")
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .env("GATE_ROOT", tree)
        .env("GATE_FILES", serde_json::json!(paths).to_string())
        .env("GATE_FOCUS", serde_json::json!(focus).to_string())
        .env("GATE_GEN", o.generate.to_string())
        .env("GATE_OUT", &out);
    // `python -m pytest` starts in the tree: a package folder there is found before the
    // installed one.
    let tail = wait(c, &own.join("log"), o.timeout)?;
    let mut s = Side { tail, ..Side::default() };
    s.read(&out);
    Ok(s)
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
    if let Some(e) = text.lines().find(|l| l.starts_with("E   ")) {
        return Ok(e[1..].trim().to_string());
    }
    let last: Vec<&str> = text.lines().rev().filter(|l| l.chars().any(char::is_alphanumeric)).take(3).collect();
    Ok(last.into_iter().rev().map(str::trim).collect::<Vec<_>>().join("; "))
}
