//! The kitty graphics protocol. Copied from AgentOS (crates/agentos-cli/src/tui/graphics.rs)
//! until both use one crate.
//!
//! Pictures are shown through Unicode placeholders: a picture is sent once with a virtual
//! placement, then drawn by writing U+10EEEE cells (row and column in combining diacritics,
//! the picture's id in the 24-bit text color). The terminal treats those cells as text, so
//! scrolling, redraws and pop-ups over them need no bookkeeping.

use std::io::Write;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use flate2::Compression;
use flate2::write::ZlibEncoder;
use ratatui::style::{Color, Style};
use ratatui::text::Span;

use crate::diacritics::DIACRITICS;

/// The character of a picture's cells.
pub const PLACEHOLDER: char = '\u{10EEEE}';

/// The most cells a picture has in a row or a column: one diacritic each.
pub const MOST_CELLS: u16 = DIACRITICS.len() as u16;

/// Asks for the graphics protocol (a 1x1 picture, not shown) and the size of a cell. It goes
/// before a Device Attributes query, whose answer comes last from every terminal.
pub const QUERY: &str = "\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\\x1b[16t";

/// Whether a terminal can be asked: Apple's Terminal prints the question on the screen.
pub fn may_ask() -> bool {
    std::env::var("TERM_PROGRAM").as_deref() != Ok("Apple_Terminal")
}

/// The size of a cell in pixels when the answer to `QUERY` says the terminal shows pictures.
pub fn cell_from(answer: &str) -> Option<(u16, u16)> {
    if !answer.contains("_Gi=31;OK") {
        return None;
    }
    Some(cell_override().or_else(|| reported_cell(answer)).or_else(window_cell).unwrap_or((8, 16)))
}

/// `CSI 6 ; height ; width t`.
fn reported_cell(answer: &str) -> Option<(u16, u16)> {
    let rest = &answer[answer.find("\x1b[6;")? + 4..];
    let (h, w) = rest[..rest.find('t')?].split_once(';')?;
    let (h, w) = (h.parse().ok()?, w.parse().ok()?);
    (h > 0 && w > 0).then_some((w, h))
}

/// The size of a cell as the terminal's window size gives it.
fn window_cell() -> Option<(u16, u16)> {
    let ws = ratatui::crossterm::terminal::window_size().ok()?;
    let (w, h) = (ws.width.checked_div(ws.columns)?, ws.height.checked_div(ws.rows)?);
    (w > 0 && h > 0).then_some((w, h))
}

/// `CODEOS_CELL_SIZE=WxH`, for a terminal that tells no cell size or a wrong one.
fn cell_override() -> Option<(u16, u16)> {
    let v = std::env::var("CODEOS_CELL_SIZE").ok()?;
    let (w, h) = v.split_once('x')?;
    let (w, h) = (w.trim().parse().ok()?, h.trim().parse().ok()?);
    (w > 0 && h > 0).then_some((w, h))
}

/// The cell size after a resize, which a font size change is too; None when it is not told.
pub fn cell_now() -> Option<(u16, u16)> {
    if cell_override().is_some() { None } else { window_cell() }
}

/// Sends a picture's pixels (RGBA) under `id`, to be shown on `cells` columns and rows.
/// Nothing is drawn until placeholder cells name it.
pub fn upload(id: u32, rgba: &[u8], size: (u32, u32), cells: (u16, u16)) -> Vec<u8> {
    let mut z = ZlibEncoder::new(Vec::new(), Compression::fast());
    let compressed = z.write_all(rgba).and_then(|_| z.finish()).unwrap_or_default();
    let payload = B64.encode(compressed);
    let chunks: Vec<&[u8]> = payload.as_bytes().chunks(4096).collect();
    let mut out = Vec::with_capacity(payload.len() + chunks.len() * 16);
    for (i, chunk) in chunks.iter().enumerate() {
        let more = u8::from(i + 1 < chunks.len());
        let control = if i == 0 { format!("a=t,f=32,s={},v={},o=z,i={id},q=2,m={more}", size.0, size.1) } else { format!("q=2,m={more}") };
        out.extend_from_slice(format!("\x1b_G{control};").as_bytes());
        out.extend_from_slice(chunk);
        out.extend_from_slice(b"\x1b\\");
    }
    out.extend_from_slice(format!("\x1b_Ga=p,U=1,i={id},c={},r={},q=2\x1b\\", cells.0, cells.1).as_bytes());
    out
}

/// Frees a picture and its placements in the terminal.
pub fn delete(id: u32) -> Vec<u8> {
    format!("\x1b_Ga=d,d=I,i={id},q=2\x1b\\").into_bytes()
}

/// One row of a picture `cols` cells wide, a span per cell.
pub fn row(id: u32, row: u16, cols: u16) -> Vec<Span<'static>> {
    let style = Style::default().fg(Color::Rgb((id >> 16) as u8, (id >> 8) as u8, id as u8));
    let mark = |n: u16| DIACRITICS[(n as usize).min(DIACRITICS.len() - 1)];
    (0..cols).map(|col| Span::styled(String::from_iter([PLACEHOLDER, mark(row), mark(col)]), style)).collect()
}

/// Whether a span is a cell of a picture.
pub fn is_cell(s: &Span) -> bool {
    s.content.starts_with(PLACEHOLDER)
}

/// A new picture id. Ids start from a number of this process, so two editors in one terminal
/// do not share them, and fit the 24 bits of a color.
pub fn new_id() -> u32 {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let _ = NEXT.compare_exchange(0, (std::process::id() % 0x8000) * 0x100 + 1, Ordering::Relaxed, Ordering::Relaxed);
    loop {
        let id = NEXT.fetch_add(1, Ordering::Relaxed) & 0xFF_FFFF;
        if id != 0 {
            return id;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_are_on_only_when_the_terminal_says_so() {
        // spec: pictures.AC-012
        assert_eq!(cell_from("\x1b_Gi=31;OK\x1b\\\x1b[6;34;16t\x1b]11;rgb:1e/1e/2e\x07\x1b[?62;c"), Some((16, 34)));
        assert_eq!(cell_from("\x1b[6;34;16t\x1b[?62;c"), None);
        assert_eq!(cell_from("\x1b_Gi=31;ENOTSUPPORTED\x1b\\\x1b[?62;c"), None);
    }

    #[test]
    fn a_picture_is_sent_in_chunks_and_placed_on_its_cells() {
        let rgba: Vec<u8> = (0..64 * 64 * 4).map(|i: u32| (i.wrapping_mul(2_654_435_761) >> 24) as u8).collect();
        let out = String::from_utf8(upload(7, &rgba, (64, 64), (8, 4))).unwrap();
        assert!(out.starts_with("\x1b_Ga=t,f=32,s=64,v=64,o=z,i=7,q=2,m=1;"));
        assert!(out.contains("m=0;") && out.ends_with("\x1b_Ga=p,U=1,i=7,c=8,r=4,q=2\x1b\\"));
    }
}
