// This file is subject to the terms and conditions defined
// in file 'LICENSE', which is part of this source code package.

//! Port of SteamKit2's `DepotManifest`: the sectioned protobuf container
//! (payload / metadata / signature, magic-framed) used by the CDN and by
//! DepotDownloader's on-disk `{depot}_{manifest}.manifest` cache.

use crate::error::{ContentDownloaderError, Result};
use protobuf::Message;
use steam_vent_proto::content_manifest::{
    ContentManifestMetadata, ContentManifestPayload, ContentManifestSignature,
};

// Magic constants from SteamKit2's DepotManifest.
const PROTOBUF_PAYLOAD_MAGIC: u32 = 0x71F6_17D0;
const PROTOBUF_METADATA_MAGIC: u32 = 0x1F48_12BE;
const PROTOBUF_SIGNATURE_MAGIC: u32 = 0x1B81_B817;
const PROTOBUF_ENDOFMANIFEST_MAGIC: u32 = 0x32C4_15AB;

/// Port of `DepotManifest.ChunkData`.
#[derive(Debug, Clone, PartialEq)]
pub struct ChunkData {
    /// SHA-1 hash chunk id (also the CDN URL path element).
    pub chunk_id: Vec<u8>,
    /// Adler-32 (seed 0) of the decompressed chunk data.
    pub checksum: u32,
    pub offset: u64,
    pub compressed_length: u32,
    pub uncompressed_length: u32,
}

/// Port of `DepotManifest.FileData`.
#[derive(Debug, Clone, PartialEq)]
pub struct FileData {
    pub file_name: String,
    pub file_name_hash: Vec<u8>,
    /// EDepotFileFlag bitmask (see proto_manifest::e_depot_file_flag).
    pub flags: u32,
    pub total_size: u64,
    pub file_hash: Vec<u8>,
    pub chunks: Vec<ChunkData>,
}

/// Port of `DepotManifest`.
#[derive(Debug, Clone, Default)]
pub struct DepotManifest {
    pub files: Vec<FileData>,
    pub filenames_encrypted: bool,
    pub depot_id: u32,
    pub manifest_gid: u64,
    pub creation_time_ticks: i64,
    pub total_uncompressed_size: u64,
    pub total_compressed_size: u64,
}

impl DepotManifest {
    /// Port of `DepotManifest.InternalDeserialize`: magic-framed protobuf
    /// sections, then filename decryption when the metadata says so.
    pub fn deserialize_sections(data: &[u8], depot_key: Option<&[u8]>) -> Result<Self> {
        let mut payload: Option<ContentManifestPayload> = None;
        let mut metadata: Option<ContentManifestMetadata> = None;
        let mut _signature: Option<ContentManifestSignature> = None;

        let mut pos = 0usize;
        while pos + 8 <= data.len() {
            let magic = u32::from_le_bytes(data[pos..pos + 4].try_into().unwrap());
            pos += 4;
            if magic == PROTOBUF_ENDOFMANIFEST_MAGIC {
                break;
            }
            let len = i32::from_le_bytes(data[pos..pos + 4].try_into().unwrap()) as usize;
            pos += 4;
            if pos + len > data.len() {
                return Err(ContentDownloaderError::new(format!(
                    "Unrecognized or truncated manifest section (magic {magic:X})"
                )));
            }
            let section = &data[pos..pos + len];
            pos += len;
            match magic {
                PROTOBUF_PAYLOAD_MAGIC => {
                    payload = Some(ContentManifestPayload::parse_from_bytes(section)?);
                }
                PROTOBUF_METADATA_MAGIC => {
                    metadata = Some(ContentManifestMetadata::parse_from_bytes(section)?);
                }
                PROTOBUF_SIGNATURE_MAGIC => {
                    _signature = Some(ContentManifestSignature::parse_from_bytes(section)?);
                }
                other => {
                    return Err(ContentDownloaderError::new(format!(
                        "Unrecognized magic value {other:X} in depot manifest"
                    )));
                }
            }
        }

        let payload = payload
            .ok_or_else(|| ContentDownloaderError::new("manifest is missing the payload section"))?;

        let filenames_encrypted = metadata
            .as_ref()
            .and_then(|m| m.filenames_encrypted)
            .unwrap_or(false);

        let mut files = Vec::with_capacity(payload.mappings.len());
        for mapping in &payload.mappings {
            let file_name = if filenames_encrypted {
                let key = depot_key
                    .ok_or_else(|| ContentDownloaderError::new("manifest is encrypted but no depot key was provided"))?;
                let encoded = mapping.filename.as_deref().unwrap_or_default();
                crate::cdn_client::decrypt_filename(encoded.as_bytes(), key)?
            } else {
                mapping.filename.clone().unwrap_or_default()
            };

            let chunks = mapping
                .chunks
                .iter()
                .map(|c| ChunkData {
                    chunk_id: c.sha.clone().unwrap_or_default(),
                    checksum: c.crc.unwrap_or(0),
                    offset: c.offset.unwrap_or(0),
                    compressed_length: c.cb_compressed.unwrap_or(0),
                    uncompressed_length: c.cb_original.unwrap_or(0),
                })
                .collect();

            files.push(FileData {
                file_name,
                file_name_hash: mapping.sha_filename.clone().unwrap_or_default(),
                flags: mapping.flags.unwrap_or(0),
                total_size: mapping.size.unwrap_or(0),
                file_hash: mapping.sha_content.clone().unwrap_or_default(),
                chunks,
            });
        }

        let mut total_uncompressed_size = 0u64;
        let mut total_compressed_size = 0u64;
        for file in &files {
            for chunk in &file.chunks {
                total_uncompressed_size += chunk.uncompressed_length as u64;
                total_compressed_size += chunk.compressed_length as u64;
            }
        }

        Ok(Self {
            files,
            filenames_encrypted,
            depot_id: metadata.as_ref().and_then(|m| m.depot_id).unwrap_or(0),
            manifest_gid: metadata.as_ref().and_then(|m| m.gid_manifest).unwrap_or(0),
            creation_time_ticks: metadata
                .as_ref()
                .and_then(|m| m.creation_time)
                .map(|t| t as i64 * 10_000_000)
                .unwrap_or(0),
            total_uncompressed_size,
            total_compressed_size,
        })
    }

    /// Port of `DepotManifest.LoadFromFile` (sectioned container, not zipped).
    pub fn load_from_file(filename: &std::path::Path) -> Result<Self> {
        let data = std::fs::read(filename)?;
        Self::deserialize_sections(&data, None)
    }

    /// Port of `DepotManifest.SaveToFile` (same sectioned layout).
    pub fn save_to_file(&self, filename: &std::path::Path) -> Result<()> {
        let mut buf = Vec::new();
        let mappings = self
            .files
            .iter()
            .map(|file| {
                let chunks = file
                    .chunks
                    .iter()
                    .map(|c| {
                        steam_vent_proto::content_manifest::content_manifest_payload::file_mapping::ChunkData {
                            sha: Some(c.chunk_id.clone()),
                            crc: Some(c.checksum),
                            offset: Some(c.offset),
                            cb_original: Some(c.uncompressed_length),
                            cb_compressed: Some(c.compressed_length),
                            ..Default::default()
                        }
                    })
                    .collect();
                steam_vent_proto::content_manifest::content_manifest_payload::FileMapping {
                    filename: Some(file.file_name.clone()),
                    size: Some(file.total_size),
                    flags: Some(file.flags),
                    sha_filename: Some(file.file_name_hash.clone()),
                    sha_content: Some(file.file_hash.clone()),
                    chunks,
                    linktarget: None,
                    special_fields: Default::default(),
                }
            })
            .collect();

        let payload = ContentManifestPayload { mappings, special_fields: Default::default() };
        let metadata = ContentManifestMetadata {
            depot_id: Some(self.depot_id),
            gid_manifest: Some(self.manifest_gid),
            creation_time: Some((self.creation_time_ticks / 10_000_000) as u32),
            filenames_encrypted: Some(self.filenames_encrypted),
            cb_disk_original: Some(self.total_uncompressed_size),
            cb_disk_compressed: Some(self.total_compressed_size),
            unique_chunks: Some(1),
            crc_encrypted: None,
            crc_clear: None,
            special_fields: Default::default(),
        };

        for (magic, section) in [
            (PROTOBUF_PAYLOAD_MAGIC, payload.write_to_bytes()?),
            (PROTOBUF_METADATA_MAGIC, metadata.write_to_bytes()?),
        ] {
            buf.extend_from_slice(&magic.to_le_bytes());
            buf.extend_from_slice(&(section.len() as i32).to_le_bytes());
            buf.extend_from_slice(&section);
        }
        buf.extend_from_slice(&PROTOBUF_ENDOFMANIFEST_MAGIC.to_le_bytes());
        std::fs::write(filename, buf)?;
        Ok(())
    }
}
