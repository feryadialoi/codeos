//! OpenAPI 3.x and Swagger 2 specs (JSON or YAML) drawn as text: a header with the title and
//! servers, an index of operations grouped by tag, each operation with its parameters, body and
//! responses, and the spec's schemas as trees.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use serde_json::Value;

use super::canvas::{spans_width, width as text_width};
use super::{dim, wrap};
use crate::theme::theme;

const METHODS: [&str; 8] = ["get", "put", "post", "delete", "options", "head", "patch", "trace"];
/// How deep a schema tree goes before it stops, whatever the refs say.
const MAX_DEPTH: usize = 10;
/// The most enum values listed before the rest are counted.
const MAX_ENUM: usize = 8;

pub fn render(src: &str, width: usize) -> Result<Vec<Line<'static>>, String> {
    let root = parse(src)?;
    let Some(obj) = root.as_object() else { return Err("not an OpenAPI or Swagger spec".into()) };
    if !["openapi", "swagger", "paths"].iter().any(|k| obj.contains_key(*k)) {
        return Err("not an OpenAPI or Swagger spec (no openapi, swagger or paths key)".into());
    }
    let spec = Spec { root: &root };
    let mut out = Out { lines: Vec::new(), width: width.max(20) };
    spec.header(&mut out);
    let ops = spec.operations();
    if !ops.is_empty() {
        spec.index(&ops, &mut out);
        for op in &ops {
            spec.operation(op, &mut out);
        }
    }
    spec.schemas(&mut out);
    while out.lines.last().is_some_and(|l| spans_width(&l.spans) == 0) {
        out.lines.pop();
    }
    Ok(out.lines)
}

/// The spec as JSON, or else as YAML.
fn parse(src: &str) -> Result<Value, String> {
    let t = src.trim();
    if t.is_empty() {
        return Err("empty spec".into());
    }
    let json = match serde_json::from_str::<Value>(t) {
        Ok(v) => return Ok(v),
        Err(e) => e,
    };
    match serde_yaml_ng::from_str::<serde_yaml_ng::Value>(t) {
        // A plain YAML string is text that is neither JSON nor a YAML mapping.
        Ok(serde_yaml_ng::Value::String(_)) | Ok(serde_yaml_ng::Value::Null) => Err("not an OpenAPI or Swagger spec".into()),
        Ok(y) => Ok(from_yaml(y)),
        Err(_) if t.starts_with('{') => Err(format!("invalid JSON: {json}")),
        Err(e) => Err(format!("invalid YAML: {e}")),
    }
}

/// A YAML value as JSON. Keys that YAML reads as numbers or booleans (a status code like 200)
/// become strings.
fn from_yaml(y: serde_yaml_ng::Value) -> Value {
    use serde_yaml_ng::Value as Y;
    match y {
        Y::Null => Value::Null,
        Y::Bool(b) => Value::Bool(b),
        Y::Number(n) => {
            if let Some(i) = n.as_i64() {
                Value::from(i)
            } else if let Some(u) = n.as_u64() {
                Value::from(u)
            } else {
                n.as_f64().and_then(serde_json::Number::from_f64).map_or(Value::Null, Value::Number)
            }
        }
        Y::String(s) => Value::String(s),
        Y::Sequence(s) => Value::Array(s.into_iter().map(from_yaml).collect()),
        Y::Mapping(m) => Value::Object(m.into_iter().map(|(k, v)| (key_text(k), from_yaml(v))).collect()),
        Y::Tagged(t) => from_yaml(t.value),
    }
}

fn key_text(k: serde_yaml_ng::Value) -> String {
    match from_yaml(k) {
        Value::String(s) => s,
        Value::Null => "null".into(),
        other => other.to_string(),
    }
}

/// Lines being drawn, `width` columns wide.
struct Out {
    lines: Vec<Line<'static>>,
    width: usize,
}

impl Out {
    fn push(&mut self, spans: Vec<Span<'static>>) {
        self.lines.push(Line::from(trim_end(spans)));
    }

    /// An empty line, never two in a row.
    fn gap(&mut self) {
        if self.lines.last().is_some_and(|l| spans_width(&l.spans) > 0) {
            self.lines.push(Line::default());
        }
    }

    /// Markdown text wrapped from column `indent`, a paragraph per blank-line-separated part.
    fn text(&mut self, text: &str, indent: usize, style: Style) {
        for (k, part) in text.split("\n\n").map(|p| p.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|p| !p.is_empty()).enumerate() {
            if k > 0 {
                self.push(Vec::new());
            }
            for l in wrap(&crate::docs::inline(&part, style), self.width.saturating_sub(indent).max(20)) {
                let mut spans = vec![Span::raw(" ".repeat(indent))];
                spans.extend(l);
                self.push(spans);
            }
        }
    }

    /// A section heading with a rule under it.
    fn section(&mut self, title: &str) {
        self.gap();
        self.push(vec![Span::styled(title.to_string(), Style::default().fg(theme().strong).add_modifier(Modifier::BOLD))]);
        self.push(vec![Span::styled("─".repeat(text_width(title)), dim())]);
    }

    fn label(&mut self, title: &str, rest: Vec<Span<'static>>) {
        let mut spans = vec![Span::styled(title.to_string(), Style::default().fg(theme().accent).add_modifier(Modifier::BOLD))];
        spans.extend(rest);
        self.push(spans);
    }
}

/// Spans without the spaces they end in.
fn trim_end(mut spans: Vec<Span<'static>>) -> Vec<Span<'static>> {
    while let Some(last) = spans.last_mut() {
        let t = last.content.trim_end();
        if t.is_empty() {
            spans.pop();
            continue;
        }
        if t.len() != last.content.len() {
            last.content = t.to_string().into();
        }
        break;
    }
    spans
}

fn plain(spans: &[Span]) -> String {
    spans.iter().map(|s| s.content.as_ref()).collect()
}

fn pad(spans: &mut Vec<Span<'static>>, to: usize) {
    let w = spans_width(spans);
    if w < to {
        spans.push(Span::raw(" ".repeat(to - w)));
    }
}

/// A JSON value as short text: strings without quotes.
fn short(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn method_style(method: &str) -> Style {
    let color = match method {
        "get" => Some(Color::Green),
        "post" => Some(Color::Blue),
        "put" => Some(Color::Yellow),
        "patch" => Some(Color::Cyan),
        "delete" => Some(Color::Red),
        _ => None,
    };
    let s = Style::default().add_modifier(Modifier::BOLD);
    color.map_or(s, |c| s.fg(c))
}

fn status_style(code: &str) -> Style {
    let s = Style::default().add_modifier(Modifier::BOLD);
    match code.chars().next() {
        Some('2') => s.fg(Color::Green),
        Some('3') => s.fg(Color::Cyan),
        Some('4') => s.fg(Color::Yellow),
        Some('5') => s.fg(Color::Red),
        _ => s,
    }
}

/// A path with its `{params}` in the accent color.
fn path_spans(path: &str, base: Style) -> Vec<Span<'static>> {
    let param = base.fg(theme().accent);
    let mut spans = Vec::new();
    let mut rest = path;
    while let Some(open) = rest.find('{') {
        let Some(close) = rest[open..].find('}').map(|c| open + c) else { break };
        if open > 0 {
            spans.push(Span::styled(rest[..open].to_string(), base));
        }
        spans.push(Span::styled(rest[open..=close].to_string(), param));
        rest = &rest[close + 1..];
    }
    if !rest.is_empty() {
        spans.push(Span::styled(rest.to_string(), base));
    }
    spans
}

/// One operation: a method on a path.
struct Op<'a> {
    method: &'static str,
    path: &'a str,
    item: &'a Value,
    op: &'a Value,
}

/// A row of a schema tree: a property (or a variant), its type, notes and children.
struct Row {
    name: String,
    ty: Vec<Span<'static>>,
    /// `required` and `recursive`: kept beside the type.
    marks: Vec<Span<'static>>,
    /// Enum values, ranges and the like: beside the type when they fit, else under it.
    notes: Vec<String>,
    desc: String,
    kids: Vec<Row>,
}

struct Spec<'a> {
    root: &'a Value,
}

impl<'a> Spec<'a> {
    fn get(&self, path: &[&str]) -> Option<&'a Value> {
        path.iter().try_fold(self.root, |v, k| v.get(*k))
    }

    /// The value a `#/...` JSON pointer names.
    fn pointer(&self, r: &str) -> Option<&'a Value> {
        let p = r.strip_prefix('#')?;
        let p: String = p.split('/').map(|k| k.replace("%7B", "{").replace("%7D", "}")).collect::<Vec<_>>().join("/");
        self.root.pointer(&p)
    }

    /// A value with its `$ref` chain followed, and the name of the last ref's target.
    fn deref<'b>(&'b self, v: &'b Value) -> (Option<&'b Value>, Option<String>) {
        let mut cur = v;
        let mut name = None;
        for _ in 0..32 {
            let Some(r) = cur.get("$ref").and_then(Value::as_str) else { return (Some(cur), name) };
            name = Some(r.rsplit('/').next().unwrap_or(r).to_string());
            match self.pointer(r) {
                Some(next) => cur = next,
                None => return (None, name),
            }
        }
        (None, name)
    }

    /// The ref names a schema goes through to its last array items: a field is recursive when
    /// one of them is already open above it.
    fn ref_chain(&self, v: &Value) -> Vec<String> {
        let mut names = Vec::new();
        let mut cur = v;
        for _ in 0..MAX_DEPTH {
            let (s, name) = self.deref(cur);
            names.extend(name);
            match s.filter(|s| is_array(s)).and_then(|s| s.get("items")) {
                Some(items) => cur = items,
                None => break,
            }
        }
        names
    }

    fn header(&self, out: &mut Out) {
        let title = self.get(&["info", "title"]).map_or("API".to_string(), short);
        let mut spans = vec![Span::styled(title.clone(), Style::default().fg(theme().strong).add_modifier(Modifier::BOLD))];
        if let Some(v) = self.get(&["info", "version"]) {
            spans.push(Span::styled(format!("  {}", short(v)), Style::default().fg(theme().accent)));
        }
        let kind = match (self.root.get("openapi"), self.root.get("swagger")) {
            (Some(v), _) => format!("OpenAPI {}", short(v)),
            (_, Some(v)) => format!("Swagger {}", short(v)),
            _ => String::new(),
        };
        if !kind.is_empty() {
            spans.push(Span::styled(format!("  {kind}"), dim()));
        }
        out.push(spans);
        out.push(vec![Span::styled("━".repeat(text_width(&title)), Style::default().fg(theme().accent))]);
        if let Some(d) = self.get(&["info", "description"]).and_then(Value::as_str) {
            out.gap();
            out.text(d, 0, Style::default());
        }
        let servers = self.servers();
        if !servers.is_empty() {
            out.gap();
            let w = servers.iter().map(|(u, _)| text_width(u)).max().unwrap_or(0);
            for (k, (url, about)) in servers.iter().enumerate() {
                let mut spans = vec![Span::styled(if k == 0 { "Servers  " } else { "         " }, dim()), Span::raw(url.clone())];
                if !about.is_empty() {
                    pad(&mut spans, 9 + w);
                    spans.push(Span::styled(format!("  {about}"), dim()));
                }
                out.push(spans);
            }
        }
    }

    /// Server URLs with their descriptions; for Swagger 2 the host and base path.
    fn servers(&self) -> Vec<(String, String)> {
        if let Some(list) = self.root.get("servers").and_then(Value::as_array) {
            return list
                .iter()
                .filter_map(|s| {
                    let url = s.get("url").map(short)?;
                    Some((url, s.get("description").map(short).unwrap_or_default()))
                })
                .collect();
        }
        let Some(host) = self.root.get("host").map(short) else { return Vec::new() };
        let base = self.root.get("basePath").map(short).unwrap_or_default();
        let schemes: Vec<String> = self.root.get("schemes").and_then(Value::as_array).map(|a| a.iter().map(short).collect()).unwrap_or_default();
        let schemes = if schemes.is_empty() { vec!["https".to_string()] } else { schemes };
        schemes.iter().map(|s| (format!("{s}://{host}{base}"), String::new())).collect()
    }

    /// Every operation, in path order.
    fn operations(&self) -> Vec<Op<'a>> {
        let mut ops = Vec::new();
        let Some(paths) = self.root.get("paths").and_then(Value::as_object) else { return ops };
        for (path, item) in paths {
            let item = match item.get("$ref").and_then(Value::as_str).and_then(|r| self.pointer(r)) {
                Some(target) => target,
                None => item,
            };
            for m in METHODS {
                if let Some(op) = item.get(m).filter(|o| o.is_object()) {
                    ops.push(Op { method: m, path, item, op });
                }
            }
        }
        ops
    }

    /// The operations grouped by tag: the spec's tags first, in its order. With no tags, one
    /// group with no name.
    fn groups<'o>(&self, ops: &'o [Op<'a>]) -> Vec<(String, String, Vec<&'o Op<'a>>)> {
        let tags_of = |op: &Op| -> Vec<String> { op.op.get("tags").and_then(Value::as_array).map(|a| a.iter().map(short).collect()).unwrap_or_default() };
        if ops.iter().all(|o| tags_of(o).is_empty()) {
            return vec![(String::new(), String::new(), ops.iter().collect())];
        }
        let mut groups: Vec<(String, String, Vec<&Op>)> = Vec::new();
        for t in self.root.get("tags").and_then(Value::as_array).into_iter().flatten() {
            if let Some(name) = t.get("name").map(short)
                && !groups.iter().any(|g| g.0 == name)
            {
                groups.push((name, t.get("description").map(short).unwrap_or_default(), Vec::new()));
            }
        }
        for op in ops {
            let tags = tags_of(op);
            for t in if tags.is_empty() { vec!["Other".to_string()] } else { tags } {
                match groups.iter_mut().find(|g| g.0 == t) {
                    Some(g) => g.2.push(op),
                    None => groups.push((t, String::new(), vec![op])),
                }
            }
        }
        groups.retain(|g| !g.2.is_empty());
        groups
    }

    fn index(&self, ops: &[Op<'a>], out: &mut Out) {
        out.section("Operations");
        let mw = ops.iter().map(|o| o.method.len()).max().unwrap_or(3);
        let groups = self.groups(ops);
        let indent = if groups.len() == 1 && groups[0].0.is_empty() { 0 } else { 2 };
        let pw = ops.iter().map(|o| text_width(o.path)).max().unwrap_or(0).min(out.width / 2);
        for (name, about, list) in &groups {
            if !name.is_empty() {
                out.gap();
                let mut spans = vec![Span::styled(name.clone(), Style::default().add_modifier(Modifier::BOLD))];
                if !about.is_empty() {
                    spans.push(Span::styled(format!("  {}", about.split_whitespace().collect::<Vec<_>>().join(" ")), dim()));
                }
                out.push(spans);
            }
            for op in list {
                let deprecated = op.op.get("deprecated").and_then(Value::as_bool) == Some(true);
                let mut spans = vec![Span::raw(" ".repeat(indent)), Span::styled(format!("{:<mw$}", op.method.to_uppercase()), method_style(op.method)), Span::raw(" ")];
                let base = if deprecated { dim().add_modifier(Modifier::CROSSED_OUT) } else { Style::default() };
                spans.extend(path_spans(op.path, base));
                let summary = op.op.get("summary").or_else(|| op.op.get("operationId")).map(short).unwrap_or_default();
                if summary.is_empty() {
                    out.push(spans);
                    continue;
                }
                let col = indent + mw + 1 + pw.max(text_width(op.path)) + 2;
                pad(&mut spans, col - 2);
                spans.push(Span::raw("  "));
                let room = out.width.saturating_sub(col);
                let text = crate::docs::inline(&summary, dim());
                if room >= 20 || spans_width(&text) <= room {
                    for (k, l) in wrap(&text, room.max(20)).into_iter().enumerate() {
                        if k > 0 {
                            spans = vec![Span::raw(" ".repeat(col))];
                        }
                        spans.extend(l);
                        out.push(std::mem::take(&mut spans));
                    }
                } else {
                    // Too narrow beside the path: the summary goes under it.
                    out.push(spans);
                    let at = indent + mw + 1;
                    for l in wrap(&text, out.width.saturating_sub(at).max(20)) {
                        let mut s = vec![Span::raw(" ".repeat(at))];
                        s.extend(l);
                        out.push(s);
                    }
                }
            }
        }
    }

    fn operation(&self, o: &Op<'a>, out: &mut Out) {
        out.gap();
        let deprecated = o.op.get("deprecated").and_then(Value::as_bool) == Some(true);
        let mut head = vec![Span::styled(o.method.to_uppercase(), method_style(o.method)), Span::raw(" ")];
        head.extend(path_spans(o.path, Style::default().add_modifier(Modifier::BOLD)));
        if deprecated {
            head.push(Span::styled("  deprecated", Style::default().fg(Color::Red)));
        }
        let w = spans_width(&head);
        out.push(head);
        out.push(vec![Span::styled("─".repeat(w.min(out.width)), dim())]);
        if let Some(s) = o.op.get("summary").and_then(Value::as_str) {
            out.text(s, 0, Style::default().add_modifier(Modifier::BOLD));
        }
        if let Some(d) = o.op.get("description").and_then(Value::as_str) {
            out.text(d, 0, Style::default());
        }
        let mut facts = Vec::new();
        if let Some(id) = o.op.get("operationId") {
            facts.push(format!("operationId {}", short(id)));
        }
        let auth = self.security(o.op);
        if !auth.is_empty() {
            facts.push(format!("auth {}", auth.join(", ")));
        }
        if !facts.is_empty() {
            out.push(vec![Span::styled(facts.join("  "), dim())]);
        }

        let (params, body) = self.parameters(o);
        if !params.is_empty() {
            out.gap();
            out.label("Parameters", Vec::new());
            let header: Vec<String> = ["name", "in", "type", "required", "description"].map(String::from).to_vec();
            let rows: Vec<Vec<String>> = params.iter().map(|p| self.param_row(p)).collect();
            let align = [super::table::Align::Left; 5];
            out.lines.extend(super::table::render(&header, &align, &rows, out.width, false));
        }

        if let Some(body) = body {
            out.gap();
            let mut rest = Vec::new();
            if body.required {
                rest.push(Span::styled("  required", Style::default().fg(theme().strong)));
            }
            out.label("Request body", rest);
            if !body.description.is_empty() {
                out.text(&body.description, 0, dim());
            }
            self.media(&body.content, 0, out);
        }

        self.responses(o, out);
    }

    /// Security requirements as `scheme (scopes)`.
    fn security(&self, op: &Value) -> Vec<String> {
        let list = op.get("security").or_else(|| self.root.get("security")).and_then(Value::as_array);
        list.into_iter()
            .flatten()
            .filter_map(Value::as_object)
            .flat_map(|req| {
                req.iter().map(|(k, scopes)| {
                    let s: Vec<String> = scopes.as_array().map(|a| a.iter().map(short).collect()).unwrap_or_default();
                    if s.is_empty() { k.clone() } else { format!("{k} ({})", s.join(", ")) }
                })
            })
            .collect()
    }

    /// The operation's parameters (path-level ones first, the operation's own replacing them),
    /// and its request body. Swagger 2 `body` and `formData` parameters become the body.
    fn parameters(&self, o: &Op<'a>) -> (Vec<&'a Value>, Option<Body>) {
        let mut params: Vec<&Value> = Vec::new();
        let all = [o.item.get("parameters"), o.op.get("parameters")];
        for p in all.into_iter().flatten().filter_map(Value::as_array).flatten() {
            let p = match p.get("$ref").and_then(Value::as_str).and_then(|r| self.pointer(r)) {
                Some(target) => target,
                None => p,
            };
            let key = |v: &Value| (v.get("in").map(short), v.get("name").map(short));
            match params.iter().position(|q| key(q) == key(p)) {
                Some(i) => params[i] = p,
                None => params.push(p),
            }
        }
        let mut body = None;
        if let Some(rb) = o.op.get("requestBody") {
            let rb = self.deref(rb).0.unwrap_or(rb);
            body = Some(Body {
                description: rb.get("description").map(short).unwrap_or_default(),
                required: rb.get("required").and_then(Value::as_bool) == Some(true),
                content: content(rb.get("content")),
            });
        }
        let consumes = o.op.get("consumes").or_else(|| self.root.get("consumes")).and_then(Value::as_array).and_then(|a| a.first()).map(short);
        let mut form = serde_json::Map::new();
        let mut form_required = Vec::new();
        let mut plain = Vec::new();
        for p in params {
            match p.get("in").and_then(Value::as_str) {
                Some("body") => {
                    body = Some(Body {
                        description: p.get("description").map(short).unwrap_or_default(),
                        required: p.get("required").and_then(Value::as_bool) == Some(true),
                        content: vec![(consumes.clone().unwrap_or("application/json".into()), p.get("schema").cloned().unwrap_or(Value::Null))],
                    });
                }
                Some("formData") => {
                    let name = p.get("name").map(short).unwrap_or_default();
                    let mut s = p.as_object().cloned().unwrap_or_default();
                    for k in ["name", "in", "required"] {
                        s.remove(k);
                    }
                    if p.get("required").and_then(Value::as_bool) == Some(true) {
                        form_required.push(Value::String(name.clone()));
                    }
                    form.insert(name, Value::Object(s));
                }
                _ => plain.push(p),
            }
        }
        if !form.is_empty() && body.is_none() {
            let schema = serde_json::json!({"type": "object", "properties": form, "required": form_required});
            body = Some(Body {
                description: String::new(),
                required: !form_required.is_empty(),
                content: vec![(consumes.unwrap_or("multipart/form-data".into()), schema)],
            });
        }
        (plain, body)
    }

    /// A parameter as a table row: name, in, type, required, description with its notes.
    fn param_row(&self, p: &Value) -> Vec<String> {
        // OpenAPI 3 keeps the type in `schema` (or `content`), Swagger 2 on the parameter.
        let schema = p.get("schema").or_else(|| p.get("content").and_then(Value::as_object).and_then(|c| c.values().next()).and_then(|m| m.get("schema"))).unwrap_or(p);
        let ty = plain(&self.label(schema, true));
        let place = p.get("in").map(short).unwrap_or_default();
        let required = p.get("required").and_then(Value::as_bool) == Some(true) || place == "path";
        // The notes follow the description as sentences, so its own full stop is dropped.
        let text = p.get("description").map(|d| short(d).split_whitespace().collect::<Vec<_>>().join(" ").trim_end_matches('.').to_string());
        let mut desc: Vec<String> = text.into_iter().filter(|t| !t.is_empty()).collect();
        if let Some(s) = self.deref(schema).0 {
            desc.extend(notes(s));
        }
        if p.get("deprecated").and_then(Value::as_bool) == Some(true) {
            desc.push("deprecated".into());
        }
        vec![p.get("name").map(short).unwrap_or_default(), place, ty, if required { "yes".into() } else { String::new() }, desc.join(". ")]
    }

    /// Content types and their schemas; types that share a schema are listed together.
    fn media(&self, content: &[(String, Value)], indent: usize, out: &mut Out) {
        let mut shown: Vec<(Vec<String>, &Value)> = Vec::new();
        for (ty, schema) in content {
            match shown.iter_mut().find(|s| s.1 == schema) {
                Some(s) => s.0.push(ty.clone()),
                None => shown.push((vec![ty.clone()], schema)),
            }
        }
        for (types, schema) in shown {
            out.push(vec![Span::raw(" ".repeat(indent)), Span::styled(types.join(", "), dim())]);
            if !schema.is_null() {
                self.tree(schema, None, indent, false, out);
            }
        }
    }

    fn responses(&self, o: &Op<'a>, out: &mut Out) {
        let Some(responses) = o.op.get("responses").and_then(Value::as_object) else { return };
        out.gap();
        out.label("Responses", Vec::new());
        let produces = o.op.get("produces").or_else(|| self.root.get("produces")).and_then(Value::as_array).and_then(|a| a.first()).map(short);
        let cw = responses.keys().map(|k| text_width(k)).max().unwrap_or(3);
        for (code, r) in responses {
            let r = self.deref(r).0.unwrap_or(r);
            let mut spans = vec![Span::styled(format!("{code:<cw$}"), status_style(code))];
            let desc = r.get("description").map(short).unwrap_or_default();
            let desc = desc.split_whitespace().collect::<Vec<_>>().join(" ");
            let mut media = content(r.get("content"));
            if media.is_empty()
                && let Some(schema) = r.get("schema")
            {
                media.push((produces.clone().unwrap_or("application/json".into()), schema.clone()));
            }
            if !desc.is_empty() {
                spans.push(Span::raw("  "));
                let room = out.width.saturating_sub(cw + 2).max(20);
                let lines = wrap(&crate::docs::inline(&desc, Style::default()), room);
                for (k, l) in lines.into_iter().enumerate() {
                    if k > 0 {
                        spans = vec![Span::raw(" ".repeat(cw + 2))];
                    }
                    spans.extend(l);
                    out.push(std::mem::take(&mut spans));
                }
            } else {
                out.push(spans);
            }
            self.media(&media, cw + 2, out);
        }
    }

    fn schemas(&self, out: &mut Out) {
        let Some(list) = self.get(&["components", "schemas"]).or_else(|| self.root.get("definitions")).and_then(Value::as_object) else { return };
        if list.is_empty() {
            return;
        }
        out.section("Schemas");
        for (name, schema) in list {
            out.gap();
            self.tree(schema, Some(name), 0, true, out);
        }
    }

    /// A schema drawn as a tree from column `indent`: a first line with its name (a given one,
    /// or its ref's) and type, then its properties.
    fn tree(&self, raw: &Value, name: Option<&str>, indent: usize, describe: bool, out: &mut Out) {
        let (s, ref_name) = self.deref(raw);
        let title = name.map(String::from).or(ref_name.clone().filter(|_| s.is_some_and(|s| !is_array(s))));
        let mut spans = vec![Span::raw(" ".repeat(indent))];
        match &title {
            Some(t) => {
                spans.push(Span::styled(t.clone(), Style::default().fg(theme().strong).add_modifier(Modifier::BOLD)));
                spans.push(Span::raw("  "));
                spans.extend(match s {
                    Some(s) => self.label(s, false),
                    None => vec![Span::styled("unresolved", Style::default().fg(Color::Red))],
                });
            }
            None => spans.extend(self.label(raw, true)),
        }
        if let Some(s) = s {
            let n = notes(s);
            if !n.is_empty() {
                spans.push(Span::styled(format!("  {}", n.join("  ")), dim()));
            }
        }
        out.push(spans);
        if describe && let Some(d) = s.and_then(|s| s.get("description")).and_then(Value::as_str) {
            out.text(d, indent, dim());
        }
        // A named schema is open from its first line, so a field that refers back to it stops.
        let mut stack: Vec<String> = name.map(String::from).into_iter().collect();
        let kids = self.kids(raw, &mut stack, 0);
        self.draw(&kids, &" ".repeat(indent), out);
    }

    /// The rows under a schema: its properties, its array items' properties, or its variants.
    fn kids(&self, raw: &Value, stack: &mut Vec<String>, depth: usize) -> Vec<Row> {
        if depth > MAX_DEPTH {
            return Vec::new();
        }
        let (Some(s), name) = self.deref(raw) else { return Vec::new() };
        if let Some(n) = &name {
            if stack.contains(n) {
                return Vec::new();
            }
            stack.push(n.clone());
        }
        let rows = self.kids_of(s, stack, depth);
        if name.is_some() {
            stack.pop();
        }
        rows
    }

    fn kids_of(&self, s: &Value, stack: &mut Vec<String>, depth: usize) -> Vec<Row> {
        if is_array(s) {
            return s.get("items").map(|i| self.kids(i, stack, depth)).unwrap_or_default();
        }
        if let Some(parts) = s.get("allOf").and_then(Value::as_array) {
            if let Some(merged) = self.flatten(s, stack) {
                return self.props(&merged, stack, depth);
            }
            return parts.iter().enumerate().map(|(i, p)| self.row(format!("part {}", i + 1), p, false, stack, depth)).collect();
        }
        for key in ["oneOf", "anyOf"] {
            if let Some(variants) = s.get(key).and_then(Value::as_array) {
                let mut rows: Vec<Row> = variants.iter().enumerate().map(|(i, v)| self.row(format!("option {}", i + 1), v, false, stack, depth)).collect();
                // Properties beside the variants hold for every option.
                rows.extend(self.props(s, stack, depth));
                return rows;
            }
        }
        if s.get("properties").is_some() {
            return self.props(s, stack, depth);
        }
        if let Some(extra) = s.get("additionalProperties").filter(|a| a.is_object()) {
            return self.kids(extra, stack, depth);
        }
        Vec::new()
    }

    fn props(&self, s: &Value, stack: &mut Vec<String>, depth: usize) -> Vec<Row> {
        let required: Vec<&str> = s.get("required").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
        let Some(props) = s.get("properties").and_then(Value::as_object) else { return Vec::new() };
        props.iter().map(|(k, v)| self.row(k.clone(), v, required.contains(&k.as_str()), stack, depth)).collect()
    }

    fn row(&self, name: String, raw: &Value, required: bool, stack: &mut Vec<String>, depth: usize) -> Row {
        let s = self.deref(raw).0;
        let chain = self.ref_chain(raw);
        let cyclic = chain.iter().any(|n| stack.contains(n));
        // A named schema below the root shows its name only: the Schemas section has its tree.
        let named = !chain.is_empty();
        let mut marks = Vec::new();
        if required {
            marks.push(Span::styled("required", Style::default().fg(theme().strong)));
        }
        if cyclic {
            if !marks.is_empty() {
                marks.push(Span::raw("  "));
            }
            marks.push(Span::styled("↻ recursive", dim()));
        }
        // A description beside the $ref (OpenAPI 3.1) is the field's own; the target's belongs
        // to the target's entry.
        let desc = raw.get("description").or_else(|| s.filter(|_| !named).and_then(|s| s.get("description"))).map(short).unwrap_or_default();
        let desc = desc.split("\n\n").next().unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ");
        let kids = if cyclic || named { Vec::new() } else { self.kids(raw, stack, depth + 1) };
        let notes = if named { Vec::new() } else { s.map(notes).unwrap_or_default() };
        Row { name, ty: self.label(raw, true), marks, notes, desc, kids }
    }

    /// allOf parts merged into one object schema, when every part is an object (or another
    /// mergeable allOf). None when a part is a oneOf, anyOf or a non-object type.
    fn flatten(&self, s: &Value, stack: &[String]) -> Option<Value> {
        let mut props = serde_json::Map::new();
        let mut required = Vec::new();
        let mut desc = s.get("description").cloned();
        let mut take = |p: &Value, props: &mut serde_json::Map<String, Value>| {
            if let Some(pp) = p.get("properties").and_then(Value::as_object) {
                for (k, v) in pp {
                    props.insert(k.clone(), v.clone());
                }
            }
            required.extend(p.get("required").and_then(Value::as_array).cloned().unwrap_or_default());
        };
        for part in s.get("allOf").and_then(Value::as_array).into_iter().flatten() {
            let (p, name) = self.deref(part);
            if name.as_ref().is_some_and(|n| stack.contains(n)) {
                continue;
            }
            let p = p?;
            if p.get("oneOf").is_some() || p.get("anyOf").is_some() || p.get("type").is_some_and(|t| t != "object") {
                return None;
            }
            let p = if p.get("allOf").is_some() {
                let mut deeper = stack.to_vec();
                deeper.extend(name);
                self.flatten(p, &deeper)?
            } else {
                p.clone()
            };
            if desc.is_none() {
                desc = p.get("description").cloned();
            }
            take(&p, &mut props);
        }
        take(s, &mut props);
        let mut out = serde_json::json!({"type": "object", "properties": props, "required": required});
        if let Some(d) = desc {
            out["description"] = d;
        }
        Some(out)
    }

    /// A schema's type: its ref name (when `named`), `array of X`, `one of A | B`, or its JSON
    /// type with the format after it.
    fn label(&self, raw: &Value, named: bool) -> Vec<Span<'static>> {
        let refs = Style::default().fg(theme().accent);
        let (s, name) = self.deref(raw);
        let Some(s) = s else { return vec![Span::styled(name.unwrap_or_else(|| "any".into()), refs)] };
        if is_array(s) {
            let mut spans = vec![Span::raw("array of ")];
            spans.extend(s.get("items").map_or(vec![Span::raw("any")], |i| self.label(i, true)));
            return spans;
        }
        if named && let Some(n) = name {
            return vec![Span::styled(n, refs)];
        }
        for (key, word, sep) in [("oneOf", "one of ", " | "), ("anyOf", "any of ", " | "), ("allOf", "all of ", " & ")] {
            if let Some(parts) = s.get(key).and_then(Value::as_array) {
                if key == "allOf" && self.flatten(s, &[]).is_some() {
                    break;
                }
                let mut spans = vec![Span::raw(word)];
                for (k, p) in parts.iter().enumerate() {
                    if k > 0 {
                        spans.push(Span::raw(sep));
                    }
                    spans.extend(self.label(p, true));
                }
                return spans;
            }
        }
        let mut types = types(s);
        types.retain(|t| t != "null");
        // An object with no properties of its own but a schema for any key is a map.
        if (types.is_empty() || types == ["object"])
            && s.get("properties").is_none()
            && let Some(extra) = s.get("additionalProperties").filter(|a| a.is_object())
        {
            let mut spans = vec![Span::raw("map of ")];
            spans.extend(self.label(extra, true));
            return spans;
        }
        if types.is_empty() && (s.get("properties").is_some() || s.get("allOf").is_some()) {
            types.push("object".into());
        }
        let mut spans = vec![Span::raw(if types.is_empty() { "any".to_string() } else { types.join(" | ") })];
        if let Some(f) = s.get("format") {
            spans.push(Span::styled(format!("({})", short(f)), dim()));
        }
        spans
    }

    /// Rows drawn under `prefix`, their names and types in columns.
    fn draw(&self, rows: &[Row], prefix: &str, out: &mut Out) {
        let nw = rows.iter().map(|r| text_width(&r.name)).max().unwrap_or(0).min(24);
        let tw = rows.iter().map(|r| spans_width(&r.ty)).max().unwrap_or(0).min(28);
        for (i, row) in rows.iter().enumerate() {
            let last = i + 1 == rows.len();
            let (branch, cont) = if last { ("└─ ", "   ") } else { ("├─ ", "│  ") };
            let mut spans = vec![Span::styled(format!("{prefix}{branch}"), dim()), Span::styled(row.name.clone(), Style::default().add_modifier(Modifier::BOLD))];
            pad(&mut spans, text_width(prefix) + 3 + nw);
            spans.push(Span::raw("  "));
            spans.extend(row.ty.clone());
            let beside = |spans: &mut Vec<Span<'static>>, more: Vec<Span<'static>>| {
                pad(spans, text_width(prefix) + 3 + nw + 2 + tw);
                spans.push(Span::raw("  "));
                spans.extend(more);
            };
            if !row.marks.is_empty() {
                beside(&mut spans, row.marks.clone());
            }
            // Notes and the description go beside the type when they fit, else under the row,
            // the notes split by dots there since wrapping keeps one space between words.
            let mut under: Vec<Vec<Span<'static>>> = Vec::new();
            if !row.notes.is_empty() {
                let mut wide = spans.clone();
                beside(&mut wide, vec![Span::styled(row.notes.join("  "), dim())]);
                if spans_width(&wide) <= out.width {
                    spans = wide;
                } else {
                    under.push(vec![Span::styled(row.notes.join(" · "), dim())]);
                }
            }
            if !row.desc.is_empty() {
                let desc = crate::docs::inline(&row.desc, dim());
                if under.is_empty() && spans_width(&spans) + 2 + spans_width(&desc) <= out.width {
                    beside(&mut spans, desc);
                } else {
                    under.push(desc);
                }
            }
            out.push(spans);
            // In line with the children, the line of the next sibling kept.
            let lead = format!("{prefix}{cont}{}", if row.kids.is_empty() { "   " } else { "│  " });
            for text in under {
                for l in wrap(&text, out.width.saturating_sub(text_width(&lead)).max(20)) {
                    let mut s = vec![Span::styled(lead.clone(), dim())];
                    s.extend(l);
                    out.push(s);
                }
            }
            self.draw(&row.kids, &format!("{prefix}{cont}"), out);
        }
    }
}

/// A request body: its description, whether it is required, and its content types.
struct Body {
    description: String,
    required: bool,
    content: Vec<(String, Value)>,
}

/// The content types of a `content` map and their schemas.
fn content(c: Option<&Value>) -> Vec<(String, Value)> {
    c.and_then(Value::as_object).map(|m| m.iter().map(|(k, v)| (k.clone(), v.get("schema").cloned().unwrap_or(Value::Null))).collect()).unwrap_or_default()
}

fn types(s: &Value) -> Vec<String> {
    match s.get("type") {
        Some(Value::String(t)) => vec![t.clone()],
        Some(Value::Array(a)) => a.iter().map(short).collect(),
        _ => Vec::new(),
    }
}

fn is_array(s: &Value) -> bool {
    types(s).iter().any(|t| t == "array") || s.get("items").is_some()
}

/// What a schema allows beyond its type: nullable, enum values, default, ranges, pattern.
fn notes(s: &Value) -> Vec<String> {
    let mut out = Vec::new();
    let num = |k: &str| s.get(k).filter(|v| v.is_number()).map(short);
    if s.get("nullable").and_then(Value::as_bool) == Some(true) || types(s).iter().any(|t| t == "null") {
        out.push("nullable".into());
    }
    if s.get("readOnly").and_then(Value::as_bool) == Some(true) {
        out.push("read-only".into());
    }
    if s.get("writeOnly").and_then(Value::as_bool) == Some(true) {
        out.push("write-only".into());
    }
    if s.get("deprecated").and_then(Value::as_bool) == Some(true) {
        out.push("deprecated".into());
    }
    if let Some(e) = s.get("enum").and_then(Value::as_array) {
        let mut vals: Vec<String> = e.iter().take(MAX_ENUM).map(short).collect();
        if e.len() > MAX_ENUM {
            vals.push(format!("+{} more", e.len() - MAX_ENUM));
        }
        out.push(format!("enum: {}", vals.join(" | ")));
    }
    if let Some(c) = s.get("const") {
        out.push(format!("always {}", short(c)));
    }
    if let Some(d) = s.get("default") {
        out.push(format!("default {}", short(d)));
    }
    if let Some(r) = range(num("minLength"), num("maxLength"), " chars") {
        out.push(r);
    }
    if let Some(r) = range(num("minItems"), num("maxItems"), " items") {
        out.push(r);
    }
    // Bounds: exclusiveMinimum is a flag in OpenAPI 3.0 and a number in 3.1.
    let excl = |k: &str| s.get(k).and_then(Value::as_bool) == Some(true);
    let low = num("exclusiveMinimum").map(|v| (v, true)).or(num("minimum").map(|v| (v, excl("exclusiveMinimum"))));
    let high = num("exclusiveMaximum").map(|v| (v, true)).or(num("maximum").map(|v| (v, excl("exclusiveMaximum"))));
    match (low, high) {
        (Some((a, false)), Some((b, false))) => out.push(format!("{a} to {b}")),
        (low, high) => {
            let mut parts = Vec::new();
            if let Some((a, x)) = low {
                parts.push(format!("{} {a}", if x { ">" } else { ">=" }));
            }
            if let Some((b, x)) = high {
                parts.push(format!("{} {b}", if x { "<" } else { "<=" }));
            }
            if !parts.is_empty() {
                out.push(parts.join(", "));
            }
        }
    }
    if let Some(m) = num("multipleOf") {
        out.push(format!("multiple of {m}"));
    }
    if s.get("uniqueItems").and_then(Value::as_bool) == Some(true) {
        out.push("unique".into());
    }
    if let Some(p) = s.get("pattern").and_then(Value::as_str) {
        out.push(format!("pattern {p}"));
    }
    out
}

/// `1 to 40 chars`, `at least 1 chars`, `at most 40 chars`.
fn range(min: Option<String>, max: Option<String>, unit: &str) -> Option<String> {
    match (min, max) {
        (Some(a), Some(b)) if a == b => Some(format!("exactly {a}{unit}")),
        (Some(a), Some(b)) => Some(format!("{a} to {b}{unit}")),
        (Some(a), None) => Some(format!("at least {a}{unit}")),
        (None, Some(b)) => Some(format!("at most {b}{unit}")),
        (None, None) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(src: &str, width: usize) -> Vec<String> {
        render(src, width).unwrap().iter().map(|l| l.to_string()).collect()
    }

    /// The lines from the one that starts with `first`, `n` of them.
    fn from(lines: &[String], first: &str, n: usize) -> Vec<String> {
        let at = lines.iter().position(|l| l.starts_with(first)).unwrap_or_else(|| panic!("no line {first:?} in {lines:#?}"));
        lines[at..(at + n).min(lines.len())].to_vec()
    }

    const PETS: &str = r##"{
      "openapi": "3.0.3",
      "info": {"title": "Pets", "version": "2.1"},
      "tags": [{"name": "pets", "description": "Animals"}],
      "paths": {
        "/pets": {
          "get": {"tags": ["pets"], "summary": "List pets",
            "parameters": [{"name": "limit", "in": "query", "description": "Page size", "schema": {"type": "integer", "minimum": 1, "maximum": 50}}],
            "responses": {"200": {"description": "The pets", "content": {"application/json": {"schema": {"type": "array", "items": {"$ref": "#/components/schemas/Pet"}}}}}}},
          "post": {"tags": ["pets"], "summary": "Add a pet",
            "requestBody": {"required": true, "content": {"application/json": {"schema": {"$ref": "#/components/schemas/Pet"}}}},
            "responses": {"201": {"description": "Added"}}}
        },
        "/pets/{petId}": {
          "parameters": [{"name": "petId", "in": "path", "required": true, "schema": {"type": "string"}}],
          "delete": {"tags": ["pets"], "summary": "Remove a pet", "responses": {"404": {"description": "No such pet"}}}
        }
      },
      "components": {"schemas": {
        "Pet": {"type": "object", "required": ["id"], "properties": {
          "id": {"type": "integer", "format": "int64"},
          "kind": {"type": "string", "enum": ["cat", "dog"]},
          "owner": {"type": "object", "properties": {"name": {"type": "string", "minLength": 1, "maxLength": 40}}}
        }}
      }}
    }"##;

    #[test]
    fn operations_are_indexed_by_tag() {
        let lines = shown(PETS, 80);
        assert_eq!(lines[0], "Pets  2.1  OpenAPI 3.0.3");
        assert_eq!(
            from(&lines, "Operations", 6),
            ["Operations", "──────────", "", "pets  Animals", "  GET    /pets          List pets", "  POST   /pets          Add a pet"]
        );
        assert!(lines.contains(&"  DELETE /pets/{petId}  Remove a pet".to_string()), "{lines:#?}");
    }

    #[test]
    fn parameters_are_a_table() {
        let lines = shown(PETS, 80);
        assert_eq!(
            from(&lines, "Parameters", 5),
            [
                "Parameters",
                "┌───────┬───────┬─────────┬──────────┬────────────────────┐",
                "│ name  │ in    │ type    │ required │ description        │",
                "├───────┼───────┼─────────┼──────────┼────────────────────┤",
                "│ limit │ query │ integer │          │ Page size. 1 to 50 │",
            ]
        );
        // A path-level parameter belongs to the operations under it, and is always required.
        assert!(lines.iter().any(|l| l.starts_with("│ petId │ path │ string │ yes")), "{lines:#?}");
    }

    #[test]
    fn a_ref_is_named_and_expanded_with_nested_objects() {
        let lines = shown(PETS, 80);
        assert_eq!(
            from(&lines, "Pet  object", 6),
            [
                "Pet  object",
                "├─ id     integer(int64)  required",
                "├─ kind   string          enum: cat | dog",
                "└─ owner  object",
                "   └─ name  string  1 to 40 chars",
                "",
            ]
        );
        assert_eq!(from(&lines, "200", 4), ["200  The pets", "     application/json", "     array of Pet", "     ├─ id     integer(int64)  required"]);
        assert_eq!(from(&lines, "Request body", 3), ["Request body  required", "application/json", "Pet  object"]);
    }

    #[test]
    fn yaml_specs_and_cyclic_refs() {
        let src = "\
swagger: '2.0'
info:
  title: Tree
  version: 1.0.0
paths:
  /nodes:
    get:
      responses:
        200:
          description: A node
          schema:
            $ref: '#/definitions/Node'
definitions:
  Node:
    type: object
    properties:
      name:
        type: string
      children:
        type: array
        items:
          $ref: '#/definitions/Node'
      parent:
        $ref: '#/definitions/Node'
";
        let lines = shown(src, 80);
        assert_eq!(lines[0], "Tree  1.0.0  Swagger 2.0");
        assert_eq!(
            from(&lines, "Node  object", 5),
            ["Node  object", "├─ name      string", "├─ children  array of Node  ↻ recursive", "└─ parent    Node           ↻ recursive"]
        );
        assert_eq!(from(&lines, "200", 3), ["200  A node", "     application/json", "     Node  object"]);
    }

    #[test]
    fn all_of_is_merged_and_one_of_is_listed() {
        let src = r##"{"openapi": "3.1.0", "info": {"title": "T", "version": "1"}, "paths": {},
          "components": {"schemas": {
            "Base": {"type": "object", "required": ["id"], "properties": {"id": {"type": "string"}}},
            "Post": {"allOf": [{"$ref": "#/components/schemas/Base"}, {"properties": {"body": {"type": ["string", "null"]}}}]},
            "Item": {"oneOf": [{"$ref": "#/components/schemas/Post"}, {"type": "object", "properties": {"n": {"type": "integer"}}}]}
          }}}"##;
        let lines = shown(src, 80);
        assert_eq!(from(&lines, "Post  object", 3), ["Post  object", "├─ id    string  required", "└─ body  string  nullable"]);
        // A named variant shows its name only; an inline one is expanded.
        assert_eq!(from(&lines, "Item", 4), ["Item  one of Post | object", "├─ option 1  Post", "└─ option 2  object", "   └─ n  integer"]);
    }

    #[test]
    fn named_refs_below_the_root_show_their_name_only() {
        let src = "\
openapi: 3.0.0
info: {title: T, version: '1'}
paths:
  /posts:
    get:
      responses:
        '200':
          description: OK
          content:
            application/json:
              schema: {$ref: '#/components/schemas/Post'}
components:
  schemas:
    Author:
      type: object
      properties:
        name: {type: string}
    Post:
      type: object
      required: [author]
      properties:
        author: {$ref: '#/components/schemas/Author'}
        editors: {type: array, items: {$ref: '#/components/schemas/Author'}}
        meta:
          type: object
          properties:
            by: {$ref: '#/components/schemas/Author'}
";
        let lines = shown(src, 80);
        let tree = ["Post  object", "├─ author   Author           required", "├─ editors  array of Author", "└─ meta     object", "   └─ by  Author"];
        assert_eq!(from(&lines, "     Post  object", 5).iter().map(|l| l[5..].to_string()).collect::<Vec<_>>(), tree);
        assert_eq!(from(&lines, "Post  object", 5), tree);
    }

    #[test]
    fn a_broken_spec_is_an_error() {
        assert!(render("{\"openapi\": ", 80).unwrap_err().starts_with("invalid JSON"));
        assert!(render("openapi: [1, 2\n", 80).unwrap_err().starts_with("invalid YAML"));
        assert!(render("just: a map", 80).is_err());
    }
}
