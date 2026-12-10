# DepotDownloader — Rust port (core + egui/wgpu GUI)

Rust port of [SteamRE DepotDownloader](https://github.com/SteamRE/DepotDownloader)
(C#, GPL-2.0) plus a modern desktop GUI, in two crates:

```
crates/depot-downloader       core library + CLI (mirrors DepotDownloader/*.cs)
crates/depot-downloader-ui    desktop GUI (eframe/egui, wgpu renderer)
```

## Architecture mapping (C# → Rust)

| C# (DepotDownloader)            | Rust (crates/depot-downloader)      |
|---------------------------------|-------------------------------------|
| Program.cs                      | src/main.rs (clap + single-dash flag shim) |
| DownloadConfig.cs               | src/download_config.rs              |
| Steam3Session.cs                | src/steam3_session.rs (steam-vent adapter) |
| CDNClientPool.cs                | src/cdn_client_pool.rs              |
| CDN.Client (SteamKit2)          | src/cdn_client.rs (+ HttpClientFactory) |
| DepotManifest (SteamKit2)       | src/manifest.rs (+ src/zip.rs zip reader) |
| ProtoManifest.cs                | src/proto_manifest.rs               |
| DepotConfigStore.cs             | src/depot_config_store.rs           |
| AccountSettingsStore.cs         | src/account_settings_store.rs       |
| Util.cs                         | src/util.rs                         |
| PlatformUtilities.cs            | src/platform_utilities.rs           |
| Ansi.cs                         | src/ansi.rs                         |
| ContentDownloader.cs            | src/content_downloader.rs           |

The Avalonia UI (`DepotDownloaderUI/`) is ported to `crates/depot-downloader-ui`:
it keeps the original architecture — the GUI drives the CLI as a subprocess,
streams stdout/stderr, parses `xx.xx% path` progress lines and Steam Guard
prompts, and submits 2FA codes via stdin (`subprocess.rs` = the port of
`MainWindowViewModel.RunDepotDownloaderAsync`).

## Build & run

```bash
cargo build --release --workspace   # builds clean with zero warnings
./target/release/depot-downloader -app <id> [-depot <id> [-manifest <id>]] ...
./target/release/depot-downloader-ui     # GUI (wgpu backend)
```

The GUI remembers the username, app/depot IDs, install directory and options
in `~/.config/DepotDownloaderUI/settings.conf` (never the password) between
runs.

## Verified status (this workspace)

- `cargo build --workspace`: green, no debug instrumentation left.
- CLI: usage/version output mirrors `Program.cs`; single-dash C#-style flags
  (`-app`, `-depot 1 2 3`, case-insensitive) are supported via a flag shim.
- **Live-tested against real Steam (anonymous, app 740 / depot 731):**
  - CM discovery + anonymous logon.
  - PICS app info **and package info** (binary-VDF buffers, gzip/zlib/zstd
    detection — package buffers are compressed binary KeyValues, not text).
  - Depot key request via `CMsgClientGetDepotDecryptionKey` job.
  - Manifest request code via `CContentServerDirectory_GetManifestRequestCode`.
  - **Full manifest download + parse**: `/depot/{id}/manifest/{gid}/5/{code}`,
    ZIP-wrapped magic-framed protobuf sections (payload 0x71F617D0, metadata
    0x1F4812BE, signature 0x1B81B817, end 0x32C415AB), base64+AES-256-CBC
    filename decryption (2808 files / 33392 chunks parsed, `.manifest` +
    `.sha` saved, `-manifest-only` dump written).
  - **Full chunk download**: AES-256-CBC with ECB-encrypted IV prefix,
    VSZa/zstd + legacy VZip/LZMA + ZIP + raw decompression, Adler-32 verify.
    SHA-1 of a downloaded file matched the manifest hash; a 133 MB / 142-chunk
    file downloaded with a matching SHA-1.

### Authenticated download (live)

- Login works: fresh password login banks a refresh token
  (`DEPOTDOWNLOADER_SAVE_TOKEN=1`); later runs use the saved token. The GUI
  always launches the CLI with that env var, so after the first password
  login the UI works with the username alone (password field optional).
- Fixed: the account's licenses were never populated — the port now collects
  the pushed `CMsgClientLicenseList` (EMsg 780) from steam-vent's unprocessed
  queue after logon, port of `LicenseListCallback`.
- **Full real download verified**: app 2722710 / depot 2722711 (Starfield
  Creation Kit) — 1.86 GB compressed / 2.55 GB uncompressed, 1438 manifest
  entries (1353 files + 85 directory placeholders), all files on disk, SHA-1
  spot checks (incl. a 1.42 GB archive) match the manifest hashes.

### Install paths on non-Windows hosts (deliberate deviation)

Manifest file names use Windows separators (`Data\file.ext`). The C#
original's `Path.Combine` turns them into real subdirectories on Windows but
flattens everything with literal backslashes on Linux; `util::install_path`
converts separators to the host form so Linux installs get a proper tree.

### Debugging notes that cost the most time

1. The CDN 401 was a URL-shape bug: manifests are fetched from
   `depot/{id}/manifest/{gid}/5/{manifestRequestCode}` (version `5` in the
   path, request code as the *last path element*, not a query param) — plus
   the CDN auth token, when present, goes in the query **verbatim**
   (SteamKit2 `BuildCommand`).
2. PICS `buffer` fields are compressed binary VDF — a text parser hangs.
3. `steam-vent-proto` types are **rust-protobuf** (not prost): `parse_from_bytes`,
   `Option<T>` fields; the manifest `filename` is a `String` carrying base64.

## GUI status

- Desktop app verified to launch and show its window (WSLg).
- Event flow fixed: the worker's event receiver is now kept alive (it was
  dropped after the first frame, freezing the UI at "Starting… 0%").
- Progress lines are split on `\r` as well as `\n`, so the CLI's
  carriage-return progress redraws arrive live.
- Steam Guard prompts are detectable by the GUI: the CLI wraps steam-vent's
  confirmation-handler output so the prompt (`email: gmail.com`) gets a
  trailing newline and is routed to stderr; the GUI pops a centered
  "Steam Guard code required" modal with a large paste field (submit on
  Enter/button, or abort with an empty line).

## Known gaps / open items

1. Workshop (`-pubfile`/`-ugc`) and passworded branches are not implemented
   (explicitly reported as unsupported at runtime rather than failing silently).
2. QR login: **implemented** — `Authentication#BeginAuthSessionViaQR` +
   `PollAuthSessionStatus` driven over `service_method` (steam-vent has no
   built-in QR support), unicode QR rendering via `qrcode`, challenge-URL
   rotation redraw, refresh token banked, session opened with
   `Connection::access`. Verified live against Steam.
3. The GUI was run on a real display (WSLg/Hyprland): window opens cleanly,
   no wgpu errors, and a screenshot confirms the dark Steam-blue theme
   (background #16181F, cards #1B1E27, accent tones) with sidebar and cards
   painted. Interactive clicking was not automatable in this environment.
4. Anonymous sessions work for fully-public depots; authenticated `-username`
   flows (licensing checks, branch/CDN tokens) are implemented but were only
   smoke-tested (Steam Guard code consumption made repeat testing costly).

## License

GPL-2.0, same as the original (see `../LICENSE`).
