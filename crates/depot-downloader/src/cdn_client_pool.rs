// This file is subject to the terms and conditions defined
// in file 'LICENSE', which is part of this source code package.

//! Port of C# `CDNClientPool` — a weighted pool of CDN endpoints with
//! content-server penalty tracking, requesting CDN tokens as needed.

use crate::cdn_client::{CdnClient, Server};
use crate::steam3_session::Steam3Session;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::sync::RwLock;

pub struct CdnClientPool {
    steam_session: Option<std::sync::Arc<Steam3Session>>,
    app_id: u32,
    pub cdn_client: CdnClient,
    pub proxy_server: RwLock<Option<Server>>,
    servers: RwLock<Vec<Server>>,
    next_server: AtomicUsize,
}

impl CdnClientPool {
    pub fn new(steam_session: std::sync::Arc<Steam3Session>, app_id: u32) -> Self {
        Self {
            steam_session: Some(steam_session),
            app_id,
            cdn_client: CdnClient::new(),
            proxy_server: RwLock::new(None),
            servers: RwLock::new(Vec::new()),
            next_server: AtomicUsize::new(0),
        }
    }

    /// Access to the Steam session for CDN-token handling in the downloader.
    pub fn steam_session(&self) -> Option<&std::sync::Arc<Steam3Session>> {
        self.steam_session.as_ref()
    }

    /// Port of `CDNClientPool.UpdateServerList`.
    pub async fn update_server_list(&self) -> crate::error::Result<()> {
        let Some(session) = self.steam_session.as_ref() else {
            return Err(crate::error::ContentDownloaderError::new("no steam session"));
        };
        let all_servers = session.get_servers_for_steam_pipe().await?;

        let proxy = all_servers.iter().find(|s| s.use_as_proxy).cloned();
        *self.proxy_server.write().await = proxy;

        let mut weighted: Vec<(i32, u32, &Server)> = all_servers
            .iter()
            .filter(|server| {
                let eligible_for_app =
                    server.allowed_app_ids.is_empty() || server.allowed_app_ids.contains(&self.app_id);
                eligible_for_app && (server.type_ == "SteamCache" || server.type_ == "CDN")
            })
            .map(|server| {
                let penalty = crate::account_settings_store::AccountSettingsStore::content_server_penalty(&server.host);
                (penalty, server.weighted_load, server)
            })
            .collect();

        weighted.sort_by_key(|(penalty, load, _)| (*penalty, *load));

        let mut servers = Vec::new();
        for (_, _, server) in weighted {
            for _ in 0..server.num_entries.max(1) {
                servers.push(server.clone());
            }
        }

        if servers.is_empty() {
            return Err(crate::error::ContentDownloaderError::new(
                "Failed to retrieve any download servers.",
            ));
        }

        *self.servers.write().await = servers;
        Ok(())
    }

    /// Port of `CDNClientPool.GetConnection`.
    pub async fn get_connection(&self) -> Option<Server> {
        let servers = self.servers.read().await;
        if servers.is_empty() {
            return None;
        }
        let index = self.next_server.load(Ordering::SeqCst) % servers.len();
        Some(servers[index].clone())
    }

    /// Port of `CDNClientPool.ReturnConnection` (no-op in C# too).
    pub async fn return_connection(&self, server: Option<&Server>) {
        let _ = server;
    }

    /// Port of `CDNClientPool.ReturnBrokenConnection` — advances the rotation
    /// and records a penalty for the broken server's host.
    pub async fn return_broken_connection(&self, server: Option<&Server>) {
        let Some(server) = server else { return };
        let servers = self.servers.read().await;
        if servers.is_empty() {
            return;
        }
        let current = self.next_server.load(Ordering::SeqCst) % servers.len();
        if servers[current].host == server.host {
            self.next_server.fetch_add(1, Ordering::SeqCst);
        }
        crate::account_settings_store::AccountSettingsStore::bump_content_server_penalty(&server.host);
        crate::account_settings_store::AccountSettingsStore::save();
    }
}
