//! A bounded plain-text transcript of the same PTY output used by the console.

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

const CAPACITY: usize = 1024 * 1024;
pub const MAX_READ: usize = 64 * 1024;

#[derive(Default)]
pub struct SessionLog {
    parser: vte::Parser,
    text: Transcript,
}

#[derive(Default)]
struct Transcript {
    bytes: VecDeque<u8>,
    start: u64,
    line: VecDeque<u8>,
    line_dropped: u64,
    rewind: bool,
}

#[derive(Deserialize, Serialize)]
pub struct LogPage {
    pub text: String,
    /// UTF-8 byte offset in the normalized transcript.
    pub cursor: u64,
    pub end_cursor: u64,
    pub truncated: bool,
}

pub fn page_text(text: &str, cursor: Option<u64>, limit: usize) -> LogPage {
    let limit = limit.clamp(4, MAX_READ);
    let end = text.len();
    let from = cursor.map_or(end.saturating_sub(limit), |cursor| {
        cursor.min(end as u64) as usize
    });
    let from = text.ceil_char_boundary(from);
    let to = text.floor_char_boundary((from + limit).min(end));
    LogPage {
        text: text[from..to].to_owned(),
        cursor: to as u64,
        end_cursor: end as u64,
        truncated: cursor.is_none() && from > 0,
    }
}

impl SessionLog {
    pub fn feed(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.text, bytes);
        self.text.line_dropped += trim(&mut self.text.line) as u64;
        self.text.start += trim(&mut self.text.bytes) as u64;
    }

    pub fn finish(&mut self) {
        let newline = self.text.rewind && !self.text.line.is_empty();
        self.text.commit(newline);
        self.text.start += trim(&mut self.text.bytes) as u64;
        self.parser = vte::Parser::new();
    }

    pub fn archive_tail(&self, limit: usize) -> (String, bool) {
        let bytes = &self.text.bytes;
        let mut start = bytes.len().saturating_sub(limit);
        let truncated = start > 0 || self.text.start > 0;
        if truncated {
            // Discard the leading partial line, which could contain the tail
            // of a secret that cannot be matched after byte retention.
            while start < bytes.len() {
                start += 1;
                if bytes[start - 1] == b'\n' {
                    break;
                }
            }
        }
        let text: Vec<_> = bytes.range(start..).copied().collect();
        (String::from_utf8_lossy(&text).into_owned(), truncated)
    }

    /// Without a cursor, return the latest page. With a cursor, resume at the
    /// earliest still-available byte and report any retention gap.
    pub fn read(&self, cursor: Option<u64>, limit: usize, until: Option<u64>) -> LogPage {
        let Transcript { bytes, start, .. } = &self.text;
        let limit = limit.clamp(4, MAX_READ);
        let end_cursor = *start + bytes.len() as u64;
        let end = until.unwrap_or(end_cursor).clamp(*start, end_cursor);
        let requested = cursor.unwrap_or(end.saturating_sub(limit as u64));
        let mut from = (requested.clamp(*start, end) - start) as usize;
        let end_index = (end - start) as usize;
        while from < end_index && bytes.get(from).is_some_and(|byte| continuation(*byte)) {
            from += 1;
        }
        let mut to = (from + limit).min(end_index);
        while to > from && bytes.get(to).is_some_and(|byte| continuation(*byte)) {
            to -= 1;
        }
        let text: Vec<_> = bytes.range(from..to).copied().collect();
        LogPage {
            text: String::from_utf8_lossy(&text).into_owned(),
            cursor: *start + to as u64,
            end_cursor: end,
            truncated: requested < *start || (cursor.is_none() && from != 0),
        }
    }
}

impl Transcript {
    fn clear_line(&mut self) {
        self.line.clear();
        self.line_dropped = 0;
        self.rewind = false;
    }

    fn append(&mut self, data: &[u8]) {
        if self.rewind {
            self.clear_line();
        }
        self.line.extend(data);
    }

    fn commit(&mut self, newline: bool) {
        self.rewind = false;
        if self.line_dropped > 0 {
            self.start += self.bytes.len() as u64 + std::mem::take(&mut self.line_dropped);
            self.bytes.clear();
        }
        self.bytes.append(&mut self.line);
        if newline {
            self.bytes.push_back(b'\n');
        }
    }
}

fn trim(bytes: &mut VecDeque<u8>) -> usize {
    let mut skipped = bytes.len().saturating_sub(CAPACITY);
    while bytes.get(skipped).is_some_and(|byte| continuation(*byte)) {
        skipped += 1;
    }
    bytes.drain(..skipped);
    skipped
}

fn continuation(byte: u8) -> bool {
    byte & 0b1100_0000 == 0b1000_0000
}

impl vte::Perform for Transcript {
    fn print(&mut self, ch: char) {
        if !ch.is_control() {
            self.append(ch.encode_utf8(&mut [0; 4]).as_bytes());
        }
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            b'\r' => self.rewind = true,
            b'\n' => self.commit(true),
            b'\t' => self.append(b"\t"),
            0x08 if !self.rewind => while self.line.pop_back().is_some_and(continuation) {},
            _ => {}
        }
    }

    fn csi_dispatch(
        &mut self,
        params: &vte::Params,
        intermediates: &[u8],
        ignore: bool,
        command: char,
    ) {
        if ignore || !intermediates.is_empty() {
            return;
        }
        let first = params
            .iter()
            .next()
            .and_then(|param| param.first())
            .copied()
            .unwrap_or(0);
        match (command, first) {
            ('G', 0 | 1) => self.rewind = true,
            ('K', 2) => self.clear_line(),
            ('K', 0) if self.rewind => self.clear_line(),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_cursor_reads_preserve_unicode_and_strip_terminal_commands() {
        let mut log = SessionLog::default();
        log.feed(b"build\r");
        log.feed(b"\r\n\x1b[31m\xf0\x9f");
        log.feed(b"\x9a\x80\x1b[0m\x1b]52;c;ignored\x07\r\n");
        log.feed(b"next\tline\r");
        log.finish();
        let first = log.read(Some(0), 9, None);
        assert_eq!(first.text, "build\n");
        let rest = log.read(Some(first.cursor), MAX_READ, Some(first.end_cursor));
        assert_eq!(rest.text, "🚀\nnext\tline\n");
        assert_eq!(rest.cursor, rest.end_cursor);
        // A tail read can start in the middle of a Unicode scalar.
        assert_eq!(log.read(None, 4, Some(11)).text, "\n");
        for _ in 0..=CAPACITY / 8192 {
            log.feed(&[b'.'; 8192]);
        }
        log.finish();
        let resumed = log.read(Some(rest.cursor), 12, None);
        assert!(resumed.truncated);
        assert_eq!(resumed.text, "............");
        assert!(log.text.bytes.len() <= CAPACITY);
    }

    #[test]
    fn spinner_updates_do_not_advance_the_cursor_or_change_committed_lines() {
        let mut log = SessionLog::default();
        log.feed(b"Starting\r\nprogress 1\r");
        let first = log.read(Some(0), MAX_READ, None);
        assert_eq!(first.text, "Starting\n");
        log.feed(b"progress 2\r\x1b[");
        log.feed(b"2Kprogress 3\x1b[1Gprogress 4\r");
        let redraws = log.read(Some(first.cursor), MAX_READ, None);
        assert_eq!(redraws.cursor, first.cursor);
        assert!(redraws.text.is_empty());
        log.feed(b"Complete!\x08.\r\npartial final line");
        let next = log.read(Some(first.cursor), MAX_READ, None);
        assert_eq!(next.text, "Complete.\n");
        log.finish();
        let last = log.read(Some(next.cursor), MAX_READ, None);
        assert_eq!(last.text, "partial final line");
        assert_eq!(last.cursor, last.end_cursor);
        assert_eq!(
            log.archive_tail(CAPACITY).0,
            "Starting\nComplete.\npartial final line"
        );
    }

    #[test]
    fn a_fully_erased_spinner_is_absent_and_a_final_frame_is_kept_once() {
        let mut log = SessionLog::default();
        log.feed(b"first\rsecond\r\x1b[Kmessage\r\n");
        log.feed(b"spinner erased\r\x1b[K");
        log.finish();
        assert_eq!(log.read(Some(0), MAX_READ, None).text, "message\n");
        log.feed(b"frame 1\rframe 2\r");
        log.finish();
        assert_eq!(log.read(Some(0), MAX_READ, None).text, "message\nframe 2\n");
    }
}
