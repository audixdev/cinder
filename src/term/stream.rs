//! Splits program output into text, escape sequences and graphics commands.
//!
//! Text is by far the most common, so it is handled here in whole runs. Escape
//! sequences go to `vte`, except APC strings: `vte` drops those, and kitty
//! graphics are made of them.

use memchr::memchr;
use vte::Perform;

use super::Term;

/// Longest APC string kept. The protocol asks for chunks of 4 KiB, but some
/// programs send a whole image in one piece.
const MAX_APC: usize = 64 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    Text,
    /// An ESC came last; what follows decides who gets it.
    Escape,
    /// Inside a sequence that `vte` is reading.
    Sequence,
    Apc,
    ApcEscape,
}

pub struct Stream {
    vte: vte::Parser,
    state: State,
    /// The start of a character cut off by the end of the last chunk.
    partial: Vec<u8>,
    apc: Vec<u8>,
}

impl Default for Stream {
    fn default() -> Self {
        Stream {
            vte: vte::Parser::new(),
            state: State::Text,
            partial: Vec::new(),
            apc: Vec::new(),
        }
    }
}

impl Stream {
    pub fn advance(&mut self, term: &mut Term, mut bytes: &[u8]) {
        while let Some(&first) = bytes.first() {
            match self.state {
                State::Text => bytes = self.text(term, bytes),
                State::Escape if first == b'_' => {
                    self.state = State::Apc;
                    bytes = &bytes[1..];
                }
                State::Escape => {
                    self.state = State::Sequence;
                    self.feed(term, b"\x1b");
                }
                State::Sequence => {
                    let end = memchr(0x1b, bytes).unwrap_or(bytes.len());
                    if end == 0 {
                        // Ends any unfinished string, so an APC can follow it.
                        if bytes.get(1) == Some(&b'_') {
                            self.vte.advance(term, b"\x1b\\");
                        }
                        self.state = State::Escape;
                        bytes = &bytes[1..];
                    } else {
                        let read = self.feed(term, &bytes[..end]);
                        bytes = &bytes[read..];
                    }
                }
                State::Apc => {
                    let end = memchr(0x1b, bytes).unwrap_or(bytes.len());
                    if self.apc.len() + end <= MAX_APC {
                        self.apc.extend_from_slice(&bytes[..end]);
                    }
                    if end < bytes.len() {
                        self.state = State::ApcEscape;
                        bytes = &bytes[end + 1..];
                    } else {
                        bytes = &[];
                    }
                }
                State::ApcEscape => {
                    if first == b'\\' {
                        term.apc(&self.apc);
                        self.state = State::Text;
                        bytes = &bytes[1..];
                    } else {
                        self.state = State::Escape;
                    }
                    self.apc.clear();
                    self.apc.shrink_to(64 * 1024);
                }
            }
        }
    }

    /// Hands bytes to `vte` until a sequence is complete, which puts it back in
    /// its ground state and lets text go around it again.
    fn feed(&mut self, term: &mut Term, bytes: &[u8]) -> usize {
        term.sequence_done = false;
        let read = self.vte.advance_until_terminated(term, bytes);
        if term.sequence_done {
            self.state = State::Text;
        }
        read
    }

    fn text<'a>(&mut self, term: &mut Term, bytes: &'a [u8]) -> &'a [u8] {
        let first = bytes[0];
        if !self.partial.is_empty() {
            // Finish the cut-off character, or give up on it.
            if first & 0xc0 == 0x80 {
                self.partial.push(first);
                match std::str::from_utf8(&self.partial) {
                    Ok(s) => print_str(term, s),
                    Err(e) if e.error_len().is_none() => return &bytes[1..],
                    Err(_) => term.print(char::REPLACEMENT_CHARACTER),
                }
                self.partial.clear();
                return &bytes[1..];
            }
            self.partial.clear();
            term.print(char::REPLACEMENT_CHARACTER);
        }
        match first {
            b' '..=b'~' => {
                let end = bytes.iter().position(|b| !(b' '..=b'~').contains(b));
                let (run, rest) = bytes.split_at(end.unwrap_or(bytes.len()));
                term.print_ascii(run);
                rest
            }
            0x1b => {
                self.state = State::Escape;
                &bytes[1..]
            }
            0x80.. => {
                let end = bytes.iter().position(|b| *b < 0x80).unwrap_or(bytes.len());
                let (mut run, rest) = bytes.split_at(end);
                while !run.is_empty() {
                    let error = match std::str::from_utf8(run) {
                        Ok(s) => {
                            print_str(term, s);
                            break;
                        }
                        Err(e) => e,
                    };
                    let (valid, bad) = run.split_at(error.valid_up_to());
                    print_str(term, std::str::from_utf8(valid).unwrap_or_default());
                    match error.error_len() {
                        None if rest.is_empty() => {
                            self.partial.extend_from_slice(bad);
                            break;
                        }
                        skip => {
                            term.print(char::REPLACEMENT_CHARACTER);
                            run = &bad[skip.unwrap_or(bad.len())..];
                        }
                    }
                }
                rest
            }
            _ => {
                term.execute(first);
                &bytes[1..]
            }
        }
    }
}

fn print_str(term: &mut Term, s: &str) {
    // C1 controls, which programs don't use in UTF-8, are dropped.
    for c in s.chars().filter(|c| !matches!(c, '\u{80}'..='\u{9f}')) {
        term.print(c);
    }
}
