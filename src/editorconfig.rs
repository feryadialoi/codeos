//! .editorconfig: the settings the nearest .editorconfig files give a path (the walk up stops
//! at one with `root = true`). Read through the ec4rs crate, which knows the glob sections
//! ([*.go], [*.{js,ts}], [Makefile]) and the precedence rules.

use std::path::Path;

use ec4rs::property::{Charset, EndOfLine, FinalNewline, IndentSize, IndentStyle, TabWidth, TrimTrailingWs};

use crate::file::Indent;

/// What .editorconfig says about one file. None: it says nothing, so CodeOS decides.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rules {
    pub indent: Option<Indent>,
    /// end_of_line: true for crlf, false for lf (cr alone is not supported).
    pub crlf: Option<bool>,
    pub final_newline: Option<bool>,
    pub trim_trailing: Option<bool>,
    /// A charset other than utf-8, which CodeOS does not write; it is named in a message.
    pub other_charset: Option<String>,
}

impl Rules {
    pub fn is_empty(&self) -> bool {
        *self == Rules::default()
    }
}

/// The rules for `path`. A broken .editorconfig gives no rules rather than an error: the file
/// still opens and saves.
pub fn rules(path: &Path) -> Rules {
    let Ok(mut props) = ec4rs::properties_of(path) else { return Rules::default() };
    props.use_fallbacks();
    let size = |p: &ec4rs::Properties| match p.get::<IndentSize>() {
        Ok(IndentSize::Value(n)) if n > 0 => Some(n),
        Ok(IndentSize::UseTabWidth) => match p.get::<TabWidth>() {
            Ok(TabWidth::Value(n)) if n > 0 => Some(n),
            _ => None,
        },
        _ => None,
    };
    let indent = match props.get::<IndentStyle>() {
        Ok(IndentStyle::Tabs) => Some(Indent::Tabs),
        Ok(IndentStyle::Spaces) => Some(Indent::Spaces(size(&props).unwrap_or(4))),
        // A size alone says how wide a level of spaces is.
        Err(_) => size(&props).map(Indent::Spaces),
    };
    Rules {
        indent,
        crlf: match props.get::<EndOfLine>() {
            Ok(EndOfLine::CrLf) => Some(true),
            Ok(EndOfLine::Lf) => Some(false),
            _ => None,
        },
        final_newline: match props.get::<FinalNewline>() {
            Ok(FinalNewline::Value(b)) => Some(b),
            _ => None,
        },
        trim_trailing: match props.get::<TrimTrailingWs>() {
            Ok(TrimTrailingWs::Value(b)) => Some(b),
            _ => None,
        },
        other_charset: match props.get::<Charset>() {
            Ok(Charset::Utf8) | Ok(Charset::Utf8Bom) | Err(_) => None,
            Ok(other) => Some(other.to_string()),
        },
    }
}

/// The text as the rules want it saved: trailing blanks trimmed, line breaks in one style and
/// a final line break added or taken away. None when nothing changes.
pub fn fix(text: &str, rules: &Rules) -> Option<String> {
    let mut out = text.to_string();
    if rules.trim_trailing == Some(true) {
        // A line's \r stays after its trimmed text.
        out = out
            .split('\n')
            .map(|l| {
                let body = l.trim_end_matches('\r').trim_end_matches([' ', '\t']);
                if l.ends_with('\r') { format!("{body}\r") } else { body.to_string() }
            })
            .collect::<Vec<_>>()
            .join("\n");
    }
    match rules.crlf {
        Some(true) => out = out.replace("\r\n", "\n").replace('\n', "\r\n"),
        Some(false) => out = out.replace("\r\n", "\n"),
        None => {}
    }
    let eol = if rules.crlf == Some(true) || (rules.crlf.is_none() && out.contains("\r\n")) { "\r\n" } else { "\n" };
    match rules.final_newline {
        Some(true) if !out.is_empty() && !out.ends_with('\n') => out.push_str(eol),
        Some(false) => {
            while out.ends_with('\n') {
                out.pop();
                if out.ends_with('\r') {
                    out.pop();
                }
            }
        }
        _ => {}
    }
    (out != text).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(files: &[(&str, &str)]) -> std::path::PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        let d = std::env::temp_dir().join(format!("codeos-ec-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        for (name, text) in files {
            let p = d.join(name);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        d
    }

    #[test]
    fn sections_and_root_decide_the_rules() {
        let d = dir(&[
            (".editorconfig", "root = true\n[*]\nindent_style = space\nindent_size = 2\nend_of_line = lf\n[*.go]\nindent_style = tab\n[*.{js,ts}]\nindent_size = 3\n[Makefile]\nindent_style = tab\n"),
            ("sub/.editorconfig", "[*.py]\nindent_size = 8\ntrim_trailing_whitespace = true\ninsert_final_newline = true\n"),
        ]);
        assert_eq!(rules(&d.join("a.rs")).indent, Some(Indent::Spaces(2)));
        assert_eq!(rules(&d.join("a.go")).indent, Some(Indent::Tabs));
        assert_eq!(rules(&d.join("x/a.ts")).indent, Some(Indent::Spaces(3)));
        assert_eq!(rules(&d.join("Makefile")).indent, Some(Indent::Tabs));
        let py = rules(&d.join("sub/a.py"));
        assert_eq!((py.indent, py.trim_trailing, py.final_newline, py.crlf), (Some(Indent::Spaces(8)), Some(true), Some(true), Some(false)));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn an_open_file_follows_editorconfig_and_save_fixes_its_text() {
        let d = dir(&[(".editorconfig", "root = true\n[*.rs]\nindent_style = tab\ntrim_trailing_whitespace = true\ninsert_final_newline = true\n"), ("a.rs", "fn a() {\n    x();   \n}")]);
        let file = crate::file::File::open(&d.join("a.rs")).unwrap();
        // Spaces in the file, but .editorconfig wins.
        assert_eq!(file.indent, Indent::Tabs);
        let mut e = crate::editor::Editor::new(file);
        e.set_cursor(15);
        e.fix_for_save();
        assert_eq!(e.file.text.to_string(), "fn a() {\n    x();\n}\n");
        assert_eq!(e.cursor, 15);
        e.undo();
        assert_eq!(e.file.text.to_string(), "fn a() {\n    x();   \n}");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn fix_trims_converts_and_ends_lines() {
        let all = Rules { trim_trailing: Some(true), final_newline: Some(true), crlf: Some(false), ..Default::default() };
        assert_eq!(fix("a  \r\nb\t\nc", &all).as_deref(), Some("a\nb\nc\n"));
        assert_eq!(fix("a\nb\n", &all), None);
        let crlf = Rules { crlf: Some(true), final_newline: Some(true), ..Default::default() };
        assert_eq!(fix("a\nb", &crlf).as_deref(), Some("a\r\nb\r\n"));
        let none = Rules { final_newline: Some(false), ..Default::default() };
        assert_eq!(fix("a\n\n", &none).as_deref(), Some("a"));
        let trim = Rules { trim_trailing: Some(true), ..Default::default() };
        assert_eq!(fix("a \r\nb", &trim).as_deref(), Some("a\r\nb"));
    }
}
