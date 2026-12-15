//! `codeos deps` as the built binary (specs/file-deps.md): a temporary Go module, and this
//! repository. It reads source only, so no language server is needed.

use std::path::{Path, PathBuf};
use std::process::Command;

fn deps(dir: &Path, args: &[&str]) -> (bool, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_codeos")).arg("deps").args(args).current_dir(dir).output().unwrap();
    (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

fn module() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("codeos-deps-e2e-{}", std::process::id()));
    for (name, text) in [
        ("go.mod", "module example.com/shop\n\ngo 1.22\n"),
        ("cart/cart.go", "package cart\n\nimport \"example.com/shop/price\"\n\nfunc Total() int { return price.Of(1) }\n"),
        ("price/price.go", "package price\n\nimport (\n\t\"fmt\"\n\t\"strings\"\n)\n\nfunc Of(n int) int { _ = fmt.Sprint(n); _ = strings.ToUpper(\"\"); return n }\n"),
        ("main.go", "package main\n\nimport \"example.com/shop/cart\"\n\nfunc main() { _ = cart.Total() }\n"),
    ] {
        let p = dir.join(name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    dir
}

#[test]
// spec: file-deps.AC-010
fn a_go_module_end_to_end_and_this_repository() {
    let dir = module();
    let (ok, out, err) = deps(&dir, &["cart/cart.go"]);
    assert!(ok, "{err}");
    assert_eq!(out, "imports (1)\n  price/price.go\nexternal: none\nimported by (1)\n  main.go\n");

    let (ok, out, err) = deps(&dir, &["price/price.go", "--json"]);
    assert!(ok, "{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["file"], "price/price.go");
    assert_eq!(v["imports"], serde_json::json!([]));
    assert_eq!(v["external"], serde_json::json!(["fmt", "strings"]));
    assert_eq!(v["imported_by"], serde_json::json!(["cart/cart.go"]));

    let (ok, _, err) = deps(&dir, &["go.mod"]);
    assert!(!ok && err.contains("Rust, Go, TypeScript, JavaScript and Python"), "{err}");
    assert_eq!(Command::new(env!("CARGO_BIN_EXE_codeos")).args(["deps"]).output().unwrap().status.code(), Some(2));
    std::fs::remove_dir_all(&dir).ok();

    let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
    let (ok, out, err) = deps(repo, &["src/query.rs", "--json"]);
    assert!(ok, "{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let has = |key: &str, path: &str| v[key].as_array().unwrap().iter().any(|p| p == path);
    assert!(has("imports", "src/cli.rs"), "{v}");
    assert!(has("imported_by", "src/main.rs"), "{v}");
    assert!(has("imported_by", "src/mcp.rs"), "{v}");
}
