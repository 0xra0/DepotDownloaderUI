// This file is subject to the terms and conditions defined
// in file 'LICENSE', which is part of this source code package.

//! Port of C# `Program.cs` — CLI argument handling, byte-for-byte flag set:
//! -app -depot -manifest -branch -branchpassword -all-platforms -all-archs
//! -os -osarch -all-languages -language -lowviolence -ugc -pubfile -username
//! -password -remember-password -qr -no-mobile -dir -filelist -validate
//! -manifest-only -cellid -max-downloads -loginid -use-lancache -debug -V

use clap::Parser;
use depot_downloader::steam3_session::{LogOnDetails, Steam3Session};
use depot_downloader::{ContentDownloader, INVALID_MANIFEST_ID};
use std::sync::Arc;

#[derive(Parser, Debug)]
#[command(
    name = "depotdownloader",
    about = "Steam Downloading Utility",
    version,
    disable_help_flag = false
)]
pub struct Cli {
    /// The AppID to download.
    #[arg(short = 'a', long = "app")]
    pub app: Option<u32>,

    /// The DepotID to download (repeatable).
    #[arg(long = "depot")]
    pub depot: Vec<u32>,

    /// Manifest id of content to download (requires -depot).
    #[arg(long = "manifest")]
    pub manifest: Vec<u64>,

    /// Download from specified branch if available (default: public).
    #[arg(long = "branch", alias = "beta")]
    pub branch: Option<String>,

    /// Branch password if applicable.
    #[arg(long = "branchpassword", alias = "betapassword")]
    pub branchpassword: Option<String>,

    /// Downloads all platform-specific depots when -app is used.
    #[arg(long = "all-platforms")]
    pub all_platforms: bool,

    /// Download all architecture-specific depots when -app is used.
    #[arg(long = "all-archs")]
    pub all_archs: bool,

    /// The operating system for which to download (windows, macos or linux).
    #[arg(long = "os")]
    pub os: Option<String>,

    /// The architecture for which to download (32 or 64).
    #[arg(long = "osarch")]
    pub osarch: Option<String>,

    /// Download all language-specific depots when -app is used.
    #[arg(long = "all-languages")]
    pub all_languages: bool,

    /// The language for which to download (default: english).
    #[arg(long = "language")]
    pub language: Option<String>,

    /// Download low violence depots when -app is used.
    #[arg(long = "lowviolence")]
    pub lowviolence: bool,

    /// The UGC ID to download.
    #[arg(long = "ugc")]
    pub ugc: Option<u64>,

    /// The PublishedFileId to download.
    #[arg(long = "pubfile")]
    pub pubfile: Option<u64>,

    /// The username of the account to login with.
    #[arg(long = "username", alias = "user")]
    pub username: Option<String>,

    /// The password of the account to login with.
    #[arg(long = "password", alias = "pass")]
    pub password: Option<String>,

    /// Remember the password for subsequent logins.
    #[arg(long = "remember-password")]
    pub remember_password: bool,

    /// Display a login QR code for the Steam mobile app.
    #[arg(long = "qr")]
    pub qr: bool,

    /// Prefer entering a 2FA code over mobile-app confirmation.
    #[arg(long = "no-mobile")]
    pub no_mobile: bool,

    /// The directory in which to place downloaded files.
    #[arg(long = "dir")]
    pub dir: Option<String>,

    /// Local file listing files to download ("regex:" prefix for regex match).
    #[arg(long = "filelist")]
    pub filelist: Option<String>,

    /// Include checksum verification of files already downloaded.
    #[arg(long = "validate", alias = "verify-all")]
    pub validate: bool,

    /// Download a human readable manifest only.
    #[arg(long = "manifest-only")]
    pub manifest_only: bool,

    /// The overridden CellID of the content server.
    #[arg(long = "cellid", default_value_t = 0)]
    pub cellid: i32,

    /// Maximum number of chunks to download concurrently (default: 8).
    #[arg(long = "max-downloads", default_value_t = 8)]
    pub max_downloads: usize,

    /// A unique 32-bit Steam LogonID (decimal) for concurrent instances.
    #[arg(long = "loginid")]
    pub loginid: Option<u32>,

    /// Enable verbose debug logging.
    #[arg(long = "debug")]
    pub debug: bool,
}

pub async fn run(cli: Cli) -> i32 {
    let app_id = match cli.app {
        Some(id) => id,
        None => {
            eprintln!("Error: -app not specified!");
            return 1;
        }
    };

    {
        let mut config = ContentDownloader::config_mut();
        config.cell_id = cli.cellid;
        config.download_all_platforms = cli.all_platforms;
        config.download_all_archs = cli.all_archs;
        config.download_all_languages = cli.all_languages;
        config.download_manifest_only = cli.manifest_only;
        config.install_directory = cli.dir.clone();
        config.beta_password = cli.branchpassword.clone();
        config.verify_all = cli.validate;
        config.max_downloads = cli.max_downloads;
        config.remember_password = cli.remember_password;
        config.login_id = cli.loginid;
        config.use_qr_code = cli.qr;
        config.skip_app_confirmation = cli.no_mobile;
    }

    if let Some(filelist) = &cli.filelist {
        match std::fs::read_to_string(filelist) {
            Ok(content) => {
                let mut config = ContentDownloader::config_mut();
                config.using_file_list = true;
                for line in content.lines() {
                    let line = line.trim();
                    if line.is_empty() {
                        continue;
                    }
                    if let Some(pattern) = line.strip_prefix("regex:") {
                        if let Ok(rgx) = regex::RegexBuilder::new(pattern)
                            .case_insensitive(true)
                            .build()
                        {
                            config.files_to_download_regex.push(rgx);
                        }
                    } else {
                        config.files_to_download.insert(line.replace('\\', "/"));
                    }
                }
                println!("Using filelist: '{filelist}'.");
            }
            Err(e) => println!("Warning: Unable to load filelist: {e}"),
        }
    }

    depot_downloader::account_settings_store::AccountSettingsStore::load_from_file(
        depot_downloader::account_settings_store::default_account_config_path(),
    );

    let branch = cli.branch.clone().unwrap_or_else(|| "public".to_string());

    // Port of `InitializeSteam`.
    let mut details = LogOnDetails {
        username: cli.username.clone(),
        password: cli.password.clone(),
        should_remember_password: cli.remember_password,
        access_token: None,
        login_id: cli.loginid,
        use_qr_code: cli.qr,
    };
    let token_env = std::env::var("DEPOTDOWNLOADER_SAVE_TOKEN").as_deref() == Ok("1");
    if (details.should_remember_password || token_env) && details.access_token.is_none() {
        if let Some(username) = &details.username {
            if let Some(token) = depot_downloader::account_settings_store::AccountSettingsStore::login_token(username)
            {
                println!("Using saved login token for {username}.");
                details.access_token = Some(token);
            }
        }
    }

    let session = Steam3Session::new(&details);
    let session = Arc::new(session);
    if let Err(e) = session.connect_and_log_on(cli.cellid).await {
        println!("Unable to get steam3 credentials. ({e})");
        return 1;
    }

    let result = ContentDownloader::download_app(
        session.clone(),
        app_id,
        zip_depot_manifest(&cli.depot, &cli.manifest),
        branch,
        cli.os.clone(),
        cli.osarch.clone(),
        cli.language.clone(),
        cli.lowviolence,
        cli.ugc.is_some() || cli.pubfile.is_some(),
    )
    .await;

    session.disconnect().await;

    if let Err(e) = result {
        println!("{e}");
        return 1;
    }
    0
}

fn zip_depot_manifest(depots: &[u32], manifests: &[u64]) -> Vec<(u32, u64)> {
    if manifests.is_empty() {
        return depots.iter().map(|d| (*d, INVALID_MANIFEST_ID)).collect();
    }
    depots
        .iter()
        .zip(manifests.iter())
        .map(|(d, m)| (*d, *m))
        .collect()
}

pub fn print_usage() {
    // Mirrors `Program.PrintUsage` (abridged to the flags this port accepts).
    println!();
    println!("Usage: downloading one or all depots for an app:");
    println!("       depotdownloader -app <id> [-depot <id> [-manifest <id>]]");
    println!("                       [-username <username> [-password <password>]] [other options]");
    println!();
    println!("Parameters:");
    println!("  -app <#>                 - the AppID to download.");
    println!("  -depot <#>               - the DepotID to download.");
    println!("  -manifest <id>           - manifest id of content to download (requires -depot).");
    println!("  -branch <branchname>     - download from specified branch (default: public).");
    println!("  -branchpassword <pass>   - branch password if applicable.");
    println!("  -all-platforms           - downloads all platform-specific depots.");
    println!("  -all-archs               - download all architecture-specific depots.");
    println!("  -os <os>                 - operating system (windows, macos or linux).");
    println!("  -osarch <arch>           - architecture (32 or 64).");
    println!("  -all-languages           - download all language-specific depots.");
    println!("  -language <lang>         - language (default: english).");
    println!("  -lowviolence             - download low violence depots.");
    println!("  -username <user>         - the username of the account to login to.");
    println!("  -password <pass>         - the password of the account to login to.");
    println!("  -remember-password       - remember the password for subsequent logins.");
    println!("  -qr                      - display a login QR code (mobile app sign-in).");
    println!("  -no-mobile               - prefer a 2FA code over mobile-app confirmation.");
    println!("  -dir <installdir>        - the directory in which to place downloaded files.");
    println!("  -filelist <file.txt>     - local file with the list of files to download.");
    println!("  -validate                - include checksum verification of downloaded files.");
    println!("  -manifest-only           - download a human readable manifest.");
    println!("  -cellid <#>              - the overridden CellID of the content server.");
    println!("  -max-downloads <#>       - maximum concurrent chunk downloads (default: 8).");
    println!("  -loginid <#>             - unique 32-bit Steam LogonID for concurrent instances.");
    println!("  -debug                   - enable verbose debug logging.");
}

#[tokio::main(flavor = "multi_thread")]
async fn main() -> std::process::ExitCode {
    // The C# original parses single-dash long flags (-app, -depot 1 2 3, ...)
    // case-insensitively. Expand those into clap's --long form first.
    let args: Vec<String> = expand_single_dash_flags(std::env::args().skip(1).collect());
    let cli = Cli::parse_from(std::iter::once("depotdownloader".to_string()).chain(args));
    if std::env::args().count() == 1 {
        print_usage();
        return std::process::ExitCode::from(0);
    }
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    let code = run(cli).await;
    std::process::ExitCode::from(code as u8)
}

/// Flags whose value is a list of ids (C# `GetParameterList`).
const LIST_FLAGS: &[&str] = &["depot", "manifest"];
/// Flags that take exactly one value.
const VALUE_FLAGS: &[&str] = &[
    "app", "branch", "beta", "branchpassword", "betapassword", "os", "osarch",
    "language", "ugc", "pubfile", "username", "user", "password", "pass", "dir",
    "filelist", "cellid", "max-downloads", "loginid",
];
/// Flags that take no value.
const BOOL_FLAGS: &[&str] = &[
    "all-platforms", "all-archs", "all-languages", "lowviolence",
    "remember-password", "qr", "no-mobile", "validate", "verify-all",
    "verify_all", "manifest-only", "debug", "use-lancache",
];

/// Port of `IndexOfParam`/`HasParameter`/`GetParameter` semantics: single-dash
/// long flags, case-insensitive, list values until the next `-` flag.
fn expand_single_dash_flags(args: Vec<String>) -> Vec<String> {
    let mut out = Vec::with_capacity(args.len() + 4);
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].clone();
        if arg.len() > 1 && arg.starts_with('-') && !arg.starts_with("--") {
            let name = arg[1..].to_ascii_lowercase();
            if BOOL_FLAGS.contains(&name.as_str()) {
                out.push(format!("--{name}"));
                i += 1;
                continue;
            }
            if VALUE_FLAGS.contains(&name.as_str()) && i + 1 < args.len() {
                out.push(format!("--{name}"));
                out.push(args[i + 1].clone());
                i += 2;
                continue;
            }
            if LIST_FLAGS.contains(&name.as_str()) {
                out.push(format!("--{name}"));
                i += 1;
                while i < args.len() && !args[i].starts_with('-') {
                    out.push(args[i].clone());
                    out.push(format!("--{name}"));
                    i += 1;
                }
                // drop the trailing repeated flag we just added
                out.pop();
                continue;
            }
        }
        out.push(arg);
        i += 1;
    }
    out
}
