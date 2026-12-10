// This file is subject to the terms and conditions defined
// in file 'LICENSE', which is part of this source code package.

//! Port of `MainWindowViewModel.RunDepotDownloaderAsync` — drives the
//! `depot-downloader` CLI as a subprocess, streaming stdout/stderr, parsing
//! progress lines and Steam Guard prompts, submitting 2FA codes via stdin.

use crate::view_model::LogLine;
use std::io::{Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

/// Removes ANSI escape sequences (`ESC [ … letter`), which the CLI emits to
/// clear the line before each carriage-return progress update.
fn strip_ansi(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.clone().next() == Some('[') {
                chars.next();
                for c2 in chars.by_ref() {
                    if c2.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// Matches lines like "  45.23% path/to/file.pak".
fn progress_of(line: &str) -> Option<(f32, String)> {
    let line = strip_ansi(line);
    let line = line.trim_start();
    let pct_end = line.find('%')?;
    let pct: f32 = line[..pct_end].trim().parse().ok()?;
    let rest = line[pct_end + 1..].trim();
    if rest.is_empty() {
        return None;
    }
    Some((pct, rest.to_string()))
}

/// Reads `reader`, yielding segments split on `\n` or `\r` — the CLI redraws
/// its progress line with carriage returns, so splitting on newlines only
/// would deliver the whole run's output in one lump at the end.
fn read_segments<R: std::io::Read, F: FnMut(String)>(reader: R, cancel: &AtomicBool, mut emit: F) {
    let mut raw = std::io::BufReader::new(reader);
    let mut buf = [0u8; 8192];
    let mut segment = Vec::new();
    let mut last_was_cr = false;
    loop {
        if cancel.load(Ordering::SeqCst) {
            return;
        }
        match raw.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                for &b in &buf[..n] {
                    match b {
                        b'\n' => {
                            if !(last_was_cr && segment.is_empty()) {
                                emit(String::from_utf8_lossy(&segment).into_owned());
                            }
                            segment.clear();
                            last_was_cr = false;
                        }
                        b'\r' => {
                            // Carriage return: redraw on the same line. Yield
                            // only non-empty segments so `\r\n` doesn't
                            // produce a phantom blank line.
                            if !segment.is_empty() {
                                emit(String::from_utf8_lossy(&segment).into_owned());
                                segment.clear();
                            }
                            last_was_cr = true;
                        }
                        other => {
                            segment.push(other);
                            last_was_cr = false;
                        }
                    }
                }
            }
            Err(_) => break,
        }
    }
    if !segment.is_empty() {
        emit(String::from_utf8_lossy(&segment).into_owned());
    }
}

fn is_steam_guard_prompt(pending: &str) -> bool {
    let trimmed = pending.trim_end();
    // steam-vent's confirmation handler prints `<type>: <details>` (e.g.
    // `email: gmail.com`, `device code: ...`); only these two ask for a typed
    // code (the others are app confirmations without a token).
    trimmed.starts_with("email: ")
        || trimmed.starts_with("device code: ")
        || ((trimmed.contains("STEAM GUARD") || trimmed.contains("two factor"))
            && trimmed.ends_with(':'))
}

pub enum WorkerEvent {
    Line(LogLine),
    Progress(f32, String),
    TwoFactorPrompt(String),
    Exited(i32),
}

pub struct DownloadHandle {
    child: Arc<Mutex<Option<Child>>>,
    stdin: Arc<Mutex<Option<ChildStdin>>>,
    cancel: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
}

impl Drop for DownloadHandle {
    fn drop(&mut self) {
        // The child has already exited (or was cancelled); reap the reader
        // threads so no handles leak between downloads.
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

impl DownloadHandle {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
        if let Ok(mut guard) = self.child.lock() {
            if let Some(child) = guard.as_mut() {
                let _ = child.kill();
            }
        }
    }

    pub fn submit_two_factor(&self, code: &str) {
        if let Ok(mut guard) = self.stdin.lock() {
            if let Some(stdin) = guard.as_mut() {
                let _ = writeln!(stdin, "{code}");
                let _ = stdin.flush();
            }
        }
    }

}

/// Locates the CLI next to the GUI executable (dev layout: same target dir).
pub fn find_depot_downloader_exe() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let candidate = dir.join("depot-downloader");
    if candidate.exists() {
        return Some(candidate);
    }
    // cargo target layout: ui binary in debug/, core binary also in debug/
    let candidate = dir
        .parent()
        .map(|p| p.join("debug").join("depot-downloader"));
    candidate.filter(|p| p.exists())
}

/// Builds the CLI argument string (port of `BuildArgs`).
pub fn build_args(vm: &crate::view_model::ViewModel) -> String {
    let mut args = Vec::new();
    args.push(format!("-app {}", vm.app_id.trim()));
    if !vm.depot_id.trim().is_empty() {
        args.push(format!("-depot {}", vm.depot_id.trim()));
    }
    if !vm.username.trim().is_empty() {
        args.push(format!("-username {}", vm.username.trim()));
        if !vm.password.is_empty() {
            args.push(format!("-password {}", vm.password));
        }
        if vm.remember_password {
            args.push("-remember-password".into());
        }
    }
    if vm.use_qr_code {
        args.push("-qr".into());
    }
    if vm.no_mobile {
        args.push("-no-mobile".into());
    }
    if !vm.install_dir.trim().is_empty() {
        args.push(format!("-dir {}", vm.install_dir.trim()));
    }
    if !vm.branch.trim().is_empty() && vm.branch.trim() != "public" {
        args.push(format!("-branch {}", vm.branch.trim()));
    }
    if vm.selected_os != "Auto" {
        args.push(format!("-os {}", vm.selected_os));
    }
    if vm.selected_arch != "Auto" {
        args.push(format!("-osarch {}", vm.selected_arch));
    }
    if vm.validate_files {
        args.push("-validate".into());
    }
    if vm.manifest_only {
        args.push("-manifest-only".into());
    }
    let max = vm.max_downloads.round() as i32;
    if max != 8 {
        args.push(format!("-max-downloads {max}"));
    }
    args.join(" ")
}

/// Spawns the CLI (port of `RunDepotDownloaderAsync` + `ReadStreamAsync`).
pub fn spawn(
    exe: &std::path::Path,
    args: &str,
    tx: std::sync::mpsc::Sender<WorkerEvent>,
) -> Result<DownloadHandle, String> {
    let mut child = Command::new(exe)
        .args(args.split_whitespace())
        // Bank/reuse the refresh token: with a saved token the CLI logs in
        // without a password and without another Steam Guard round-trip
        // (the GUI passes -username alone when the password field is empty).
        .env("DEPOTDOWNLOADER_SAVE_TOKEN", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to spawn CLI: {e}"))?;

    let stdin = child.stdin.take().expect("stdin piped");
    let stdout = child.stdout.take().expect("stdout piped");
    let stderr = child.stderr.take().expect("stderr piped");

    let child = Arc::new(Mutex::new(Some(child)));
    let stdin = Arc::new(Mutex::new(Some(stdin)));
    let cancel = Arc::new(AtomicBool::new(false));
    let mut threads = Vec::new();

    // stdout reader (stdout carries the progress percentage lines)
    {
        let tx = tx.clone();
        let cancel = cancel.clone();
        threads.push(std::thread::spawn(move || {
            read_segments(stdout, &cancel, |segment| {
                let segment = strip_ansi(&segment);
                if let Some((pct, path)) = progress_of(&segment) {
                    let _ = tx.send(WorkerEvent::Progress(pct, path));
                }
                let _ = tx.send(WorkerEvent::Line(LogLine { text: segment, is_error: false }));
            });
        }));
    }

    // stderr reader with Steam Guard prompt detection (partial-line aware)
    {
        let tx = tx.clone();
        let cancel = cancel.clone();
        threads.push(std::thread::spawn(move || {
            let mut pending = String::new();
            read_segments(stderr, &cancel, |line| {
                let line = strip_ansi(&line);
                let _ = tx.send(WorkerEvent::Line(LogLine { text: line.clone(), is_error: true }));
                pending.push_str(&line);
                if is_steam_guard_prompt(&pending) {
                    let _ = tx.send(WorkerEvent::TwoFactorPrompt(pending.clone()));
                    pending.clear();
                } else if pending.len() > 2048 {
                    pending.clear();
                }
            });
        }));
    }

    // exit waiter
    {
        let tx = tx.clone();
        let child = child.clone();
        let cancel = cancel.clone();
        threads.push(std::thread::spawn(move || {
            loop {
                std::thread::sleep(std::time::Duration::from_millis(150));
                if cancel.load(Ordering::SeqCst) {
                    let _ = tx.send(WorkerEvent::Exited(-1));
                    return;
                }
                let mut guard = match child.lock() {
                    Ok(g) => g,
                    Err(_) => return,
                };
                let Some(c) = guard.as_mut() else { return };
                match c.try_wait() {
                    Ok(Some(status)) => {
                        let code = status.code().unwrap_or(-1);
                        let _ = tx.send(WorkerEvent::Exited(code));
                        guard.take();
                        return;
                    }
                    Ok(None) => {}
                    Err(_) => {
                        let _ = tx.send(WorkerEvent::Exited(-1));
                        return;
                    }
                }
            }
        }));
    }

    Ok(DownloadHandle { child, stdin, cancel, threads })
}
