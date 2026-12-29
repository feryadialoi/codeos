//! Pictures in previews: images, SVG and Mermaid diagrams drawn as pixels and shown through
//! the kitty protocol (graphics.rs, specs/pictures.md). The drawing started from AgentOS's
//! (crates/agentos-cli/src/tui/pictures.rs and images.rs).
//!
//! A preview asks for a picture while it is rendered and gets it once it is ready. One thread
//! draws, one picture at a time, and reports over a channel the main loop drains; what no
//! tab shows any more is not drawn, or freed in the terminal.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::sync::mpsc::{Receiver, Sender, channel};

use image::{DynamicImage, ImageDecoder, ImageReader};
use merman::svg::SvgPipeline;
use merman::theme::{Appearance, ThemeCompiler, ThemeSelection};
use merman::{OperationControl, RenderOutput, RenderRequest, Renderer, SvgRequest};
use resvg::tiny_skia::{Color, Pixmap, Transform};
use resvg::usvg;

use crate::app::App;
use crate::graphics::{self, MOST_CELLS};

/// Longer sources stay text.
const MOST_SOURCE: usize = 50_000;
/// Larger images are not read into memory.
const MOST_PIXELS: u64 = 50_000_000;
/// The least a diagram is shrunk to fit the width, of the size at which its text is as large
/// as the terminal's; a wider one scrolls sideways.
const LEAST_SCALE: f32 = 0.5;

#[derive(Clone, Hash, Debug, PartialEq)]
pub enum What {
    Mermaid(String),
    Svg(String),
    /// An image or SVG file, and when it was last changed.
    File(PathBuf, Option<(std::time::SystemTime, u64)>),
}

/// A picture to draw.
#[derive(Clone, Hash, Debug)]
pub struct Ask {
    pub what: What,
    /// The room it has, in cells.
    pub cols: u16,
    pub rows: u16,
    /// Alone in its tab: a drawing (not an image) fills the room.
    pub alone: bool,
}

/// A picture the terminal has: its id and size in cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Thumb {
    pub id: u32,
    pub cols: u16,
    pub rows: u16,
}

/// How far a picture is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shown {
    Soon,
    Ready(Thumb),
    /// It cannot be drawn (`Pictures::problem` says why).
    Failed,
}

enum State {
    Waiting(Ask),
    Drawing,
    Ready(Thumb),
    /// Why it cannot be drawn.
    Failed(String),
}

struct Job {
    key: u64,
    ask: Ask,
    cell: (u16, u16),
    light: bool,
}

/// A drawn picture: what to send to the terminal, and what it then has.
type Drawn = Result<(Vec<u8>, Thumb), String>;

/// The pictures of the open previews.
pub struct Pictures {
    /// The size of a cell in pixels; None when the terminal shows no pictures.
    cell: Option<(u16, u16)>,
    states: RefCell<HashMap<u64, State>>,
    /// Counts up when a picture is ready or all are drawn again: previews render again.
    revision: Cell<u64>,
    worker: Option<Sender<Job>>,
    results: Option<Receiver<(u64, Drawn)>>,
    /// Escapes to write between two frames.
    out: Vec<u8>,
}

impl Pictures {
    pub fn new(cell: Option<(u16, u16)>) -> Pictures {
        Pictures { cell, states: RefCell::default(), revision: Cell::new(0), worker: None, results: None, out: Vec::new() }
    }

    pub fn on(&self) -> bool {
        self.cell.is_some()
    }

    pub fn revision(&self) -> u64 {
        self.revision.get()
    }

    /// The key of the picture asked for and how far it is; None when it is not drawn at all.
    /// One not known yet is drawn soon.
    pub fn show(&self, ask: Ask) -> Option<(u64, Shown)> {
        let too_long = matches!(&ask.what, What::Mermaid(s) | What::Svg(s) if s.len() > MOST_SOURCE || s.trim().is_empty());
        if !self.on() || too_long {
            return None;
        }
        let mut hasher = DefaultHasher::new();
        (&ask, crate::theme::light(), self.cell).hash(&mut hasher);
        let key = hasher.finish();
        let mut states = self.states.borrow_mut();
        let shown = match states.entry(key).or_insert(State::Waiting(ask)) {
            State::Ready(t) => Shown::Ready(*t),
            State::Failed(_) => Shown::Failed,
            _ => Shown::Soon,
        };
        Some((key, shown))
    }

    /// Whether the terminal still has this picture.
    pub fn has(&self, key: u64) -> bool {
        matches!(self.states.borrow().get(&key), Some(State::Ready(_)))
    }

    /// Why a picture cannot be drawn, on one line; None for one that can.
    pub fn problem(&self, key: u64) -> Option<String> {
        match self.states.borrow().get(&key) {
            Some(State::Failed(why)) => Some(why.lines().find(|l| !l.trim().is_empty()).unwrap_or("it cannot be drawn").trim().to_string()),
            _ => None,
        }
    }

    /// Takes finished pictures; whether there were any.
    fn poll(&mut self) -> bool {
        let mut any = false;
        while let Some(Ok((key, drawn))) = self.results.as_ref().map(Receiver::try_recv) {
            any = true;
            self.take(key, drawn);
        }
        any
    }

    fn take(&mut self, key: u64, drawn: Drawn) {
        let state = match drawn {
            Ok((bytes, thumb)) => {
                self.out.extend(bytes);
                State::Ready(thumb)
            }
            Err(why) => State::Failed(why),
        };
        self.states.get_mut().insert(key, state);
        self.revision.set(self.revision.get() + 1);
    }

    /// After a frame that shows the pictures `used`: the others are freed, and the next one
    /// waiting is drawn.
    fn after_frame(&mut self, used: &HashSet<u64>) {
        let states = self.states.get_mut();
        let out = &mut self.out;
        states.retain(|key, state| {
            let keep = used.contains(key) || matches!(state, State::Drawing);
            if !keep && let State::Ready(t) = state {
                out.extend(graphics::delete(t.id));
            }
            keep
        });
        let Some(cell) = self.cell else { return };
        if states.values().any(|s| matches!(s, State::Drawing)) {
            return;
        }
        let Some((&key, state)) = states.iter_mut().find(|(_, s)| matches!(s, State::Waiting(_))) else { return };
        let State::Waiting(ask) = std::mem::replace(state, State::Drawing) else { return };
        let worker = self.worker.get_or_insert_with(|| {
            let (jobs, inbox) = channel::<Job>();
            let (answers, results) = channel();
            self.results = Some(results);
            // A diagram nested deep needs more stack than a thread has by default. When the
            // thread cannot start, `send` below fails and the text stays.
            let _ = std::thread::Builder::new().name("pictures".into()).stack_size(16 << 20).spawn(move || {
                while let Ok(job) = inbox.recv() {
                    if answers.send((job.key, draw(&job))).is_err() {
                        break;
                    }
                }
            });
            jobs
        });
        if worker.send(Job { key, ask, cell, light: crate::theme::light() }).is_err() {
            *state = State::Failed("the drawing thread is gone".into());
        }
    }

    /// Frees every picture; previews then ask for theirs again.
    fn clear(&mut self) {
        // One being drawn comes back under its key and is freed if nobody wants it.
        let states = self.states.get_mut();
        for state in states.values() {
            if let State::Ready(t) = state {
                self.out.extend(graphics::delete(t.id));
            }
        }
        states.retain(|_, s| matches!(s, State::Drawing));
        self.revision.set(self.revision.get() + 1);
    }

    /// Takes the cell size the terminal has now: all pictures are drawn again on a new one.
    fn resized(&mut self) {
        if let Some(cell) = self.cell
            && let Some(now) = graphics::cell_now()
            && now != cell
        {
            self.cell = Some(now);
            self.clear();
        }
    }

    fn flush(&mut self, out: &mut impl std::io::Write) -> std::io::Result<()> {
        if self.out.is_empty() {
            return Ok(());
        }
        out.write_all(&std::mem::take(&mut self.out))?;
        out.flush()
    }
}

impl App {
    /// Takes finished pictures; whether to draw the screen again.
    pub fn pictures_poll(&mut self) -> bool {
        self.pictures.poll()
    }

    /// Before a frame: sends the new pictures to the terminal.
    pub fn pictures_before(&mut self, out: &mut impl std::io::Write) -> std::io::Result<()> {
        self.pictures.resized();
        self.pictures.flush(out)
    }

    /// After a frame: frees the pictures no tab shows and starts drawing the next.
    pub fn pictures_after(&mut self, out: &mut impl std::io::Write) -> std::io::Result<()> {
        let used = self.tabs.iter().filter_map(|e| e.file.preview.as_ref()).flat_map(|p| p.doc.pictures.iter().flat_map(|p| [Some(p.key), p.shown.map(|s| s.0)])).flatten().collect();
        self.pictures.after_frame(&used);
        self.pictures.flush(out)
    }

    /// The terminal lost the pictures (another program had the screen), or CodeOS ends.
    pub fn pictures_clear(&mut self, out: &mut impl std::io::Write) -> std::io::Result<()> {
        self.pictures.clear();
        self.pictures.flush(out)
    }
}

/// Whether a file is an image, by its name.
pub fn is_image(path: &Path) -> bool {
    matches!(extension(path).as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp")
}

pub fn is_svg(path: &Path) -> bool {
    extension(path) == "svg"
}

fn extension(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

/// An image file in a few words: `512 x 512  PNG  18 KB`.
pub fn describe(path: &Path) -> String {
    let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let size = match size {
        n if n < 1024 => format!("{n} B"),
        n if n < 1024 * 1024 => format!("{} KB", n / 1024),
        n => format!("{:.1} MB", n as f64 / 1_048_576.0),
    };
    let reader = ImageReader::open(path).and_then(ImageReader::with_guessed_format);
    let read = reader.ok().and_then(|r| {
        let format = format!("{:?}", r.format()?).to_uppercase();
        let (w, h) = r.into_dimensions().ok()?;
        Some(format!("{w} x {h}  {format}  {size}"))
    });
    read.unwrap_or_else(|| format!("not an image that can be read  {size}"))
}

thread_local! {
    static DRAWING: Cell<bool> = const { Cell::new(false) };
}

/// Whether this thread draws a picture: a panic then costs only the picture.
pub fn drawing() -> bool {
    DRAWING.get()
}

/// Pixels (RGBA) and the cells they cover.
struct Image {
    rgba: Vec<u8>,
    size: (u32, u32),
    cells: (u16, u16),
}

fn draw(job: &Job) -> Drawn {
    DRAWING.set(true);
    let image = std::panic::catch_unwind(|| pixels(&job.ask, job.cell, job.light)).unwrap_or_else(|_| Err("the drawing failed".into()));
    DRAWING.set(false);
    let image = image?;
    let id = graphics::new_id();
    Ok((graphics::upload(id, &image.rgba, image.size, image.cells), Thumb { id, cols: image.cells.0, rows: image.cells.1 }))
}

fn pixels(ask: &Ask, cell: (u16, u16), light: bool) -> Result<Image, String> {
    match &ask.what {
        What::Mermaid(source) => raster(&mermaid(source, light)?, ask, cell, None),
        // A drawing without a ground of its own is made for a light page: a dark terminal
        // would hide its black lines.
        What::Svg(source) => raster(source, ask, cell, (!light).then_some(Color::WHITE)),
        What::File(path, _) if is_svg(path) => {
            let source = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
            raster(&source, ask, cell, (!light).then_some(Color::WHITE))
        }
        What::File(path, _) => photo(&std::fs::read(path).map_err(|e| e.to_string())?, ask, cell),
    }
}

/// An image shrunk to its room; one that fits keeps its size.
fn photo(bytes: &[u8], ask: &Ask, cell: (u16, u16)) -> Result<Image, String> {
    let reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format().map_err(|e| e.to_string())?;
    let mut decoder = reader.into_decoder().map_err(|e| e.to_string())?;
    let (w, h) = decoder.dimensions();
    if u64::from(w) * u64::from(h) > MOST_PIXELS {
        return Err(format!("{w} x {h} pixels are too many"));
    }
    // Photos of a phone say which side is up.
    let turned = decoder.orientation().ok();
    let mut img = DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    if let Some(o) = turned {
        img.apply_orientation(o);
    }
    let (cw, ch) = (f64::from(cell.0), f64::from(cell.1));
    let (cols, rows) = (f64::from(img.width()) / cw, f64::from(img.height()) / ch);
    let scale = (f64::from(ask.cols) / cols).min(f64::from(ask.rows) / rows).min(1.0);
    let cells = (((cols * scale).round() as u16).clamp(1, MOST_CELLS), ((rows * scale).round() as u16).clamp(1, MOST_CELLS));
    let size = (u32::from(cells.0) * u32::from(cell.0), u32::from(cells.1) * u32::from(cell.1));
    let small = img.resize_exact(size.0, size.1, image::imageops::FilterType::Triangle);
    Ok(Image { rgba: small.to_rgba8().into_raw(), size, cells })
}

fn mermaid(source: &str, light: bool) -> Result<String, String> {
    let appearance = if light { Appearance::Light } else { Appearance::Dark };
    let document = br##"{"schema_version":2,"extends":"studio","seed":{"accent":"#3B82F6"}}"##;
    let look = ThemeCompiler::new().compile_json(document, Some(appearance)).map_err(|e| e.to_string())?;
    let mut request = SvgRequest::default().with_native_theme(ThemeSelection::compiled(look));
    request.pipeline = Some(SvgPipeline::resvg_safe());
    match Renderer::new().render(RenderRequest::svg(source, OperationControl::new(), request)) {
        Ok(RenderOutput::Svg(Some(svg))) => Ok(svg.svg().to_owned()),
        Ok(_) => Err("this is no Mermaid diagram".into()),
        Err(e) => {
            // "Diagram parse error (flowchart-v2): what is wrong": only the last part helps.
            let why = e.to_string();
            let short = why.strip_prefix("Diagram parse error (").and_then(|w| w.split_once("): ")).map(|w| w.1.to_string());
            Err(short.unwrap_or(why))
        }
    }
}

fn raster(svg: &str, ask: &Ask, cell: (u16, u16), ground: Option<Color>) -> Result<Image, String> {
    static FONTS: LazyLock<usvg::FontdbResolver> = LazyLock::new(usvg::FontdbResolver::system);
    let options = usvg::Options { font_family: "Helvetica".into(), ..usvg::Options::default() };
    let resolvers = usvg::Resolvers {
        font: &*FONTS,
        // A drawing must not read files of this computer.
        image_href: usvg::ImageHrefResolver { resolve_string: Box::new(|_, _, _| None), ..usvg::ImageHrefResolver::default() },
    };
    let tree = usvg::Tree::from_str(svg, &options, &resolvers).map_err(|e| e.to_string())?;
    let (cw, ch) = (f32::from(cell.0), f32::from(cell.1));
    let (w, h) = (tree.size().width(), tree.size().height());
    let fit = f32::from(ask.cols) * cw / w;
    let high = f32::from(ask.rows) * ch / h;
    // Text of the usual 16 px gets about the size of the terminal's own.
    let natural = ch / 20.0;
    let scale = match ask.what {
        _ if ask.alone => fit.min(high),
        What::Mermaid(_) => natural.min(fit).max(natural * LEAST_SCALE).min(high),
        _ => natural.min(fit).min(high),
    };
    let most = f32::from(MOST_CELLS);
    let scale = scale.min(most * cw / w).min(most * ch / h);
    let cells = (((w * scale / cw).ceil() as u16).clamp(1, MOST_CELLS), ((h * scale / ch).ceil() as u16).clamp(1, MOST_CELLS));
    let size = (u32::from(cells.0) * u32::from(cell.0), u32::from(cells.1) * u32::from(cell.1));
    let mut map = Pixmap::new(size.0, size.1).ok_or("the picture has no size")?;
    if let Some(c) = ground {
        map.fill(c);
    }
    let place = Transform::from_scale(scale, scale).post_translate((size.0 as f32 - w * scale) / 2.0, (size.1 as f32 - h * scale) / 2.0);
    resvg::render(&tree, place, &mut map.as_mut());
    let rgba = map.pixels().iter().map(|p| p.demultiply()).flat_map(|c| [c.red(), c.green(), c.blue(), c.alpha()]).collect();
    Ok(Image { rgba, size, cells })
}

#[cfg(test)]
pub mod tests {
    use super::*;

    const CELL: (u16, u16) = (10, 20);

    pub fn png(w: u32, h: u32) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        DynamicImage::ImageRgb8(image::RgbImage::from_pixel(w, h, image::Rgb([200, 0, 0]))).write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    fn ask(what: What) -> Ask {
        Ask { what, cols: 40, rows: 20, alone: false }
    }

    #[test]
    fn a_large_image_is_shrunk_to_its_room_and_a_small_one_keeps_its_size() {
        // spec: pictures.AC-002
        let file = ask(What::File("a.png".into(), None));
        let large = photo(&png(1600, 400), &file, CELL).unwrap();
        assert_eq!((large.cells, large.size), ((40, 5), (400, 100)));
        assert_eq!(large.rgba.len(), 400 * 100 * 4);
        assert_eq!(photo(&png(100, 40), &file, CELL).unwrap().cells, (10, 2));
    }

    #[test]
    fn broken_and_huge_images_are_an_error() {
        // spec: pictures.AC-010
        let file = ask(What::File("a.png".into(), None));
        assert!(photo(b"not an image", &file, CELL).is_err());
        let mut huge = png(1, 1);
        // The header's width and height, and its checksum.
        huge[16..24].copy_from_slice(&[0, 0, 0x4e, 0x20, 0, 0, 0x4e, 0x20]);
        let mut crc = flate2::Crc::new();
        crc.update(&huge[12..29]);
        huge[29..33].copy_from_slice(&crc.sum().to_be_bytes());
        assert_eq!(photo(&huge, &file, CELL).err().as_deref(), Some("20000 x 20000 pixels are too many"));
        assert!(raster("<svg", &file, CELL, None).is_err());
    }

    #[test]
    fn an_svg_reads_no_other_file() {
        // spec: pictures.AC-009
        let path = std::env::temp_dir().join(format!("codeos-pictures-{}.png", std::process::id()));
        std::fs::write(&path, png(20, 20)).unwrap();
        let svg = format!("<svg xmlns='http://www.w3.org/2000/svg' width='20' height='20'><image href='{}' width='20' height='20'/></svg>", path.display());
        let image = raster(&svg, &ask(What::Svg(svg.clone())), CELL, None).unwrap();
        std::fs::remove_file(&path).ok();
        assert!(image.rgba.iter().all(|&b| b == 0), "nothing is drawn");
    }

    #[test]
    fn a_wide_diagram_keeps_readable_text_and_one_alone_fills_its_room() {
        let svg = "<svg xmlns='http://www.w3.org/2000/svg' width='2000' height='100'><rect width='2000' height='100'/></svg>";
        let wide = raster(svg, &ask(What::Mermaid(String::new())), CELL, None).unwrap();
        assert_eq!(wide.cells, (100, 3), "half its size, wider than the 40 columns it has");
        let alone = Ask { alone: true, ..ask(What::Svg(String::new())) };
        assert_eq!(raster("<svg xmlns='http://www.w3.org/2000/svg' width='10' height='10'/>", &alone, CELL, None).unwrap().cells, (40, 20));
    }

    #[test]
    fn mermaid_is_drawn() {
        let image = pixels(&ask(What::Mermaid("flowchart LR\n A --> B\n".into())), CELL, true).unwrap();
        assert!(image.rgba.chunks(4).any(|p| p[3] > 0));
        assert!(pixels(&ask(What::Mermaid("what is this".into())), CELL, true).is_err());
        let why = mermaid("flowchart LR\n A --> B\n B --> C[\n", true).unwrap_err();
        assert_eq!(why, "Unterminated node label (missing `]`)");
    }

    /// Waits for the picture being drawn.
    fn settle(pictures: &mut Pictures) {
        let (key, drawn) = pictures.results.as_ref().unwrap().recv().unwrap();
        pictures.take(key, drawn);
    }

    /// The main loop until every picture is drawn, `frame` as its drawing: what it wrote.
    pub fn run(app: &mut App, mut frame: impl FnMut(&mut App)) -> String {
        let mut out = Vec::new();
        loop {
            app.pictures_before(&mut out).unwrap();
            frame(app);
            app.pictures_after(&mut out).unwrap();
            if !app.pictures.states.get_mut().values().any(|s| matches!(s, State::Drawing)) {
                return String::from_utf8(out).unwrap();
            }
            settle(&mut app.pictures);
        }
    }

    #[test]
    fn a_picture_nobody_shows_is_freed() {
        // spec: pictures.AC-011
        let mut p = Pictures::new(Some(CELL));
        let a = ask(What::Svg("<svg xmlns='http://www.w3.org/2000/svg' width='9' height='9'/>".into()));
        let (key, Shown::Soon) = p.show(a.clone()).unwrap() else { panic!("not drawn yet") };
        p.after_frame(&HashSet::from([key]));
        settle(&mut p);
        let Some((_, Shown::Ready(thumb))) = p.show(a) else { panic!("drawn") };
        p.out.clear();
        p.after_frame(&HashSet::from([key]));
        assert!(p.out.is_empty(), "still shown");
        p.after_frame(&HashSet::new());
        assert_eq!(p.out, graphics::delete(thumb.id));
        assert!(p.states.get_mut().is_empty());
    }
}
