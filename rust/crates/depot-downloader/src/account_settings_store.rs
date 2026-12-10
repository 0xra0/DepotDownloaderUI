// This file is subject to the terms and conditions defined
// in file 'LICENSE', which is part of this source code package.

//! Port of C# `AccountSettingsStore` — content server penalties, login tokens
//! and guard data, protobuf-net field numbers preserved (2/4/5), Deflate-wrapped.
//!
//! C# keeps this in IsolatedStorage (`GetUserStoreForAssembly`); Rust has no
//! equivalent, so the file lives in the OS config dir instead. Same wire format.

use crate::error::Result;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use flate2::Compression;
use prost::Message;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::{Mutex, MutexGuard, OnceLock};

#[derive(Clone, PartialEq, Message)]
struct AccountSettingsStoreProto {
    // Member 1 was a Dictionary<string, byte[]> for SentryData.
    #[prost(map = "string, int32", tag = "2")]
    pub content_server_penalty: HashMap<String, i32>,
    // Member 3 was a Dictionary<string, string> for LoginKeys.
    #[prost(map = "string, string", tag = "4")]
    pub login_tokens: HashMap<String, String>,
    #[prost(map = "string, string", tag = "5")]
    pub guard_data: HashMap<String, String>,
}

pub struct AccountSettingsStore {
    pub content_server_penalty: HashMap<String, i32>,
    pub login_tokens: HashMap<String, String>,
    pub guard_data: HashMap<String, String>,
    file_name: std::path::PathBuf,
}

static INSTANCE: OnceLock<Mutex<AccountSettingsStore>> = OnceLock::new();

/// Resolves where `account.config` lives. C# used .NET IsolatedStorage; we use
/// the per-user config directory (`dirs::config_dir/DepotDownloader`).
pub fn default_account_config_path() -> std::path::PathBuf {
    let base = dirs::config_dir()
        .unwrap_or_else(|| std::path::PathBuf::from("."))
        .join("DepotDownloader");
    let _ = std::fs::create_dir_all(&base);
    base.join("account.config")
}

impl AccountSettingsStore {
    /// Port of `AccountSettingsStore.LoadFromFile`.
    pub fn load_from_file(filename: std::path::PathBuf) {
        let store = if filename.exists() {
            let load = || -> Result<AccountSettingsStore> {
                let deflated = std::fs::read(&filename)?;
                let mut decoder = DeflateDecoder::new(&deflated[..]);
                let mut raw = Vec::new();
                decoder.read_to_end(&mut raw)?;
                let proto = AccountSettingsStoreProto::decode(&raw[..])?;
                Ok(AccountSettingsStore {
                    content_server_penalty: proto.content_server_penalty,
                    login_tokens: proto.login_tokens,
                    guard_data: proto.guard_data,
                    file_name: filename.clone(),
                })
            };
            match load() {
                Ok(s) => s,
                Err(e) => {
                    println!("Failed to load account settings: {e}");
                    AccountSettingsStore {
                        content_server_penalty: HashMap::new(),
                        login_tokens: HashMap::new(),
                        guard_data: HashMap::new(),
                        file_name: filename.clone(),
                    }
                }
            }
        } else {
            AccountSettingsStore {
                content_server_penalty: HashMap::new(),
                login_tokens: HashMap::new(),
                guard_data: HashMap::new(),
                file_name: filename,
            }
        };

        let cell = INSTANCE.get_or_init(|| {
            Mutex::new(AccountSettingsStore {
                content_server_penalty: HashMap::new(),
                login_tokens: HashMap::new(),
                guard_data: HashMap::new(),
                file_name: std::path::PathBuf::new(),
            })
        });
        *cell.lock().unwrap() = store;
    }

    fn instance() -> MutexGuard<'static, AccountSettingsStore> {
        INSTANCE
            .get_or_init(|| {
                Mutex::new(AccountSettingsStore {
                    content_server_penalty: HashMap::new(),
                    login_tokens: HashMap::new(),
                    guard_data: HashMap::new(),
                    file_name: std::path::PathBuf::new(),
                })
            })
            .lock()
            .unwrap()
    }

    /// Port of `AccountSettingsStore.Save`.
    pub fn save() {
        let guard = Self::instance();
        if guard.file_name.as_os_str().is_empty() {
            return;
        }
        let proto = AccountSettingsStoreProto {
            content_server_penalty: guard.content_server_penalty.clone(),
            login_tokens: guard.login_tokens.clone(),
            guard_data: guard.guard_data.clone(),
        };
        let buf = {
            let mut buf = Vec::new();
            if proto.encode(&mut buf).is_err() {
                return;
            }
            buf
        };
        let write = || -> Result<()> {
            let file = std::fs::File::create(&guard.file_name)?;
            let mut encoder = DeflateEncoder::new(file, Compression::default());
            encoder.write_all(&buf)?;
            encoder.finish()?;
            Ok(())
        };
        if let Err(e) = write() {
            println!("Failed to save account settings: {e}");
        }
    }

    /// Case-insensitive lookup, matching the C# StringComparer.OrdinalIgnoreCase
    /// dictionaries.
    pub fn login_token(username: &str) -> Option<String> {
        let guard = Self::instance();
        guard
            .login_tokens
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(username))
            .map(|(_, v)| v.clone())
    }

    pub fn set_login_token(username: &str, token: String) {
        Self::instance().login_tokens.insert(username.to_ascii_lowercase(), token);
    }

    pub fn remove_login_token(username: &str) {
        let mut guard = Self::instance();
        guard.login_tokens.remove(&username.to_ascii_lowercase());
    }

    pub fn guard_data(username: &str) -> Option<String> {
        let guard = Self::instance();
        guard
            .guard_data
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(username))
            .map(|(_, v)| v.clone())
    }

    pub fn set_guard_data(username: &str, data: String) {
        Self::instance().guard_data.insert(username.to_ascii_lowercase(), data);
    }

    pub fn remove_guard_data(username: &str) {
        let mut guard = Self::instance();
        guard.guard_data.remove(&username.to_ascii_lowercase());
    }

    pub fn content_server_penalty(host: &str) -> i32 {
        Self::instance().content_server_penalty.get(host).copied().unwrap_or(0)
    }

    pub fn bump_content_server_penalty(host: &str) {
        let mut guard = Self::instance();
        *guard.content_server_penalty.entry(host.to_string()).or_insert(0) += 1;
    }
}
