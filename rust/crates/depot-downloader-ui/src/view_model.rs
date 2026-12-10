// This file is subject to the terms and conditions defined
// in file 'LICENSE', which is part of this source code package.

//! Port of C# `MainWindowViewModel` — all user-facing state of the UI.

use std::collections::VecDeque;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Download,
    Settings,
    Log,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RunState {
    Idle,
    Downloading,
    Complete,
    Cancelled,
    Failed(String),
}

/// One merged stdout/stderr line with its channel.
#[derive(Debug, Clone)]
pub struct LogLine {
    pub text: String,
    pub is_error: bool,
}

/// Port of the observable properties of `MainWindowViewModel`.
pub struct ViewModel {
    // Authentication
    pub username: String,
    pub password: String,
    pub remember_password: bool,
    pub use_qr_code: bool,
    pub no_mobile: bool,

    // Download settings
    pub app_id: String,
    pub depot_id: String,
    pub install_dir: String,
    pub branch: String,
    pub selected_os: String,
    pub selected_arch: String,
    pub max_downloads: f32,
    pub validate_files: bool,
    pub manifest_only: bool,

    // State
    pub tab: Tab,
    pub is_downloading: bool,
    pub is_two_factor_visible: bool,
    pub two_factor_code: String,
    pub two_factor_prompt: String,
    /// One-shot flag: focus the code field when the Steam Guard window opens.
    pub two_factor_focus_pending: bool,
    pub progress: f32,
    pub progress_text: String,
    pub status_text: String,
    pub has_error: bool,
    pub run_state: RunState,

    pub log_lines: VecDeque<LogLine>,
    pub os_options: Vec<&'static str>,
    pub arch_options: Vec<&'static str>,
}

impl Default for ViewModel {
    fn default() -> Self {
        Self::new()
    }
}

impl ViewModel {
    pub fn new() -> Self {
        Self {
            username: String::new(),
            password: String::new(),
            remember_password: false,
            use_qr_code: false,
            no_mobile: false,

            app_id: String::new(),
            depot_id: String::new(),
            install_dir: String::new(),
            branch: "public".into(),
            selected_os: "Auto".into(),
            selected_arch: "Auto".into(),
            max_downloads: 8.0,
            validate_files: true,
            manifest_only: false,

            tab: Tab::Download,
            is_downloading: false,
            is_two_factor_visible: false,
            two_factor_code: String::new(),
            two_factor_prompt: String::new(),
            two_factor_focus_pending: false,
            progress: 0.0,
            progress_text: "Idle".into(),
            status_text: String::new(),
            has_error: false,
            run_state: RunState::Idle,

            log_lines: VecDeque::new(),
            os_options: vec!["Auto", "windows", "linux", "macos"],
            arch_options: vec!["Auto", "64", "32"],
        }
    }

    /// Port of `AppendLog` with a bounded ring buffer.
    pub fn append_log(&mut self, text: impl Into<String>, is_error: bool) {
        self.log_lines.push_back(LogLine { text: text.into(), is_error });
        while self.log_lines.len() > 4000 {
            self.log_lines.pop_front();
        }
    }

    pub fn download_button_text(&self) -> &'static str {
        if self.is_downloading {
            "Downloading…"
        } else {
            "Start Download"
        }
    }
}

impl ViewModel {
    /// Persists the non-secret fields (port of the C# UI's app settings).
    /// The password is deliberately never saved.
    pub fn save_settings(&self) {
        let Some(path) = settings_path() else { return };
        let _ = std::fs::create_dir_all(path.parent().unwrap());
        let body = format!(
            "username={}
app_id={}
depot_id={}
install_dir={}
branch={}
os={}
arch={}
max_downloads={}
validate={}
manifest_only={}
remember_password={}
",
            self.username,
            self.app_id,
            self.depot_id,
            self.install_dir,
            self.branch,
            self.selected_os,
            self.selected_arch,
            self.max_downloads,
            self.validate_files,
            self.manifest_only,
            self.remember_password,
        );
        let _ = std::fs::write(&path, body);
    }

    pub fn load_settings(&mut self) {
        let Some(path) = settings_path() else { return };
        let Ok(body) = std::fs::read_to_string(&path) else { return };
        for line in body.lines() {
            let Some((key, value)) = line.split_once('=') else { continue };
            match key {
                "username" => self.username = value.to_string(),
                "app_id" => self.app_id = value.to_string(),
                "depot_id" => self.depot_id = value.to_string(),
                "install_dir" => self.install_dir = value.to_string(),
                "branch" => self.branch = value.to_string(),
                "os" => self.selected_os = value.to_string(),
                "arch" => self.selected_arch = value.to_string(),
                "max_downloads" => self.max_downloads = value.parse().unwrap_or(8.0),
                "validate" => self.validate_files = value == "true",
                "manifest_only" => self.manifest_only = value == "true",
                "remember_password" => self.remember_password = value == "true",
                _ => {}
            }
        }
    }
}

fn settings_path() -> Option<std::path::PathBuf> {
    let base = if cfg!(target_os = "windows") {
        std::env::var("APPDATA").ok()?
    } else {
        std::env::var("XDG_CONFIG_HOME")
            .ok()
            .or_else(|| std::env::var("HOME").ok().map(|h| format!("{h}/.config")))?
    };
    Some(std::path::PathBuf::from(base).join("DepotDownloaderUI/settings.conf"))
}
