# DepotDownloaderUI — Rust

A modern desktop GUI and CLI for downloading Steam depot content, **without installing the Steam client** — a full Rust port of [SteamRE DepotDownloader](https://github.com/SteamRE/DepotDownloader) (C#, GPL-2.0, file-for-file mapping).

![Screenshot](docs_screenshot.png)

Built with **egui + wgpu** (via eframe). Two crates:

```
crates/depot-downloader       core library + CLI (mirrors DepotDownloader/*.cs)
crates/depot-downloader-ui    desktop GUI (drives the CLI as a subprocess)
```

## Features

- **Login** — anonymous, username/password, saved refresh token (no password after the first login), or **QR code** scanned with the Steam mobile app
- **Downloads** — app/depot selection, branch, OS/architecture, filelist filtering, resumable staged writes, parallel chunk downloads
- **Validation** — every chunk is Adler-32 verified in flight; `-validate` re-checks existing files against manifest SHA-1s
- **Live progress** — per-chunk percentage streamed from the CLI into the GUI progress bar
- **Steam Guard** — email code modal in the GUI, or scan the QR printed by the CLI

## Build & run

```bash
cargo build --release --workspace
./target/release/depot-downloader -app <id> [-depot <id> [-manifest <id>]] [-dir <path>]
./target/release/depot-downloader-ui          # GUI
```

Prebuilt Linux binaries: see [Releases](https://github.com/0xra0/DepotDownloaderUI/releases).

## How the port stays faithful

Every C# source file has a named Rust counterpart (`Program.cs` → `main.rs`, `Steam3Session.cs` → `steam3_session.rs`, …), and wire-format details were taken from the SteamKit2/SteamDatabase sources rather than guessed:

- Manifests are ZIP-wrapped, magic-framed protobuf sections (`0x71F617D0` payload / `0x1F4812BE` metadata / `0x1B81B817` signature / `0x32C415AB` end)
- Filenames decrypt from base64 → AES-256-CBC with an ECB-encrypted IV prefix
- Chunks decrypt the same way, then decompress via VSZa/zstd, legacy VZip/LZMA, ZIP, or raw, and verify with Adler-32 (seed 0)
- PICS buffers are compressed **binary VDF** (a text parser silently hangs)
- The license list arrives as a pushed `CMsgClientLicenseList` (EMsg 780)

See [ARCHITECTURE.md](RUST_README.md) for the full C# → Rust file mapping, verified-status notes, and debugging notes.

## Download example

```bash
# download depot 2722711 of app 2722710 into ~/Downloads (validated)
./depot-downloader -app 2722710 -depot 2722711 -dir ~/Downloads -validate
```

## Known limitations

- Workshop content (`-pubfile` / `-ugc`) is not implemented yet
- Passworded branches are reported as unsupported rather than failing silently
- The GUI is Linux-first; Windows builds compile but are not shipped yet

## License

GPL-2.0, same as the original (see [LICENSE](LICENSE)).
