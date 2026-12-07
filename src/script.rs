//! init.lua: the user's configuration in Lua, as Neovim's. It runs at startup from the
//! config folder and can map keys, add `:` commands, react to events and run actions:
//!
//! ```lua
//! codeos.keymap("n", "<leader>tt", "view.toggleTerminal")
//! codeos.keymap("n", "gh", function() codeos.notify(codeos.buf.path()) end)
//! codeos.command("Make", function(args) codeos.run("make " .. args) end)
//! codeos.on("save", function(path) codeos.notify("saved " .. path) end)
//! ```
//!
//! Lua runs on the main thread, between keys. What a callback asks the editor to do
//! (insert, notify, action, run, opt) is queued and done when the callback returns; what it
//! reads (codeos.buf, codeos.opt) is the editor as it was when the callback started. An
//! error never stops the editor: it shows in the status line with its line in init.lua.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use mlua::{AppDataRefMut, Function, Lua, Table, Value};
use ratatui::crossterm::event::{KeyCode, KeyEvent};

use crate::app::App;
use crate::keymap::{ALT, Action, CMD, CTRL, Chord, SHIFT};

/// What a mapping or a user command does.
#[derive(Clone)]
pub enum Target {
    Action(Action),
    /// An ex command, written `":w"` in init.lua.
    Ex(String),
    Lua(Function),
}

impl Target {
    fn describe(&self) -> String {
        match self {
            Target::Action(a) => a.title().split_once(": ").map_or(a.title(), |(_, t)| t).trim_end_matches("...").to_string(),
            Target::Ex(c) => format!(":{c}"),
            Target::Lua(_) => "Lua function".into(),
        }
    }
}

/// A key mapping. Mode is 'n', 'i', 'v', or 'd' for the default (non-vim) keys.
struct Mapping {
    mode: char,
    keys: Vec<Chord>,
    target: Target,
    desc: String,
}

/// What Lua asked the editor to do, done after the callback returns.
enum Effect {
    Insert(String),
    Notify(String),
    Action(Action),
    Run(String),
    Opt(&'static str, String),
}

/// The current file as a callback sees it. A Rope clone shares the text, so it is cheap.
#[derive(Default)]
struct Buf {
    path: Option<String>,
    text: ropey::Rope,
    /// Line and column, from 1.
    cursor: (usize, usize),
}

/// Settings codeos.opt reads and sets, and whether each is a boolean.
const OPTS: &[(&str, bool)] = &[
    ("theme", false),
    ("wrap", true),
    ("relative_numbers", true),
    ("format_on_save", true),
    ("transparent", true),
    ("inlay_hints", true),
    ("sticky_scroll", true),
];

const EVENTS: &[&str] = &["save", "open", "start"];

/// The Lua state's own data: what init.lua defined and what the running callback queued.
#[derive(Default)]
struct Shared {
    maps: Vec<Mapping>,
    commands: HashMap<String, Target>,
    hooks: HashMap<&'static str, Vec<Function>>,
    effects: Vec<Effect>,
    buf: Buf,
    /// Each setting's value as config.toml writes it ("true", "dark").
    opts: HashMap<&'static str, String>,
}

pub struct Script {
    lua: Lua,
    /// The init.lua loaded at startup, for :source.
    pub path: Option<PathBuf>,
    /// Keys typed so far of a mapping that needs more, and the vim prefix shown for them.
    pending: Vec<KeyEvent>,
    mirror: String,
    /// Keys given back to the built-in handling after a mapping did not match.
    replaying: bool,
    /// Callbacks running inside callbacks (a save hook that saves), to stop a loop.
    depth: usize,
}

enum Lookup {
    Exact(Target),
    Prefix,
    Miss,
}

/// Wraps each Rust function so an error points at the line of init.lua that called it.
const PRELUDE: &str = r#"
local raw, message = ...
local function wrap(f)
  return function(...)
    local r = table.pack(pcall(f, ...))
    if not r[1] then error(message(r[2]), 2) end
    return table.unpack(r, 2, r.n)
  end
end
codeos = { buf = {} }
for _, name in ipairs({ "keymap", "command", "on", "run", "insert", "notify", "action" }) do
  codeos[name] = wrap(raw[name])
end
for _, name in ipairs({ "path", "text", "line", "cursor" }) do
  codeos.buf[name] = wrap(raw["buf_" .. name])
end
codeos.opt = setmetatable({}, { __index = wrap(raw.opt_get), __newindex = wrap(raw.opt_set) })
-- print would write over the screen: it goes to the status line instead.
print = function(...)
  local t = table.pack(...)
  for i = 1, t.n do t[i] = tostring(t[i]) end
  codeos.notify(table.concat(t, "\t"))
end
"#;

fn shared(lua: &Lua) -> mlua::Result<AppDataRefMut<'_, Shared>> {
    lua.app_data_mut::<Shared>().ok_or_else(|| mlua::Error::runtime("codeos is not ready"))
}

fn queue(lua: &Lua, effect: Effect) -> mlua::Result<()> {
    shared(lua)?.effects.push(effect);
    Ok(())
}

fn action_of(id: &str) -> mlua::Result<Action> {
    Action::from_id(id).ok_or_else(|| mlua::Error::runtime(format!("unknown action {id:?}")))
}

fn target_of(value: Value) -> mlua::Result<Target> {
    match value {
        Value::String(s) => {
            let s = s.to_str()?.to_string();
            match s.strip_prefix(':') {
                Some(cmd) => Ok(Target::Ex(cmd.trim().to_string())),
                None => Ok(Target::Action(action_of(&s)?)),
            }
        }
        Value::Function(f) => Ok(Target::Lua(f)),
        other => Err(mlua::Error::runtime(format!("expected an action id, \":command\" or a function, got {}", other.type_name()))),
    }
}

fn mode_of(mode: &str) -> mlua::Result<char> {
    match mode {
        "n" => Ok('n'),
        "i" => Ok('i'),
        "v" => Ok('v'),
        "" => Ok('d'),
        other => Err(mlua::Error::runtime(format!("unknown mode {other:?}: use \"n\", \"i\", \"v\" or \"\""))),
    }
}

/// The first line of an error: Lua's own message, with its place in init.lua.
pub fn describe(e: &mlua::Error) -> String {
    let text = match e {
        mlua::Error::CallbackError { cause, .. } => return describe(cause),
        mlua::Error::BadArgument { pos, cause, .. } => format!("bad argument #{pos}: {}", describe(cause)),
        mlua::Error::RuntimeError(m) | mlua::Error::MemoryError(m) => m.clone(),
        mlua::Error::SyntaxError { message, .. } => message.clone(),
        other => other.to_string(),
    };
    text.lines().next().unwrap_or_default().trim().to_string()
}

/// A key name inside < >, as vim writes it: `C-s`, `space`, `leader`, `CR`, `S-Tab`.
fn named_key(name: &str) -> Result<Chord, String> {
    let mut mods = 0;
    let mut rest = name;
    while rest.len() > 2 && rest.as_bytes()[1] == b'-' {
        mods |= match rest.as_bytes()[0].to_ascii_lowercase() {
            b'c' => CTRL,
            b's' => SHIFT,
            b'a' | b'm' => ALT,
            b'd' => CMD,
            _ => return Err(format!("unknown key <{name}>")),
        };
        rest = &rest[2..];
    }
    let key = match rest.to_ascii_lowercase().as_str() {
        "space" | "leader" => KeyCode::Char(' '),
        "cr" | "enter" | "return" => KeyCode::Enter,
        "esc" => KeyCode::Esc,
        "tab" => KeyCode::Tab,
        "bs" | "backspace" => KeyCode::Backspace,
        "del" | "delete" => KeyCode::Delete,
        "up" => KeyCode::Up,
        "down" => KeyCode::Down,
        "left" => KeyCode::Left,
        "right" => KeyCode::Right,
        "home" => KeyCode::Home,
        "end" => KeyCode::End,
        "pageup" => KeyCode::PageUp,
        "pagedown" => KeyCode::PageDown,
        "lt" => KeyCode::Char('<'),
        "bar" => KeyCode::Char('|'),
        "bslash" => KeyCode::Char('\\'),
        f if f.len() > 1 && f.starts_with('f') && f[1..].parse::<u8>().is_ok() => KeyCode::F(f[1..].parse().unwrap_or(1)),
        _ if rest.chars().count() == 1 => {
            let c = rest.chars().next().unwrap_or(' ');
            // <C-S> is <C-s>, as in vim; <A> alone is Shift+a.
            if c.is_ascii_uppercase() && mods & CTRL == 0 {
                mods |= SHIFT;
            }
            KeyCode::Char(c.to_ascii_lowercase())
        }
        _ => return Err(format!("unknown key <{name}>")),
    };
    Ok(normal(Chord { mods, key }))
}

/// The chord as Chord::from_event makes it from a key press, so the two compare equal.
fn normal(mut chord: Chord) -> Chord {
    if let KeyCode::Char(c) = chord.key
        && chord.mods & SHIFT != 0
        && !c.is_alphabetic()
        && c != ' '
        && !"`1234567890-=[]\\;',./".contains(c)
    {
        chord.mods &= !SHIFT;
    }
    chord
}

/// Keys in vim notation: "gh", "<space>tt", "<C-s>", "<leader>x" (the leader is Space).
pub fn parse_keys(text: &str) -> Result<Vec<Chord>, String> {
    let chars: Vec<char> = text.chars().collect();
    let mut keys = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '<'
            && let Some(len) = chars[i + 1..].iter().position(|c| *c == '>')
            && len > 0
        {
            let name: String = chars[i + 1..i + 1 + len].iter().collect();
            keys.push(named_key(&name)?);
            i += len + 2;
            continue;
        }
        let c = chars[i];
        let chord = if c.is_ascii_uppercase() { Chord { mods: SHIFT, key: KeyCode::Char(c.to_ascii_lowercase()) } } else { Chord { mods: 0, key: KeyCode::Char(c) } };
        keys.push(normal(chord));
        i += 1;
    }
    if keys.is_empty() {
        return Err("no keys to map".into());
    }
    Ok(keys)
}

/// How a key shows in the hint window: `t`, `T`, `Space`, `⌃S`.
fn label(c: &Chord) -> String {
    match (c.mods, c.key) {
        (0, KeyCode::Char(' ')) => "Space".into(),
        (0, KeyCode::Char(ch)) => ch.to_string(),
        (SHIFT, KeyCode::Char(ch)) if ch.is_ascii_lowercase() => ch.to_ascii_uppercase().to_string(),
        _ => c.to_string(),
    }
}

/// The character vim's own prefix uses for a key, when it has one.
fn vim_char(ev: &KeyEvent) -> Option<char> {
    let c = Chord::from_event(ev);
    match (c.mods, c.key) {
        (0, KeyCode::Char(ch)) => Some(ch),
        (SHIFT, KeyCode::Char(ch)) if ch.is_ascii_lowercase() => Some(ch.to_ascii_uppercase()),
        _ => None,
    }
}

fn install(lua: &Lua) -> mlua::Result<()> {
    let raw = lua.create_table()?;
    raw.set(
        "keymap",
        lua.create_function(|lua, (mode, keys, target, opts): (Value, String, Value, Option<Table>)| {
            let modes = match mode {
                Value::String(s) => vec![mode_of(&s.to_str()?)?],
                Value::Table(t) => t.sequence_values::<String>().map(|m| mode_of(&m?)).collect::<mlua::Result<Vec<char>>>()?,
                other => return Err(mlua::Error::runtime(format!("mode must be \"n\", \"i\", \"v\" or \"\", got {}", other.type_name()))),
            };
            let keys = parse_keys(&keys).map_err(mlua::Error::runtime)?;
            let target = target_of(target)?;
            let desc = match opts {
                Some(o) => o.get::<Option<String>>("desc")?,
                None => None,
            }
            .unwrap_or_else(|| target.describe());
            let mut sh = shared(lua)?;
            for mode in modes {
                sh.maps.retain(|m| !(m.mode == mode && m.keys == keys));
                sh.maps.push(Mapping { mode, keys: keys.clone(), target: target.clone(), desc: desc.clone() });
            }
            Ok(())
        })?,
    )?;
    raw.set(
        "command",
        lua.create_function(|lua, (name, target): (String, Value)| {
            let ok = name.chars().next().is_some_and(|c| c.is_ascii_uppercase()) && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
            if !ok {
                return Err(mlua::Error::runtime(format!("command name {name:?} must start with a capital letter (letters, digits and _ only)")));
            }
            let target = target_of(target)?;
            shared(lua)?.commands.insert(name, target);
            Ok(())
        })?,
    )?;
    raw.set(
        "on",
        lua.create_function(|lua, (event, f): (String, Function)| {
            let Some(event) = EVENTS.iter().find(|e| **e == event) else {
                return Err(mlua::Error::runtime(format!("unknown event {event:?}: use \"save\", \"open\" or \"start\"")));
            };
            shared(lua)?.hooks.entry(event).or_default().push(f);
            Ok(())
        })?,
    )?;
    raw.set("run", lua.create_function(|lua, cmd: String| queue(lua, Effect::Run(cmd)))?)?;
    raw.set("insert", lua.create_function(|lua, text: String| queue(lua, Effect::Insert(text)))?)?;
    raw.set(
        "notify",
        lua.create_function(|lua, v: Value| {
            let text = v.to_string()?;
            queue(lua, Effect::Notify(text))
        })?,
    )?;
    raw.set("action", lua.create_function(|lua, id: String| queue(lua, Effect::Action(action_of(&id)?)))?)?;
    raw.set("buf_path", lua.create_function(|lua, ()| Ok(shared(lua)?.buf.path.clone()))?)?;
    raw.set("buf_text", lua.create_function(|lua, ()| Ok(shared(lua)?.buf.text.to_string()))?)?;
    raw.set(
        "buf_line",
        lua.create_function(|lua, n: i64| {
            let sh = shared(lua)?;
            let text = &sh.buf.text;
            if n < 1 || n as usize > text.len_lines() || (n as usize == text.len_lines() && text.line(n as usize - 1).len_chars() == 0 && n > 1) {
                return Ok(None);
            }
            let line = text.line(n as usize - 1).to_string();
            Ok(Some(line.trim_end_matches(['\n', '\r']).to_string()))
        })?,
    )?;
    raw.set("buf_cursor", lua.create_function(|lua, ()| Ok(shared(lua)?.buf.cursor))?)?;
    raw.set(
        "opt_get",
        lua.create_function(|lua, (_, key): (Table, String)| {
            let sh = shared(lua)?;
            let Some((name, boolean)) = OPTS.iter().find(|o| o.0 == key) else {
                return Err(mlua::Error::runtime(format!("unknown option {key:?}")));
            };
            Ok(match sh.opts.get(name) {
                None => Value::Nil,
                Some(v) if *boolean => Value::Boolean(v == "true"),
                Some(v) => Value::String(lua.create_string(v)?),
            })
        })?,
    )?;
    raw.set(
        "opt_set",
        lua.create_function(|lua, (_, key, value): (Table, String, Value)| {
            let Some((name, boolean)) = OPTS.iter().find(|o| o.0 == key) else {
                return Err(mlua::Error::runtime(format!("unknown option {key:?}")));
            };
            let text = match (value, boolean) {
                (Value::Boolean(b), true) => b.to_string(),
                (Value::String(s), false) => {
                    let s = s.to_str()?.to_string();
                    if s != "auto" && crate::theme::named(&s).is_none() {
                        let names = crate::theme::names();
                        return Err(mlua::Error::runtime(format!("theme {s:?}: use \"auto\" or one of {}", names.join(", "))));
                    }
                    s
                }
                (v, _) => return Err(mlua::Error::runtime(format!("{key} needs a {}, got {}", if *boolean { "boolean" } else { "string" }, v.type_name()))),
            };
            let mut sh = shared(lua)?;
            sh.opts.insert(name, text.clone());
            sh.effects.push(Effect::Opt(name, text));
            Ok(())
        })?,
    )?;
    let message = lua.create_function(|_, v: Value| {
        Ok(match v {
            Value::Error(e) => describe(&e),
            other => other.to_string().unwrap_or_else(|_| other.type_name().to_string()),
        })
    })?;
    lua.load(PRELUDE).set_name("=codeos").call::<()>((raw, message))
}

impl Script {
    pub fn new() -> Script {
        let lua = Lua::new();
        lua.set_app_data(Shared::default());
        // The API is fixed code: it fails only if Lua cannot allocate, and then the error says so.
        if let Err(e) = install(&lua) {
            eprintln!("codeos: Lua API: {}", describe(&e));
        }
        Script { lua, path: None, pending: Vec::new(), mirror: String::new(), replaying: false, depth: 0 }
    }

    /// Runs a chunk of Lua in this state. `name` is how errors name it ("init.lua").
    pub fn exec(&self, name: &str, source: &str) -> Result<(), String> {
        self.lua.load(source).set_name(format!("@{name}")).exec().map_err(|e| describe(&e))
    }

    fn lookup(&self, mode: char, seq: &[Chord]) -> Lookup {
        let Some(sh) = self.lua.app_data_ref::<Shared>() else { return Lookup::Miss };
        if let Some(m) = sh.maps.iter().find(|m| m.mode == mode && m.keys == seq) {
            return Lookup::Exact(m.target.clone());
        }
        if sh.maps.iter().any(|m| m.mode == mode && m.keys.len() > seq.len() && m.keys.starts_with(seq)) { Lookup::Prefix } else { Lookup::Miss }
    }

    fn command(&self, name: &str) -> Option<Target> {
        self.lua.app_data_ref::<Shared>()?.commands.get(name).cloned()
    }

    fn hooks(&self, event: &str) -> Vec<Function> {
        self.lua.app_data_ref::<Shared>().and_then(|sh| sh.hooks.get(event).cloned()).unwrap_or_default()
    }

    /// What init.lua defined, for `codeos config check`.
    pub fn summary(&self) -> String {
        let Some(sh) = self.lua.app_data_ref::<Shared>() else { return String::new() };
        let hooks: usize = sh.hooks.values().map(Vec::len).sum();
        format!("{} key mappings, {} commands, {} event handlers", sh.maps.len(), sh.commands.len(), hooks)
    }

    /// Whether keys of a longer mapping are waiting for the rest.
    pub fn waiting(&self) -> bool {
        !self.pending.is_empty()
    }
}

impl App {
    /// Loads init.lua at startup, when there is one.
    pub fn script_init(&mut self, path: &Path) {
        self.script.path = Some(path.to_path_buf());
        if let Ok(source) = std::fs::read_to_string(path) {
            let before = self.message.take();
            let ok = self.script_load("init.lua", &source);
            // Settings problems found before stay in the message too.
            if let Some(b) = before {
                self.message = Some(match self.message.take() {
                    Some(m) if !ok => format!("{b} · {m}"),
                    _ => b,
                });
            }
        }
    }

    /// Runs Lua source in the editor's state; false (and the error in the status line) when
    /// it failed.
    pub fn script_load(&mut self, name: &str, source: &str) -> bool {
        let name = name.to_string();
        let source = source.to_string();
        self.script_run(move |s| s.exec(&name, &source))
    }

    /// :source: init.lua again, from a fresh state (mappings and commands it no longer
    /// defines go away).
    fn script_reload(&mut self) {
        let Some(path) = self.script.path.clone() else {
            self.message = Some("No init.lua to source".into());
            return;
        };
        let Ok(source) = std::fs::read_to_string(&path) else {
            self.message = Some(format!("No init.lua at {}", path.display()));
            return;
        };
        self.script = Script::new();
        self.script.path = Some(path);
        self.message = None;
        if self.script_load("init.lua", &source) && self.message.is_none() {
            self.message = Some("Sourced init.lua".into());
        }
    }

    /// The editor as Lua sees it: the current file and the settings.
    fn script_snapshot(&mut self) {
        let buf = match self.current() {
            Some(e) => {
                let line = e.line_of(e.cursor);
                Buf {
                    path: e.file.path.as_ref().map(|p| p.display().to_string()),
                    text: e.file.text.clone(),
                    cursor: (line + 1, e.cursor - e.line_start(line) + 1),
                }
            }
            None => Buf::default(),
        };
        let opts = OPTS.iter().map(|(k, _)| (*k, self.setting_value(k))).collect();
        if let Some(mut sh) = self.script.lua.app_data_mut::<Shared>() {
            sh.buf = buf;
            sh.opts = opts;
        }
    }

    /// Runs Lua, then does what it queued. An error goes to the status line. Returns
    /// whether it ran without an error.
    fn script_run(&mut self, f: impl FnOnce(&Script) -> Result<(), String>) -> bool {
        if self.script.depth >= 8 {
            self.message = Some("init.lua: callbacks called each other 8 deep; stopped".into());
            return false;
        }
        self.script_snapshot();
        self.script.depth += 1;
        let result = f(&self.script);
        let effects = self.script.lua.app_data_mut::<Shared>().map(|mut sh| std::mem::take(&mut sh.effects)).unwrap_or_default();
        for effect in effects {
            self.script_apply(effect);
        }
        self.script.depth -= 1;
        match result {
            Ok(()) => true,
            Err(e) => {
                self.message = Some(e);
                false
            }
        }
    }

    fn script_apply(&mut self, effect: Effect) {
        match effect {
            Effect::Insert(text) => {
                if let Some(e) = self.editor() {
                    e.each(|e| e.insert_text(&text));
                    self.follow_cursor = true;
                }
            }
            Effect::Notify(text) => self.message = Some(text),
            Effect::Action(a) => self.run(a),
            Effect::Run(cmd) => self.test = Some(crate::testrun::TestRun::start(cmd.clone(), cmd, self.root.clone())),
            Effect::Opt(key, value) => {
                let on = value == "true";
                match key {
                    "theme" => {
                        crate::theme::set(&value);
                        self.theme_setting = value;
                    }
                    "wrap" if self.wrap != on => {
                        self.wrap = on;
                        for e in self.tabs.iter_mut() {
                            e.scroll_col = 0;
                            e.forget_column();
                        }
                    }
                    "relative_numbers" => self.relative_numbers = on,
                    "sticky_scroll" => self.sticky_scroll = on,
                    "format_on_save" => self.format_on_save = on,
                    "transparent" => {
                        self.transparent = on;
                        crate::theme::set_transparent(on);
                    }
                    "highlight_references" => self.lsp.refs.on = on,
                    "semantic_highlighting" => self.set_semantic(on),
                    "inlay_hints" if self.lsp.inlay_on != on => {
                        self.lsp.inlay_on = on;
                        if !on {
                            for e in self.tabs.iter_mut() {
                                e.inlay.clear();
                            }
                        }
                        self.lsp.inlay_asked.clear();
                    }
                    _ => {}
                }
            }
        }
    }

    fn script_fire(&mut self, target: Target, args: Option<String>) {
        match target {
            Target::Action(a) => self.run(a),
            Target::Ex(cmd) => {
                if !self.ex_command(&cmd) {
                    self.message = Some(format!("Not an editor command: {cmd}"));
                }
            }
            Target::Lua(f) => {
                self.script_run(move |_| f.call::<()>(args).map_err(|e| describe(&e)));
            }
        }
    }

    /// Tells init.lua's handlers for `event` ("save", "open", "start").
    pub fn script_event(&mut self, event: &str, path: Option<&Path>) {
        let hooks = self.script.hooks(event);
        let arg = path.map(|p| p.display().to_string());
        for f in hooks {
            let arg = arg.clone();
            self.script_run(move |_| f.call::<()>(arg).map_err(|e| describe(&e)));
        }
    }

    /// A `:` command for init.lua: :source, :lua, or a command it added. None for others.
    pub(crate) fn script_ex(&mut self, cmd: &str) -> Option<bool> {
        let (name, args) = cmd.split_once(char::is_whitespace).map_or((cmd, ""), |(n, a)| (n, a.trim()));
        match name {
            "source" | "so" if args.is_empty() => self.script_reload(),
            "source" | "so" => {
                let path = self.root.join(args);
                match std::fs::read_to_string(&path) {
                    Ok(source) => {
                        let name = path.file_name().map_or(args.to_string(), |n| n.to_string_lossy().into_owned());
                        self.message = None;
                        if self.script_load(&name, &source) && self.message.is_none() {
                            self.message = Some(format!("Sourced {name}"));
                        }
                    }
                    Err(e) => self.message = Some(format!("Can't read {args}: {e}")),
                }
            }
            "lua" => {
                self.script_load("lua", args);
            }
            _ => {
                let target = self.script.command(name)?;
                self.script_fire(target, Some(args.to_string()));
            }
        }
        Some(true)
    }

    /// A key for init.lua's mappings in `mode` ('n', 'i', 'v', or 'd' for default keys).
    /// True when a mapping took it: it ran one, or it waits for the rest of a longer one.
    /// Keys that turn out to match nothing go back to the built-in keys, in order.
    pub(crate) fn script_key(&mut self, ev: KeyEvent, mode: char) -> bool {
        if self.script.replaying {
            return false;
        }
        // Something else (a click, Esc) cleared the vim prefix the waiting keys showed.
        if self.script.waiting() && self.vim.as_ref().is_some_and(|v| v.pending != self.script.mirror) {
            self.script.pending.clear();
            self.script.mirror.clear();
        }
        // Inside a built-in command (d, 2, "a): its keys, not mappings.
        if !self.script.waiting() && self.vim.as_ref().is_some_and(|v| !v.pending.is_empty()) {
            return false;
        }
        let mut seq: Vec<Chord> = self.script.pending.iter().map(Chord::from_event).collect();
        seq.push(Chord::from_event(&ev));
        match self.script.lookup(mode, &seq) {
            Lookup::Exact(target) => {
                self.script_clear_pending();
                self.script_fire(target, None);
                true
            }
            Lookup::Prefix => {
                self.script.pending.push(ev);
                // In Normal and Visual mode the prefix shows like vim's own, with the hints.
                if matches!(mode, 'n' | 'v') {
                    let text: Option<String> = self.script.pending.iter().map(vim_char).collect();
                    let text = text.unwrap_or_default();
                    self.script.mirror = text.clone();
                    if let Some(v) = self.vim.as_mut() {
                        v.pending = text;
                    }
                }
                true
            }
            Lookup::Miss if !self.script.waiting() => false,
            Lookup::Miss => {
                let mut keys = std::mem::take(&mut self.script.pending);
                keys.push(ev);
                self.script_clear_pending();
                // The first key as the built-in one; the rest may start another mapping.
                let first = keys.remove(0);
                self.script.replaying = true;
                self.key(first);
                self.script.replaying = false;
                for k in keys {
                    self.key(k);
                }
                true
            }
        }
    }

    fn script_clear_pending(&mut self) {
        self.script.pending.clear();
        if !self.script.mirror.is_empty()
            && let Some(v) = self.vim.as_mut()
        {
            v.pending.clear();
        }
        self.script.mirror.clear();
    }
}

/// The hint window's keys: vim's own after Space, g or z, with init.lua's mappings that
/// continue the keys typed so far (a mapping replaces a built-in key it shadows).
pub fn follow_ups(app: &App) -> Option<(String, Vec<(String, String)>)> {
    let v = app.vim.as_ref()?;
    if v.pending.is_empty() && !app.script.waiting() {
        return None;
    }
    let built = crate::vim::follow_ups(&v.pending);
    let mode = match v.mode {
        crate::vim::Mode::Normal => 'n',
        crate::vim::Mode::Visual | crate::vim::Mode::VisualLine | crate::vim::Mode::VisualBlock => 'v',
        _ => return built.map(|(k, l)| (k.to_string(), l)),
    };
    let seq: Vec<Chord> = if app.script.waiting() {
        app.script.pending.iter().map(Chord::from_event).collect()
    } else {
        v.pending.chars().map(|c| if c.is_ascii_uppercase() { Chord { mods: SHIFT, key: KeyCode::Char(c.to_ascii_lowercase()) } } else { Chord { mods: 0, key: KeyCode::Char(c) } }).collect()
    };
    let mut user: Vec<(String, String)> = Vec::new();
    if let Some(sh) = app.script.lua.app_data_ref::<Shared>() {
        for m in sh.maps.iter().filter(|m| m.mode == mode && m.keys.len() > seq.len() && m.keys.starts_with(&seq)) {
            let key = label(&m.keys[seq.len()]);
            let what = if m.keys.len() == seq.len() + 1 { m.desc.clone() } else { "+more".into() };
            match user.iter_mut().find(|(k, _)| *k == key) {
                // Several mappings under one key: the key leads to more.
                Some(entry) => entry.1 = "+more".into(),
                None => user.push((key, what)),
            }
        }
    }
    if user.is_empty() {
        return built.map(|(k, l)| (k.to_string(), l));
    }
    let title = match &built {
        Some((k, _)) => k.to_string(),
        None => seq.iter().map(label).collect::<Vec<_>>().join(" "),
    };
    let mut list = built.map(|(_, l)| l).unwrap_or_default();
    list.retain(|(k, _)| !user.iter().any(|(u, _)| u == k));
    list.extend(user);
    Some((title, list))
}

pub const CONFIG_USAGE: &str = "\
Usage: codeos config check [FILE]
       codeos config default
       codeos config init
       codeos config update

check    Loads init.lua (or FILE) without the editor and reports the first error with its
         line, and checks config.toml and keybindings.toml. Exits 1 when something is wrong.
default  Prints config.toml as CodeOS ships it: every setting, commented out at its default,
         with what it does. The first start writes it when there is no config.toml.
init     What a start does: writes config.toml when there is none, and brings an old one
         (missing a setting) up to the shipped file with your settings kept. install.sh runs it.
update   Rewrites config.toml as the shipped file with your settings in it, for a file from
         an older CodeOS; the old file is kept as config.toml.bak.";

/// `codeos config check [FILE]` and `codeos config default`.
pub fn config_cli(args: &[String]) -> i32 {
    match args.first().map(String::as_str) {
        Some("check") => {}
        Some("default") => {
            print!("{}", crate::config::DEFAULT);
            return 0;
        }
        Some("init") => {
            let path = crate::config::dir().join("config.toml");
            match crate::config::prepare() {
                crate::config::Prepared::Written => println!("wrote {}", path.display()),
                crate::config::Prepared::Upgraded => println!("updated {} with every setting; yours are kept (the old file is config.toml.bak)", path.display()),
                crate::config::Prepared::Kept => println!("{} is up to date", path.display()),
            }
            return 0;
        }
        Some("update") => {
            return match crate::config::update_file() {
                Ok(done) => {
                    println!("{done}");
                    0
                }
                Err(e) => {
                    eprintln!("codeos config update: {e}");
                    1
                }
            };
        }
        _ => {
            eprintln!("{CONFIG_USAGE}");
            return 2;
        }
    }
    let mut failed = false;
    if args.get(1).is_none() {
        let (_, keys) = crate::keymap::Keymap::load(&crate::config::dir().join("keybindings.toml"));
        for p in crate::config::Config::load().problems.into_iter().chain(keys) {
            eprintln!("settings: {p}");
            failed = true;
        }
    }
    let path = args.get(1).map(PathBuf::from).unwrap_or_else(|| crate::config::dir().join("init.lua"));
    match std::fs::read_to_string(&path) {
        Ok(source) => {
            let script = Script::new();
            let name = path.file_name().map_or("init.lua".into(), |n| n.to_string_lossy().into_owned());
            match script.exec(&name, &source) {
                Ok(()) => println!("{}: ok ({})", path.display(), script.summary()),
                Err(e) => {
                    eprintln!("{e}");
                    failed = true;
                }
            }
        }
        Err(e) if args.get(1).is_some() => {
            eprintln!("codeos: can't read {}: {e}", path.display());
            failed = true;
        }
        Err(_) => println!("No init.lua at {}", path.display()),
    }
    i32::from(failed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::icons::Icons;
    use crate::keymap::Keymap;
    use ratatui::crossterm::event::{Event, KeyEventKind, KeyModifiers};

    /// An App on a file with `text` in a fresh temp folder, in vim mode or not.
    fn app(text: &str, vim: bool) -> App {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!("codeos-script-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.rs");
        std::fs::write(&path, text).unwrap();
        let config = Config { icons: Icons::None, vim, lsp: Default::default(), problems: Vec::new(), format_on_save: false, theme: "dark".into(), wrap: false, inlay_hints: true, transparent: false, relative_numbers: false, inline_diagnostics: true, highlight_references: true, semantic_highlighting: true, sticky_scroll: true, test_lens: true, spell: crate::spell::Scope::Markdown, persistent_undo: true, quality: Default::default(), markdown_viewer: Vec::new() };
        let mut app = App::new(dir, Some(path), Keymap::defaults(), Vec::new(), config);
        app.clipboard = crate::clipboard::Clipboard::memory();
        app
    }

    fn press(app: &mut App, code: KeyCode, mods: KeyModifiers) {
        app.handle(Event::Key(KeyEvent::new_with_kind(code, mods, KeyEventKind::Press)));
    }

    fn keys(app: &mut App, keys: &str) {
        for c in keys.chars() {
            let mods = if c.is_ascii_uppercase() { KeyModifiers::SHIFT } else { KeyModifiers::NONE };
            press(app, KeyCode::Char(c), mods);
        }
    }

    fn text(app: &App) -> String {
        app.current().unwrap().file.text.to_string()
    }

    #[test]
    fn keys_parse_in_vim_notation() {
        let c = |mods, ch| Chord { mods, key: KeyCode::Char(ch) };
        assert_eq!(parse_keys("<space>tt").unwrap(), vec![c(0, ' '), c(0, 't'), c(0, 't')]);
        assert_eq!(parse_keys("<leader>G").unwrap(), vec![c(0, ' '), c(SHIFT, 'g')]);
        assert_eq!(parse_keys("<C-s>").unwrap(), vec![c(CTRL, 's')]);
        assert_eq!(parse_keys("<C-S-p>").unwrap(), vec![c(CTRL | SHIFT, 'p')]);
        assert_eq!(parse_keys("<CR>").unwrap(), vec![Chord { mods: 0, key: KeyCode::Enter }]);
        assert_eq!(parse_keys("<<").unwrap(), vec![c(0, '<'), c(0, '<')]);
        assert!(parse_keys("<nope>").is_err());
        assert!(parse_keys("").is_err());
        // What a key press makes compares equal.
        let ev = KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL);
        assert_eq!(Chord::from_event(&ev), parse_keys("<C-s>").unwrap()[0]);
    }

    #[test]
    fn keymap_runs_an_action() {
        let mut a = app("one\n", true);
        assert!(a.script_load("init.lua", r#"codeos.keymap("n", "<C-e>", "view.toggleWordWrap")"#));
        assert!(!a.wrap);
        press(&mut a, KeyCode::Char('e'), KeyModifiers::CONTROL);
        assert!(a.wrap);
        // The default keys have their own mode.
        let mut d = app("one\n", false);
        assert!(d.script_load("init.lua", r#"codeos.keymap("", "<C-k><C-w>", "view.toggleWordWrap")"#));
        press(&mut d, KeyCode::Char('k'), KeyModifiers::CONTROL);
        assert!(!d.wrap);
        press(&mut d, KeyCode::Char('w'), KeyModifiers::CONTROL);
        assert!(d.wrap);
    }

    #[test]
    fn keymap_runs_a_lua_function() {
        let mut a = app("one\n", true);
        assert!(a.script_load("init.lua", r#"codeos.keymap("n", "gh", function() codeos.insert("hi ") end)"#));
        keys(&mut a, "gh");
        assert_eq!(text(&a), "hi one\n");
        // In Insert mode too.
        assert!(a.script_load("init.lua", r#"codeos.keymap("i", "<C-d>", function() codeos.insert("[d]") end)"#));
        keys(&mut a, "A");
        press(&mut a, KeyCode::Char('d'), KeyModifiers::CONTROL);
        assert_eq!(text(&a), "hi one[d]\n");
    }

    #[test]
    fn a_longer_mapping_waits_then_fires_and_a_miss_goes_to_vim() {
        let mut a = app("one\ntwo\nthree\n", true);
        assert!(a.script_load("init.lua", r#"
            codeos.keymap("n", "<leader>tt", function() codeos.insert("T") end, { desc = "Insert T" })
            codeos.keymap("n", "gh", function() codeos.insert("G") end)
        "#));
        keys(&mut a, " t");
        assert_eq!(text(&a), "one\ntwo\nthree\n");
        assert_eq!(a.vim.as_ref().unwrap().pending, " t");
        // The hint window lists the mapping under Space t, and under Space next to vim's own.
        let (title, list) = follow_ups(&a).unwrap();
        assert_eq!(title, "Space t");
        assert_eq!(list, vec![("t".to_string(), "Insert T".to_string())]);
        keys(&mut a, "t");
        assert_eq!(text(&a), "Tone\ntwo\nthree\n");
        assert!(a.vim.as_ref().unwrap().pending.is_empty());
        keys(&mut a, " ");
        let (title, list) = follow_ups(&a).unwrap();
        assert_eq!(title, "Space");
        assert!(list.iter().any(|(k, w)| k == "t" && w == "+more"));
        assert!(list.iter().any(|(k, _)| k == "p"));
        press(&mut a, KeyCode::Esc, KeyModifiers::NONE);
        // gg is not gh: the keys go back to vim, which goes to the top.
        keys(&mut a, "jjgg");
        assert_eq!(a.current().unwrap().cursor, 0);
        keys(&mut a, "jgh");
        assert_eq!(text(&a), "Tone\nGtwo\nthree\n");
    }

    #[test]
    fn user_command_gets_its_arguments() {
        let mut a = app("one\n", true);
        assert!(a.script_load("init.lua", r#"
            codeos.command("Greet", function(args) codeos.notify("hello " .. args) end)
            codeos.command("Wrap", "view.toggleWordWrap")
        "#));
        assert!(a.ex_command("Greet big world"));
        assert_eq!(a.message.as_deref(), Some("hello big world"));
        assert!(a.ex_command("Wrap"));
        assert!(a.wrap);
        // Lower case is not a user command name.
        assert!(!a.script_load("init.lua", r#"codeos.command("greet", "file.save")"#));
    }

    #[test]
    fn save_event_gets_the_path() {
        let mut a = app("one\n", true);
        assert!(a.script_load("init.lua", r#"codeos.on("save", function(path) codeos.notify("saved:" .. path) end)"#));
        keys(&mut a, "x");
        assert!(a.ex_command("w"));
        let path = a.current().unwrap().file.path.clone().unwrap();
        assert_eq!(a.message, Some(format!("saved:{}", path.display())));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "ne\n");
    }

    #[test]
    fn errors_show_their_line_and_the_editor_keeps_working() {
        let mut a = app("one\n", true);
        assert!(!a.script_load("init.lua", "local x = 1\n\ncodeos.keymap(\"n\", \"Q\", \"no.such\")\n"));
        assert_eq!(a.message.as_deref(), Some("init.lua:3: unknown action \"no.such\""));
        assert!(!a.script_load("init.lua", "codeos.keymap(\"n\", \"gb\", function()\n  error(\"boom\")\nend)\nlocal = \n"));
        assert!(a.message.as_deref().unwrap().starts_with("init.lua:4:"), "{:?}", a.message);
        // A runtime error in a mapped function, with its line.
        assert!(a.script_load("init.lua", "codeos.keymap(\"n\", \"gb\", function()\n  error(\"boom\")\nend)\n"));
        keys(&mut a, "gb");
        assert_eq!(a.message.as_deref(), Some("init.lua:2: boom"));
        // And through the API from a callback.
        assert!(a.script_load("init.lua", "codeos.keymap(\"n\", \"gb\", function()\n\n  codeos.action(\"bad\")\nend)\n"));
        keys(&mut a, "gb");
        assert_eq!(a.message.as_deref(), Some("init.lua:3: unknown action \"bad\""));
        keys(&mut a, "x");
        assert_eq!(text(&a), "ne\n");
    }

    #[test]
    fn buf_api_reads_the_current_file() {
        let mut a = app("one\ntwo\n", true);
        keys(&mut a, "jl");
        assert!(a.script_load("init.lua", r#"
            codeos.keymap("n", "gi", function()
                local line, col = codeos.buf.cursor()
                local name = codeos.buf.path():match("[^/]+$")
                codeos.notify(string.format("%s|%s|%d,%d|%s|%s", name, codeos.buf.line(2), line, col, (codeos.buf.text():gsub("\n", ";")), tostring(codeos.buf.line(3))))
            end)
        "#));
        keys(&mut a, "gi");
        assert_eq!(a.message.as_deref(), Some("a.rs|two|2,2|one;two;|nil"));
    }

    #[test]
    fn opt_reads_and_sets_settings_and_print_goes_to_the_status_line() {
        let mut a = app("one\n", true);
        assert!(a.script_load("init.lua", r#"
            assert(codeos.opt.wrap == false)
            codeos.opt.relative_numbers = true
            print("rel", codeos.opt.relative_numbers)
        "#));
        assert!(a.relative_numbers);
        assert_eq!(a.message.as_deref(), Some("rel\ttrue"));
        assert!(!a.script_load("init.lua", "codeos.opt.wrap = 1"));
        assert_eq!(a.message.as_deref(), Some("init.lua:1: wrap needs a boolean, got integer"));
    }

    #[test]
    fn source_reloads_init_lua_from_a_fresh_state() {
        let mut a = app("one\n", true);
        let path = a.root.join("init.lua");
        std::fs::write(&path, r#"codeos.command("One", "view.toggleWordWrap")"#).unwrap();
        a.script_init(&path);
        assert!(a.ex_command("One"));
        assert!(a.wrap);
        std::fs::write(&path, r#"codeos.command("Two", "view.toggleWordWrap")"#).unwrap();
        assert!(a.ex_command("source"));
        assert_eq!(a.message.as_deref(), Some("Sourced init.lua"));
        assert!(a.ex_command("Two"));
        assert!(!a.wrap);
        // One is gone; it is not a command now.
        assert!(a.script_ex("One").is_none());
    }
}
