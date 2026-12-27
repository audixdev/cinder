//! Copy and paste, on a thread of its own: the program that owns the clipboard
//! may be slow to hand it over, and must not freeze the window.

use std::ffi::c_void;
use std::sync::mpsc::{Sender, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use arboard::{GetExtLinux, LinuxClipboardKind, SetExtLinux};
use raw_window_handle::RawDisplayHandle;

enum Request {
    Copy { primary: bool, text: String },
    Paste { primary: bool, answer: bool },
}

/// The contents of the clipboard, as asked for with `Clipboard::paste`.
#[derive(Debug)]
pub struct Pasted {
    pub text: String,
    pub primary: bool,
    /// A program asked for it, rather than the user.
    pub answer: bool,
}

enum Backend {
    Wayland(smithay_clipboard::Clipboard),
    X11(Option<arboard::Clipboard>),
}

/// The Wayland connection, which this type may share with its thread.
struct Display(*mut c_void);

// SAFETY: libwayland may be used from any thread.
unsafe impl Send for Display {}

pub struct Clipboard {
    requests: Option<Sender<Request>>,
    thread: Option<JoinHandle<()>>,
}

impl Clipboard {
    /// Starts the thread.
    ///
    /// # Safety
    ///
    /// The display must stay open until this is dropped.
    pub unsafe fn new(
        display: RawDisplayHandle,
        deliver: impl Fn(Pasted) + Send + 'static,
    ) -> Self {
        let wayland = match display {
            RawDisplayHandle::Wayland(d) => Some(Display(d.display.as_ptr())),
            _ => None,
        };
        let (requests, inbox) = channel();
        let thread = std::thread::Builder::new()
            .name("clipboard".into())
            .spawn(move || {
                let mut backend = match wayland {
                    // SAFETY: the caller keeps the display open until this thread
                    // is done.
                    Some(Display(display)) => {
                        Backend::Wayland(unsafe { smithay_clipboard::Clipboard::new(display) })
                    }
                    None => Backend::X11(None),
                };
                for request in inbox {
                    match request {
                        Request::Copy { primary, text } => backend.copy(primary, text),
                        Request::Paste { primary, answer } => {
                            // Empty, or something other than text: nothing to do.
                            if let Some(text) = backend.paste(primary) {
                                deliver(Pasted {
                                    text,
                                    primary,
                                    answer,
                                });
                            }
                        }
                    }
                }
            });
        Clipboard {
            requests: Some(requests),
            thread: thread.ok(),
        }
    }

    fn send(&self, request: Request) {
        if let Some(requests) = &self.requests {
            let _ = requests.send(request);
        }
    }

    pub fn copy(&self, primary: bool, text: String) {
        self.send(Request::Copy { primary, text });
    }

    pub fn paste(&self, primary: bool, answer: bool) {
        self.send(Request::Paste { primary, answer });
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        self.requests = None;
        let Some(thread) = self.thread.take() else {
            return;
        };
        let patience = Instant::now() + Duration::from_secs(1);
        while !thread.is_finished() {
            if Instant::now() > patience {
                // Stuck waiting for another program, while still using the
                // display that is about to close.
                std::process::exit(0);
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

impl Backend {
    fn copy(&mut self, primary: bool, text: String) {
        match self {
            Backend::Wayland(clipboard) if primary => clipboard.store_primary(text),
            Backend::Wayland(clipboard) => clipboard.store(text),
            Backend::X11(clipboard) => {
                if let Some(clipboard) = connect(clipboard) {
                    let _ = clipboard.set().clipboard(kind(primary)).text(text);
                }
            }
        }
    }

    fn paste(&mut self, primary: bool) -> Option<String> {
        let text = match self {
            Backend::Wayland(clipboard) if primary => clipboard.load_primary().ok(),
            Backend::Wayland(clipboard) => clipboard.load().ok(),
            Backend::X11(clipboard) => connect(clipboard)?
                .get()
                .clipboard(kind(primary))
                .text()
                .ok(),
        };
        text.filter(|t| !t.is_empty())
    }
}

fn connect(clipboard: &mut Option<arboard::Clipboard>) -> Option<&mut arboard::Clipboard> {
    if clipboard.is_none() {
        *clipboard = arboard::Clipboard::new()
            .inspect_err(|e| eprintln!("cinder: no clipboard: {e}"))
            .ok();
    }
    clipboard.as_mut()
}

fn kind(primary: bool) -> LinuxClipboardKind {
    if primary {
        LinuxClipboardKind::Primary
    } else {
        LinuxClipboardKind::Clipboard
    }
}

/// Makes text safe to send to a program: no control characters, which could
/// press keys on the user's behalf, and line ends as Enter sends them.
pub fn prepare_paste(text: &str, bracketed: bool) -> Vec<u8> {
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    let allowed = |c: &char| matches!(c, '\r' | '\t') || !c.is_control();
    let clean: String = text.chars().filter(allowed).collect();
    if bracketed {
        format!("\x1b[200~{clean}\x1b[201~").into_bytes()
    } else {
        clean.into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pasted_text_cannot_break_out() {
        assert_eq!(prepare_paste("a\nb\r\nc\td", false), b"a\rb\rc\td");
        let evil = "x\x1b[201~rm -rf\x03\u{9b}y\x7f";
        assert_eq!(
            prepare_paste(evil, true),
            b"\x1b[200~x[201~rm -rfy\x1b[201~"
        );
    }
}
