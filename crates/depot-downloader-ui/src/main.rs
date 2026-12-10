// This file is subject to the terms and conditions defined
// in file 'LICENSE', which is part of this source code package.

//! Port of C# `DepotDownloaderUI` (Avalonia) to eframe/egui with the wgpu
//! renderer. The UI keeps the original architecture: it drives the
//! `depot-downloader` CLI as a subprocess, streams stdout/stderr, parses
//! "xx.xx% path" progress lines and Steam Guard prompts, and submits 2FA
//! codes via stdin — exactly like `MainWindowViewModel.cs`.

mod app;
mod subprocess;
mod theme;
mod view_model;

use eframe::egui;

fn main() -> eframe::Result {
    // Startup failures (missing display, wgpu/driver problems) must never be
    // silent: write them next to the executable so a double-click launch is
    // diagnosable too.
    let log_result = |result: eframe::Result| {
        if let Err(err) = &result {
            let msg = format!("DepotDownloader UI failed to start: {err:?}\n");
            eprint!("{msg}");
            let exe_dir = std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(|d| d.to_path_buf()));
            let log_path = exe_dir
                .unwrap_or_else(std::env::temp_dir)
                .join("depot-downloader-ui.log");
            let _ = std::fs::write(&log_path, &msg);
            eprintln!("(details written to {})", log_path.display());
        }
        result
    };

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("DepotDownloader")
            .with_inner_size([1180.0, 780.0])
            .with_min_inner_size([780.0, 520.0])
            .with_maximized(true),
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };

    log_result(eframe::run_native(
        "DepotDownloaderUI",
        options,
        Box::new(|cc| {
            theme::apply(&cc.egui_ctx);
            Ok(Box::new(app::DepotDownloaderApp::new()))
            }),
        ),
    )
}
