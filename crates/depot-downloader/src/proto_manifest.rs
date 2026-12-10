// This file is subject to the terms and conditions defined
// in file 'LICENSE', which is part of this source code package.

//! Port of C# `ProtoManifest` — the legacy pre-SteamKit2 manifest format
//! (`{depot}_{manifest}.bin` + `.sha`), protobuf-net field numbers preserved,
//! Deflate-wrapped protobuf payload.

use crate::error::Result;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use flate2::Compression;
use prost::Message;
use std::io::{Read, Write};

/// Port of `ProtoManifest.ChunkData`.
#[derive(Clone, PartialEq, Message)]
pub struct ChunkData {
    /// SHA-1 hash chunk id.
    #[prost(bytes, tag = "1")]
    pub chunk_id: Vec<u8>,
    /// Expected Adler32 checksum of this chunk (little-endian 4 bytes).
    #[prost(bytes, tag = "2")]
    pub checksum: Vec<u8>,
    #[prost(uint64, tag = "3")]
    pub offset: u64,
    #[prost(uint32, tag = "4")]
    pub compressed_length: u32,
    #[prost(uint32, tag = "5")]
    pub uncompressed_length: u32,
}

/// Port of `ProtoManifest.FileData`.
#[derive(Clone, PartialEq, Message)]
pub struct FileData {
    #[prost(string, tag = "1")]
    pub file_name: String,
    #[prost(message, repeated, tag = "2")]
    pub chunks: Vec<ChunkData>,
    /// EDepotFileFlag bitmask.
    #[prost(uint32, tag = "3")]
    pub flags: u32,
    #[prost(uint64, tag = "4")]
    pub total_size: u64,
    #[prost(bytes, tag = "5")]
    pub file_hash: Vec<u8>,
}

#[derive(Clone, PartialEq, Message)]
struct ProtoManifestProto {
    #[prost(message, repeated, tag = "1")]
    pub files: Vec<FileData>,
    #[prost(uint64, tag = "2")]
    pub id: u64,
    /// protobuf-net serializes DateTime as a BCL message; we keep the raw
    /// .NET ticks (100ns since 0001-01-01) to stay compatible.
    #[prost(int64, tag = "3")]
    pub creation_time_ticks: i64,
}

/// EDepotFileFlag constants (SteamKit2).
pub mod e_depot_file_flag {
    pub const USER_CONFIG: u32 = 0;
    pub const VERSIONED_USER_CONFIG: u32 = 1;
    pub const ENCRYPTED: u32 = 2;
    pub const READ_ONLY: u32 = 4;
    pub const HIDDEN: u32 = 8;
    pub const EXECUTABLE: u32 = 64;
    pub const DIRECTORY: u32 = 64;
    pub const SYMLINK: u32 = 512;
}

pub struct ProtoManifest {
    pub files: Vec<FileData>,
    pub id: u64,
    /// .NET ticks (100ns since 0001-01-01), protobuf-net compatible.
    pub creation_time_ticks: i64,
}

impl ProtoManifest {
    pub fn new(files: Vec<FileData>, id: u64, creation_time_ticks: i64) -> Self {
        Self { files, id, creation_time_ticks }
    }

    /// Port of `ProtoManifest.LoadFromFile` (deflated protobuf + SHA-1 sidecar).
    pub fn load_from_file(filename: &std::path::Path, checksum: &mut Vec<u8>) -> Result<Option<Self>> {
        if !filename.exists() {
            checksum.clear();
            return Ok(None);
        }
        let deflated = std::fs::read(filename)?;
        let mut decoder = DeflateDecoder::new(&deflated[..]);
        let mut raw = Vec::new();
        decoder.read_to_end(&mut raw)?;
        *checksum = crate::util::sha1_of(&raw);
        let proto = ProtoManifestProto::decode(&raw[..])?;
        Ok(Some(Self {
            files: proto.files,
            id: proto.id,
            creation_time_ticks: proto.creation_time_ticks,
        }))
    }

    /// Port of `ProtoManifest.SaveToFile`.
    pub fn save_to_file(&self, filename: &std::path::Path) -> Result<Vec<u8>> {
        let proto = ProtoManifestProto {
            files: self.files.clone(),
            id: self.id,
            creation_time_ticks: self.creation_time_ticks,
        };
        let mut raw = Vec::new();
        proto.encode(&mut raw)?;
        let checksum = crate::util::sha1_of(&raw);
        let file = std::fs::File::create(filename)?;
        let mut encoder = DeflateEncoder::new(file, Compression::default());
        encoder.write_all(&raw)?;
        encoder.finish()?;
        Ok(checksum)
    }

    /// Port of `ProtoManifest.ConvertToSteamManifest`.
    pub fn convert_to_steam_manifest(&self, depot_id: u32) -> crate::manifest::DepotManifest {
        use sha1::{Digest, Sha1};

        let mut uncompressed_size: u64 = 0;
        let mut compressed_size: u64 = 0;
        let mut files = Vec::with_capacity(self.files.len());

        for file in &self.files {
            let normalized = file.file_name.replace('/', "\\").to_lowercase();
            let mut hasher = Sha1::new();
            hasher.update(normalized.as_bytes());
            let file_name_hash = hasher.finalize().to_vec();

            let mut chunks = Vec::with_capacity(file.chunks.len());
            for chunk in &file.chunks {
                uncompressed_size += chunk.uncompressed_length as u64;
                compressed_size += chunk.compressed_length as u64;
                let mut checksum = [0u8; 4];
                let n = chunk.checksum.len().min(4);
                checksum[..n].copy_from_slice(&chunk.checksum[..n]);
                chunks.push(crate::manifest::ChunkData {
                    chunk_id: chunk.chunk_id.clone(),
                    checksum: u32::from_le_bytes(checksum),
                    offset: chunk.offset,
                    compressed_length: chunk.compressed_length,
                    uncompressed_length: chunk.uncompressed_length,
                });
            }

            files.push(crate::manifest::FileData {
                file_name: file.file_name.clone(),
                file_name_hash,
                flags: file.flags,
                total_size: file.total_size,
                file_hash: file.file_hash.clone(),
                chunks,
            });
        }

        crate::manifest::DepotManifest {
            files,
            filenames_encrypted: false,
            depot_id,
            manifest_gid: self.id,
            creation_time_ticks: self.creation_time_ticks,
            total_uncompressed_size: uncompressed_size,
            total_compressed_size: compressed_size,
        }
    }
}
