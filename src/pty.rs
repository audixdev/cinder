//! The shell process and the thread that reads its output.

use std::io;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use rustix::event::{EventfdFlags, PollFd, PollFlags, Timespec, eventfd, poll};
use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
use rustix::process::{Pid, PidfdFlags, ioctl_tiocsctty, pidfd_open, setsid};
use rustix::pty::{OpenptFlags, grantpt, ioctl_tiocgptpeer, openpt, unlockpt};
use rustix::termios::{InputModes, OptionalActions, Winsize, tcgetattr, tcsetattr, tcsetwinsize};

use crate::term::{Size, Stream, Term};

/// Output parsed in one go before the renderer gets a turn at the lock.
const BATCH: usize = 64 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    /// The screen changed.
    Redraw,
    /// There is something in `Term::take_events`.
    News,
    /// The shell exited.
    Exit,
}

pub struct Shell {
    pub command: Vec<String>,
    pub working_directory: Option<PathBuf>,
    /// Added to the environment, TERM included.
    pub env: Vec<(String, String)>,
}

/// State shared between the window and the reader thread.
pub struct Session {
    term: Mutex<Term>,
    /// The window wants the lock; the reader lets it go first.
    waiting: AtomicBool,
    redraw_sent: AtomicBool,
    news_sent: AtomicBool,
    pid: i32,
    outgoing: Mutex<Vec<u8>>,
    wake: OwnedFd,
    master: OwnedFd,
}

impl Session {
    /// Locks the terminal ahead of the reader thread, which would otherwise
    /// take the lock straight back while output floods in.
    pub fn term(&self) -> MutexGuard<'_, Term> {
        self.waiting.store(true, Ordering::Relaxed);
        let guard = self.term.lock().unwrap_or_else(|e| e.into_inner());
        self.waiting.store(false, Ordering::Relaxed);
        guard
    }

    /// Call before drawing, so that later output asks for another redraw.
    pub fn redraw_started(&self) {
        self.redraw_sent.store(false, Ordering::Release);
    }

    /// Call before taking events, so that later ones are announced again.
    pub fn news_started(&self) {
        self.news_sent.store(false, Ordering::Release);
    }

    /// The folder the shell is in right now.
    pub fn working_directory(&self) -> Option<PathBuf> {
        std::fs::read_link(format!("/proc/{}/cwd", self.pid)).ok()
    }

    /// Queues input for the program. Never blocks, however large.
    pub fn write(&self, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        self.outgoing
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .extend_from_slice(data);
        let _ = rustix::io::write(&self.wake, &1u64.to_ne_bytes());
    }

    pub fn resize(&self, size: Size) {
        self.term().resize(size);
        let _ = tcsetwinsize(&self.master, winsize(size));
    }

    /// Sends what is queued, until the program stops reading.
    fn flush(&self) -> io::Result<()> {
        let mut out = self.outgoing.lock().unwrap_or_else(|e| e.into_inner());
        while !out.is_empty() {
            match rustix::io::write(&self.master, &out) {
                Ok(n) => drop(out.drain(..n)),
                Err(rustix::io::Errno::AGAIN) => break,
                Err(rustix::io::Errno::INTR) => {}
                Err(e) => {
                    out.clear();
                    return Err(e.into());
                }
            }
        }
        Ok(())
    }
}

/// Starts the shell and a thread that feeds its output to `term`.
pub fn spawn(
    shell: &Shell,
    term: Term,
    notify: impl Fn(Event) + Send + 'static,
) -> io::Result<Arc<Session>> {
    let flags = OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC;
    let master = openpt(flags)?;
    grantpt(&master)?;
    unlockpt(&master)?;
    let slave = ioctl_tiocgptpeer(&master, flags)?;
    let mut tio = tcgetattr(&slave)?;
    tio.input_modes |= InputModes::IUTF8;
    tcsetattr(&slave, OptionalActions::Now, &tio)?;
    tcsetwinsize(&master, winsize(term.size()))?;

    let child = start(shell, slave)?;
    let pid = Pid::from_child(&child);
    let exited = pidfd_open(pid, PidfdFlags::empty())?;
    fcntl_setfl(&master, fcntl_getfl(&master)? | OFlags::NONBLOCK)?;

    let session = Arc::new(Session {
        term: Mutex::new(term),
        waiting: AtomicBool::new(false),
        redraw_sent: AtomicBool::new(false),
        news_sent: AtomicBool::new(false),
        pid: pid.as_raw_nonzero().get(),
        outgoing: Mutex::new(Vec::new()),
        wake: eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK)?,
        master,
    });
    let reader = session.clone();
    std::thread::Builder::new()
        .name("pty".into())
        .spawn(move || {
            if let Err(e) = read_loop(&reader, &exited, child, &notify) {
                eprintln!("cinder: lost the connection to the shell: {e}");
            }
            notify(Event::Exit);
        })?;
    Ok(session)
}

/// The user's login shell.
pub fn default_shell() -> String {
    let shell = std::env::var("SHELL").ok().filter(|s| !s.is_empty());
    shell.unwrap_or_else(|| "/bin/sh".into())
}

fn start(shell: &Shell, slave: OwnedFd) -> io::Result<Child> {
    let default = default_shell();
    let (program, args) = match shell.command.split_first() {
        Some((program, args)) => (program, args),
        None => (&default, &[][..]),
    };
    let mut cmd = Command::new(program);
    cmd.args(args)
        .env("COLORTERM", "truecolor")
        .env("TERM_PROGRAM", "cinder")
        .env("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION"))
        .envs(shell.env.iter().map(|(k, v)| (k, v)))
        .stdin(slave.try_clone()?)
        .stdout(slave.try_clone()?)
        .stderr(slave);
    // Left over from the launcher or from the terminal Cinder was started in.
    for var in [
        "COLUMNS",
        "LINES",
        "DESKTOP_STARTUP_ID",
        "XDG_ACTIVATION_TOKEN",
        "WINDOWID",
        "VTE_VERSION",
        "KITTY_WINDOW_ID",
        "KITTY_PID",
        "KONSOLE_VERSION",
        "TMUX",
        "TMUX_PANE",
    ] {
        cmd.env_remove(var);
    }
    if let Some(dir) = &shell.working_directory {
        cmd.current_dir(dir);
    }
    // SAFETY: only async-signal-safe system calls between fork and exec.
    unsafe {
        cmd.pre_exec(|| {
            // Whoever started Cinder may have had signals ignored or blocked,
            // which programs inherit; Ctrl+C would do nothing.
            for signal in [
                libc::SIGINT,
                libc::SIGQUIT,
                libc::SIGHUP,
                libc::SIGTERM,
                libc::SIGCHLD,
            ] {
                libc::signal(signal, libc::SIG_DFL);
            }
            let mut none = std::mem::zeroed();
            libc::sigemptyset(&mut none);
            libc::sigprocmask(libc::SIG_SETMASK, &none, std::ptr::null_mut());
            setsid()?;
            ioctl_tiocsctty(rustix::stdio::stdin())?;
            Ok(())
        });
    }
    cmd.spawn()
        .map_err(|e| io::Error::new(e.kind(), format!("cannot start '{program}': {e}")))
}

fn read_loop(
    session: &Session,
    exited: &OwnedFd,
    mut child: Child,
    notify: &impl Fn(Event),
) -> io::Result<()> {
    let mut stream = Stream::default();
    let mut buf = vec![0u8; BATCH];
    // Set while a synchronized update holds back drawing.
    let mut sync_left: Option<Duration> = None;
    let redraw = || {
        if !session.redraw_sent.swap(true, Ordering::AcqRel) {
            notify(Event::Redraw);
        }
    };

    loop {
        let (mut readable, mut done) = (false, false);
        {
            let pending = !session
                .outgoing
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_empty();
            let mut master = PollFlags::IN;
            master.set(PollFlags::OUT, pending);
            let mut fds = [
                PollFd::new(&session.master, master),
                PollFd::from_borrowed_fd(session.wake.as_fd(), PollFlags::IN),
                PollFd::from_borrowed_fd(exited.as_fd(), PollFlags::IN),
            ];
            let timeout = sync_left.map(|d| Timespec {
                tv_sec: d.as_secs() as _,
                tv_nsec: d.subsec_nanos() as _,
            });
            match poll(&mut fds, timeout.as_ref()) {
                Ok(0) => {
                    sync_left = None;
                    redraw();
                }
                Ok(_) => {
                    let ready = PollFlags::IN | PollFlags::HUP | PollFlags::ERR;
                    readable = fds[0].revents().intersects(ready);
                    done = !fds[2].revents().is_empty();
                    if !fds[1].revents().is_empty() {
                        let _ = rustix::io::read(&session.wake, &mut [0u8; 8]);
                    }
                }
                Err(rustix::io::Errno::INTR) => continue,
                Err(e) => return Err(e.into()),
            }
        }
        // The program may be gone already; its last output is still worth reading.
        let _ = session.flush();

        let mut closed = false;
        while readable {
            // The kernel hands out at most 4 KiB per read, so gather a batch.
            let mut len = 0;
            while len < BATCH {
                match rustix::io::read(&session.master, &mut buf[len..]) {
                    Ok(0) => closed = true,
                    Ok(n) => {
                        len += n;
                        continue;
                    }
                    Err(rustix::io::Errno::INTR) => continue,
                    Err(rustix::io::Errno::AGAIN) => {}
                    // Linux reports a closed terminal as an I/O error.
                    Err(_) => closed = true,
                }
                break;
            }
            if len > 0 {
                while session.waiting.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_micros(20));
                }
                let mut term = session.term.lock().unwrap_or_else(|e| e.into_inner());
                stream.advance(&mut term, &buf[..len]);
                let replies = term.take_replies();
                sync_left = term.sync_remaining();
                let drawable = term.drawable();
                let news = term.has_events();
                drop(term);
                session.write(&replies);
                if drawable {
                    redraw();
                }
                if news && !session.news_sent.swap(true, Ordering::AcqRel) {
                    notify(Event::News);
                }
            }
            // After the shell exits, keep reading until its output runs out.
            readable = done && len == BATCH;
        }
        if done || closed {
            let _ = child.wait();
            return Ok(());
        }
    }
}

fn winsize(size: Size) -> Winsize {
    let clamp = |v: usize| v.min(u16::MAX as usize) as u16;
    Winsize {
        ws_row: clamp(size.rows),
        ws_col: clamp(size.cols),
        ws_xpixel: clamp(size.cols * size.cell_w),
        ws_ypixel: clamp(size.rows * size.cell_h),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use std::sync::mpsc;

    fn run(command: &[&str], input: &[u8]) -> String {
        let shell = Shell {
            command: command.iter().map(|s| s.to_string()).collect(),
            working_directory: Some("/".into()),
            env: vec![("TERM".into(), "xterm-256color".into())],
        };
        let size = Size {
            cols: 40,
            rows: 5,
            cell_w: 10,
            cell_h: 20,
        };
        let (tx, rx) = mpsc::channel();
        let session = spawn(&shell, Term::new(size, &Config::default()), move |e| {
            let _ = tx.send(e);
        })
        .unwrap();
        session.write(input);
        while rx.recv_timeout(Duration::from_secs(20)).expect("no exit") != Event::Exit {
            session.redraw_started();
        }
        session.term().visible_text()
    }

    #[test]
    fn shell_gets_a_terminal_of_the_right_size() {
        let out = run(
            &[
                "sh",
                "-c",
                "tty >/dev/null && stty size && echo $TERM && pwd",
            ],
            b"",
        );
        assert_eq!(out, "5 40\nxterm-256color\n/");
    }

    #[test]
    fn answers_reach_the_program() {
        let script = "stty raw -echo; printf '\\033[5n'; dd bs=1 count=4 2>/dev/null | od -An -c";
        assert_eq!(run(&["sh", "-c", script], b"").trim(), "033   [   0   n");
    }

    #[test]
    fn all_output_arrives_before_exit() {
        let out = run(&["sh", "-c", "seq 1 50000"], b"");
        assert!(out.ends_with("49999\n50000"), "{out}");
    }

    #[test]
    fn large_input_does_not_block() {
        let mut input = "y".repeat(100).into_bytes();
        input.push(b'\n');
        let input = input.repeat(5000);
        let out = run(&["sh", "-c", "stty -echo; head -n 5000 | wc -c"], &input);
        assert!(out.contains("505000"), "{out}");
    }

    #[test]
    fn missing_program_is_an_error() {
        let shell = Shell {
            command: vec!["/no/such/program".into()],
            working_directory: None,
            env: Vec::new(),
        };
        let term = Term::new(
            Size {
                cols: 1,
                rows: 1,
                ..Size::default()
            },
            &Config::default(),
        );
        let err = spawn(&shell, term, |_| {}).err().unwrap().to_string();
        assert!(err.contains("/no/such/program"), "{err}");
    }
}
