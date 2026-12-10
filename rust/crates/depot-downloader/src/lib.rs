// This file is subject to the terms and conditions defined
// in file 'LICENSE', which is part of this source code package.
//
// Rust port of DepotDownloader (SteamRE). Mirrors the C# project file-for-file:
//   Steam3Session.cs -> steam3_session.rs
//   CDNClientPool.cs -> cdn_client_pool.rs
//   ContentDownloader.cs -> content_downloader.rs
//   ProtoManifest.cs / DepotManifest -> proto_manifest.rs / manifest.rs
//   DepotConfigStore.cs / AccountSettingsStore.cs -> *_store.rs
//   DownloadConfig.cs -> download_config.rs
//   Util.cs -> util.rs

pub mod error;
pub mod download_config;
pub mod util;
pub mod keyvalue;
// pub mod proto; // superseded by steam_vent_proto types
pub mod depot_config_store;
pub mod account_settings_store;
pub mod proto_manifest;
pub mod manifest;
pub mod cdn_client;
pub mod zip;
pub mod cdn_client_pool;
pub mod steam3_session;
pub mod content_downloader;
pub mod platform_utilities;
pub mod ansi;

pub use content_downloader::{ContentDownloader, INVALID_APP_ID, INVALID_DEPOT_ID, INVALID_MANIFEST_ID, DEFAULT_BRANCH};
pub use download_config::DownloadConfig;
pub use error::ContentDownloaderError;

/// Version string, mirrors AssemblyInformationalVersionAttribute.
pub const VERSION: &str = concat!("v", env!("CARGO_PKG_VERSION"));
