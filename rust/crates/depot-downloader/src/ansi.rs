// This file is subject to the terms and conditions defined
// in file 'LICENSE', which is part of this source code package.

//! Port of C# `Ansi` — progress rendering for terminals that support
//! single-line overwrite (the GUI parses plain "xx.xx% path" lines instead).

use std::io::Write;

pub struct Ansi;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ProgressState {
    Indeterminate,
    Hidden,
}

impl Ansi {
    pub fn init() {
        // Port of Ansi.Init: enable VT processing on Windows terminals.
        #[cfg(windows)]
        unsafe {
            // ENABLE_VIRTUAL_TERMINAL_PROCESSING via kernel32; harmless no-op if unsupported.
            extern "system" {
                fn GetStdHandle(nStdHandle: i32) -> *mut core::ffi::c_void;
                fn GetConsoleMode(hConsoleHandle: *mut core::ffi::c_void, lpMode: *mut u32) -> i32;
                fn SetConsoleMode(hConsoleHandle: *mut core::ffi::c_void, dwMode: u32) -> i32;
            }
            let handle = GetStdHandle(-11);
            let mut mode: u32 = 0;
            if GetConsoleMode(handle, &mut mode) != 0 {
                SetConsoleMode(handle, mode | 0x0004);
            }
        }
    }

    pub fn progress(state: ProgressState) {
        // Flush after every carriage-return print: stdout is block-buffered
        // when piped (the GUI reads it through a pipe), so without an explicit
        // flush the progress line would never arrive until process exit.
        match state {
            ProgressState::Indeterminate => print!("\rworking..."),
            ProgressState::Hidden => print!("\r\x1b[2K"),
        }
        let _ = std::io::stdout().flush();
    }

    pub fn progress_bytes(completed: u64, complete: u64) {
        let percent = if complete == 0 {
            100.0
        } else {
            completed as f64 / complete as f64 * 100.0
        };
        print!("\r\x1b[2K{percent:6.2}% {completed}/{complete}");
        let _ = std::io::stdout().flush();
    }
}
