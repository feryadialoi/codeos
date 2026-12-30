//! Themes. "dark" and "light" use the terminal's own palette for text and syntax, so they
//! follow its theme, and add only the shades CodeOS draws (selection, current row, indent
//! guides, accent). The bundled themes (One Dark, Gruvbox) bring everything: a background,
//! a text color, a 16-color palette that every named color on screen is drawn through, and
//! syntax colors of their own.

use std::io::{Read, Write};
use std::sync::RwLock;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use ratatui::style::Color;

#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    pub accent: Color,
    pub selection: Color,
    pub row: Color,
    pub guides: [Color; 6],
    /// The line the debugger stopped on.
    pub exec: Color,
    /// Text that stands out: titles, the active tab, the cursor's line number.
    pub strong: Color,
    /// Merge conflict rows: yours, the base, theirs; each plain and with the cursor in it.
    pub conflict: [(Color, Color); 3],
    /// Other uses of the symbol under the cursor: read and text, then write.
    pub reference: [Color; 2],
    /// A bundled theme's own colors; None follows the terminal.
    pub palette: Option<Palette>,
    pub syntax: Option<Syntax>,
}

/// A terminal-style palette: background, text, and the 16 ANSI colors.
#[derive(Clone, Debug, PartialEq)]
pub struct Palette {
    pub bg: Color,
    pub fg: Color,
    pub ansi: [Color; 16],
}

/// Syntax colors by kind; `comment` is drawn italic.
#[derive(Clone, Debug, PartialEq)]
pub struct Syntax {
    pub keyword: Color,
    pub function: Color,
    pub macros: Color,
    pub types: Color,
    pub string: Color,
    pub escape: Color,
    pub comment: Color,
    pub number: Color,
    pub property: Color,
    pub attribute: Color,
    pub tag: Color,
    pub module: Color,
    pub parameter: Color,
}

const fn hex(rgb: u32) -> Color {
    Color::Rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

pub const DARK: Theme = Theme {
    accent: Color::Cyan,
    selection: Color::Rgb(38, 79, 120),
    row: Color::Rgb(44, 49, 58),
    guides: [
        Color::Rgb(92, 84, 52),
        Color::Rgb(56, 86, 64),
        Color::Rgb(54, 78, 104),
        Color::Rgb(88, 64, 100),
        Color::Rgb(46, 88, 92),
        Color::Rgb(100, 64, 70),
    ],
    exec: Color::Rgb(62, 54, 20),
    strong: Color::White,
    conflict: [
        (Color::Rgb(28, 56, 38), Color::Rgb(42, 96, 58)),
        (Color::Rgb(44, 44, 50), Color::Rgb(74, 74, 84)),
        (Color::Rgb(28, 44, 76), Color::Rgb(42, 68, 122)),
    ],
    reference: [Color::Rgb(50, 62, 84), Color::Rgb(84, 66, 44)],
    palette: None,
    syntax: None,
};

pub const LIGHT: Theme = Theme {
    accent: Color::Blue,
    selection: Color::Rgb(173, 214, 255),
    row: Color::Rgb(232, 236, 242),
    guides: [
        Color::Rgb(214, 196, 120),
        Color::Rgb(150, 198, 160),
        Color::Rgb(150, 180, 220),
        Color::Rgb(196, 164, 214),
        Color::Rgb(140, 200, 206),
        Color::Rgb(222, 160, 166),
    ],
    exec: Color::Rgb(250, 236, 170),
    strong: Color::Black,
    conflict: [
        (Color::Rgb(218, 242, 222), Color::Rgb(168, 226, 180)),
        (Color::Rgb(234, 234, 236), Color::Rgb(206, 206, 214)),
        (Color::Rgb(218, 230, 250), Color::Rgb(168, 198, 242)),
    ],
    reference: [Color::Rgb(214, 224, 240), Color::Rgb(244, 224, 196)],
    palette: None,
    syntax: None,
};

/// Atom's One Dark.
pub const ONE_DARK: Theme = Theme {
    accent: hex(0x61afef),
    selection: hex(0x3e4451),
    row: hex(0x2c313a),
    guides: [hex(0x4b4636), hex(0x384838), hex(0x36435a), hex(0x48384f), hex(0x324a4d), hex(0x4f3a3d)],
    exec: hex(0x4a4630),
    strong: hex(0xe6e6e6),
    conflict: [(hex(0x2f3d32), hex(0x3f5a43)), (hex(0x343944), hex(0x4b5263)), (hex(0x2b394c), hex(0x35527c))],
    reference: [hex(0x3a4254), hex(0x4d4538)],
    palette: Some(Palette {
        bg: hex(0x282c34),
        fg: hex(0xabb2bf),
        ansi: [
            hex(0x282c34), hex(0xe06c75), hex(0x98c379), hex(0xe5c07b), hex(0x61afef), hex(0xc678dd), hex(0x56b6c2), hex(0xabb2bf),
            hex(0x5c6370), hex(0xe06c75), hex(0x98c379), hex(0xe5c07b), hex(0x61afef), hex(0xc678dd), hex(0x56b6c2), hex(0xffffff),
        ],
    }),
    syntax: Some(Syntax {
        keyword: hex(0xc678dd),
        function: hex(0x61afef),
        macros: hex(0x56b6c2),
        types: hex(0xe5c07b),
        string: hex(0x98c379),
        escape: hex(0x56b6c2),
        comment: hex(0x5c6370),
        number: hex(0xd19a66),
        property: hex(0xe06c75),
        attribute: hex(0xd19a66),
        tag: hex(0xe06c75),
        module: hex(0xe5c07b),
        parameter: hex(0xd19a66),
    }),
};

/// Gruvbox, dark (medium contrast).
pub const GRUVBOX_DARK: Theme = Theme {
    accent: hex(0x83a598),
    selection: hex(0x504945),
    row: hex(0x3c3836),
    guides: [hex(0x4a4226), hex(0x3a4226), hex(0x2f4040), hex(0x47333c), hex(0x34433a), hex(0x4a2f2c)],
    exec: hex(0x5a4a1a),
    strong: hex(0xfbf1c7),
    conflict: [(hex(0x32361a), hex(0x4a5220)), (hex(0x3c3836), hex(0x504945)), (hex(0x26343a), hex(0x35505a))],
    reference: [hex(0x45403d), hex(0x5a4a30)],
    palette: Some(Palette {
        bg: hex(0x282828),
        fg: hex(0xebdbb2),
        ansi: [
            hex(0x282828), hex(0xcc241d), hex(0x98971a), hex(0xd79921), hex(0x458588), hex(0xb16286), hex(0x689d6a), hex(0xa89984),
            hex(0x928374), hex(0xfb4934), hex(0xb8bb26), hex(0xfabd2f), hex(0x83a598), hex(0xd3869b), hex(0x8ec07c), hex(0xebdbb2),
        ],
    }),
    syntax: Some(Syntax {
        keyword: hex(0xfb4934),
        function: hex(0xb8bb26),
        macros: hex(0x8ec07c),
        types: hex(0xfabd2f),
        string: hex(0xb8bb26),
        escape: hex(0xfe8019),
        comment: hex(0x928374),
        number: hex(0xd3869b),
        property: hex(0x83a598),
        attribute: hex(0xfe8019),
        tag: hex(0x8ec07c),
        module: hex(0x8ec07c),
        parameter: hex(0x83a598),
    }),
};

/// Gruvbox, light (medium contrast).
pub const GRUVBOX_LIGHT: Theme = Theme {
    accent: hex(0x076678),
    selection: hex(0xd5c4a1),
    row: hex(0xebdbb2),
    guides: [hex(0xe6d9a8), hex(0xd8deb0), hex(0xc9dcd6), hex(0xe2cfd6), hex(0xcfe0cf), hex(0xeccfc4)],
    exec: hex(0xf9e0a0),
    strong: hex(0x282828),
    conflict: [(hex(0xe6ebc4), hex(0xcfd89a)), (hex(0xebdbb2), hex(0xd5c4a1)), (hex(0xd8e5e8), hex(0xb4d0d8))],
    reference: [hex(0xe0d2a8), hex(0xf2cfa0)],
    palette: Some(Palette {
        bg: hex(0xfbf1c7),
        fg: hex(0x3c3836),
        ansi: [
            hex(0xfbf1c7), hex(0xcc241d), hex(0x98971a), hex(0xd79921), hex(0x458588), hex(0xb16286), hex(0x689d6a), hex(0x7c6f64),
            hex(0x928374), hex(0x9d0006), hex(0x79740e), hex(0xb57614), hex(0x076678), hex(0x8f3f71), hex(0x427b58), hex(0x3c3836),
        ],
    }),
    syntax: Some(Syntax {
        keyword: hex(0x9d0006),
        function: hex(0x79740e),
        macros: hex(0x427b58),
        types: hex(0xb57614),
        string: hex(0x79740e),
        escape: hex(0xaf3a03),
        comment: hex(0x928374),
        number: hex(0x8f3f71),
        property: hex(0x076678),
        attribute: hex(0xaf3a03),
        tag: hex(0x427b58),
        module: hex(0x427b58),
        parameter: hex(0x076678),
    }),
};

/// JetBrains IDEs' New UI Dark scheme (IntelliJ IDEA, RustRover, GoLand): orange keywords,
/// blue functions, green strings, teal numbers, purple fields, plain text for types and names.
pub const JETBRAINS_DARK: Theme = Theme {
    accent: hex(0x3574f0),
    selection: hex(0x214283),
    row: hex(0x26282e),
    guides: [hex(0x403a2c), hex(0x2f3f30), hex(0x2c3a4f), hex(0x3d3245), hex(0x2a4044), hex(0x47302f)],
    exec: hex(0x2d3f5c),
    strong: hex(0xdfe1e5),
    conflict: [(hex(0x293c2c), hex(0x375239)), (hex(0x2b2d30), hex(0x43454a)), (hex(0x25324d), hex(0x2f4670))],
    reference: [hex(0x373b39), hex(0x402f33)],
    palette: Some(Palette {
        bg: hex(0x1e1f22),
        fg: hex(0xbcbec4),
        ansi: [
            hex(0x1e1f22), hex(0xf0524f), hex(0x5c962c), hex(0xa68a0d), hex(0x3993d4), hex(0xa771bf), hex(0x00a3a3), hex(0xbcbec4),
            hex(0x6f737a), hex(0xff4050), hex(0x4fc414), hex(0xe5bf00), hex(0x1fb0ff), hex(0xed7eed), hex(0x00e5e5), hex(0xffffff),
        ],
    }),
    syntax: Some(Syntax {
        keyword: hex(0xcf8e6d),
        function: hex(0x56a8f5),
        macros: hex(0x56a8f5),
        types: hex(0xbcbec4),
        string: hex(0x6aab73),
        escape: hex(0xcf8e6d),
        comment: hex(0x7a7e85),
        number: hex(0x2aacb8),
        property: hex(0xc77dbb),
        attribute: hex(0xb3ae60),
        tag: hex(0xd5b778),
        module: hex(0xbcbec4),
        parameter: hex(0xbcbec4),
    }),
};

/// JetBrains IDEs' New UI Light scheme: blue keywords, green strings, teal functions, purple
/// fields on white.
pub const JETBRAINS_LIGHT: Theme = Theme {
    accent: hex(0x3574f0),
    selection: hex(0xa6d2ff),
    row: hex(0xf5f8fe),
    guides: [hex(0xf0e6c4), hex(0xd8ecd8), hex(0xd6e2f8), hex(0xebdcf2), hex(0xd2ecee), hex(0xf6d8d8)],
    exec: hex(0xdbe7ff),
    strong: hex(0x000000),
    conflict: [(hex(0xe2f4e2), hex(0xbfe6c2)), (hex(0xf0f1f3), hex(0xdadce0)), (hex(0xe2ebfc), hex(0xbcd2f7))],
    reference: [hex(0xedebfc), hex(0xfce8e0)],
    palette: Some(Palette {
        bg: hex(0xffffff),
        fg: hex(0x080808),
        ansi: [
            hex(0xffffff), hex(0xc7222d), hex(0x067d17), hex(0x9e880d), hex(0x0033b3), hex(0x871094), hex(0x00627a), hex(0x6c707e),
            hex(0x8c8c8c), hex(0xe5484d), hex(0x208a3c), hex(0xa36b00), hex(0x3574f0), hex(0xa548c0), hex(0x1a7f8e), hex(0x080808),
        ],
    }),
    syntax: Some(Syntax {
        keyword: hex(0x0033b3),
        function: hex(0x00627a),
        macros: hex(0x00627a),
        types: hex(0x000000),
        string: hex(0x067d17),
        escape: hex(0x0037a6),
        comment: hex(0x8c8c8c),
        number: hex(0x1750eb),
        property: hex(0x871094),
        attribute: hex(0x9e880d),
        tag: hex(0x0033b3),
        module: hex(0x000000),
        parameter: hex(0x080808),
    }),
};

/// JetBrains IDEs' classic Darcula scheme: orange keywords, yellow functions, olive strings,
/// blue numbers, purple fields.
pub const DARCULA: Theme = Theme {
    accent: hex(0x4a88c7),
    selection: hex(0x214283),
    row: hex(0x323232),
    guides: [hex(0x45402c), hex(0x34402c), hex(0x2f3c4c), hex(0x40344a), hex(0x2c4242), hex(0x4a3230)],
    exec: hex(0x2d4a6c),
    strong: hex(0xdddddd),
    conflict: [(hex(0x2f3d2a), hex(0x405636)), (hex(0x353535), hex(0x4a4a4a)), (hex(0x2b3a4f), hex(0x35507a))],
    reference: [hex(0x344134), hex(0x40332b)],
    palette: Some(Palette {
        bg: hex(0x2b2b2b),
        fg: hex(0xa9b7c6),
        ansi: [
            hex(0x2b2b2b), hex(0xff6b68), hex(0xa8c023), hex(0xd6bf55), hex(0x5394ec), hex(0xae8abe), hex(0x299999), hex(0xa9b7c6),
            hex(0x606366), hex(0xff8785), hex(0xbcd42a), hex(0xffc66d), hex(0x7eaef1), hex(0xff99ff), hex(0x6cdada), hex(0xffffff),
        ],
    }),
    syntax: Some(Syntax {
        keyword: hex(0xcc7832),
        function: hex(0xffc66d),
        macros: hex(0xffc66d),
        types: hex(0xa9b7c6),
        string: hex(0x6a8759),
        escape: hex(0xcc7832),
        comment: hex(0x808080),
        number: hex(0x6897bb),
        property: hex(0x9876aa),
        attribute: hex(0xbbb529),
        tag: hex(0xe8bf6a),
        module: hex(0xa9b7c6),
        parameter: hex(0xa9b7c6),
    }),
};

/// The themes by their config.toml name, in the order Settings goes through them.
pub const THEMES: &[(&str, &Theme)] = &[
    ("dark", &DARK),
    ("light", &LIGHT),
    ("one-dark", &ONE_DARK),
    ("gruvbox-dark", &GRUVBOX_DARK),
    ("gruvbox-light", &GRUVBOX_LIGHT),
    ("jetbrains-dark", &JETBRAINS_DARK),
    ("jetbrains-light", &JETBRAINS_LIGHT),
    ("darcula", &DARCULA),
];

/// The theme in use, by index in THEMES. AUTO: what "auto" found at startup (0 not asked,
/// 1 dark, 2 light), so switching back to auto needs no new question to the terminal.
static CURRENT: AtomicU8 = AtomicU8::new(0);
static AUTO: AtomicU8 = AtomicU8::new(0);
/// Whether the theme in use is "auto" (set by `set`): with no answer from the terminal, its
/// shade is then a guess.
static FOLLOWS_AUTO: AtomicBool = AtomicBool::new(false);
/// The terminal's background as 0x01RRGGBB, 0 when it did not say.
static TERMINAL_BG: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// `transparent = true`: a bundled theme leaves the background to the terminal.
static TRANSPARENT: AtomicBool = AtomicBool::new(false);
#[cfg(not(test))]
static RICH: AtomicBool = AtomicBool::new(false);

/// Themes from files in the config folder's `themes/` (see `themefile`), by name.
static USER: RwLock<Vec<(&'static str, &'static Theme)>> = RwLock::new(Vec::new());
/// Whether USER was read; and the user theme in use, when CURRENT is USER_CURRENT.
static USER_READ: AtomicBool = AtomicBool::new(false);
static USER_THEME: RwLock<Option<&'static Theme>> = RwLock::new(None);
const USER_CURRENT: u8 = u8::MAX;

/// Reads the theme files again (Color Theme does, so a new file shows at once); the files
/// that failed, with why.
pub fn reload_user() -> Vec<String> {
    let (themes, errors) = if cfg!(test) { (Vec::new(), Vec::new()) } else { crate::themefile::load_dir(&crate::config::dir().join("themes")) };
    let leaked = themes.into_iter().map(|(n, t)| (&*Box::leak(n.into_boxed_str()), &*Box::leak(Box::new(t)))).collect();
    if let Ok(mut u) = USER.write() {
        *u = leaked;
    }
    USER_READ.store(true, Ordering::Relaxed);
    errors
}

fn user() -> Vec<(&'static str, &'static Theme)> {
    if !USER_READ.load(Ordering::Relaxed) {
        reload_user();
    }
    USER.read().map(|u| u.clone()).unwrap_or_default()
}

/// Every theme name: the bundled ones, then the files'.
pub fn names() -> Vec<&'static str> {
    THEMES.iter().map(|t| t.0).chain(user().into_iter().map(|t| t.0)).collect()
}

/// A theme by name, bundled or from a file.
pub fn named(name: &str) -> Option<&'static Theme> {
    THEMES.iter().find(|t| t.0 == name).map(|t| t.1).or_else(|| user().into_iter().find(|t| t.0 == name).map(|t| t.1))
}

/// The theme in use (dark until one is chosen).
pub fn theme() -> &'static Theme {
    let i = CURRENT.load(Ordering::Relaxed);
    if i == USER_CURRENT
        && let Ok(Some(t)) = USER_THEME.read().map(|t| *t)
    {
        return t;
    }
    THEMES.get(i as usize).map_or(&DARK, |t| t.1)
}

/// The name of the theme in use.
#[cfg(test)]
pub fn current_name() -> &'static str {
    THEMES.get(CURRENT.load(Ordering::Relaxed) as usize).map_or("user", |t| t.0)
}

/// Changes the theme while running: a name from THEMES, or "auto" (what startup found).
pub fn set(setting: &str) {
    FOLLOWS_AUTO.store(setting == "auto", Ordering::Relaxed);
    let name = if setting == "auto" { if AUTO.load(Ordering::Relaxed) == 2 { "light" } else { "dark" } } else { setting };
    if let Some(i) = THEMES.iter().position(|t| t.0 == name) {
        CURRENT.store(i as u8, Ordering::Relaxed);
    } else if let Some(t) = user().into_iter().find(|t| t.0 == name) {
        if let Ok(mut u) = USER_THEME.write() {
            *u = Some(t.1);
        }
        CURRENT.store(USER_CURRENT, Ordering::Relaxed);
    } else {
        CURRENT.store(0, Ordering::Relaxed);
    }
}

/// Whether startup asked the terminal, so "auto" is known now.
pub fn auto_known() -> bool {
    AUTO.load(Ordering::Relaxed) != 0
}

pub fn set_transparent(on: bool) {
    TRANSPARENT.store(on, Ordering::Relaxed);
}

/// `ui = "rich"`: panels are surfaces in a tint of the background instead of bordered cards.
pub fn set_rich(on: bool) {
    #[cfg(test)]
    TEST_RICH.set(on);
    #[cfg(not(test))]
    RICH.store(on, Ordering::Relaxed);
}

// Tests run side by side: each has its own switch and terminal background, so one that draws
// the rich UI does not change the screens of the others.
#[cfg(test)]
thread_local! {
    static TEST_RICH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub static TEST_GROUND: std::cell::Cell<Option<(u8, u8, u8)>> = const { std::cell::Cell::new(None) };
}

type Rgb = (u8, u8, u8);

/// Whether the rich UI was asked for; `surface` says whether it can be drawn.
pub fn rich() -> bool {
    #[cfg(test)]
    return TEST_RICH.get();
    #[cfg(not(test))]
    RICH.load(Ordering::Relaxed)
}

/// The background there is: the theme's own unless it is left to the terminal, else the
/// terminal's when it told.
fn ground() -> Option<Rgb> {
    if cfg!(test) {
        #[cfg(test)]
        return TEST_GROUND.get();
    }
    if let Some(Palette { bg: Color::Rgb(r, g, b), .. }) = theme().palette
        && !TRANSPARENT.load(Ordering::Relaxed)
    {
        return Some((r, g, b));
    }
    let bg = TERMINAL_BG.load(Ordering::Relaxed);
    (bg != 0).then_some(((bg >> 16) as u8, (bg >> 8) as u8, bg as u8))
}

fn blend(a: Rgb, b: Rgb, part: f32) -> Rgb {
    let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * part).round() as u8;
    (mix(a.0, b.0), mix(a.1, b.1), mix(a.2, b.2))
}

/// The background moved toward black on a light one (`light` of the way), toward white on a
/// dark one (`dark`). None in the simple UI and when the background is not known.
fn tint(light: f32, dark: f32) -> Option<Rgb> {
    let ground = ground().filter(|_| rich())?;
    let is_light = luminance(ground.0 as u16 * 257, ground.1 as u16 * 257, ground.2 as u16 * 257) > 0.5;
    Some(if is_light { blend(ground, (0, 0, 0), light) } else { blend(ground, (255, 255, 255), dark) })
}

fn raised_rgb() -> Option<Rgb> {
    // Less on a dark background, where dim text would get lost in it.
    tint(0.11, 0.08)
}

/// The color of a panel in the rich UI, a little off the background. None in the simple UI,
/// and when the background is not known: panels are bordered cards then.
pub fn surface() -> Option<Color> {
    tint(0.05, 0.035).map(|(r, g, b)| Color::Rgb(r, g, b))
}

/// The color of a pop-up in the rich UI: a step past `surface`, so that it stands out from a
/// panel under it too.
pub fn raised() -> Option<Color> {
    raised_rgb().map(|(r, g, b)| Color::Rgb(r, g, b))
}

/// The background of the selected item of a list: `row`, or in the rich UI a step past
/// `raised`, since the panel or pop-up under it is already close to `row`.
pub fn selected() -> Color {
    tint(0.21, 0.17).map_or_else(row, |(r, g, b)| Color::Rgb(r, g, b))
}

/// The accent color fading into a pop-up: all of it at 1, None once nothing is left.
pub fn glow(part: f32) -> Option<Color> {
    let (raised, t) = (raised_rgb().filter(|_| part > 0.0)?, theme());
    let accent = match t.palette.as_ref().map_or(t.accent, |p| through(p, t.accent, false)) {
        Color::Rgb(r, g, b) => (r, g, b),
        Color::Cyan => (0, 150, 170),
        Color::Magenta => (150, 80, 190),
        _ => (60, 110, 220),
    };
    let (r, g, b) = blend(raised, accent, part.min(1.0));
    Some(Color::Rgb(r, g, b))
}

/// Chooses the theme at startup: a name from THEMES, or "auto" (the terminal's background).
/// `also` is asked of the terminal in the same go; returns all it answered.
pub fn choose(setting: &str, also: &str) -> String {
    // Asked whatever the setting: the row color of "dark" and "light" comes from it too.
    let answer = ask_terminal(also).unwrap_or_default();
    let bg = parse_background(&answer);
    if let Some((r, g, b)) = bg {
        TERMINAL_BG.store(0x0100_0000 | ((r as u32 >> 8) << 16) | ((g as u32 >> 8) << 8) | (b as u32 >> 8), Ordering::Relaxed);
    }
    if setting == "auto" {
        let light = bg.is_some_and(|(r, g, b)| luminance(r, g, b) > 0.5);
        AUTO.store(if light { 2 } else { 1 }, Ordering::Relaxed);
    }
    set(setting);
    answer
}

/// Whether the background is light: the theme's own background, else the terminal's when it
/// told, else the theme's name.
pub fn light() -> bool {
    let t = theme();
    if let Some(Palette { bg: Color::Rgb(r, g, b), .. }) = &t.palette {
        return luminance(*r as u16 * 257, *g as u16 * 257, *b as u16 * 257) > 0.5;
    }
    let bg = TERMINAL_BG.load(Ordering::Relaxed);
    if bg != 0 {
        let (r, g, b) = ((bg >> 16) & 0xff, (bg >> 8) & 0xff, bg & 0xff);
        return luminance(r as u16 * 257, g as u16 * 257, b as u16 * 257) > 0.5;
    }
    if FOLLOWS_AUTO.load(Ordering::Relaxed) {
        return AUTO.load(Ordering::Relaxed) == 2;
    }
    THEMES.get(CURRENT.load(Ordering::Relaxed) as usize).is_some_and(|t| t.0.ends_with("light"))
}

/// The background of the current line, a selected item and the sticky headers. A theme that
/// follows the terminal ("dark", "light") has no background of its own, so a fixed color can
/// be the opposite shade of the terminal's (a white bar on a dark terminal): when the terminal
/// told its background, the row is that background moved a little toward the text instead.
pub fn row() -> Color {
    let t = theme();
    row_choice(t.row, t.palette.is_some(), TERMINAL_BG.load(Ordering::Relaxed), FOLLOWS_AUTO.load(Ordering::Relaxed))
}

/// The row color for a theme (its own `row`, whether it has its own background) on a terminal
/// background (`TERMINAL_BG`, 0 when the terminal did not tell), with the theme "auto" or not.
fn row_choice(own: Color, has_background: bool, bg: u32, auto: bool) -> Color {
    if has_background {
        return own;
    }
    if bg == 0 {
        // The terminal did not tell its background (Rex in a pane made from the command line).
        // "auto" then cannot know light from dark, and a fixed shade is wrong on one of them:
        // the terminal's own bright black, a mid gray in light and dark themes alike, is right
        // on both. "dark" or "light" set by name says which the terminal is: their row.
        return if auto { Color::Indexed(8) } else { own };
    }
    row_for(((bg >> 16) & 0xff) as u8, ((bg >> 8) & 0xff) as u8, (bg & 0xff) as u8)
}

/// A row color for a background: 10% toward white on a dark one, 7% toward black on a light one.
fn row_for(r: u8, g: u8, b: u8) -> Color {
    let light = luminance(r as u16 * 257, g as u16 * 257, b as u16 * 257) > 0.5;
    let mix = |c: u8| if light { (c as f64 * 0.93) as u8 } else { (c as f64 + (255.0 - c as f64) * 0.10) as u8 };
    Color::Rgb(mix(r), mix(g), mix(b))
}

/// A named color through a bundled theme's palette: Reset becomes its text color (or its
/// background, for `bg`), the 16 ANSI colors become its own. Others are kept.
pub fn through(p: &Palette, c: Color, bg: bool) -> Color {
    let i = match c {
        Color::Reset => {
            return if !bg {
                p.fg
            } else if TRANSPARENT.load(Ordering::Relaxed) {
                Color::Reset
            } else {
                p.bg
            };
        }
        Color::Black => 0,
        Color::Red => 1,
        Color::Green => 2,
        Color::Yellow => 3,
        Color::Blue => 4,
        Color::Magenta => 5,
        Color::Cyan => 6,
        Color::Gray => 7,
        Color::DarkGray => 8,
        Color::LightRed => 9,
        Color::LightGreen => 10,
        Color::LightYellow => 11,
        Color::LightBlue => 12,
        Color::LightMagenta => 13,
        Color::LightCyan => 14,
        Color::White => 15,
        Color::Indexed(n) if n < 16 => n as usize,
        other => return other,
    };
    p.ansi[i]
}

fn luminance(r: u16, g: u16, b: u16) -> f64 {
    (0.2126 * r as f64 + 0.7152 * g as f64 + 0.0722 * b as f64) / 65535.0
}

/// Parses an OSC 11 answer, `ESC ] 11 ; rgb:RRRR/GGGG/BBBB` (2 to 4 hex digits each).
pub fn parse_background(answer: &str) -> Option<(u16, u16, u16)> {
    let rgb = &answer[answer.find("rgb:")? + 4..];
    let mut parts = rgb.split('/').map(|p| {
        let hex: String = p.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
        let v = u16::from_str_radix(&hex, 16).ok()?;
        // Scale to 16 bits.
        Some(match hex.len() {
            1 => v * 0x1111,
            2 => v * 0x101,
            3 => (v << 4) | (v >> 8),
            _ => v,
        })
    });
    Some((parts.next()??, parts.next()??, parts.next()??))
}

/// Asks the terminal `also` and its background color. A Device Attributes query follows,
/// which every terminal answers, so a terminal that ignores the others is not waited on.
fn ask_terminal(also: &str) -> Option<String> {
    use ratatui::crossterm::terminal;
    if !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
        return None;
    }
    terminal::enable_raw_mode().ok()?;
    let mut out = std::io::stdout();
    let _ = write!(out, "{also}\x1b]11;?\x1b\\\x1b[c");
    let _ = out.flush();
    let mut answer = Vec::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(300);
    let mut stdin = std::io::stdin();
    while std::time::Instant::now() < deadline {
        let mut fds = libc::pollfd { fd: 0, events: libc::POLLIN, revents: 0 };
        // SAFETY: one valid pollfd for stdin, which outlives the call.
        let ready = unsafe { libc::poll(&mut fds, 1, 50) };
        if ready <= 0 {
            continue;
        }
        let mut buf = [0u8; 256];
        match stdin.read(&mut buf) {
            Ok(n) if n > 0 => answer.extend_from_slice(&buf[..n]),
            _ => break,
        }
        // The Device Attributes answer, ESC [ ? ... c, comes last.
        let text = String::from_utf8_lossy(&answer);
        if let Some(i) = text.rfind("\x1b[?")
            && text[i..].contains('c')
        {
            break;
        }
    }
    let _ = terminal::disable_raw_mode();
    Some(String::from_utf8_lossy(&answer).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_row_follows_the_terminal_background() {
        // A dark terminal gets a slightly lighter row, a light one a slightly darker row.
        assert_eq!(row_for(0x1e, 0x1e, 0x2e), Color::Rgb(52, 52, 66));
        assert_eq!(row_for(0xff, 0xff, 0xff), Color::Rgb(237, 237, 237));
    }

    #[test]
    fn the_row_when_the_terminal_does_not_tell_its_background() {
        let own = Color::Rgb(232, 236, 242);
        // "auto" cannot know light from dark: the terminal's own palette decides.
        assert_eq!(row_choice(own, false, 0, true), Color::Indexed(8));
        // "light" or "dark" by name: the theme's row.
        assert_eq!(row_choice(own, false, 0, false), own);
        // A theme with its own background keeps its row; a told background shades it.
        assert_eq!(row_choice(own, true, 0, true), own);
        assert_eq!(row_choice(own, false, 0x0100_0000 | 0xffffff, true), Color::Rgb(237, 237, 237));
    }

    #[test]
    fn reads_the_background_answer() {
        assert_eq!(parse_background("\x1b]11;rgb:ffff/ffff/ffff\x1b\\\x1b[?62;c"), Some((0xffff, 0xffff, 0xffff)));
        assert_eq!(parse_background("\x1b]11;rgb:1e/1e/2e\x07"), Some((0x1e1e, 0x1e1e, 0x2e2e)));
        assert_eq!(parse_background("\x1b[?62;c"), None);
        assert!(luminance(0xffff, 0xffff, 0xffff) > 0.5);
        assert!(luminance(0x1e1e, 0x1e1e, 0x2e2e) < 0.5);
    }

    #[test]
    fn bundled_palettes_map_named_colors() {
        let p = ONE_DARK.palette.as_ref().unwrap();
        assert_eq!(through(p, Color::Reset, false), hex(0xabb2bf));
        assert_eq!(through(p, Color::Reset, true), hex(0x282c34));
        assert_eq!(through(p, Color::Magenta, false), hex(0xc678dd));
        assert_eq!(through(p, Color::DarkGray, false), hex(0x5c6370));
        assert_eq!(through(p, Color::Indexed(2), false), hex(0x98c379));
        // Truecolor and the 256-color cube are drawn as they are.
        assert_eq!(through(p, Color::Rgb(1, 2, 3), true), Color::Rgb(1, 2, 3));
        assert_eq!(through(p, Color::Indexed(200), false), Color::Indexed(200));
    }
}
