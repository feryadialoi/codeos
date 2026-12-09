//! Test lenses: a dim `▶ Run  ⏵ Debug` after the header of each test, clickable, and the
//! result of the last run (`✓ passed`, `✗ failed`) until the file is edited.
//!
//! The lens is drawn at the end of the test's header line, not as a line of its own: a
//! virtual row would make the screen row to buffer line mapping (scrolling, clicks, folds,
//! wrapping) differ from the buffer's own.

use std::collections::HashMap;
use std::path::PathBuf;

use ratatui::style::Color;

use crate::app::App;
use crate::syntax::Language;
use crate::testrun::{self, Scope, Status};

/// A test in a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TestMark {
    /// The line the lens is drawn on: the `#[test]` attribute for Rust, else the declaration.
    pub lens_line: usize,
    /// The line where the name is declared; the cursor goes here to run the test.
    pub decl_line: usize,
    pub name: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Click {
    Run,
    Debug,
}

/// One piece of a lens.
pub struct Piece {
    pub text: String,
    pub click: Option<Click>,
    pub color: Option<Color>,
}

/// The pieces of a lens after a header line's code, given the test's last run.
/// `debug` is false where there is nothing to debug (a Makefile target).
pub fn pieces(status: Option<Status>, debug: bool) -> Vec<Piece> {
    let plain = |t: &str, click| Piece { text: t.to_string(), click, color: None };
    let mut out = vec![plain("  ", None), plain("▶ Run", Some(Click::Run))];
    if debug {
        out.extend([plain("  ", None), plain("⏵ Debug", Some(Click::Debug))]);
    }
    let result = match status {
        Some(Status::Running) => Some(("… running", Color::Yellow)),
        Some(Status::Passed) => Some(("✓ passed", Color::Green)),
        Some(Status::Failed(_)) => Some(("✗ failed", Color::Red)),
        None => None,
    };
    if let Some((text, color)) = result {
        out.push(plain("  ", None));
        out.push(Piece { text: text.to_string(), click: None, color: Some(color) });
    }
    out
}

/// Every test in a file, in order, found with the Run Test detectors.
pub fn test_marks(language: Language, lines: &[&str]) -> Vec<TestMark> {
    let mut out = Vec::new();
    if language == Language::Http {
        let doc = crate::http::parse(&lines.join("\n"));
        return doc
            .requests
            .into_iter()
            .map(|r| TestMark { lens_line: r.line, decl_line: r.line, name: r.name.unwrap_or_else(|| format!("{} {}", r.method, r.url)) })
            .collect();
    }
    if language == Language::Sql || language == Language::MongoDb {
        let text = lines.join("\n");
        let list = if language == Language::Sql { crate::db::statements(&text) } else { crate::db::mongo_blocks(&text) };
        return list.into_iter().map(|s| TestMark { lens_line: s.first, decl_line: s.first, name: s.text }).collect();
    }
    if language == Language::Robot || language == Language::Gherkin {
        let text = lines.join("\n");
        let list = if language == Language::Robot { crate::robot::tests(&text) } else { crate::gherkin::scenarios(&text) };
        return list.into_iter().map(|(name, line, _)| TestMark { lens_line: line, decl_line: line, name }).collect();
    }
    if language == Language::Makefile {
        let text = lines.join("\n");
        let rules = crate::syntax::make_rules(&text);
        return rules.into_iter().map(|(line, _, name)| TestMark { lens_line: line, decl_line: line, name }).collect();
    }
    for (i, line) in lines.iter().enumerate() {
        let (name, lens_line) = match language {
            Language::Rust => {
                if testrun::declared(line, "fn").is_none() {
                    continue;
                }
                let Some(name) = testrun::rust_test(lines, i) else { continue };
                // The topmost test attribute of the block directly above the fn.
                let mut top = i;
                for j in (0..i).rev() {
                    let t = lines[j].trim();
                    if t.starts_with("#[") && t.contains("test") {
                        top = j;
                    } else if !(t.starts_with("#[") || t.starts_with("//")) {
                        break;
                    }
                }
                (name, top)
            }
            Language::Go => {
                if testrun::declared(line, "func").is_none() {
                    continue;
                }
                let Some(name) = testrun::go_test(lines, i) else { continue };
                (name, i)
            }
            Language::Python => {
                let t = line.trim_start();
                if !(t.starts_with("def ") || t.starts_with("async def ")) {
                    continue;
                }
                let Some(name) = testrun::python_test(lines, i) else { continue };
                (name, i)
            }
            Language::JavaScript | Language::TypeScript | Language::Tsx => {
                // js_test looks upward, so the line itself must be the test call.
                let t = line.trim_start();
                if !["it(", "test(", "it.only(", "test.only("].iter().any(|c| t.starts_with(c)) {
                    continue;
                }
                let Some(name) = testrun::js_test(lines, i) else { continue };
                (name, i)
            }
            _ => return out,
        };
        out.push(TestMark { lens_line, decl_line: i, name });
    }
    out
}

/// The tests of each file, by path, for the revision of the text they were found in.
#[derive(Default)]
pub struct Cache {
    files: HashMap<PathBuf, (u64, Vec<TestMark>)>,
}

impl App {
    /// The tests of the tab's file (empty when lenses are off or it has none).
    pub fn lens_marks(&mut self, tab: usize) -> Vec<TestMark> {
        if !self.test_lens {
            return Vec::new();
        }
        let Some(e) = self.tabs.get(tab) else { return Vec::new() };
        let (Some(path), Some(language)) = (e.file.path.clone(), e.file.language) else { return Vec::new() };
        let revision = e.file.revision();
        if let Some((rev, marks)) = self.lens_cache.files.get(&path)
            && *rev == revision
        {
            return marks.clone();
        }
        let text = e.file.text.to_string();
        let lines: Vec<&str> = text.lines().collect();
        let marks = test_marks(language, &lines);
        self.lens_cache.files.insert(path, (revision, marks.clone()));
        marks
    }

    /// The last run of test `name` in `tab`'s file, if the file is unchanged since.
    pub fn lens_status(&self, tab: usize, name: &str) -> Option<Status> {
        let e = self.tabs.get(tab)?;
        let run = self.test.as_ref()?;
        let (path, revision) = run.file.as_ref()?;
        (Some(path) == e.file.path.as_ref() && *revision == e.file.revision() && run.label == name).then_some(run.status)
    }

    /// The pieces of a mark's lens: in a .http file ▶ Send and the status, in a .sql file
    /// ▶ Run and the row count, else the test's Run (and Debug) and its last result.
    pub fn lens_pieces(&self, tab: usize, mark: &TestMark) -> Vec<Piece> {
        let e = self.tabs.get(tab);
        let language = e.and_then(|e| e.file.language);
        // A Tool's result for this line, while the file is as it was run.
        let here = e.and_then(|e| Some((e.file.path.clone()?, mark.decl_line, e.file.revision())));
        let (label, result) = match language {
            Some(Language::Http) => {
                use crate::http::Outcome;
                let outcome = here.and_then(|(p, l, rev)| self.http.outcomes.get(&(p, l)).filter(|(r, _)| *r == rev).map(|(_, o)| o.clone()));
                let result = outcome.map(|o| match o {
                    Outcome::Sending => ("… sending".to_string(), Color::Yellow),
                    Outcome::Status(code) if code < 400 => (format!("✓ {code}"), Color::Green),
                    Outcome::Status(code) => (format!("✗ {code}"), Color::Red),
                    Outcome::Failed => ("✗ failed".to_string(), Color::Red),
                });
                ("▶ Send", result)
            }
            Some(Language::Sql | Language::MongoDb) => {
                use crate::db::Outcome;
                let outcome = here.and_then(|(p, l, rev)| self.db.outcomes.get(&(p, l)).filter(|(r, _)| *r == rev).map(|(_, o)| o.clone()));
                let result = outcome.map(|o| match o {
                    Outcome::Running => ("… running".to_string(), Color::Yellow),
                    Outcome::Rows(1) => ("✓ 1 row".to_string(), Color::Green),
                    Outcome::Rows(n) => (format!("✓ {n} rows"), Color::Green),
                    Outcome::Failed => ("✗ error".to_string(), Color::Red),
                });
                ("▶ Run", result)
            }
            // No debugger for a make target or a Karate scenario; a Robot test is debugged
            // through RobotCode.
            _ => return pieces(self.lens_status(tab, &mark.name), !matches!(language, Some(Language::Makefile | Language::Gherkin))),
        };
        let plain = |t: &str, click| Piece { text: t.to_string(), click, color: None };
        let mut out = vec![plain("  ", None), plain(label, Some(Click::Run))];
        if let Some((text, color)) = result {
            out.push(plain("  ", None));
            out.push(Piece { text, click: None, color: Some(color) });
        }
        out
    }

    /// A click on a lens: the cursor goes to the test, then it runs or is debugged.
    pub fn lens_click(&mut self, decl_line: usize, click: Click) {
        let Some(e) = self.editor() else { return };
        let pos = e.line_start(decl_line);
        e.set_cursor(pos);
        match click {
            Click::Run => self.run_test(Scope::Here),
            Click::Debug => self.start_debugging(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marks(language: Language, text: &str) -> Vec<(usize, usize, String)> {
        let lines: Vec<&str> = text.lines().collect();
        test_marks(language, &lines).into_iter().map(|m| (m.lens_line, m.decl_line, m.name)).collect()
    }

    #[test]
    fn rust_lens_sits_on_the_attribute() {
        let src = "fn helper() {}\n\n#[test]\nfn adds() {}\n\n/// docs\n#[tokio::test]\n#[ignore]\nasync fn waits() {}\n\nfn plain() {}\n";
        assert_eq!(marks(Language::Rust, src), vec![(2, 3, "adds".to_string()), (6, 8, "waits".to_string())]);
    }

    #[test]
    fn makefile_lens_on_each_target_without_debug() {
        let src = ".PHONY: all\nall: app\n\t@echo hi\n\nlint test:\n\t./run\n";
        assert_eq!(marks(Language::Makefile, src), vec![(1, 1, "all".to_string()), (4, 4, "lint".to_string())]);
        assert!(pieces(None, false).iter().all(|p| p.click != Some(Click::Debug)));
    }

    #[test]
    fn go_lens_sits_on_the_func() {
        let src = "package x\n\nfunc helper() {}\n\nfunc TestA(t *testing.T) {\n}\n\nfunc TestB(t *testing.T) {}\n";
        assert_eq!(marks(Language::Go, src), vec![(4, 4, "TestA".to_string()), (7, 7, "TestB".to_string())]);
    }

    #[test]
    fn python_names_carry_their_class() {
        let src = "def helper():\n    pass\n\nclass TestMath:\n    def test_add(self):\n        assert 1\n\ndef test_free():\n    pass\n";
        assert_eq!(marks(Language::Python, src), vec![(4, 4, "TestMath::test_add".to_string()), (7, 7, "test_free".to_string())]);
    }

    #[test]
    fn js_lens_skips_describe_and_calls_inside_tests() {
        let src = "describe(\"math\", () => {\n  it('adds two', () => {\n    expect(1).toBe(1)\n  })\n  test.only(\"subs\", () => {})\n})\n";
        assert_eq!(marks(Language::TypeScript, src), vec![(1, 1, "adds two".to_string()), (4, 4, "subs".to_string())]);
    }

    #[test]
    fn pieces_show_the_result() {
        let text = |s| pieces(s, true).iter().map(|p| p.text.clone()).collect::<String>();
        assert_eq!(text(None), "  ▶ Run  ⏵ Debug");
        assert_eq!(text(Some(Status::Passed)), "  ▶ Run  ⏵ Debug  ✓ passed");
        assert_eq!(text(Some(Status::Failed(101))), "  ▶ Run  ⏵ Debug  ✗ failed");
        assert_eq!(pieces(None, true).iter().filter(|p| p.click.is_some()).count(), 2);
    }

    fn app(on: bool) -> App {
        use crate::config::Config;
        use crate::icons::Icons;
        let dir = std::env::temp_dir().join(format!("codeos-lens-{}-{on}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.rs");
        std::fs::write(&path, "fn helper() {}\n\n#[test]\nfn adds() {\n    assert_eq!(1, 1);\n}\n").unwrap();
        let config = Config { icons: Icons::None, vim: true, lsp: Default::default(), problems: Vec::new(), format_on_save: false, theme: "dark".into(), wrap: false, inlay_hints: true, transparent: false, relative_numbers: false, inline_diagnostics: true, highlight_references: true, semantic_highlighting: true, sticky_scroll: true, test_lens: on, spell: crate::spell::Scope::Markdown, persistent_undo: true, quality: Default::default(), markdown_viewer: Vec::new() };
        App::new(dir, Some(path), crate::keymap::Keymap::defaults(), Vec::new(), config)
    }

    fn screen(a: &mut App) -> Vec<String> {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 20)).unwrap();
        term.draw(|f| crate::ui::draw(f, a)).unwrap();
        let buf = term.backend().buffer().clone();
        (0..buf.area.height).map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol().to_string()).collect()).collect()
    }

    fn click(a: &mut App, x: u16, y: u16) {
        use ratatui::crossterm::event::{Event, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
        a.handle(Event::Mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: x, row: y, modifiers: KeyModifiers::NONE }));
    }

    #[test]
    fn the_lens_is_drawn_clickable_and_shows_the_result() {
        let mut a = app(true);
        let rows = screen(&mut a);
        assert_eq!(rows.iter().filter(|r| r.contains("▶ Run")).count(), 1);
        let header = rows.iter().find(|r| r.contains("#[test]")).unwrap();
        assert!(header.contains("#[test]  ▶ Run  ⏵ Debug"), "{header}");
        assert_eq!(a.layout.lens.len(), 2);

        // Run: the cursor goes to the test and the test runs.
        let (rect, line, _) = a.layout.lens[0];
        assert_eq!(line, 3);
        click(&mut a, rect.x + 1, rect.y);
        assert_eq!(a.test.as_ref().unwrap().label, "adds");
        let e = a.editor().unwrap();
        assert_eq!(e.line_of(e.cursor), 3);

        // The result shows until the file is edited.
        a.test.as_mut().unwrap().status = Status::Failed(101);
        assert!(screen(&mut a).iter().any(|r| r.contains("✗ failed")));
        a.test.as_mut().unwrap().status = Status::Passed;
        assert!(screen(&mut a).iter().any(|r| r.contains("✓ passed")));
        a.editor().unwrap().insert_text("x");
        assert!(!screen(&mut a).iter().any(|r| r.contains("✓ passed")));
    }

    #[test]
    fn no_lens_when_the_setting_is_off() {
        let mut a = app(false);
        assert!(!screen(&mut a).iter().any(|r| r.contains("▶ Run")));
        assert!(a.layout.lens.is_empty());
    }
}
