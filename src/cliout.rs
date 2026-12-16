//! A command's answer on standard output. A reader that goes away (`| head`, a viewer closed
//! early) ends the writing quietly: `print!` would panic with "failed printing to stdout".

use std::io::{self, Write};

/// Writes `text` to standard output; false when it could not, such as a closed pipe.
pub fn write(text: &str) -> bool {
    write_to(&mut io::stdout().lock(), text)
}

/// Writes `text` to `out` and flushes it; false on any error, a closed pipe included.
pub fn write_to(out: &mut impl Write, text: &str) -> bool {
    out.write_all(text.as_bytes()).and_then(|()| out.flush()).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Closed;

    impl Write for Closed {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::from(io::ErrorKind::BrokenPipe))
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    // spec: preview-pipes.AC-004
    fn a_closed_pipe_stops_the_writing_without_a_panic() {
        assert!(!write_to(&mut Closed, "src/a.rs:1:1  fn a() {}\n"));
        let mut buf = Vec::new();
        assert!(write_to(&mut buf, "ok\n"));
        assert_eq!(buf, b"ok\n");
    }
}
