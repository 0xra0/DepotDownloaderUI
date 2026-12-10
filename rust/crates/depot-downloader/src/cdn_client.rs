// This file is subject to the terms and conditions defined
// in file 'LICENSE', which is part of this source code package.

//! Port of SteamKit2's `Steam.CDN.Client` / `DepotChunk` subset used by
//! DepotDownloader, verified against the SteamKit2 master sources:
//!   - manifest URL: depot/{depot}/manifest/{gid}/5/{manifestRequestCode}
//!   - manifest payload: ZIP archive, single entry, magic-sectioned protobufs
//!   - chunk URL: depot/{depot}/chunk/{sha1-hex}
//!   - chunk crypto: AES-256-CBC, IV stored ECB-encrypted at the head
//!   - compression: VSZa (zstd), VZip (lzma, legacy), ZIP, or raw
//!   - verification: Adler-32 (seed 0) of the decompressed data == checksum

use crate::error::{ContentDownloaderError, Result};
use crate::manifest::ChunkData;
use base64::Engine;
use flate2::read::ZlibDecoder;
use sha1::{Digest, Sha1};
use std::io::Read;

/// One Steam CDN server entry (SteamKit2 `CDN.Client.Server`).
#[derive(Debug, Clone, Default)]
pub struct Server {
    pub host: String,
    pub cell_id: u32,
    pub vhost: String,
    pub usages: u32,
    pub load: u32,
    pub weighted_load: u32,
    pub https_support: String,
    pub num_entries: u32,
    pub use_as_proxy: bool,
    pub type_: String,
    pub allowed_app_ids: Vec<u32>,
}

impl Server {
}

/// Non-HTTP CDN failure modes (distinguished from HTTP status codes).
#[derive(Debug, thiserror::Error)]
pub enum CdnError {
    #[error("http {0}")]
    Http(u16),
    #[error("transport: {0}")]
    Transport(String),
}

pub struct CdnClient {
    http: reqwest::Client,
}

impl CdnClient {
    pub fn new() -> Self {
        Self {
            http: crate::cdn_client::http_client_factory::create_http_client(),
        }
    }

    /// Port of SteamKit2 `CDNClient.BuildCommand`: host from `VHost`, token
    /// string used verbatim as the query.
    fn build_command(&self, server: &Server, path: &str, query: Option<&str>) -> String {
        let scheme = if server.https_support == "refuse" { "http" } else { "https" };
        let host = if server.vhost.is_empty() { &server.host } else { &server.vhost };
        match query {
            Some(q) if !q.is_empty() => format!("{scheme}://{host}/{path}?{q}"),
            _ => format!("{scheme}://{host}/{path}"),
        }
    }

    async fn get(&self, url: &str, server: &Server) -> std::result::Result<bytes::Bytes, CdnError> {
        let mut request = self.http.get(url);
        // SteamKit2 sends the request to VHost; keep Host honest when they differ.
        if !server.vhost.is_empty() && server.vhost != server.host {
            if let Ok(host) = reqwest::header::HeaderValue::from_str(&server.host) {
                request = request.header(reqwest::header::HOST, host);
            }
        }
        let response = request
            .send()
            .await
            .map_err(|e| CdnError::Transport(e.to_string()))?;
        let status = response.status();
        let body = response
            .bytes()
            .await
            .map_err(|e| CdnError::Transport(e.to_string()))?;
        if !status.is_success() {
            return Err(CdnError::Http(status.as_u16()));
        }
        Ok(body)
    }

    /// Port of `CDNClient.DownloadManifestAsync`.
    pub async fn download_manifest(
        &self,
        depot_id: u32,
        manifest_id: u64,
        manifest_request_code: u64,
        server: &Server,
        depot_key: Option<&[u8]>,
        cdn_token: Option<&str>,
    ) -> Result<crate::manifest::DepotManifest> {
        const MANIFEST_VERSION: u32 = 5;
        let path = if manifest_request_code > 0 {
            format!("depot/{depot_id}/manifest/{manifest_id}/{MANIFEST_VERSION}/{manifest_request_code}")
        } else {
            format!("depot/{depot_id}/manifest/{manifest_id}/{MANIFEST_VERSION}")
        };
        let url = self.build_command(server, &path, cdn_token);
        let body = self
            .get(&url, server)
            .await
            .map_err(|e| ContentDownloaderError::new(e.to_string()))?;

        // Port of the SteamKit2 ZipArchive step: exactly one entry.
        let entry = crate::zip::single_entry_payload(&body)
            .map_err(|e| ContentDownloaderError::new(format!("manifest zip: {e}")))?;
        crate::manifest::DepotManifest::deserialize_sections(&entry, depot_key)
    }

    /// Port of `CDNClient.DownloadDepotChunkAsync` + `DepotChunk.Process`.
    /// Returns the decompressed chunk data after depot-key decryption,
    /// decompression and Adler-32 validation.
    pub async fn download_depot_chunk(
        &self,
        depot_id: u32,
        chunk: &ChunkData,
        server: &Server,
        depot_key: &[u8],
        cdn_token: Option<&str>,
    ) -> Result<Vec<u8>> {
        let chunk_id_hex: String = chunk
            .chunk_id
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let path = format!("depot/{depot_id}/chunk/{chunk_id_hex}");
        let url = self.build_command(server, &path, cdn_token);
        let body = self
            .get(&url, server)
            .await
            .map_err(|e| ContentDownloaderError::new(e.to_string()))?;

        process_depot_chunk(&body, chunk, depot_key)
    }
}

/// Port of `DepotChunk.Process`: decrypt (CBC, encrypted IV), decompress
/// (VSZa / VZip / ZIP / raw), verify Adler-32 against the chunk checksum.
pub fn process_depot_chunk(body: &[u8], chunk: &ChunkData, depot_key: &[u8]) -> Result<Vec<u8>> {
    let decrypted = decrypt_with_prepended_encrypted_iv(body, depot_key)?;
    let data = decompress_chunk(&decrypted)?;

    // Port of `DepotChunk.AdlerHash` (Adler-32 seeded with zero, LE compare).
    let adler = adler32(&data);
    if adler != chunk.checksum {
        return Err(ContentDownloaderError::new(format!(
            "Chunk checksum mismatch (expected {:08x}, got {:08x})",
            chunk.checksum, adler
        )));
    }
    Ok(data)
}

/// AES-256: the first 16 bytes of `data` hold the IV, stored ECB-encrypted
/// with the depot key (`DecryptEcb(data[..iv], iv, None)`), the remainder is
/// CBC/PKCS7 ciphertext.
pub fn decrypt_with_prepended_encrypted_iv(data: &[u8], key: &[u8]) -> Result<Vec<u8>> {
    use aes::cipher::{BlockDecrypt, KeyInit};
    if data.len() < 32 || data.len() % 16 != 0 {
        return Err(ContentDownloaderError::new(format!(
            "chunk data too short or unaligned ({} bytes)",
            data.len()
        )));
    }
    let cipher = aes::Aes256::new_from_slice(key)
        .map_err(|_| ContentDownloaderError::new("invalid depot key length"))?;

    // Decrypt the stored IV block in place (ECB, no padding).
    let mut iv_block = aes::Block::clone_from_slice(&data[..16]);
    cipher.decrypt_block(&mut iv_block);
    let iv = iv_block;

    // Manual CBC decrypt of the remainder, chaining over the ciphertext.
    let mut out = Vec::with_capacity(data.len());
    let mut prev = iv;
    for block in data[16..].chunks_exact(16) {
        let mut cur = aes::Block::clone_from_slice(block);
        cipher.decrypt_block(&mut cur);
        for (b, p) in cur.iter_mut().zip(prev.iter()) {
            *b ^= p;
        }
        out.extend_from_slice(cur.as_slice());
        prev = aes::Block::clone_from_slice(block);
    }

    // Strip PKCS7 padding.
    if let Some(&pad) = out.last() {
        let pad = pad as usize;
        if pad > 0 && pad <= 16 && pad <= out.len() && out[out.len() - pad..].iter().all(|&b| b == pad as u8) {
            out.truncate(out.len() - pad);
        }
    }
    Ok(out)
}

/// Magic-based decompression: VSZa (VZstd), VZip (LZMA, legacy), ZIP, raw.
pub fn decompress_chunk(data: &[u8]) -> Result<Vec<u8>> {
    // VZstd: magic "VSZa" (0x615A5356 LE), header 8 (magic+crc), footer 15
    // (crc + size + unknown + "zsv").
    if data.starts_with(b"VSZa") {
        if data.len() < 8 + 15 {
            return Err(ContentDownloaderError::new("VZstd data too short"));
        }
        let payload = &data[8..data.len() - 15];
        let out = zstd::decode_all(std::io::Cursor::new(payload))
            .map_err(|e| ContentDownloaderError::new(format!("zstd chunk: {e}")))?;
        let expected_crc = u32::from_le_bytes(data[4..8].try_into().unwrap());
        if crc32fast::hash(&out) != expected_crc {
            return Err(ContentDownloaderError::new("VZstd CRC32 mismatch"));
        }
        return Ok(out);
    }
    // Legacy VZip (LZMA): "VZ" magic + version + crc/timestamp header (7
    // bytes), 5-byte LZMA properties, raw LZMA stream, 10-byte footer
    // (crc32 + decompressed size + "zv").
    if data.starts_with(b"VZ") {
        return decompress_vzip(data);
    }
    // ZIP archive (SteamKit2 ZipUtil: first entry, Crc32 verified).
    if data.starts_with(b"PK") {
        let out = crate::zip::single_entry_payload(data)
            .map_err(|e| ContentDownloaderError::new(format!("zip chunk: {e}")))?;
        return Ok(out);
    }
    // Zlib fallback.
    if data.first() == Some(&0x78) {
        let mut decoder = ZlibDecoder::new(std::io::Cursor::new(data));
        let mut out = Vec::new();
        decoder
            .read_to_end(&mut out)
            .map_err(|e| ContentDownloaderError::new(format!("zlib chunk: {e}")))?;
        return Ok(out);
    }
    Ok(data.to_vec())
}

/// Port of SteamKit2's `VZipUtil.Decompress` for the legacy LZMA container.
pub fn decompress_vzip(data: &[u8]) -> Result<Vec<u8>> {
    const HEADER_LENGTH: usize = 7;
    const PROPS_LENGTH: usize = 5;
    const FOOTER_LENGTH: usize = 10;
    if data.len() < HEADER_LENGTH + PROPS_LENGTH + FOOTER_LENGTH {
        return Err(ContentDownloaderError::new("VZip data is too short"));
    }
    if &data[..2] != b"VZ" {
        return Err(ContentDownloaderError::new("Expecting VZipHeader at start of stream"));
    }
    let footer = &data[data.len() - FOOTER_LENGTH..];
    if u16::from_le_bytes([footer[8], footer[9]]) != 0x767A {
        return Err(ContentDownloaderError::new("Expecting VZipFooter at end of stream"));
    }
    let output_crc = u32::from_le_bytes(footer[0..4].try_into().unwrap());
    let size_decompressed = i32::from_le_bytes(footer[4..8].try_into().unwrap());
    if size_decompressed < 0 {
        return Err(ContentDownloaderError::new(format!(
            "VZip decompressed size is negative (was {size_decompressed})"
        )));
    }

    // LZMA properties: 1 props byte + 4-byte dictionary size.
    let props = data[HEADER_LENGTH];
    let dict_size = u32::from_le_bytes(
        data[HEADER_LENGTH + 1..HEADER_LENGTH + PROPS_LENGTH].try_into().unwrap(),
    );
    let compressed = &data[HEADER_LENGTH + PROPS_LENGTH..data.len() - FOOTER_LENGTH];

    use lzma_rust2::LzmaReader;
    use std::io::Read;
    let mut reader = LzmaReader::new_with_props(
        std::io::Cursor::new(compressed),
        size_decompressed as u64,
        props,
        dict_size,
        None,
    )
    .map_err(|e| ContentDownloaderError::new(format!("VZip lzma: {e}")))?;
    let mut out = Vec::with_capacity(size_decompressed as usize);
    reader
        .read_to_end(&mut out)
        .map_err(|e| ContentDownloaderError::new(format!("VZip lzma: {e}")))?;
    if out.len() != size_decompressed as usize {
        return Err(ContentDownloaderError::new(format!(
            "VZip decompressed size mismatch (expected {size_decompressed}, got {})",
            out.len()
        )));
    }
    if crc32fast::hash(&out) != output_crc {
        return Err(ContentDownloaderError::new("VZip CRC32 mismatch"));
    }
    Ok(out)
}

/// Exact Adler-32 (mod 65521, zero seed) as in C# `Util.AdlerHash`.
pub fn adler32(data: &[u8]) -> u32 {
    let mut a: u32 = 0;
    let mut b: u32 = 0;
    for &c in data {
        a = (a + c as u32) % 65521;
        b = (b + a) % 65521;
    }
    a | (b << 16)
}

/// Port of `DepotManifest.DecryptFilename`: the payload filename is base64
/// text over [ECB-encrypted IV][CBC ciphertext]; depot-key decrypted, then
/// trailing NULs trimmed.
pub fn decrypt_filename(encrypted: &[u8], depot_key: &[u8]) -> Result<String> {
    // Steam line-wraps the base64 blob; strip all ASCII whitespace first.
    let compact: Vec<u8> = encrypted
        .iter()
        .copied()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(&compact)
        .map_err(|e| ContentDownloaderError::new(format!("filename base64: {e}")))?;
    let plain = decrypt_with_prepended_encrypted_iv(&decoded, depot_key)?;
    let trimmed = match plain.last() {
        Some(&0) => &plain[..plain.len() - 1],
        _ => &plain[..],
    };
    String::from_utf8(trimmed.to_vec())
        .map_err(|_| ContentDownloaderError::new("decrypted filename is not UTF-8"))
}

/// `HttpClientFactory` equivalent (kept beside the CDN client it serves).
pub mod http_client_factory {
    pub fn create_http_client() -> reqwest::Client {
        reqwest::Client::builder()
            .user_agent(concat!(
                "DepotDownloader/",
                env!("CARGO_PKG_VERSION"),
                " (compatible; rust port)"
            ))
            .build()
            .expect("failed to build http client")
    }
}

/// SHA-1 helper re-exported for the manifest layer.
pub fn sha1_of(data: &[u8]) -> Vec<u8> {
    let mut hasher = Sha1::new();
    hasher.update(data);
    hasher.finalize().to_vec()
}
