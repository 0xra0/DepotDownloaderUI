// This file is subject to the terms and conditions defined
// in file 'LICENSE', which is part of this source code package.

/// Port of C# `DownloadConfig`.
#[derive(Debug, Clone, Default)]
pub struct DownloadConfig {
    pub cell_id: i32,
    pub download_all_platforms: bool,
    pub download_all_archs: bool,
    pub download_all_languages: bool,
    pub download_manifest_only: bool,
    pub install_directory: Option<String>,

    pub using_file_list: bool,
    pub files_to_download: std::collections::HashSet<String>,
    pub files_to_download_regex: Vec<regex::Regex>,

    pub beta_password: Option<String>,

    pub verify_all: bool,

    pub max_downloads: usize,

    pub remember_password: bool,

    /// A Steam LoginID to allow multiple concurrent connections.
    pub login_id: Option<u32>,

    pub use_qr_code: bool,
    pub skip_app_confirmation: bool,
}

// NOTE: the workspace does not pull `regex` at workspace level; declare locally.
