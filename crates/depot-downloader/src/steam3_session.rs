// This file is subject to the terms and conditions defined
// in file 'LICENSE', which is part of this source code package.

//! Port of C# `Steam3Session` on top of `steam-vent` 0.5 (SteamDatabase's Rust
//! Steam client protocol — the SteamKit2 equivalent).
//!
//! This module is the ONLY place that touches steam-vent; all steam-vent-proto
//! message types are used by their real names so EMsg routing stays intact:
//!   - service methods (CContentServerDirectory_*) via Connection::service_method
//!   - job messages (depot key, PICS) via Connection::job

use crate::cdn_client::Server;
use crate::error::{ContentDownloaderError, Result};
use crate::keyvalue::Node;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;

use steam_vent::connection::ConnectionTrait;

use steam_vent_proto::steammessages_clientserver_2::{
    CMsgClientGetDepotDecryptionKey, CMsgClientGetDepotDecryptionKeyResponse,
};
use steam_vent_proto::steammessages_clientserver_appinfo::{
    CMsgClientPICSProductInfoRequest, CMsgClientPICSProductInfoResponse,
};
use steam_vent_proto::steammessages_contentsystem_steamclient::{
    CContentServerDirectory_GetCDNAuthToken_Request, CContentServerDirectory_GetCDNAuthToken_Response,
    CContentServerDirectory_GetManifestRequestCode_Request,
    CContentServerDirectory_GetManifestRequestCode_Response,
    CContentServerDirectory_GetServersForSteamPipe_Request,
    CContentServerDirectory_GetServersForSteamPipe_Response,
};

/// Port of `SteamUser.LogOnDetails` (subset used by DepotDownloader).
#[derive(Debug, Clone, Default)]
pub struct LogOnDetails {
    pub username: Option<String>,
    pub password: Option<String>,
    pub should_remember_password: bool,
    pub access_token: Option<String>,
    pub login_id: Option<u32>,
    /// Port of `DownloadConfig.UseQrCode`.
    pub use_qr_code: bool,
}

/// Port of `SteamApps.LicenseListCallback.License`.
#[derive(Debug, Clone)]
pub struct License {
    pub package_id: u32,
    pub access_token: u64,
}

/// Port of `SteamContent.CDNAuthToken`.
#[derive(Debug, Clone)]
pub struct CdnAuthToken {
    pub token: String,
    pub expiration_time: u32,
}

/// A [`tokio::io::AsyncWrite`] wrapper around stdout that appends a newline
/// after each flushed chunk. steam-vent's `UserProvidedAuthConfirmationHandler`
/// prints its Steam Guard prompt (`email: gmail.com`) without a trailing
/// newline, which the GUI's line reader would never see until the process
/// exits; the injected newline makes it a complete, detectable line.
struct PromptNewlineWriter<W> {
    inner: W,
    needs_newline: bool,
}

impl<W> PromptNewlineWriter<W> {
    fn new(inner: W) -> Self {
        Self {
            inner,
            needs_newline: false,
        }
    }
}

impl<W: tokio::io::AsyncWrite + Unpin> tokio::io::AsyncWrite for PromptNewlineWriter<W> {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        self.needs_newline = true;
        std::pin::Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::task::ready!(std::pin::Pin::new(&mut self.inner).poll_flush(cx))?;
        if self.needs_newline {
            self.needs_newline = false;
            std::task::ready!(std::pin::Pin::new(&mut self.inner).poll_write(cx, b"\n"))?;
            std::task::ready!(std::pin::Pin::new(&mut self.inner).poll_flush(cx))?;
        }
        std::task::Poll::Ready(Ok(()))
    }

    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_shutdown(cx)
    }

    fn poll_write_vectored(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        bufs: &[std::io::IoSlice<'_>],
    ) -> std::task::Poll<std::io::Result<usize>> {
        self.needs_newline = true;
        std::pin::Pin::new(&mut self.inner).poll_write_vectored(cx, bufs)
    }

    fn is_write_vectored(&self) -> bool {
        self.inner.is_write_vectored()
    }
}

use steam_vent_proto::steammessages_auth_steamclient::{
    CAuthentication_BeginAuthSessionViaQR_Request, CAuthentication_BeginAuthSessionViaQR_Response,
    CAuthentication_PollAuthSessionStatus_Request, CAuthentication_PollAuthSessionStatus_Response,
};
use steam_vent_proto::steammessages_auth_steamclient::EAuthTokenPlatformType;

pub struct Steam3Session {
    logon: LogOnDetails,
    is_logged_on: RwLock<bool>,
    connection: RwLock<Option<steam_vent::Connection>>,

    pub licenses: RwLock<Option<Vec<License>>>,
    pub app_tokens: RwLock<HashMap<u32, u64>>,
    pub package_tokens: RwLock<HashMap<u32, u64>>,
    pub depot_keys: RwLock<HashMap<u32, Vec<u8>>>,
    pub cdn_auth_tokens: RwLock<HashMap<(u32, String), CdnAuthToken>>,
    pub app_info: RwLock<HashMap<u32, Node>>,
    pub package_info: RwLock<HashMap<u32, Node>>,
    pub app_beta_passwords: RwLock<HashMap<String, String>>,
}

fn err<E: std::fmt::Display>(what: &str, e: E) -> ContentDownloaderError {
    ContentDownloaderError::new(format!("{what}: {e}"))
}

impl Steam3Session {
    /// Port of the `Steam3Session` ctor.
    pub fn new(details: &LogOnDetails) -> Self {
        Self {
            logon: details.clone(),
            is_logged_on: RwLock::new(false),
            connection: RwLock::new(None),
            licenses: RwLock::new(None),
            app_tokens: RwLock::new(HashMap::new()),
            package_tokens: RwLock::new(HashMap::new()),
            depot_keys: RwLock::new(HashMap::new()),
            cdn_auth_tokens: RwLock::new(HashMap::new()),
            app_info: RwLock::new(HashMap::new()),
            package_info: RwLock::new(HashMap::new()),
            app_beta_passwords: RwLock::new(HashMap::new()),
        }
    }

    /// Port of ctor `Connect()` + `WaitForCredentials()`: discover CM servers,
    /// then log on anonymously, with a refresh token, or with credentials.
    /// Port of the C# QR login path (`BeginAuthSessionViaQRAsync` +
    /// `PollingWaitForResultAsync`): steam-vent has no built-in QR support, so
    /// the authentication service is driven directly over `service_method`.
    /// The resulting refresh token is banked, then a real session is opened
    /// with `Connection::access`.
    async fn log_on_via_qr(
        server_list: &steam_vent::ServerList,
    ) -> Result<steam_vent::Connection> {
        use std::time::Duration;

        let bootstrap = steam_vent::Connection::anonymous(server_list)
            .await
            .map_err(|e| err("anonymous logon", e))?;

        let begin: CAuthentication_BeginAuthSessionViaQR_Response = bootstrap
            .service_method(CAuthentication_BeginAuthSessionViaQR_Request {
                device_friendly_name: Some("DepotDownloader".into()),
                platform_type: Some(steam_vent_proto::protobuf::EnumOrUnknown::new(
                    EAuthTokenPlatformType::k_EAuthTokenPlatformType_SteamClient,
                )),
                website_id: Some("Client".into()),
                device_details: Default::default(),
                special_fields: Default::default(),
            })
            .await
            .map_err(|e| err("QR auth begin", e))?;

        let mut challenge_url = begin.challenge_url.clone().unwrap_or_default();
        println!("\nScan this QR code with the Steam mobile app (or open {}):", challenge_url);
        Self::print_qr(&challenge_url);

        let client_id = begin.client_id.unwrap_or_default();
        let request_id = begin.request_id.clone().unwrap_or_default();
        let interval = begin.interval.unwrap_or(10.0).clamp(1.0, 60.0) as f64;

        let (account_name, refresh_token) = loop {
            tokio::time::sleep(Duration::from_secs_f64(interval)).await;
            let poll: CAuthentication_PollAuthSessionStatus_Response = bootstrap
                .service_method(CAuthentication_PollAuthSessionStatus_Request {
                    client_id: Some(client_id),
                    request_id: Some(request_id.clone()),
                    token_to_revoke: None,
                    special_fields: Default::default(),
                })
                .await
                .map_err(|e| err("QR auth poll", e))?;

            // Steam periodically rotates the challenge URL; redraw the QR.
            if let Some(url) = &poll.new_challenge_url {
                if !url.is_empty() && url != &challenge_url {
                    challenge_url = url.clone();
                    println!("\nThe QR code has changed:");
                    Self::print_qr(&challenge_url);
                }
            }

            if let Some(token) = poll.refresh_token {
                let name = poll.account_name.unwrap_or_default();
                break (name, token);
            }
        };

        println!("Success! Next time you can login with -username {account_name} -remember-password instead of -qr.");
        crate::account_settings_store::AccountSettingsStore::set_login_token(
            &account_name,
            refresh_token.clone(),
        );
        crate::account_settings_store::AccountSettingsStore::save();

        steam_vent::Connection::access(server_list, &account_name, &refresh_token)
            .await
            .map_err(|e| err("token logon", e))
    }

    /// Renders a QR code as unicode half-blocks (port of `DisplayQrCode`).
    fn print_qr(text: &str) {
        match qrcode::QrCode::new(text.as_bytes()) {
            Ok(code) => {
                let image = code
                    .render::<qrcode::render::unicode::Dense1x2>()
                    .dark_color(qrcode::render::unicode::Dense1x2::Dark)
                    .light_color(qrcode::render::unicode::Dense1x2::Light)
                    .min_dimensions(21, 21)
                    .build();
                for line in image.lines() {
                    println!("  {line}");
                }
            }
            Err(e) => println!("(QR render failed: {e}) — open {text} in a browser instead"),
        }
    }

    /// Port of `LicenseListCallback`: Steam pushes a `CMsgClientLicenseList`
    /// right after logon; steam-vent routes unmatched messages into the
    /// unprocessed queue, so poll it briefly for the license list.
    async fn populate_licenses(&self, connection: &steam_vent::Connection) {
        use steam_vent_proto::steammessages_clientserver::CMsgClientLicenseList;
        use steam_vent_proto::protobuf::Message as _;
        use std::time::{Duration, Instant};

        let license_kind = steam_vent_proto::MsgKind::from(
            steam_vent_proto::enums_clientserver::EMsg::k_EMsgClientLicenseList,
        );
        let mut licenses = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            for msg in connection.take_unprocessed() {
                if msg.kind != license_kind {
                    continue;
                }
                match CMsgClientLicenseList::parse_from_bytes(&msg.data[..]) {
                    Ok(list) => {
                        for license in &list.licenses {
                            if let Some(package_id) = license.package_id {
                                licenses.push(License {
                                    package_id,
                                    access_token: license.access_token.unwrap_or(0) as u64,
                                });
                            }
                        }
                    }
                    Err(e) => {
                        println!("Warning: failed to parse license list: {e}");
                    }
                }
            }
            if !licenses.is_empty() || Instant::now() >= deadline {
                break;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        if licenses.is_empty() {
            println!("Warning: no license list received from Steam.");
        } else {
            println!("Got {} licenses for account!", licenses.len());
            *self.licenses.write().await = Some(licenses);
        }
    }

    pub async fn connect_and_log_on(&self, _cell_id: i32) -> Result<()> {
        print!("Connecting to Steam3...");
        let server_list = steam_vent::ServerList::discover()
            .await
            .map_err(|e| err("server discovery", e))?;
        println!(" Done!");

        let mut connection = match (&self.logon.username, &self.logon.password, &self.logon.access_token) {
            (_, _, _) if self.logon.use_qr_code && self.logon.username.is_none() => {
                print!("Logging in with QR code...");
                Self::log_on_via_qr(&server_list).await?
            }
            (None, _, _) => {
                print!("Logging anonymously into Steam3...");
                steam_vent::Connection::anonymous(&server_list)
                    .await
                    .map_err(|e| err("anonymous logon", e))?
            }
            (Some(account), _, Some(access_token)) => {
                println!("Logging '{account}' into Steam3...");
                steam_vent::Connection::access(&server_list, account, access_token)
                    .await
                    .map_err(|e| err("token logon", e))?
            }
            (Some(account), password, _) => {
                println!("Logging '{account}' into Steam3...");
                steam_vent::Connection::login(
                    &server_list,
                    account,
                    password.as_deref().unwrap_or(""),
                    steam_vent::auth::FileGuardDataStore::user_cache(),
                    // The prompt goes to stderr, where the GUI's prompt
                    // detection reads (stdout is reserved for progress lines).
                    steam_vent::auth::UserProvidedAuthConfirmationHandler::new(
                        tokio::io::stdin(),
                        PromptNewlineWriter::new(tokio::io::stderr()),
                    ),
                )
                .await
                .map_err(|e| err("logon", e))?
            }
        };

        connection.set_timeout(std::time::Duration::from_secs(30));
        self.populate_licenses(&connection).await;

        // Test hook: bank the refresh token so repeat runs skip Steam Guard.
        if std::env::var("DEPOTDOWNLOADER_SAVE_TOKEN").as_deref() == Ok("1") {
            if let (Some(username), Some(token)) = (&self.logon.username, connection.access_token()) {
                crate::account_settings_store::AccountSettingsStore::set_login_token(username, token.to_string());
                crate::account_settings_store::AccountSettingsStore::save();
            }
        }

        if let Some(username) = &self.logon.username {
            if self.logon.should_remember_password {
                if let Some(token) = connection.access_token() {
                    crate::account_settings_store::AccountSettingsStore::set_login_token(username, token.to_string());
                    crate::account_settings_store::AccountSettingsStore::save();
                }
            }
        }

        *self.connection.write().await = Some(connection);
        *self.is_logged_on.write().await = true;
        Ok(())
    }

    pub async fn disconnect(&self) {
        // steam-vent closes the socket on drop.
        *self.connection.write().await = None;
    }

    async fn conn(&self) -> tokio::sync::RwLockReadGuard<'_, Option<steam_vent::Connection>> {
        self.connection.read().await
    }

    async fn require_conn(&self) -> Result<tokio::sync::RwLockReadGuard<'_, Option<steam_vent::Connection>>> {
        Ok(self.conn().await)
    }

    /// Port of `Steam3Session.RequestDepotKey`.
    pub async fn request_depot_key(&self, depot_id: u32, app_id: u32) -> Result<()> {
        if self.depot_keys.read().await.contains_key(&depot_id) {
            return Ok(());
        }
let guard = self.require_conn().await?;
        let connection = guard
            .as_ref()
            .ok_or_else(|| ContentDownloaderError::new("not connected"))?;
        let response: CMsgClientGetDepotDecryptionKeyResponse = connection
            .job(CMsgClientGetDepotDecryptionKey {
                app_id: Some(app_id),
                depot_id: Some(depot_id),
                special_fields: Default::default(),
            })
            .await
            .map_err(|e| err("depot key", e))?;
let eresult = response.eresult.unwrap_or(-1);
        println!("Got depot key for {} result: {eresult}", depot_id);
        if eresult != 1 {
            return Ok(());
        }
        if response.depot_id != Some(depot_id) {
            return Err(ContentDownloaderError::new("Did not receive depot key for correct depot"));
        }
        self.depot_keys.write().await.insert(depot_id, response.depot_encryption_key.unwrap_or_default());
        Ok(())
    }

    /// Port of `Steam3Session.RequestCDNAuthToken` (service method form).
    pub async fn request_cdn_auth_token(&self, app_id: u32, depot_id: u32, host: &str) -> Result<()> {
        if self
            .cdn_auth_tokens
            .read()
            .await
            .contains_key(&(depot_id, host.to_string()))
        {
            return Ok(());
        }
        println!("Requesting CDN auth token for {host}");
        let guard = self.require_conn().await?;
        let connection = guard
            .as_ref()
            .ok_or_else(|| ContentDownloaderError::new("not connected"))?;
        let response: CContentServerDirectory_GetCDNAuthToken_Response = connection
            .service_method(CContentServerDirectory_GetCDNAuthToken_Request {
                depot_id: Some(depot_id),
                host_name: Some(host.to_string()),
                app_id: Some(app_id),
                special_fields: Default::default(),
            })
            .await
            .map_err(|e| err("cdn auth", e))?;
        println!("Got CDN auth token for {host} (expires {:?})", response.expiration_time);
        self.cdn_auth_tokens.write().await.insert(
            (depot_id, host.to_string()),
            CdnAuthToken {
                token: response.token.unwrap_or_default(),
                expiration_time: response.expiration_time.unwrap_or(0),
            },
        );
        Ok(())
    }

    /// Port of `Steam3Session.RequestAppInfo` (PICS product info).
    pub async fn request_app_info(&self, app_id: u32) -> Result<()> {
        if self.app_info.read().await.contains_key(&app_id) {
            return Ok(());
        }
        let access_token = self.app_tokens.read().await.get(&app_id).copied().unwrap_or(0);
        let guard = self.require_conn().await?;
        let connection = guard
            .as_ref()
            .ok_or_else(|| ContentDownloaderError::new("not connected"))?;
        let request = CMsgClientPICSProductInfoRequest {
            apps: vec![steam_vent_proto::steammessages_clientserver_appinfo::cmsg_client_picsproduct_info_request::AppInfo {
                appid: Some(app_id),
                access_token: Some(access_token),
                only_public_obsolete: None,
                special_fields: Default::default(),
            }],
            packages: vec![],
            meta_data_only: None,
            num_prev_failed: None,
            sequence_number: None,
            single_response: None,
            OBSOLETE_supports_package_tokens: None,
            special_fields: Default::default(),
        };
        // PICS product info is a multi-response job: collect until Steam says
        // the response is complete (response_pending == false).
        let responses = collect_pics_responses(connection, request).await?;

        for response in &responses {
        for app in &response.apps {
            let Some(buffer) = app.buffer.as_deref() else { continue };
            let Some(node) = kv_from_pics_buffer(buffer) else { continue };
            if let Some(appid) = app.appid {
                println!("Got AppInfo for {appid}");
                self.app_info.write().await.insert(appid, node);
            }
        }
        for unknown in &response.unknown_appids {
            println!("App {unknown} not found in PICS");
        }
        }
        Ok(())
    }

    /// Port of `Steam3Session.RequestPackageInfo`.
    pub async fn request_package_info(&self, package_ids: Vec<u32>) -> Result<()> {
        {
            let info = self.package_info.read().await;
            if package_ids.iter().all(|id| info.contains_key(id)) {
                return Ok(());
            }
        }
        let tokens = self.package_tokens.read().await.clone();
        let guard = self.require_conn().await?;
        let connection = guard
            .as_ref()
            .ok_or_else(|| ContentDownloaderError::new("not connected"))?;
        let request = CMsgClientPICSProductInfoRequest {
                apps: vec![],
                packages: package_ids
                    .iter()
                    .map(|id| steam_vent_proto::steammessages_clientserver_appinfo::cmsg_client_picsproduct_info_request::PackageInfo {
                        packageid: Some(*id),
                        access_token: tokens.get(id).copied(),
                        special_fields: Default::default(),
                    })
                    .collect(),
                meta_data_only: None,
                num_prev_failed: None,
                sequence_number: None,
                single_response: None,
            OBSOLETE_supports_package_tokens: None,
            special_fields: Default::default(),
        };
        let responses = collect_pics_responses(connection, request).await?;
        let mut info = self.package_info.write().await;
        for response in &responses {
            for package in &response.packages {
                if let (Some(pid), Some(buffer)) = (package.packageid, package.buffer.as_deref()) {
                    if let Some(node) = kv_from_pics_buffer(buffer) {
                        info.insert(pid, node);
                    }
                }
            }
        }
        Ok(())
    }

    /// Port of `SteamContent.GetServersForSteamPipe` via the content system
    /// service method.
    pub async fn get_servers_for_steam_pipe(&self) -> Result<Vec<Server>> {
        // The C# original calls GetServersForSteamPipe() with no cell id and
        // Steam returns caches matching the CM session's cell.
        let cell_id = 0u32;
        let guard = self.require_conn().await?;
        let connection = guard
            .as_ref()
            .ok_or_else(|| ContentDownloaderError::new("not connected"))?;
        let response: CContentServerDirectory_GetServersForSteamPipe_Response = connection
            .service_method(CContentServerDirectory_GetServersForSteamPipe_Request {
                cell_id: Some(cell_id),
                max_servers: None,
                ip_override: None,
                launcher_type: None,
                ipv6_public: None,
                current_connections: Vec::new(),
                special_fields: Default::default(),
            })
            .await
            .map_err(|e| err("cdn server list", e))?;

        Ok(response
            .servers
            .iter()
            .map(|s| Server {
                host: s.host.clone().unwrap_or_default(),
                cell_id: s.cell_id.unwrap_or(0).max(0) as u32,
                vhost: s.vhost.clone().unwrap_or_default(),
                usages: s.source_id.unwrap_or(0).max(0) as u32,
                load: s.load.unwrap_or(0).max(0) as u32,
                weighted_load: s.weighted_load.unwrap_or(0.0).max(0.0) as u32,
                https_support: s.https_support.clone().unwrap_or_default(),
                num_entries: s.num_entries_in_client_list.unwrap_or(1).max(1) as u32,
                use_as_proxy: s.use_as_proxy.unwrap_or(false),
                type_: s.type_.clone().unwrap_or_default(),
                allowed_app_ids: s.allowed_app_ids.clone(),
            })
            .collect())
    }

    /// Port of `SteamContent.GetManifestRequestCode` via the service method.
    pub async fn get_depot_manifest_request_code(
        &self,
        depot_id: u32,
        app_id: u32,
        manifest_id: u64,
        branch: &str,
    ) -> Result<u64> {
        let guard = self.require_conn().await?;
        let connection = guard
            .as_ref()
            .ok_or_else(|| ContentDownloaderError::new("not connected"))?;
        let response: CContentServerDirectory_GetManifestRequestCode_Response = connection
            .service_method(CContentServerDirectory_GetManifestRequestCode_Request {
                app_id: Some(app_id),
                depot_id: Some(depot_id),
                manifest_id: Some(manifest_id),
                app_branch: Some(branch.to_string()),
                branch_password_hash: None,
                special_fields: Default::default(),
            })
            .await
            .map_err(|e| err("manifest request code", e))?;
        println!(
            "Got manifest request code for depot {depot_id} from app {app_id}, manifest {manifest_id}, result: {:?}",
            response.manifest_request_code
        );
        Ok(response.manifest_request_code.unwrap_or(0))
    }

    pub fn arc(self) -> Arc<Self> {
        Arc::new(self)
    }
}


/// Turn a PICS product-info buffer into a KeyValues node: decompress by
/// magic when needed, then use binary VDF for the `0x01`-header form or text
/// VDF otherwise.
fn kv_from_pics_buffer(buffer: &[u8]) -> Option<crate::keyvalue::Node> {
    let buffer = decompress_kv_buffer(buffer);
    if buffer.first() == Some(&0x01) && buffer.len() > 5 {
        crate::keyvalue::parse_binary(&buffer)
    } else {
        crate::keyvalue::parse(&buffer)
    }
}

/// Steam PICS `buffer` fields may be gzip/zlib/zstd compressed; decompress by
/// magic before handing them to the KeyValues parser (as SteamKit2 does).
fn decompress_kv_buffer(buffer: &[u8]) -> Vec<u8> {
    use std::io::Read;
    if buffer.starts_with(&[0x1f, 0x8b]) {
        let mut decoder = flate2::read::GzDecoder::new(buffer);
        let mut out = Vec::new();
        if decoder.read_to_end(&mut out).is_ok() {
            return out;
        }
    }
    if buffer.first() == Some(&0x78) {
        let mut decoder = flate2::read::ZlibDecoder::new(buffer);
        let mut out = Vec::new();
        if decoder.read_to_end(&mut out).is_ok() {
            return out;
        }
    }
    if buffer.starts_with(&[0x28, 0xB5, 0x2F, 0xFD]) {
        if let Ok(out) = zstd::decode_all(std::io::Cursor::new(buffer)) {
            return out;
        }
    }
    buffer.to_vec()
}

/// PICS product info responses arrive as multiple job messages; collect them
/// until `response_pending` turns false (mirrors SteamKit2's callback loop).
async fn collect_pics_responses(
    connection: &steam_vent::Connection,
    request: CMsgClientPICSProductInfoRequest,
) -> Result<Vec<CMsgClientPICSProductInfoResponse>> {
    use futures_util::StreamExt;
    let mut stream = std::pin::pin!(connection.job_multi::<CMsgClientPICSProductInfoRequest, CMsgClientPICSProductInfoResponse>(request));
    let mut out = Vec::new();
    while let Some(item) = stream.next().await {
        match item {
            Ok(response) => {
                let pending = response.response_pending.unwrap_or(false);
                out.push(response);
                if !pending {
                    break;
                }
            }
            Err(e) => return Err(err("PICS product info stream", e)),
        }
    }
    Ok(out)
}
