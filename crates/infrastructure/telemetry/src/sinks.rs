//! Sink construction — the only place trace-file `std::fs` is allowed.
//!
//! Kept separate from config/pure helpers so the hexagonal-style IO boundary is
//! explicit: everything here acquires a writer or degrades safely.

use std::fs::OpenOptions;
use std::io::{self, Write};
use std::path::Path;
use tracing_subscriber::fmt::MakeWriter;

/// Append-only file writer. Failure to open returns an io error so the caller
/// can degrade to stderr without aborting startup.
pub struct TraceFile {
    file: std::fs::File,
}
impl TraceFile {
    pub fn open(path: &Path) -> io::Result<Self> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new().create(true).append(true).open(path)?;
        Ok(Self { file })
    }
}

impl Write for TraceFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.file.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

/// MakeWriter adapter so tracing-subscriber can append without an `Arc<Mutex>`
/// wrapping the whole formatting pipeline.
impl<'a> MakeWriter<'a> for TraceFile {
    type Writer = TraceFileWriter;

    fn make_writer(&'a self) -> Self::Writer {
        // Re-open on the same file descriptor semantics via try_clone; errors
        // are surfaced as an io::Error from make_writer_for below only if the
        // clone fails, which is extremely rare but must not panic.
        TraceFileWriter {
            file: self.file.try_clone().ok(),
        }
    }
}

pub struct TraceFileWriter {
    file: Option<std::fs::File>,
}

impl Write for TraceFileWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self.file.as_mut() {
            Some(file) => file.write(buf),
            None => Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "trace file writer unavailable",
            )),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self.file.as_mut() {
            Some(file) => file.flush(),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn file_sink_appends_and_creates_parent_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("logs/traces.jsonl");
        let mut sink = TraceFile::open(&path).expect("open trace sink");
        sink.write_all(b"first\n").unwrap();
        sink.flush().unwrap();
        drop(sink);
        let mut sink = TraceFile::open(&path).expect("reopen trace sink");
        sink.write_all(b"second\n").unwrap();
        drop(sink);
        let text = std::fs::read_to_string(path).unwrap();
        assert_eq!(text, "first\nsecond\n");
    }
}
