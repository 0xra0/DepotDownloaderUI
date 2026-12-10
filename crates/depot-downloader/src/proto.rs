// This file is subject to the terms and conditions defined
// in file 'LICENSE', which is part of this source code package.

//! Protobuf messages from SteamKit2's SteamKit2/ProtobufGen definitions that
//! DepotDownloader consumes (SteamDatabase/Protobufs field numbers preserved,
//! so the wire format is identical to SteamKit2's).

use prost::Message;

/// `CContentServerManifest.RequestDeviceInfo`-era EMsg is not needed here;
/// these cover depot keys, CDN auth and content manifests.
#[derive(Clone, PartialEq, Message)]
pub struct CMsgClientGetDepotDecryptionKey {
    #[prost(uint32, tag = "1")]
    pub depot_id: u32,
    #[prost(uint32, tag = "2")]
    pub app_id: u32,
}

#[derive(Clone, PartialEq, Message)]
pub struct CMsgClientGetDepotDecryptionKeyResponse {
    #[prost(int32, tag = "1")]
    pub eresult: i32,
    #[prost(uint32, tag = "2")]
    pub depot_id: u32,
    #[prost(bytes, tag = "3")]
    pub depot_key: Vec<u8>,
}

#[derive(Clone, PartialEq, Message)]
pub struct CMsgClientGetCDNAuthToken {
    #[prost(uint32, tag = "1")]
    pub depot_id: u32,
    #[prost(uint32, tag = "2")]
    pub app_id: u32,
    #[prost(string, tag = "3")]
    pub host_name: String,
}

#[derive(Clone, PartialEq, Message)]
pub struct CMsgClientGetCDNAuthTokenResponse {
    #[prost(int32, tag = "1")]
    pub eresult: i32,
    #[prost(string, tag = "2")]
    pub token: String,
    #[prost(uint32, tag = "3")]
    pub expiration_time: u32,
}

#[derive(Clone, PartialEq, Message)]
pub struct CMsgClientGetCDNList {
    #[prost(uint32, repeated, tag = "1")]
    pub cell_ids: Vec<u32>,
}

#[derive(Clone, PartialEq, Message)]
pub struct CMsgClientGetCDNListResponse {
    #[prost(message, repeated, tag = "1")]
    pub hosts: Vec<CdnServer>,
}

#[derive(Clone, PartialEq, Message)]
pub struct CdnServer {
    #[prost(string, tag = "1")]
    pub host: String,
    #[prost(string, tag = "2")]
    pub vhost: String,
    #[prost(uint32, tag = "3")]
    pub usages: u32,
    #[prost(uint32, tag = "4")]
    pub load: u32,
    #[prost(uint32, tag = "5")]
    pub weighted_load: u32,
    #[prost(string, tag = "6")]
    pub https_support: String,
    #[prost(uint32, tag = "7")]
    pub num_entries: u32,
    #[prost(bool, tag = "8")]
    pub use_as_proxy: bool,
    #[prost(string, tag = "9")]
    pub type_: String,
    #[prost(uint32, repeated, tag = "10")]
    pub allowed_app_ids: Vec<u32>,
}

#[derive(Clone, PartialEq, Message)]
pub struct ContentManifestPayload {
    #[prost(message, repeated, tag = "1")]
    pub mappings: Vec<FileMapping>,
    #[prost(bool, optional, tag = "2")]
    pub filtered: Option<bool>,
}

#[derive(Clone, PartialEq, Message)]
pub struct FileMapping {
    /// Encrypted when `ContentManifestMetadata::filenames_encrypted` is set.
    #[prost(bytes, tag = "1")]
    pub filename: Vec<u8>,
    #[prost(uint64, tag = "2")]
    pub size: u64,
    #[prost(uint32, tag = "3")]
    pub flags: u32,
    #[prost(bytes, tag = "4")]
    pub sha_filename: Vec<u8>,
    #[prost(bytes, tag = "5")]
    pub sha_content: Vec<u8>,
    #[prost(message, repeated, tag = "6")]
    pub chunks: Vec<ChunkData>,
    #[prost(bool, tag = "7")]
    pub linktarget: bool,
}

#[derive(Clone, PartialEq, Message)]
pub struct ChunkData {
    /// SHA-1 of the chunk's decompressed data; doubles as the CDN URL id.
    #[prost(bytes, tag = "1")]
    pub sha: Vec<u8>,
    /// CRC32 of the chunk's decompressed data.
    #[prost(uint32, tag = "2")]
    pub crc: u32,
    #[prost(uint64, tag = "3")]
    pub offset: u64,
    #[prost(uint32, tag = "4")]
    pub compressed_length: u32,
    #[prost(uint32, tag = "5")]
    pub uncompressed_length: u32,
}

#[derive(Clone, PartialEq, Message)]
pub struct ContentManifestMetadata {
    #[prost(uint32, tag = "1")]
    pub depot_id: u32,
    #[prost(uint64, tag = "2")]
    pub gid: u64,
    #[prost(uint32, tag = "3")]
    pub creation_time: u32,
    #[prost(uint64, tag = "4")]
    pub filesize_original: u64,
    #[prost(uint64, tag = "5")]
    pub filesize_compressed: u64,
    #[prost(bool, tag = "6")]
    pub unique_chunks: bool,
    #[prost(uint32, tag = "7")]
    pub crc_encrypted: u32,
    #[prost(uint32, tag = "8")]
    pub crc_clear: u32,
    #[prost(bytes, tag = "9")]
    pub encryption_key: Vec<u8>,
}

#[derive(Clone, PartialEq, Message)]
pub struct ContentManifestSignature {
    #[prost(bytes, tag = "1")]
    pub signature: Vec<u8>,
}
