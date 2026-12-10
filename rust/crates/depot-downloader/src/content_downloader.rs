// This file is subject to the terms and conditions defined
// in file 'LICENSE', which is part of this source code package.

//! Port of C# `ContentDownloader` — the depot download orchestration:
//! app-info access checks, depot key resolution, manifest processing,
//! chunk pipeline with pre-allocation, staging dirs and verify-all.

use crate::cdn_client_pool::CdnClientPool;
use crate::download_config::DownloadConfig;
use crate::error::{ContentDownloaderError, Result};
use crate::keyvalue::Node;
use crate::manifest::{ChunkData, DepotManifest, FileData};
use crate::proto_manifest::e_depot_file_flag;
use crate::steam3_session::Steam3Session;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

pub const INVALID_APP_ID: u32 = u32::MAX;
pub const INVALID_DEPOT_ID: u32 = u32::MAX;
pub const INVALID_MANIFEST_ID: u64 = u64::MAX;
pub const DEFAULT_BRANCH: &str = "public";

const DEFAULT_DOWNLOAD_DIR: &str = "depots";
const CONFIG_DIR: &str = ".DepotDownloader";
const STAGING_DIR: &str = ".DepotDownloader/staging";

static CONFIG: std::sync::OnceLock<std::sync::RwLock<DownloadConfig>> = std::sync::OnceLock::new();

pub struct ContentDownloader;

impl ContentDownloader {
    pub fn config() -> std::sync::RwLockReadGuard<'static, DownloadConfig> {
        CONFIG
            .get_or_init(|| std::sync::RwLock::new(DownloadConfig::default()))
            .read()
            .unwrap()
    }

    pub fn config_mut() -> std::sync::RwLockWriteGuard<'static, DownloadConfig> {
        CONFIG
            .get_or_init(|| std::sync::RwLock::new(DownloadConfig::default()))
            .write()
            .unwrap()
    }

    /// Port of `ContentDownloader.DownloadAppAsync`.
    pub async fn download_app(
        steam3: Arc<Steam3Session>,
        app_id: u32,
        depot_manifest_ids: Vec<(u32, u64)>,
        branch: String,
        os: Option<String>,
        arch: Option<String>,
        language: Option<String>,
        low_violence: bool,
        is_ugc: bool,
    ) -> Result<()> {
        let config = Self::config_clone();
        let cdn_pool = Arc::new(CdnClientPool::new(steam3.clone(), app_id));

        let config_path = match config.install_directory.as_deref() {
            Some(dir) if !dir.trim().is_empty() => PathBuf::from(dir),
            _ => PathBuf::from(DEFAULT_DOWNLOAD_DIR),
        };
        let _ = std::fs::create_dir_all(config_path.join(CONFIG_DIR));

        steam3.request_app_info(app_id).await?;

        if !Self::account_has_access(&steam3, app_id, app_id).await? {
            return Err(ContentDownloaderError::new(format!(
                "App {app_id} is not available from this account."
            )));
        }

        let has_specific_depots = !depot_manifest_ids.is_empty();
        let depot_ids_expected: Vec<u32> = depot_manifest_ids.iter().map(|(d, _)| *d).collect();

        let mut depot_manifest_ids = depot_manifest_ids;

        if is_ugc {
            // UGC path resolves via workshopdepot; explicit-only in this port.
            let _ = workshop_depot(&steam3, app_id).await?;
        } else {
            println!("Using app branch: '{branch}'.");

            let mut depot_ids_found: Vec<u32> = Vec::new();
            let depots_section = Self::get_steam3_app_section(&steam3, app_id, "depots").await?;

            if let Some(depots) = &depots_section {
                for depot_section in &depots.children {
                    if depot_section.children.is_empty() {
                        continue;
                    }
                    let Ok(id) = depot_section.name.parse::<u32>() else { continue };
                    if has_specific_depots && !depot_ids_expected.contains(&id) {
                        continue;
                    }
                    if !has_specific_depots {
                        // C# semantics: `depotSection["config"]` returns Invalid
                        // when absent, and the filters are then skipped entirely.
                        if let Some(depot_config) = depot_section.child("config") {
                            if !config.download_all_platforms {
                                if let Some(oslist) = depot_config.child("oslist").and_then(|n| n.value.as_deref()) {
                                    let wanted = os.as_deref().unwrap_or(crate::util::Util::get_steam_os());
                                    if !oslist.split(',').any(|o| o == wanted) {
                                        continue;
                                    }
                                }
                            }
                            if !config.download_all_archs {
                                if let Some(depot_arch) = depot_config.child("osarch").and_then(|n| n.value.as_deref()) {
                                    if depot_arch != arch.as_deref().unwrap_or(crate::util::Util::get_steam_arch()) {
                                        continue;
                                    }
                                }
                            }
                            if !config.download_all_languages {
                                if let Some(depot_lang) = depot_config.child("language").and_then(|n| n.value.as_deref()) {
                                    if depot_lang != language.as_deref().unwrap_or("english") {
                                        continue;
                                    }
                                }
                            }
                            if !low_violence && depot_config.child("lowviolence").map(|n| n.as_boolean()) == Some(true) {
                                continue;
                            }
                        }
                    }
                    depot_ids_found.push(id);
                    if !has_specific_depots {
                        depot_manifest_ids.push((id, INVALID_MANIFEST_ID));
                    }
                }
            }

            if depot_manifest_ids.is_empty() && !has_specific_depots {
                return Err(ContentDownloaderError::new(format!(
                    "Couldn't find any depots to download for app {app_id}"
                )));
            }
            if depot_ids_found.len() < depot_ids_expected.len() {
                let missing: Vec<String> = depot_ids_expected
                    .iter()
                    .filter(|id| !depot_ids_found.contains(id))
                    .map(|id| id.to_string())
                    .collect();
                return Err(ContentDownloaderError::new(format!(
                    "Depot {} not listed for app {app_id}",
                    missing.join(", ")
                )));
            }
        }

        let mut infos = Vec::new();
        for (depot_id, manifest_id) in depot_manifest_ids {
            if let Some(info) = Self::get_depot_info(steam3.clone(), depot_id, app_id, manifest_id, &branch).await? {
                infos.push(info);
            }
        }
        println!();

        Self::download_steam3(steam3, cdn_pool, infos).await
    }

    /// Port of `GetDepotInfo`.
    async fn get_depot_info(
        steam3: Arc<Steam3Session>,
        depot_id: u32,
        app_id: u32,
        mut manifest_id: u64,
        branch: &str,
    ) -> Result<Option<DepotDownloadInfo>> {
        if app_id != INVALID_APP_ID {
            steam3.request_app_info(app_id).await?;
        }

        if !Self::account_has_access(&steam3, app_id, depot_id).await? {
            println!("Depot {depot_id} is not available from this account.");
            return Ok(None);
        }

        if manifest_id == INVALID_MANIFEST_ID {
            manifest_id = Self::get_steam3_depot_manifest(&steam3, depot_id, app_id, branch).await?;
            if manifest_id == INVALID_MANIFEST_ID && !branch.eq_ignore_ascii_case(DEFAULT_BRANCH) {
                println!(
                    "Warning: Depot {depot_id} does not have branch named \"{branch}\". Trying {DEFAULT_BRANCH} branch."
                );
                manifest_id = Self::get_steam3_depot_manifest(&steam3, depot_id, app_id, DEFAULT_BRANCH).await?;
            }
            if manifest_id == INVALID_MANIFEST_ID {
                println!("Depot {depot_id} missing public subsection or manifest section.");
                return Ok(None);
            }
        }

steam3.request_depot_key(depot_id, app_id).await?;
let depot_key = steam3.depot_keys.read().await.get(&depot_id).cloned();
        let Some(depot_key) = depot_key else {
            println!("No valid depot key for {depot_id}, unable to download.");
            return Ok(None);
        };

        let version = Self::get_steam3_app_build_number(&steam3, app_id, branch).await?;
        let install_dir = Self::create_directories(depot_id, version)
            .ok_or_else(|| ContentDownloaderError::new("Error: Unable to create install directories!"))?;

        Ok(Some(DepotDownloadInfo {
            depot_id,
            app_id,
            manifest_id,
            branch: branch.to_string(),
            install_dir,
            depot_key,
        }))
    }

    fn create_directories(depot_id: u32, depot_version: u32) -> Option<PathBuf> {
        let config = Self::config_clone();
        let install_dir = match config.install_directory.as_deref() {
            Some(dir) if !dir.trim().is_empty() => PathBuf::from(dir),
            _ => {
                let base = PathBuf::from(DEFAULT_DOWNLOAD_DIR).join(depot_id.to_string()).join(depot_version.to_string());
                base
            }
        };
        std::fs::create_dir_all(install_dir.join(CONFIG_DIR)).ok()?;
        std::fs::create_dir_all(install_dir.join(STAGING_DIR)).ok()?;
        Some(install_dir)
    }

    /// Port of `AccountHasAccess` (license-based access check).
    async fn account_has_access(steam3: &Steam3Session, app_id: u32, depot_id: u32) -> Result<bool> {
        let licenses = steam3.licenses.read().await.clone();
        let license_query: Vec<u32> = match &licenses {
            None => vec![17906], // anonymous: dedicated server sub
            Some(licenses) => {
                let mut ids: Vec<u32> = licenses.iter().map(|l| l.package_id).collect();
                ids.sort_unstable();
                ids.dedup();
                ids
            }
        };

        steam3.request_package_info(license_query.clone()).await?;

        let package_info = steam3.package_info.read().await;
        for license in &license_query {
            if let Some(package) = package_info.get(license) {
                if let Some(appids) = package.child("appids") {
                    if appids.children.iter().any(|c| c.as_unsigned_integer() == depot_id) {
                        return Ok(true);
                    }
                }
                if let Some(depotids) = package.child("depotids") {
                    if depotids.children.iter().any(|c| c.as_unsigned_integer() == depot_id) {
                        return Ok(true);
                    }
                }
            }
        }
        drop(package_info);

        if let Some(common) = Self::get_steam3_app_section(steam3, app_id, "common").await? {
            if let Some(free) = common.child("FreeToDownload") {
                if free.as_boolean() {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    /// Port of `GetSteam3AppSection`.
    async fn get_steam3_app_section(
        steam3: &Steam3Session,
        app_id: u32,
        section_key: &str,
    ) -> Result<Option<Node>> {
        let info = steam3.app_info.read().await;
        Ok(info.get(&app_id).and_then(|app| app.child(section_key)).cloned())
    }

    /// Port of `GetSteam3AppBuildNumber`.
    async fn get_steam3_app_build_number(steam3: &Steam3Session, app_id: u32, branch: &str) -> Result<u32> {
        if app_id == INVALID_APP_ID {
            return Ok(0);
        }
        let Some(depots) = Self::get_steam3_app_section(steam3, app_id, "depots").await? else {
            return Ok(0);
        };
        let branches = depots.index("branches");
        let node = branches.index(branch);
        if node.value.is_none() && node.children.is_empty() {
            return Ok(0);
        }
        let buildid = node.index("buildid");
        match buildid.value.as_deref().and_then(|v| v.parse::<u32>().ok()) {
            Some(v) => Ok(v),
            None => Ok(0),
        }
    }

    /// Port of `GetSteam3DepotManifest` (incl. depotfromapp proxy walk).
    async fn get_steam3_depot_manifest(
        steam3: &Steam3Session,
        depot_id: u32,
        app_id: u32,
        branch: &str,
    ) -> Result<u64> {
        let Some(depots) = Self::get_steam3_app_section(steam3, app_id, "depots").await? else {
            return Ok(INVALID_MANIFEST_ID);
        };
        let depot_child = depots.index(&depot_id.to_string());
        if depot_child.value.is_none() && depot_child.children.is_empty() {
            return Ok(INVALID_MANIFEST_ID);
        }

        // Shared depots: proxy through the owning app when no manifests exist.
        let has_manifests = depot_child.child("manifests").is_some();
        let has_depot_from_app = depot_child.child("depotfromapp").is_some();
        if !has_manifests && has_depot_from_app {
            let other_app_id = depot_child.index("depotfromapp").as_unsigned_integer();
            if other_app_id == app_id {
                println!("App {app_id}, Depot {depot_id} has depotfromapp of {other_app_id}!");
                return Ok(INVALID_MANIFEST_ID);
            }
            steam3.request_app_info(other_app_id).await?;
            return Box::pin(Self::get_steam3_depot_manifest(steam3, depot_id, other_app_id, branch)).await;
        }

        let manifests = depot_child.index("manifests");
        if manifests.children.is_empty() {
            return Ok(INVALID_MANIFEST_ID);
        }
        let node = manifests.index(branch).index("gid");
        if let Some(gid) = node.value.as_deref().and_then(|v| v.parse::<u64>().ok()) {
            return Ok(gid);
        }
        if branch.eq_ignore_ascii_case(DEFAULT_BRANCH) {
            return Ok(INVALID_MANIFEST_ID);
        }
        let config = Self::config_clone();
        match config.beta_password.as_deref() {
            None | Some("") => {
                println!("Branch {branch} for depot {depot_id} was not found, either it does not exist or it has a password.");
                Ok(INVALID_MANIFEST_ID)
            }
            Some(_) => {
                // Private beta sections need CheckAppBetaPassword + PICS private
                // beta; not exposed by steam-vent, so report it explicitly.
                Err(ContentDownloaderError::new(
                    "Passworded branches are not supported yet by the steam-vent backend",
                ))
            }
        }
    }

    /// Port of `DownloadSteam3Async`.
    async fn download_steam3(
        steam3: Arc<Steam3Session>,
        cdn_pool: Arc<CdnClientPool>,
        depots: Vec<DepotDownloadInfo>,
    ) -> Result<()> {
        crate::ansi::Ansi::progress(crate::ansi::ProgressState::Indeterminate);

        cdn_pool.update_server_list().await?;

        let download_counter = Arc::new(GlobalDownloadCounter::default());
        let mut depots_to_download = Vec::with_capacity(depots.len());
        let mut all_file_names_all_depots: HashSet<String> = HashSet::new();

        for depot in &depots {
            let depot_file_data = Self::process_depot_manifest_and_files(&steam3, &cdn_pool, depot, &download_counter).await?;
            if let Some(data) = depot_file_data {
                all_file_names_all_depots.extend(data.all_file_names.iter().cloned());
                depots_to_download.push(data);
            }
        }

        // De-duplicate files by path when all depots share one directory
        // (last-depot-wins, same order as C#).
        let shared_install_dir = Self::config_clone()
            .install_directory
            .as_deref()
            .map(|d| !d.trim().is_empty())
            .unwrap_or(false);
        if shared_install_dir && !depots_to_download.is_empty() {
            let mut claimed: HashSet<String> = HashSet::new();
            for data in depots_to_download.iter_mut().rev() {
                data.filtered_files.retain(|file| !claimed.contains(&file.file_name));
                claimed.extend(data.all_file_names.iter().cloned());
            }
        }

        for depot_file_data in &depots_to_download {
            Self::download_steam3_depot_files(&cdn_pool, depot_file_data, download_counter.clone(), &all_file_names_all_depots).await?;
        }

        crate::ansi::Ansi::progress(crate::ansi::ProgressState::Hidden);
        println!(
            "Total downloaded: {} bytes ({} bytes uncompressed) from {} depots",
            download_counter.total_bytes_compressed.load(Ordering::SeqCst),
            download_counter.total_bytes_uncompressed.load(Ordering::SeqCst),
            depots.len()
        );
        Ok(())
    }

    /// Port of `ProcessDepotManifestAndFiles`.
    async fn process_depot_manifest_and_files(
        steam3: &Steam3Session,
        cdn_pool: &Arc<CdnClientPool>,
        depot: &DepotDownloadInfo,
        download_counter: &Arc<GlobalDownloadCounter>,
    ) -> Result<Option<DepotFilesData>> {
        println!("Processing depot {}", depot.depot_id);

        let config_dir = depot.install_dir.join(CONFIG_DIR);
        let mut old_manifest: Option<DepotManifest> = None;
        let mut new_manifest: Option<DepotManifest> = None;

        let last_manifest_id = crate::depot_config_store::DepotConfigStore::get_installed_manifest_id(depot.depot_id)
            .unwrap_or(INVALID_MANIFEST_ID);

        // In case we have an early exit, this will force equiv of verifyall next run.
        crate::depot_config_store::DepotConfigStore::set_installed_manifest_id(depot.depot_id, INVALID_MANIFEST_ID);
        let _ = crate::depot_config_store::DepotConfigStore::save();

        if last_manifest_id != INVALID_MANIFEST_ID {
            let bad_hash_warning = last_manifest_id != depot.manifest_id;
            old_manifest = crate::util::Util::load_manifest_from_file(&config_dir, depot.depot_id, last_manifest_id, bad_hash_warning);
        }

        if last_manifest_id == depot.manifest_id {
            if let Some(old) = &old_manifest {
                new_manifest = Some(old.clone());
                println!("Already have manifest {} for depot {}.", depot.manifest_id, depot.depot_id);
            }
        }
        if new_manifest.is_none() {
            new_manifest = crate::util::Util::load_manifest_from_file(&config_dir, depot.depot_id, depot.manifest_id, true);
            if new_manifest.is_some() {
                println!("Already have manifest {} for depot {}.", depot.manifest_id, depot.depot_id);
            }
        }

        if new_manifest.is_none() {
            println!("Downloading depot {} manifest", depot.depot_id);
            let mut manifest_request_code = 0u64;
            let mut fetched: Option<DepotManifest> = None;
            let mut attempts = 0;

            while fetched.is_none() {
                let Some(connection) = cdn_pool.get_connection().await else {
                    return Err(ContentDownloaderError::new("no cdn connections"));
                };

                let cdn_token = {
                    let tokens = steam3.cdn_auth_tokens.read().await;
                    tokens.get(&(depot.depot_id, connection.host.clone())).map(|t| t.token.clone())
                };
                let has_token_entry = {
                    let tokens = steam3.cdn_auth_tokens.read().await;
                    tokens.contains_key(&(depot.depot_id, connection.host.clone()))
                };

                if manifest_request_code == 0 {
                    manifest_request_code = steam3
                        .get_depot_manifest_request_code(depot.depot_id, depot.app_id, depot.manifest_id, &depot.branch)
                        .await?;
                }

                match cdn_pool
                    .cdn_client
                    .download_manifest(
                        depot.depot_id,
                        depot.manifest_id,
                        manifest_request_code,
                        &connection,
                        Some(&depot.depot_key),
                        cdn_token.as_deref(),
                    )
                    .await
                {
                    Ok(manifest) => {
                        cdn_pool.return_connection(Some(&connection)).await;
                        fetched = Some(manifest);
                    }
                    Err(e) => {
                        let msg = e.to_string();
                        if msg.contains("http 403") && !has_token_entry {
                            steam3.request_cdn_auth_token(depot.app_id, depot.depot_id, &connection.host).await?;
                            cdn_pool.return_connection(Some(&connection)).await;
                            continue;
                        }
                        if msg.contains("http 401") || msg.contains("http 403") {
                            // Valve caches answer 401 (not just 403) when the
                            // CDN auth token is missing; try to fetch one and
                            // retry before aborting.
                            if !has_token_entry {
                                match steam3.request_cdn_auth_token(depot.app_id, depot.depot_id, &connection.host).await {
                                    Ok(()) => {
                                        cdn_pool.return_connection(Some(&connection)).await;
                                        continue;
                                    }
                                    Err(e) => println!("CDN auth token request failed: {e}"),
                                }
                            }
                            println!("Encountered {} for depot manifest {} {}. Aborting.", msg, depot.depot_id, depot.manifest_id);
                            break;
                        }
                        if msg.contains("http 404") {
                            println!("Encountered 404 for depot manifest {} {}. Aborting.", depot.depot_id, depot.manifest_id);
                            break;
                        }
                        cdn_pool.return_broken_connection(Some(&connection)).await;
                        println!("Encountered error downloading manifest for depot {} {}: {msg}", depot.depot_id, depot.manifest_id);
                        attempts += 1;
                        if attempts > 8 {
                            break;
                        }
                    }
                }
            }

            let Some(manifest) = fetched else {
                return Err(ContentDownloaderError::new(format!(
                    "Unable to download manifest {} for depot {}",
                    depot.manifest_id, depot.depot_id
                )));
            };
            crate::util::Util::save_manifest_to_file(&config_dir, &manifest);
            new_manifest = Some(manifest);
        }

        let new_manifest = new_manifest.expect("manifest fetched");

        if Self::config_clone().download_manifest_only {
            dump_manifest_to_text_file(depot, &new_manifest);
            return Ok(None);
        }

        let staging_dir = depot.install_dir.join(STAGING_DIR);
        let depot_counter = Arc::new(DepotDownloadCounter::default());
        let mut filtered_files: Vec<FileData> = new_manifest
            .files
            .iter()
            .filter(|f| test_is_file_included(&f.file_name))
            .cloned()
            .collect();
        let mut all_file_names: HashSet<String> = HashSet::with_capacity(filtered_files.len());

        let mut complete_size = 0u64;
        for file in &mut filtered_files {
            all_file_names.insert(file.file_name.clone());
            let file_final_path = crate::util::install_path(&depot.install_dir, &file.file_name);
            let file_staging_path = crate::util::install_path(&staging_dir, &file.file_name);

            if file.flags & e_depot_file_flag::DIRECTORY != 0 {
                let _ = std::fs::create_dir_all(&file_final_path);
                let _ = std::fs::create_dir_all(&file_staging_path);
            } else {
                if let Some(parent) = file_final_path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                if let Some(parent) = file_staging_path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                complete_size += file.total_size;
            }
        }
        depot_counter.complete_download_size.fetch_add(complete_size, Ordering::SeqCst);
        download_counter.complete_download_size.fetch_add(complete_size, Ordering::SeqCst);

        Ok(Some(DepotFilesData {
            depot_download_info: depot.clone(),
            depot_counter: depot_counter.clone(),
            staging_dir,
            previous_manifest: old_manifest,
            filtered_files,
            all_file_names,
        }))
    }

    /// Port of `DownloadSteam3AsyncDepotFiles` + `DownloadSteam3AsyncDepotFile`
    /// + `DownloadSteam3AsyncDepotFileChunk`, expressed as a tokio pipeline.
    async fn download_steam3_depot_files(
        cdn_pool: &Arc<CdnClientPool>,
        depot_files_data: &DepotFilesData,
        download_counter: Arc<GlobalDownloadCounter>,
        all_file_names_all_depots: &HashSet<String>,
    ) -> Result<()> {
        let depot = &depot_files_data.depot_download_info;
        println!("Downloading depot {}", depot.depot_id);

        let files: Vec<FileData> = depot_files_data
            .filtered_files
            .iter()
            .filter(|f| f.flags & e_depot_file_flag::DIRECTORY == 0)
            .cloned()
            .collect();

        let max_downloads = Self::config_clone().max_downloads.max(1);
        let semaphore = Arc::new(tokio::sync::Semaphore::new(max_downloads));
        let shared_counter = depot_files_data.depot_counter.clone();
        let mut handles = Vec::with_capacity(files.len());

        for file in files {
            let permit = semaphore.clone().acquire_owned().await.unwrap();
            let pool = cdn_pool.clone();
            let data = depot_files_data.clone();
            let counter = download_counter.clone();
            let shared = shared_counter.clone();
            handles.push(tokio::spawn(async move {
                let _permit = permit;
                if let Err(e) = download_file(pool, data, file, counter, shared).await {
                    println!("Error: {e}");
                }
            }));
        }
        for handle in handles {
            handle.await.map_err(|e| ContentDownloaderError::new(format!("join error: {e}")))?;
        }

        // Check for deleted files if updating the depot.
        if let Some(previous) = &depot_files_data.previous_manifest {
            let mut previous_filtered: HashSet<String> = previous
                .files
                .iter()
                .filter(|f| test_is_file_included(&f.file_name))
                .map(|f| f.file_name.clone())
                .collect();

            let shared_dir = Self::config_clone()
                .install_directory
                .as_deref()
                .map(|d| !d.trim().is_empty())
                .unwrap_or(false);
            if shared_dir {
                previous_filtered.retain(|name| !all_file_names_all_depots.contains(name));
            } else {
                previous_filtered.retain(|name| !depot_files_data.all_file_names.contains(name));
            }

            for existing in previous_filtered {
                let file_final_path = depot.install_dir.join(&existing);
                if !file_final_path.exists() {
                    continue;
                }
                let _ = std::fs::remove_file(&file_final_path);
                println!("Deleted {}", file_final_path.display());
            }
        }

        crate::depot_config_store::DepotConfigStore::set_installed_manifest_id(depot.depot_id, depot.manifest_id);
        let _ = crate::depot_config_store::DepotConfigStore::save();

        println!(
            "Depot {} - Downloaded {} bytes ({} bytes uncompressed)",
            depot.depot_id,
            shared_counter.depot_bytes_compressed.load(Ordering::SeqCst),
            shared_counter.depot_bytes_uncompressed.load(Ordering::SeqCst)
        );
        Ok(())
    }

    pub fn config_clone() -> DownloadConfig {
        CONFIG
            .get_or_init(|| std::sync::RwLock::new(DownloadConfig::default()))
            .read()
            .unwrap()
            .clone()
    }
}

#[derive(Clone)]
pub struct DepotDownloadInfo {
    pub depot_id: u32,
    pub app_id: u32,
    pub manifest_id: u64,
    pub branch: String,
    pub install_dir: PathBuf,
    pub depot_key: Vec<u8>,
}

#[derive(Clone)]
struct DepotFilesData {
    depot_download_info: DepotDownloadInfo,
    depot_counter: Arc<DepotDownloadCounter>,
    staging_dir: PathBuf,
    previous_manifest: Option<DepotManifest>,
    filtered_files: Vec<FileData>,
    all_file_names: HashSet<String>,
}

#[derive(Default)]
struct GlobalDownloadCounter {
    complete_download_size: AtomicU64,
    total_bytes_compressed: AtomicU64,
    total_bytes_uncompressed: AtomicU64,
}

#[derive(Default)]
struct DepotDownloadCounter {
    size_downloaded: AtomicU64,
    complete_download_size: AtomicU64,
    depot_bytes_compressed: AtomicU64,
    depot_bytes_uncompressed: AtomicU64,
}

/// Port of `TestIsFileIncluded`.
fn test_is_file_included(filename: &str) -> bool {
    let config = ContentDownloader::config_clone();
    if !config.using_file_list {
        return true;
    }
    let normalized = filename.replace('\\', "/");
    if config.files_to_download.contains(&normalized) {
        return true;
    }
    config
        .files_to_download_regex
        .iter()
        .any(|rgx| rgx.is_match(&normalized))
}

/// Port of `DownloadSteam3AsyncDepotFile` (per-file: validate, pre-allocate,
/// enqueue needed chunks) and `DownloadSteam3AsyncDepotFileChunk` (per-chunk:
/// download, decrypt, write at offset).
async fn download_file(
    cdn_pool: Arc<CdnClientPool>,
    data: DepotFilesData,
    file: FileData,
    download_counter: Arc<GlobalDownloadCounter>,
    depot_counter: Arc<DepotDownloadCounter>,
) -> Result<()> {
    let depot = &data.depot_download_info;
    let file_final_path = crate::util::install_path(&depot.install_dir, &file.file_name);

    let old_manifest_file = data
        .previous_manifest
        .as_ref()
        .and_then(|m| m.files.iter().find(|f| f.file_name == file.file_name).cloned());

    let file_did_exist = file_final_path.exists();
    let mut needed_chunks: Vec<ChunkData> = Vec::new();

    if !file_did_exist {
        println!("Pre-allocating {}", file_final_path.display());
        let new_file = std::fs::File::create(&file_final_path)
            .and_then(|f| f.set_len(file.total_size as u64).map(|_| f))
            .map_err(|e| ContentDownloaderError::new(format!("Failed to allocate file {}: {e}", file_final_path.display())))?;
        drop(new_file);
        needed_chunks = file.chunks.clone();
    } else if let Some(old_manifest_file) = &old_manifest_file {
        let hash_matches = old_manifest_file.file_hash == file.file_hash;
        let config = ContentDownloader::config_clone();
        if config.verify_all || !hash_matches {
            if config.verify_all {
                println!("Validating {}", file_final_path.display());
            }

            let mut matching_chunks: Vec<(ChunkData, ChunkData)> = Vec::new(); // (old, new)
            for chunk in &file.chunks {
                if let Some(old_chunk) = old_manifest_file
                    .chunks
                    .iter()
                    .find(|c| c.chunk_id == chunk.chunk_id)
                {
                    matching_chunks.push((old_chunk.clone(), chunk.clone()));
                } else {
                    needed_chunks.push(chunk.clone());
                }
            }
            matching_chunks.sort_by_key(|(old, _)| old.offset);

            let mut copy_chunks: Vec<(ChunkData, ChunkData)> = Vec::new();
            {
                let mut fs_old = std::fs::File::open(&file_final_path)?;
                for (old_chunk, new_chunk) in &matching_chunks {
                    std::io::Seek::seek(&mut fs_old, std::io::SeekFrom::Start(old_chunk.offset))?;
                    let adler = crate::util::Util::adler_hash_reader(&mut fs_old, old_chunk.uncompressed_length as usize);
                    if adler != old_chunk.checksum.to_le_bytes() {
                        needed_chunks.push(new_chunk.clone());
                    } else {
                        copy_chunks.push((old_chunk.clone(), new_chunk.clone()));
                    }
                }
            }

            if !hash_matches || !needed_chunks.is_empty() {
                std::fs::rename(&file_final_path, crate::util::install_path(&data.staging_dir, &file.file_name))?;
                {
                    let mut fs_old = std::fs::File::open(crate::util::install_path(&data.staging_dir, &file.file_name))?;
                    let mut fs_new = std::fs::File::create(&file_final_path)?;
                    fs_new.set_len(file.total_size)?;
                    for (old_chunk, new_chunk) in &copy_chunks {
                        std::io::Seek::seek(&mut fs_old, std::io::SeekFrom::Start(old_chunk.offset))?;
                        let mut tmp = vec![0u8; old_chunk.uncompressed_length as usize];
                        std::io::Read::read_exact(&mut fs_old, &mut tmp)?;
                        std::io::Seek::seek(&mut fs_new, std::io::SeekFrom::Start(new_chunk.offset))?;
                        std::io::Write::write_all(&mut fs_new, &tmp)?;
                    }
                }
                let _ = std::fs::remove_file(crate::util::install_path(&data.staging_dir, &file.file_name));
            }
        }
    } else {
        // No old manifest or file not in old manifest. We must validate.
        let mut fs = std::fs::OpenOptions::new().read(true).write(true).open(&file_final_path)?;
        let length = fs.metadata()?.len();
        if length != file.total_size {
            fs.set_len(file.total_size)
                .map_err(|e| ContentDownloaderError::new(format!("Failed to allocate file {}: {e}", file_final_path.display())))?;
        }
        println!("Validating {}", file_final_path.display());
        let mut ordered = file.chunks.clone();
        ordered.sort_by_key(|c| c.offset);
        needed_chunks = crate::util::Util::validate_steam3_file_checksums(&mut fs, &ordered);
    }

    if needed_chunks.is_empty() {
        depot_counter.size_downloaded.fetch_add(file.total_size, Ordering::SeqCst);
        download_counter.complete_download_size.fetch_sub(file.total_size, Ordering::SeqCst);
        println!("100.00% {}", file_final_path.display());
        return Ok(());
    }

    let size_on_disk = file.total_size
        - needed_chunks.iter().map(|c| c.uncompressed_length as u64).sum::<u64>();
    depot_counter.size_downloaded.fetch_add(size_on_disk, Ordering::SeqCst);
    download_counter.complete_download_size.fetch_sub(size_on_disk, Ordering::SeqCst);

    let executable = file.flags & e_depot_file_flag::EXECUTABLE != 0;
    let was_executable = old_manifest_file
        .as_ref()
        .map(|f| f.flags & e_depot_file_flag::EXECUTABLE != 0)
        .unwrap_or(false);
    if executable && (!file_did_exist || !was_executable) {
        crate::platform_utilities::PlatformUtilities::set_executable(
            file_final_path.to_str().unwrap_or_default(),
            true,
        );
    } else if !executable && was_executable {
        crate::platform_utilities::PlatformUtilities::set_executable(
            file_final_path.to_str().unwrap_or_default(),
            false,
        );
    }

    // Chunks are written under a per-file lock to preserve offsets.
    let file_lock = Arc::new(tokio::sync::Mutex::new(()));
    let mut chunk_handles = Vec::with_capacity(needed_chunks.len());
    for chunk in needed_chunks {
        let pool = cdn_pool.clone();
        let lock = file_lock.clone();
        let file = file.clone();
        let depot = depot.clone();
        let counter_d = depot_counter.clone();
        let counter_g = download_counter.clone();
        let path = file_final_path.clone();
        chunk_handles.push(tokio::spawn(async move {
            let _guard = lock.lock().await;
            if let Err(e) = download_chunk(pool, depot, file, chunk, counter_d, counter_g, &path).await {
                println!("Error: {e}");
            }
        }));
    }
    for handle in chunk_handles {
        handle.await.map_err(|e| ContentDownloaderError::new(format!("join error: {e}")))?;
    }

    // Port of the per-file completion print (`remainingChunks == 0`).
    let depot_complete = depot_counter.complete_download_size.load(Ordering::SeqCst);
    let depot_pct = if depot_complete == 0 {
        100.0
    } else {
        depot_counter.size_downloaded.load(Ordering::SeqCst) as f64 / depot_complete as f64 * 100.0
    };
    println!("{depot_pct:6.2}% {}", file_final_path.display());
    Ok(())
}

/// Port of `DownloadSteam3AsyncDepotFileChunk`.
async fn download_chunk(
    cdn_pool: Arc<CdnClientPool>,
    depot: DepotDownloadInfo,
    _file: FileData,
    chunk: ChunkData,
    depot_counter: Arc<DepotDownloadCounter>,
    download_counter: Arc<GlobalDownloadCounter>,
    file_final_path: &Path,
) -> Result<()> {
    let chunk_id_hex: String = chunk.chunk_id.iter().map(|b| format!("{b:02x}")).collect();
    let mut written: Option<Vec<u8>> = None;
    let mut attempts = 0;

    while written.is_none() {
        let Some(connection) = cdn_pool.get_connection().await else {
            return Err(ContentDownloaderError::new(format!(
                "Failed to find any server with chunk {chunk_id_hex} for depot {}",
                depot.depot_id
            )));
        };

        let cdn_token = {
            let tokens = steam3_session_tokens(&cdn_pool);
            tokens.get(&(depot.depot_id, connection.host.clone())).map(|t| t.token.clone())
        };

        match cdn_pool
            .cdn_client
            .download_depot_chunk(
                depot.depot_id,
                &chunk,
                &connection,
                &depot.depot_key,
                cdn_token.as_deref(),
            )
            .await
        {
            Ok(data) => {
                cdn_pool.return_connection(Some(&connection)).await;
                written = Some(data);
            }
            Err(e) => {
                let msg = e.to_string();
                if msg.contains("http 403") {
                    // 403: request a CDN auth token and retry (port of the C# flow).
                    if let Some(session) = cdn_pool.steam_session() {
                        let _ = session.request_cdn_auth_token(depot.app_id, depot.depot_id, &connection.host).await;
                    }
                    cdn_pool.return_connection(Some(&connection)).await;
                    continue;
                }
                if msg.contains("http 401") || msg.contains("http 403") {
                    println!("Encountered status for chunk {chunk_id_hex}. Aborting.");
                    break;
                }
                cdn_pool.return_broken_connection(Some(&connection)).await;
                println!("Encountered error downloading chunk {chunk_id_hex}: {msg}");
                attempts += 1;
                if attempts > 8 {
                    break;
                }
            }
        }
    }

    let Some(data) = written else {
        return Err(ContentDownloaderError::new(format!(
            "Failed to find any server with chunk {chunk_id_hex} for depot {}",
            depot.depot_id
        )));
    };

    let mut f = std::fs::OpenOptions::new().write(true).open(file_final_path)?;
    std::io::Seek::seek(&mut f, std::io::SeekFrom::Start(chunk.offset))?;
    std::io::Write::write_all(&mut f, &data)?;

    depot_counter.size_downloaded.fetch_add(chunk.uncompressed_length as u64, Ordering::SeqCst);
    depot_counter.depot_bytes_compressed.fetch_add(chunk.compressed_length as u64, Ordering::SeqCst);
    depot_counter.depot_bytes_uncompressed.fetch_add(chunk.uncompressed_length as u64, Ordering::SeqCst);
    download_counter.total_bytes_compressed.fetch_add(chunk.compressed_length as u64, Ordering::SeqCst);
    download_counter.total_bytes_uncompressed.fetch_add(chunk.uncompressed_length as u64, Ordering::SeqCst);

    // Port of `Ansi.Progress(totalBytesUncompressed, completeDownloadSize)` —
    // emitted after every chunk so the GUI progress bar moves in real time.
    crate::ansi::Ansi::progress_bytes(
        download_counter.total_bytes_uncompressed.load(Ordering::SeqCst),
        download_counter.complete_download_size.load(Ordering::SeqCst),
    );
    Ok(())
}

/// Session accessor for token lookups; `None` only if the pool lost its
/// session, which cannot happen after `update_server_list`.
fn steam3_session_tokens(pool: &Arc<CdnClientPool>) -> std::collections::HashMap<(u32, String), crate::steam3_session::CdnAuthToken> {
    pool.steam_session()
        .and_then(|s| s.cdn_auth_tokens.try_read().ok().map(|t| t.clone()))
        .unwrap_or_default()
}

/// Port of `DumpManifestToTextFile`.
fn dump_manifest_to_text_file(depot: &DepotDownloadInfo, manifest: &DepotManifest) {
    let txt_manifest = depot
        .install_dir
        .join(format!("manifest_{}_{}.txt", depot.depot_id, depot.manifest_id));
    let Ok(sw) = std::fs::File::create(&txt_manifest) else { return };
    let mut sw = std::io::BufWriter::new(sw);
    use std::io::Write;

    let mut unique_chunks: HashSet<Vec<u8>> = HashSet::new();
    for file in &manifest.files {
        for chunk in &file.chunks {
            unique_chunks.insert(chunk.chunk_id.clone());
        }
    }

    let _ = writeln!(sw, "Content Manifest for Depot {} ", depot.depot_id);
    let _ = writeln!(sw);
    let _ = writeln!(sw, "Manifest ID / date     : {} / {} ", depot.manifest_id, manifest.creation_time_ticks);
    let _ = writeln!(sw, "Total number of files  : {} ", manifest.files.len());
    let _ = writeln!(sw, "Total number of chunks : {} ", unique_chunks.len());
    let _ = writeln!(sw, "Total bytes on disk    : {} ", manifest.total_uncompressed_size);
    let _ = writeln!(sw, "Total bytes compressed : {} ", manifest.total_compressed_size);
    let _ = writeln!(sw);
    let _ = writeln!(sw, "          Size Chunks File SHA                                 Flags Name");

    for file in &manifest.files {
        let sha1_hash: String = file.file_hash.iter().map(|b| format!("{b:02x}")).collect();
        let _ = writeln!(
            sw,
            "{:>14} {:>6} {sha1_hash} {:>5x} {}",
            file.total_size, file.chunks.len(), file.flags, file.file_name
        );
    }
}

/// Port of `GetSteam3DepotManifest` for UGC paths (workshopdepot resolution).
async fn workshop_depot(_steam3: &Steam3Session, _app_id: u32) -> Result<Option<Node>> {
    Ok(None)
}
