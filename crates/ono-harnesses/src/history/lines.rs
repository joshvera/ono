//! The lines of a file, from either end, without ever holding more than one long one.
use std::{fs::File, io, os::unix::fs::FileExt};

/// The longest line that is read, and so the largest buffer. The longest seen had 3.3 MB.
pub(super) const LINE: usize = 4 * 1024 * 1024;
const CHUNK: usize = 256 * 1024;

/// A line that ends with a line feed. `text` is without it.
pub(super) struct Line<'a> {
    pub at: u64,
    /// Where the next one begins.
    pub end: u64,
    /// None if it is longer than `LINE`.
    pub text: Option<&'a [u8]>,
}

fn last_feed(bytes: &[u8]) -> Option<usize> {
    bytes.iter().rposition(|byte| *byte == b'\n')
}
fn first_feed(bytes: &[u8]) -> Option<usize> {
    bytes.iter().position(|byte| *byte == b'\n')
}

/// Fails if the file has become shorter.
pub(super) fn read(file: &File, from: u64, to: u64) -> io::Result<Vec<u8>> {
    let length = usize::try_from(to.saturating_sub(from)).map_err(io::Error::other)?;
    let mut bytes = vec![0; length];
    file.read_exact_at(&mut bytes, from)?;
    Ok(bytes)
}

fn step(from: u64, by: usize) -> u64 {
    from.saturating_add(by as u64)
}

/// Whether a line can begin here.
pub(super) fn is_beginning(file: &File, at: u64) -> io::Result<bool> {
    Ok(at == 0 || read(file, at - 1, at)? == b"\n")
}

/// The first beginning of a line at or after `at`, or `end` if there is none before it.
pub(super) fn next_beginning(file: &File, at: u64, end: u64) -> io::Result<u64> {
    if at >= end || is_beginning(file, at)? {
        return Ok(at.min(end));
    }
    let mut at = at;
    while at < end {
        let to = step(at, CHUNK).min(end);
        if let Some(feed) = first_feed(&read(file, at, to)?) {
            return Ok(step(at, feed + 1));
        }
        at = to;
    }
    Ok(end)
}

/// Where the last whole line before `end` ends, or `begin` if there is none.
pub(super) fn last_end(file: &File, begin: u64, end: u64) -> io::Result<u64> {
    let mut to = end;
    while to > begin {
        let from = to.saturating_sub(CHUNK as u64).max(begin);
        if let Some(feed) = last_feed(&read(file, from, to)?) {
            return Ok(step(from, feed + 1));
        }
        to = from;
    }
    Ok(begin)
}

pub(super) struct Forward<'a> {
    file: &'a File,
    end: u64,
    buffer: Vec<u8>,
    /// Where the buffer begins in the file.
    base: u64,
    /// How much of the buffer is behind us.
    used: usize,
}

impl<'a> Forward<'a> {
    /// `begin` is the beginning of a line, `end` the end of one.
    pub fn new(file: &'a File, begin: u64, end: u64) -> Self {
        Self {
            file,
            end,
            buffer: vec![],
            base: begin,
            used: 0,
        }
    }

    /// False at the end.
    fn fill(&mut self) -> io::Result<bool> {
        self.buffer.drain(..self.used);
        self.base = step(self.base, self.used);
        self.used = 0;
        let from = step(self.base, self.buffer.len());
        let to = step(from, CHUNK.max(self.buffer.len())).min(self.end);
        if from >= to {
            return Ok(false);
        }
        self.buffer.extend(read(self.file, from, to)?);
        Ok(true)
    }

    pub fn next(&mut self) -> io::Result<Option<Line<'_>>> {
        let mut searched = 0;
        loop {
            if let Some(feed) = first_feed(&self.buffer[self.used + searched..]) {
                let (from, length) = (self.used, searched + feed);
                let at = step(self.base, from);
                self.used = from + length + 1;
                return Ok(Some(Line {
                    at,
                    end: step(self.base, self.used),
                    text: (length <= LINE).then(|| &self.buffer[from..from + length]),
                }));
            }
            searched = self.buffer.len() - self.used;
            if searched > LINE {
                return self.pass_long();
            }
            if !self.fill()? {
                return Ok(None);
            }
        }
    }

    fn pass_long(&mut self) -> io::Result<Option<Line<'_>>> {
        let at = step(self.base, self.used);
        loop {
            self.used = self.buffer.len();
            if !self.fill()? {
                return Ok(None);
            }
            if let Some(feed) = first_feed(&self.buffer) {
                self.used = feed + 1;
                let end = step(self.base, self.used);
                return Ok(Some(Line {
                    at,
                    end,
                    text: None,
                }));
            }
        }
    }
}

pub(super) struct Backward<'a> {
    file: &'a File,
    begin: u64,
    buffer: Vec<u8>,
    base: u64,
    /// How much of the buffer is still to come.
    left: usize,
}

impl<'a> Backward<'a> {
    /// `begin` is the beginning of a line, `end` the end of one.
    pub fn new(file: &'a File, begin: u64, end: u64) -> Self {
        Self {
            file,
            begin,
            buffer: vec![],
            base: end.max(begin),
            left: 0,
        }
    }

    /// False at the beginning.
    fn fill(&mut self) -> io::Result<bool> {
        let more = CHUNK.max(self.left) as u64;
        let from = self.base.saturating_sub(more).max(self.begin);
        if from >= self.base {
            return Ok(false);
        }
        let mut bytes = read(self.file, from, self.base)?;
        let added = bytes.len();
        bytes.extend_from_slice(&self.buffer[..self.left]);
        self.buffer = bytes;
        self.base = from;
        self.left += added;
        Ok(true)
    }

    pub fn next(&mut self) -> io::Result<Option<Line<'_>>> {
        if self.left == 0 && !self.fill()? {
            return Ok(None);
        }
        loop {
            // The last byte is this line's own line feed.
            let length = self.left - 1;
            let feed = last_feed(&self.buffer[..length]);
            if feed.is_none() && length > LINE {
                return self.pass_long();
            }
            if feed.is_none() && self.fill()? {
                continue;
            }
            let from = feed.map_or(0, |feed| feed + 1);
            let end = step(self.base, self.left);
            self.left = from;
            return Ok(Some(Line {
                at: step(self.base, from),
                end,
                text: (length - from <= LINE).then(|| &self.buffer[from..length]),
            }));
        }
    }

    fn pass_long(&mut self) -> io::Result<Option<Line<'_>>> {
        let end = step(self.base, self.left);
        loop {
            self.left = 0;
            let from = if self.fill()? {
                let Some(feed) = last_feed(&self.buffer) else {
                    continue;
                };
                feed + 1
            } else {
                0
            };
            self.left = from;
            return Ok(Some(Line {
                at: step(self.base, from),
                end,
                text: None,
            }));
        }
    }
}
