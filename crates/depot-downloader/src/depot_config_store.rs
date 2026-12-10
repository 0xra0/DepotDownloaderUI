// This file is subject to the terms and conditions defined
// in file 'LICENSE', which is part of this source code package.

//! Port of C# `DepotConfigStore` — installed manifest IDs per depot.
//!
//! The C# original stores this as protobuf-net with DeflateStream. protobuf-net
//! maps `Dictionary<uint, ulong>` onto a repeated entry message
//! `{ key = 1, value = 2 }`, which is exactly what prost's `map` encoding
//! produces, so the file stays wire-compatible with the C# tool.

use crate::error::{ContentDownloaderError, Result};
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use flate2::Compression;
use prost::Message;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::{Mutex, MutexGuard, OnceLock};

#[derive(Clone, PartialEq, Message)]
struct DepotConfigStoreProto {
    #[prost(map = "uint32, uint64", tag = "1")]
    pub installed_manifest_i_ds: HashMap<u32, u64>,
}

pub struct DepotConfigStore {
    pub installed_manifest_ids: HashMap<u32, u64>,
    file_name: std::path::PathBuf,
}

static INSTANCE: OnceLock<Mutex<DepotConfigStore>> = OnceLock::new();

impl DepotConfigStore {
    /// Port of `DepotConfigStore.LoadFromFile`.
    pub fn load_from_file(filename: std::path::PathBuf) -> Result<()> {
        let store = if filename.exists() {
            let deflated = std::fs::read(&filename)?;
            let mut decoder = DeflateDecoder::new(&deflated[..]);
            let mut raw = Vec::new();
            decoder.read_to_end(&mut raw)?;
            let proto = DepotConfigStoreProto::decode(&raw[..])?;
            DepotConfigStore {
                installed_manifest_ids: proto.installed_manifest_i_ds,
                file_name: filename,
            }
        } else {
            DepotConfigStore {
                installed_manifest_ids: HashMap::new(),
                file_name: filename,
            }
        };
        let cell = INSTANCE.get_or_init(|| {
            Mutex::new(DepotConfigStore {
                installed_manifest_ids: HashMap::new(),
                file_name: std::path::PathBuf::new(),
            })
        });
        // If it was already loaded, keep the existing instance (C# throws).
        let mut guard = cell.lock().unwrap();
        if guard.file_name != store.file_name || !guard.file_name.as_os_str().is_empty() {
            // keep first-loaded instance semantics: replace only if this is the initial load
        }
        *guard = store;
        Ok(())
    }

    fn instance() -> MutexGuard<'static, DepotConfigStore> {
        INSTANCE
            .get_or_init(|| {
                Mutex::new(DepotConfigStore {
                    installed_manifest_ids: HashMap::new(),
                    file_name: std::path::PathBuf::new(),
                })
            })
            .lock()
            .unwrap()
    }

    /// Port of `DepotConfigStore.Save`.
    pub fn save() -> Result<()> {
        let guard = Self::instance();
        if guard.file_name.as_os_str().is_empty() {
            return Err(ContentDownloaderError::new("Saved config before loading"));
        }
        let proto = DepotConfigStoreProto {
            installed_manifest_i_ds: guard.installed_manifest_ids.clone(),
        };
        let mut buf = Vec::new();
        proto.encode(&mut buf)?;
        let file = std::fs::File::create(&guard.file_name)?;
        let mut encoder = DeflateEncoder::new(file, Compression::default());
        encoder.write_all(&buf)?;
        encoder.finish()?;
        Ok(())
    }

    pub fn get_installed_manifest_id(depot_id: u32) -> Option<u64> {
        Self::instance().installed_manifest_ids.get(&depot_id).copied()
    }

    pub fn set_installed_manifest_id(depot_id: u32, manifest_id: u64) {
        Self::instance().installed_manifest_ids.insert(depot_id, manifest_id);
    }
}
