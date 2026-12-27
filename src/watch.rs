//! Noticing when the configuration changes.

use std::collections::BTreeSet;
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, OwnedFd};
use std::path::{Path, PathBuf};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fs::inotify::{self, CreateFlags, WatchFlags};
use rustix::fs::{Access, access};
use rustix::io::Errno;

/// Editors write files in several steps; wait until it has been quiet this long.
const SETTLE: Timespec = Timespec {
    tv_sec: 0,
    tv_nsec: 50_000_000,
};

/// Calls `changed` whenever something in the config folder may have changed.
/// Runs until the process ends.
pub fn start(dir: PathBuf, changed: impl Fn() + Send + 'static) {
    let run = move || {
        // Starting over after each change takes care of folders and links that
        // came or went. The new watch is in place before anyone reads the
        // files, so no change slips through.
        let mut current = watch(&dir);
        while let Ok(inotify) = &current {
            if wait(inotify).is_err() {
                break;
            }
            current = watch(&dir);
            changed();
        }
        if let Err(e) = current {
            eprintln!("cinder: cannot watch the configuration for changes: {e}");
        }
    };
    let _ = std::thread::Builder::new().name("config".into()).spawn(run);
}

fn watch(dir: &Path) -> Result<OwnedFd, Errno> {
    let inotify = inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK)?;
    let appears = WatchFlags::CREATE | WatchFlags::MOVED_TO | WatchFlags::ONLYDIR;
    let changes = appears | WatchFlags::CLOSE_WRITE | WatchFlags::MOVED_FROM | WatchFlags::DELETE;
    let mut watched = 0;
    for folder in folders(dir) {
        watched += inotify::add_watch(&inotify, &folder, changes).is_ok() as usize;
    }
    // The folder itself may not exist yet, or be a link that gets replaced.
    if let Some(parent) = dir.ancestors().skip(1).find(|p| p.is_dir()) {
        watched += inotify::add_watch(&inotify, parent, appears).is_ok() as usize;
    }
    if watched == 0 {
        Err(Errno::NOENT)
    } else {
        Ok(inotify)
    }
}

/// The config folders, and those that files linked from there really live in.
fn folders(dir: &Path) -> BTreeSet<PathBuf> {
    let themes = dir.join("themes");
    let mut folders = BTreeSet::from([dir.to_owned(), themes.clone()]);
    for folder in [dir, &themes] {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            if !path.is_symlink() {
                continue;
            }
            let Ok(real) = path.canonicalize() else {
                continue;
            };
            // What we can't write to, such as the Nix store, changes only by
            // replacing the link.
            if let Some(parent) = real.parent()
                && real.is_file()
                && access(parent, Access::WRITE_OK).is_ok()
            {
                folders.insert(parent.to_owned());
            }
        }
    }
    folders
}

/// Waits for a change, and then until things have settled down.
fn wait(inotify: &OwnedFd) -> Result<(), Errno> {
    let mut timeout = None;
    loop {
        match poll(
            &mut [PollFd::from_borrowed_fd(inotify.as_fd(), PollFlags::IN)],
            timeout,
        ) {
            Ok(0) => return Ok(()),
            Ok(_) => {
                let mut buffer = [MaybeUninit::uninit(); 4096];
                match rustix::io::read(inotify, &mut buffer) {
                    Ok(_) | Err(Errno::AGAIN | Errno::INTR) => {}
                    Err(e) => return Err(e),
                }
                timeout = Some(&SETTLE);
            }
            Err(Errno::INTR) => {}
            Err(e) => return Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn notices_every_way_of_saving() {
        let base = std::env::temp_dir().join(format!("cinder-watch-{}", std::process::id()));
        let (dir, real) = (base.join("config/cinder"), base.join("dotfiles"));
        std::fs::create_dir_all(base.join("config")).unwrap();
        std::fs::create_dir_all(&real).unwrap();
        let (tx, rx) = mpsc::channel();
        start(dir.clone(), move || {
            let _ = tx.send(());
        });
        std::thread::sleep(Duration::from_millis(100));
        let expect = |what: &str| {
            rx.recv_timeout(Duration::from_secs(10))
                .unwrap_or_else(|_| panic!("missed: {what}"));
            while rx.recv_timeout(Duration::from_millis(200)).is_ok() {}
        };
        std::fs::create_dir_all(dir.join("themes")).unwrap();
        expect("creating the folder");
        std::fs::write(dir.join("config.toml"), "").unwrap();
        expect("creating a file");
        std::fs::write(dir.join("config.toml"), "x").unwrap();
        expect("writing in place");
        std::fs::write(dir.join("new"), "y").unwrap();
        std::fs::rename(dir.join("new"), dir.join("config.toml")).unwrap();
        expect("replacing");
        std::fs::write(dir.join("themes/a.toml"), "").unwrap();
        expect("a theme");
        std::fs::remove_file(dir.join("config.toml")).unwrap();
        expect("removing");
        std::fs::write(real.join("mine.toml"), "").unwrap();
        std::os::unix::fs::symlink(real.join("mine.toml"), dir.join("config.toml")).unwrap();
        expect("linking");
        std::fs::write(real.join("mine.toml"), "z").unwrap();
        expect("writing to a linked file");
        std::fs::remove_dir_all(base).unwrap();
    }
}
