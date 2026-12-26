//! Runs the Go tests of both versions with the probe: `instrument.go` puts a wrapper around
//! each function of the changed files in the two temporary folders, `runtime.go` records what
//! the wrappers see.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

use super::Options;
use super::classify::Change;
use super::compare::{Runs, Side};
use super::python::wait;

const INSTRUMENT: &str = include_str!("goprobe/instrument.go");
const RUNTIME: &str = include_str!("goprobe/runtime.go");

/// Runs both versions, the old one twice. `all` runs every package of the modules that
/// changed, else only the packages of the changed files.
pub fn run(o: &Options, work: &Path, old: &Path, new: &Path, files: &[&Change], all: bool) -> Result<Runs, String> {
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
        for tree in [old, new] {
            instrument(&probe, tree, files)?;
        }
    }
    let one = |tree: &Path, name: &str| side(o, work, tree, name, files, all);
    let lost = |_| "a run stopped unexpectedly".to_string();
    let (a, a2, b) = std::thread::scope(|s| {
        let a = s.spawn(|| one(old, "old"));
        let a2 = s.spawn(|| one(old, "again"));
        let b = one(new, "new");
        (a.join(), a2.join(), b)
    });
    let mut runs = Runs { old: a.map_err(lost)??, again: a2.map_err(lost)??, new: b?, ..Runs::default() };
    let mut round = 0;
    // The probe does not say which test made a call, so all of them run again; once only when
    // they take longer than there is time for, which stops the merge already.
    let rounds = if runs.finished() { 2 } else { 1 };
    runs.settle(rounds, |_| {
        round += 1;
        let (a, b) = std::thread::scope(|s| {
            let a = s.spawn(|| one(old, &format!("old-{round}")));
            (a.join(), one(new, &format!("new-{round}")))
        });
        Ok((true, vec![(a.map_err(lost)??, b?)]))
    });
    Ok(runs)
}

fn instrument(probe: &Path, tree: &Path, files: &[&Change]) -> Result<(), String> {
    let here: Vec<&str> = files.iter().map(|c| c.path.as_str()).filter(|f| tree.join(f).is_file()).collect();
    if here.is_empty() {
        return Ok(());
    }
    let list = probe.join("files");
    std::fs::write(&list, here.join("\n")).map_err(|e| e.to_string())?;
    let out = Command::new(probe.join("instrument")).arg("-root").arg(tree).arg("-files").arg(format!("@{}", list.display())).arg("-gen").arg("-runtime").arg(probe.join("runtime.go")).output().map_err(|e| e.to_string())?;
    if out.status.success() { Ok(()) } else { Err(format!("the probe: {}", String::from_utf8_lossy(&out.stderr).trim())) }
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

fn side(o: &Options, work: &Path, tree: &Path, name: &str, files: &[&Change], all: bool) -> Result<Side, String> {
    let stage = if all { "all" } else { "near" };
    let mut s = Side { ended: true, ..Side::default() };
    let mut modules: BTreeMap<PathBuf, (String, BTreeSet<String>)> = BTreeMap::new();
    for c in files {
        let Some((dir, module)) = module(tree, &c.path) else {
            s.tail = "no go.mod: only Go modules are run".into();
            continue;
        };
        let package = Path::new(&c.path).parent().unwrap_or(Path::new("")).strip_prefix(&dir).unwrap_or(Path::new("")).display().to_string();
        // A package that is only in the other version has nothing to run here.
        if tree.join(&c.path).parent().is_some_and(Path::is_dir) {
            modules.entry(dir).or_insert_with(|| (module, BTreeSet::new())).1.insert(format!("./{package}"));
        }
    }
    let home = work.join(format!("home-{name}"));
    std::fs::create_dir_all(&home).map_err(|e| e.to_string())?;
    for (i, (dir, (module, packages))) in modules.into_iter().enumerate() {
        let id = format!("go-{stage}-{name}-{i}");
        let (out, cover, log) = (work.join(&id), work.join(format!("{id}.cover")), work.join(format!("{id}.log")));
        let packages: Vec<String> = packages.into_iter().collect();
        let mut c = Command::new("go");
        c.args(["test", "-json", "-vet=off", "-count=1", "-buildvcs=false", "-covermode=set"])
            .arg(format!("-timeout={}s", o.timeout.as_secs().max(2) - 1))
            .arg(format!("-coverpkg={}", packages.join(",")))
            .arg(format!("-coverprofile={}", cover.display()))
            .args(if all { vec!["./...".to_string()] } else { packages })
            .current_dir(tree.join(&dir))
            .env_clear()
            .envs(std::env::vars_os().filter(|(k, _)| {
                let k = k.to_string_lossy();
                k.starts_with("GO") || k.starts_with("CGO") || ["PATH", "LANG", "TMPDIR", "CC", "HTTPS_PROXY", "HTTP_PROXY", "NO_PROXY", "SSL_CERT_FILE"].contains(&k.as_ref())
            }))
            .envs(caches())
            .env("HOME", &home)
            // The probe is no part of the module's go.sum or vendor list, and needs neither.
            .env("GODEBUG", "randautoseed=0,randseednop=1")
            .env("GATE_SEED", "1")
            .env("GATE_GEN", o.generate.to_string())
            .env("GATE_OUT", &out);
        let tail = wait(c, &log, o.timeout + std::time::Duration::from_secs(60))?;
        let text = std::fs::read(&log).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
        let failed_to_build = read_tests(&text, &mut s);
        if tail.contains("--timeout") || text.contains("panic: test timed out") {
            s.ended = false;
        }
        if s.tests.is_empty() {
            s.tail = failed_to_build.unwrap_or(tail);
        }
        s.read(&out);
        read_cover(&std::fs::read_to_string(&cover).unwrap_or_default(), &module, &dir, &mut s);
    }
    Ok(s)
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
fn read_tests(text: &str, s: &mut Side) -> Option<String> {
    let mut complaint = None;
    let mut said: HashMap<String, String> = HashMap::new();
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
        let Some(test) = v["Test"].as_str() else { continue };
        let name = format!("{}.{test}", v["Package"].as_str().unwrap_or(""));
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

/// Reads a cover profile: `path/file.go:3.20,5.2 2 1` is a block of code and whether it ran.
fn read_cover(text: &str, module: &str, dir: &Path, s: &mut Side) {
    for l in text.lines().skip(1) {
        let Some((file, rest)) = l.rsplit_once(':') else { continue };
        let Some(rel) = file.strip_prefix(module).map(|f| f.trim_start_matches('/')) else { continue };
        let mut it = rest.split([',', ' ']);
        let line = |s: Option<&str>| s.and_then(|p| p.split('.').next()).and_then(|n| n.parse::<usize>().ok());
        let (Some(from), Some(to)) = (line(it.next()), line(it.next())) else { continue };
        let ran = it.next_back().is_some_and(|n| n != "0");
        let file = dir.join(rel).display().to_string();
        // The block's last line is often only its brace, which the next block shares.
        let lines = from..=to.saturating_sub(1).max(from);
        s.code.entry(file.clone()).or_default().extend(lines.clone());
        let hit = s.ran.entry(file).or_default();
        if ran {
            hit.extend(lines);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_tests_and_the_lines_that_ran() {
        let mut s = Side::default();
        let log = "{\"Action\":\"output\",\"Package\":\"a\",\"Test\":\"TestB\",\"Output\":\"    a_test.go:9: got 2\\n\"}\n{\"Action\":\"pass\",\"Package\":\"a\",\"Test\":\"TestA\"}\n{\"Action\":\"fail\",\"Package\":\"a\",\"Test\":\"TestB\"}\n";
        assert_eq!(read_tests(log, &mut s), None);
        assert_eq!(s.tests["a.TestA"], (true, String::new()));
        assert_eq!(s.tests["a.TestB"], (false, "a_test.go:9: got 2".to_string()));
        assert_eq!(read_tests("# a\n./a.go:3:1: undefined: x\n", &mut s).as_deref(), Some("./a.go:3:1: undefined: x"));
        read_cover("mode: set\nexample.com/a/b/c.go:3.20,5.2 2 1\nexample.com/a/b/c.go:7.2,9.3 1 0\n", "example.com/a", Path::new("x"), &mut s);
        assert_eq!(s.ran["x/b/c.go"].iter().copied().collect::<Vec<_>>(), [3, 4]);
        assert!(s.code["x/b/c.go"].contains(&8));
    }
}
