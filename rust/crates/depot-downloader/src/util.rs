// This file is subject to the terms and conditions defined
// in file 'LICENSE', which is part of this source code package.

use crate::error::{ContentDownloaderError, Result};
use aes::cipher::{block_padding::Pkcs7, BlockDecryptMut, KeyInit};
use sha1::{Digest, Sha1};
use std::io::{Read, Seek, SeekFrom};

/// Port of C# `Util`.
pub struct Util;

/// Free-function wrappers matching the C# `Util` static-call style.
/// Joins a manifest file name onto an install directory. Manifest names use
/// Windows separators (`Data\file.ext`); on non-Windows hosts a literal
/// backslash would flatten every file into the install root, so separators
/// are converted to the host form. (Deliberate deviation from the C# port's
/// `Path.Combine`, which only behaves this way on Windows.)
pub fn install_path(base: &std::path::Path, file_name: &str) -> std::path::PathBuf {
    base.join(file_name.replace('\\', std::path::MAIN_SEPARATOR_STR))
}

pub fn sha1_of(data: &[u8]) -> Vec<u8> {
    Util::sha1_of(data)
}

pub fn symmetric_decrypt_ecb(input: &[u8], key: &[u8]) -> Result<Vec<u8>> {
    Util::symmetric_decrypt_ecb(input, key)
}

impl Util {
    /// Port of `Util.GetSteamOS`.
    pub fn get_steam_os() -> &'static str {
        match std::env::consts::OS {
            "windows" => "windows",
            "macos" => "macos",
            "linux" | "freebsd" => "linux", // freebsd: steam client doesn't exist yet
            _ => "unknown",
        }
    }

    /// Port of `Util.GetSteamArch`.
    pub fn get_steam_arch() -> &'static str {
        if cfg!(target_pointer_width = "64") { "64" } else { "32" }
    }

    /// Port of `Util.ValidateSteam3FileChecksums`: returns chunks whose stored
    /// region of the file does not match the expected Adler32 checksum.
    pub fn validate_steam3_file_checksums(
        fs: &mut std::fs::File,
        chunkdata: &[crate::manifest::ChunkData],
    ) -> Vec<crate::manifest::ChunkData> {
        let mut needed = Vec::new();
        for data in chunkdata {
            if fs.seek(SeekFrom::Start(data.offset)).is_err() {
                needed.push(data.clone());
                continue;
            }
            let adler = Self::adler_hash_reader(fs, data.uncompressed_length as usize);
            if adler != data.checksum.to_le_bytes() {
                needed.push(data.clone());
            }
        }
        needed
    }

    /// Port of `Util.AdlerHash` over a stream: Adler-32 in the exact
    /// modulo-65521 form the C# code implements, returned little-endian.
    pub fn adler_hash_reader<R: Read>(reader: &mut R, length: usize) -> [u8; 4] {
        let mut a: u32 = 0;
        let mut b: u32 = 0;
        let mut buf = [0u8; 8192];
        let mut remaining = length;
        while remaining > 0 {
            let want = remaining.min(buf.len());
            let n = reader.read(&mut buf[..want]).unwrap_or(0);
            if n == 0 {
                break;
            }
            for &c in &buf[..n] {
                a = (a + c as u32) % 65521;
                b = (b + a) % 65521;
            }
            remaining -= n;
        }
        (a | (b << 16)).to_le_bytes()
    }

    /// Port of `Util.FileSHAHash`.
    pub fn file_sha_hash(filename: &str) -> Result<Vec<u8>> {
        let data = std::fs::read(filename)?;
        Ok(Self::sha1_of(&data))
    }

    /// SHA-1 helper used across the manifest layer.
    pub fn sha1_of(data: &[u8]) -> Vec<u8> {
        { let mut h = Sha1::new(); h.update(data); h.finalize().to_vec() }
    }

    /// Port of `Util.DecodeHexString`.
    pub fn decode_hex_string(hex: Option<&str>) -> Option<Vec<u8>> {
        hex.and_then(|h| {
            h.as_bytes()
                .chunks(2)
                .map(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok())
                .collect::<Option<Vec<u8>>>()
        })
    }

    /// Port of `Util.SymmetricDecryptECB`: AES/ECB/PKCS7.
    pub fn symmetric_decrypt_ecb(input: &[u8], key: &[u8]) -> Result<Vec<u8>> {
        let cipher = ecb::Decryptor::<aes::Aes256>::new_from_slice(key)
            .map_err(|_| ContentDownloaderError::new("invalid depot key length"))?;
        let mut buf = input.to_vec();
        cipher
            .decrypt_padded_mut::<Pkcs7>(&mut buf)
            .map(|d| d.to_vec())
            .map_err(|_| ContentDownloaderError::new("AES/ECB/PKCS7 decryption failed"))
    }

    /// Port of `Util.LoadManifestFromFile` (Steam format first, then legacy).
    pub fn load_manifest_from_file(
        directory: &std::path::Path,
        depot_id: u32,
        manifest_id: u64,
        bad_hash_warning: bool,
    ) -> Option<crate::manifest::DepotManifest> {
        let filename = directory.join(format!("{depot_id}_{manifest_id}.manifest"));
        if filename.exists() {
            let expected_checksum = std::fs::read(filename.with_extension("manifest.sha")).ok();
            let current_checksum = Self::file_sha_hash(filename.to_str()?).ok()?;
            if expected_checksum.as_deref() == Some(current_checksum.as_slice()) {
                return crate::manifest::DepotManifest::load_from_file(&filename).ok();
            } else if bad_hash_warning {
                println!("Manifest {manifest_id} on disk did not match the expected checksum.");
            }
        }

        // Try converting legacy manifest format.
        let filename = directory.join(format!("{depot_id}_{manifest_id}.bin"));
        if filename.exists() {
            let expected_checksum = std::fs::read(filename.with_extension("bin.sha")).ok();
            let mut current_checksum = Vec::new();
            let old_manifest = crate::proto_manifest::ProtoManifest::load_from_file(&filename, &mut current_checksum).ok().flatten();
            if let Some(old) = old_manifest {
                let hash_ok = match &expected_checksum {
                    None => true,
                    Some(expected) => expected == current_checksum.as_slice(),
                };
                if hash_ok {
                    return Some(old.convert_to_steam_manifest(depot_id));
                }
                if bad_hash_warning {
                    println!("Manifest {manifest_id} on disk did not match the expected checksum.");
                }
            }
        }
        None
    }

    /// Port of `Util.SaveManifestToFile`.
    pub fn save_manifest_to_file(
        directory: &std::path::Path,
        manifest: &crate::manifest::DepotManifest,
    ) -> bool {
        let filename = directory.join(format!(
            "{}_{}.manifest",
            manifest.depot_id, manifest.manifest_gid
        ));
        match manifest.save_to_file(&filename) {
            Ok(()) => {
                let Some(path_str) = filename.to_str() else { return false };
                match Self::file_sha_hash(path_str) {
                    Ok(sha) => std::fs::write(filename.with_extension("manifest.sha"), sha).is_ok(),
                    Err(_) => false,
                }
            }
            Err(_) => false,
        }
    }
}
