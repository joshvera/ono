//! The record on disk: one JSON object per line, in two files of limited size.
//!
//! Lines wait in memory that stays in RAM, and a thread of its own writes them. So a disk that is full or hangs costs the
//! oldest lines, and nothing else.

use crate::{lock, machine};
use serde::Serialize;
use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

/// About three hours at one line every ten seconds, or half an hour at one every two.
pub const WAITING: usize = 1 << 20;
pub const LONGEST_FILE: u64 = 16_000_000;
const CHUNK: usize = 1 << 16;
/// Short, because the last lines before the Mac goes down are the ones that matter.
const PAUSE: Duration = Duration::from_secs(1);
const PAUSE_AFTER_ERROR: Duration = Duration::from_secs(10);

/// Lines that are not written yet. The oldest go first when there is no more room.
pub struct Backlog(Mutex<Lines>);

struct Lines {
    bytes: VecDeque<u8>,
    room: usize,
    /// How many bytes were ever removed.
    gone: u64,
}

impl Lines {
    fn drop_oldest(&mut self) {
        let end = self
            .bytes
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(self.bytes.len(), |at| at + 1);
        self.remove(end);
    }

    fn remove(&mut self, count: usize) {
        self.bytes.drain(..count);
        self.gone += count as u64;
    }
}

impl Backlog {
    pub fn new(room: usize) -> Backlog {
        // Zeros first, so that the pages exist and can be kept in RAM.
        let mut bytes = VecDeque::from(vec![0; room]);
        machine::keep_in_ram(bytes.as_slices().0);
        bytes.clear();
        Backlog(Mutex::new(Lines {
            bytes,
            room,
            gone: 0,
        }))
    }

    pub fn add(&self, line: &impl Serialize) {
        let Ok(mut line) = serde_json::to_vec(line) else {
            return;
        };
        line.push(b'\n');
        self.add_line(&line);
    }

    /// With its line feed.
    pub fn add_line(&self, line: &[u8]) {
        let mut lines = lock(&self.0);
        if line.len() > lines.room {
            return;
        }
        while lines.bytes.len() + line.len() > lines.room {
            lines.drop_oldest();
        }
        lines.bytes.extend(line);
    }

    /// Whole lines, at least one if there is any, and where they end.
    fn first(&self, most: usize) -> (Vec<u8>, u64) {
        let lines = lock(&self.0);
        let some = lines.bytes.len().min(most);
        let whole = lines
            .bytes
            .range(..some)
            .rposition(|byte| *byte == b'\n')
            .or_else(|| lines.bytes.iter().position(|byte| *byte == b'\n'))
            .map_or(0, |at| at + 1);
        (
            lines.bytes.range(..whole).copied().collect(),
            lines.gone + whole as u64,
        )
    }

    /// Meanwhile some of them can have made room for newer ones.
    fn written(&self, end: u64) {
        let mut lines = lock(&self.0);
        let left = end.saturating_sub(lines.gone) as usize;
        lines.remove(left);
    }

    /// Writes what waits. After an error the rest still waits.
    pub fn write_to(&self, files: &Files) -> io::Result<()> {
        loop {
            let (bytes, end) = self.first(CHUNK);
            if bytes.is_empty() {
                return Ok(());
            }
            files.append(&bytes)?;
            self.written(end);
        }
    }

    /// Never returns.
    pub fn keep_writing(&self, files: &Files) {
        let mut was_fine = true;
        loop {
            let result = self.write_to(files);
            if let Err(error) = &result
                && was_fine
            {
                eprintln!("host-watch: the record waits in memory: {error}");
            }
            was_fine = result.is_ok();
            thread::sleep(if was_fine { PAUSE } else { PAUSE_AFTER_ERROR });
        }
    }
}

pub struct Files {
    current: PathBuf,
    older: PathBuf,
    longest: u64,
}

impl Files {
    pub fn new(folder: &Path, longest: u64) -> Files {
        Files {
            current: folder.join("record.jsonl"),
            older: folder.join("record.1.jsonl"),
            longest,
        }
    }

    /// All of it or nothing.
    fn append(&self, bytes: &[u8]) -> io::Result<()> {
        let mut file = self.open()?;
        let mut size = file.metadata()?.len();
        // One more, for the end of a line that was cut short.
        if size > 0 && size + 1 + bytes.len() as u64 > self.longest {
            fs::rename(&self.current, &self.older)?;
            file = self.open()?;
            size = 0;
        }
        append_whole(&mut file, size, bytes)
    }

    fn open(&self) -> io::Result<File> {
        OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(&self.current)
    }
}

/// A full disk can take a part. That part is cut off again.
fn append_whole(file: &mut File, size: u64, bytes: &[u8]) -> io::Result<()> {
    let mut last = *b"\n";
    if size > 0 {
        file.seek(SeekFrom::Start(size - 1))?;
        file.read_exact(&mut last)?;
    }
    file.seek(SeekFrom::Start(size))?;
    // After a power failure the last line can be cut short.
    let end = if last == *b"\n" { &b""[..] } else { &b"\n"[..] };
    let result = file.write_all(end).and_then(|()| file.write_all(bytes));
    if result.is_err() {
        file.set_len(size)?;
    }
    result
}
