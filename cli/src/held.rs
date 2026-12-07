//! What a run made that must not outlive it if it ends early: the throwaway gpg home (it holds the
//! unprotected private half), the public half written before its certification, the offline copy
//! before the secret is set. A [`Held`] path is removed when it is dropped - an error or a panic
//! unwinding - and by [`on_signals`] when the run is interrupted (SIGINT, SIGTERM, SIGHUP), unless
//! the run [`Held::keep`]s it. A run killed outright leaves its gpg home for the next run to sweep.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;

static HELD: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

pub struct Held {
    path: PathBuf,
    kept: bool,
}

impl Held {
    pub fn new(path: PathBuf) -> Held {
        if let Ok(mut held) = HELD.lock() {
            held.push(path.clone());
        }
        Held { path, kept: false }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The run is done with it, and it stays.
    pub fn keep(mut self) {
        self.kept = true;
        release(&self.path);
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        if !self.kept {
            remove(&self.path);
            release(&self.path);
        }
    }
}

fn release(path: &Path) {
    if let Ok(mut held) = HELD.lock() {
        held.retain(|p| p != path);
    }
}

/// A folder is a gpg home: its agent is stopped first. A file is removed.
fn remove(path: &Path) {
    if path.is_dir() {
        let _ = Command::new("gpgconf")
            .arg("--homedir")
            .arg(path)
            .args(["--kill", "all"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let _ = std::fs::remove_dir_all(path);
    } else {
        let _ = std::fs::remove_file(path);
    }
}

/// On SIGINT, SIGTERM or SIGHUP: remove every held path, then end with 128 + the signal.
pub fn on_signals() -> Result<(), String> {
    use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
    let mut signals = signal_hook::iterator::Signals::new([SIGINT, SIGTERM, SIGHUP])
        .map_err(|e| format!("cannot take signals: {e}"))?;
    std::thread::spawn(move || {
        if let Some(signal) = signals.forever().next() {
            let held = HELD.lock().map(|h| h.clone()).unwrap_or_default();
            for path in held.iter().rev() {
                remove(path);
            }
            eprintln!("conveyor: interrupted: what this run had made of the key is removed");
            std::process::exit(128 + signal);
        }
    });
    Ok(())
}
