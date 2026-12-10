// This file is subject to the terms and conditions defined
// in file 'LICENSE', which is part of this source code package.

//! Minimal ZIP reader for Steam CDN payloads (manifests and ZIP-wrapped
//! chunks): single-entry archives, stored or raw-deflate, CRC32-verified —
//! the subset SteamKit2's `ZipUtil` exercises.

use crate::error::{ContentDownloaderError, Result};
use std::io::Read;

const EOCD_SIG: u32 = 0x0605_4b50;
const CENTRAL_SIG: u32 = 0x0201_4b50;
const LOCAL_SIG: u32 = 0x0403_4b50;

fn u16le(b: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([b[off], b[off + 1]])
}

fn u32le(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

/// Extracts the first entry's decompressed payload (SteamKit2 asserts the
/// archive contains exactly one entry).
pub fn single_entry_payload(data: &[u8]) -> Result<Vec<u8>> {
    // Locate the End Of Central Directory record (scan backwards; the comment
    // can be up to 64KiB).
    if data.len() < 22 {
        return Err(ContentDownloaderError::new("zip: data too short"));
    }
    let mut eocd = None;
    let scan_start = data.len().saturating_sub(22 + 65_536);
    let mut i = data.len() - 22;
    loop {
        if u32le(data, i) == EOCD_SIG {
            eocd = Some(i);
            break;
        }
        if i == scan_start {
            break;
        }
        i -= 1;
    }
    let eocd = eocd.ok_or_else(|| ContentDownloaderError::new("zip: EOCD not found"))?;

    let entry_count = u16le(data, eocd + 10) as usize;
    let mut cd_offset = u32le(data, eocd + 16) as usize;
    if entry_count == 0 {
        return Err(ContentDownloaderError::new("zip: empty archive"));
    }

    // Parse the first central-directory entry.
    if cd_offset + 46 > data.len() || u32le(data, cd_offset) != CENTRAL_SIG {
        return Err(ContentDownloaderError::new("zip: bad central directory"));
    }
    let method = u16le(data, cd_offset + 10);
    let crc = u32le(data, cd_offset + 16);
    let compressed_size = u32le(data, cd_offset + 20) as usize;
    let local_offset = u32le(data, cd_offset + 42) as usize;
    let _ = &mut cd_offset;

    // Parse the matching local file header to find the data offset.
    if local_offset + 30 > data.len() || u32le(data, local_offset) != LOCAL_SIG {
        return Err(ContentDownloaderError::new("zip: bad local header"));
    }
    let name_len = u16le(data, local_offset + 26) as usize;
    let extra_len = u16le(data, local_offset + 28) as usize;
    let data_start = local_offset + 30 + name_len + extra_len;
    if data_start + compressed_size > data.len() {
        return Err(ContentDownloaderError::new("zip: entry overruns buffer"));
    }
    let raw = &data[data_start..data_start + compressed_size];

    let out = match method {
        0 => raw.to_vec(),
        8 => {
            let mut decoder = flate2::read::DeflateDecoder::new(std::io::Cursor::new(raw));
            let mut out = Vec::new();
            decoder
                .read_to_end(&mut out)
                .map_err(|e| ContentDownloaderError::new(format!("zip: inflate: {e}")))?;
            out
        }
        other => {
            return Err(ContentDownloaderError::new(format!(
                "zip: unsupported compression method {other}"
            )))
        }
    };

    // SteamKit2 verifies the entry CRC32 when decompressing chunk payloads.
    if crc != 0 && crc32fast::hash(&out) != crc {
        return Err(ContentDownloaderError::new("zip: CRC32 mismatch"));
    }
    Ok(out)
}
