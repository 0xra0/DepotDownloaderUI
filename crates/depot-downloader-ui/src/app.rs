// This file is subject to the terms and conditions defined
// in file 'LICENSE', which is part of this source code package.

//! Main window: sidebar navigation + Download / Settings / Log views.
//! Faithful port of the Avalonia `MainWindow.axaml` layout as egui.

use crate::subprocess::{self, DownloadHandle, WorkerEvent};
use crate::theme;
use crate::view_model::{RunState, Tab, ViewModel};
use eframe::egui;
use std::sync::mpsc::{Receiver, Sender};

pub struct DepotDownloaderApp {
    vm: ViewModel,
    rx: Option<Receiver<WorkerEvent>>,
    handle: Option<DownloadHandle>,
    tx: Option<Sender<WorkerEvent>>,
    picker_rx: Option<Receiver<Option<String>>>,
}

impl DepotDownloaderApp {
    pub fn new() -> Self {
        let mut vm = ViewModel::new();
        vm.status_text = "Ready.".into();
        vm.load_settings();
        Self { vm, rx: None, handle: None, tx: None, picker_rx: None }
    }

    fn start_download(&mut self) {
        if self.vm.app_id.trim().is_empty() {
            self.vm.append_log("Error: App ID is required.", true);
            self.vm.has_error = true;
            return;
        }
        let Some(exe) = subprocess::find_depot_downloader_exe() else {
            self.vm.append_log("Error: DepotDownloader executable not found. Build the CLI project first.", true);
            self.vm.has_error = true;
            self.vm.progress_text = "Error".into();
            return;
        };
        self.vm.save_settings();
        let args = subprocess::build_args(&self.vm);
        self.vm.append_log(format!("$ {} {args}", exe.file_name().unwrap_or_default().to_string_lossy()), false);
        self.vm.append_log("", false);

        let (tx, rx) = std::sync::mpsc::channel();
        match subprocess::spawn(&exe, &args, tx.clone()) {
            Ok(handle) => {
                self.handle = Some(handle);
                self.rx = Some(rx);
                self.tx = Some(tx);
                self.vm.is_downloading = true;
                self.vm.has_error = false;
                self.vm.run_state = RunState::Downloading;
                self.vm.progress = 0.0;
                self.vm.progress_text = "Starting…".into();
                self.vm.log_lines.clear();
            }
            Err(e) => {
                self.vm.append_log(e, true);
                self.vm.has_error = true;
            }
        }
    }

    fn cancel_download(&mut self) {
        if let Some(handle) = &self.handle {
            handle.cancel();
        }
        self.vm.run_state = RunState::Cancelled;
        self.vm.progress_text = "Cancelling…".into();
        self.vm.status_text = "Download cancelled by user.".into();
    }

    fn submit_two_factor(&mut self) {
        if let Some(handle) = &self.handle {
            let code = self.vm.two_factor_code.trim().to_string();
            if code.is_empty() {
                return;
            }
            handle.submit_two_factor(&code);
            self.vm.append_log("> [2FA code submitted]", false);
        }
        self.vm.two_factor_code.clear();
        self.vm.is_two_factor_visible = false;
    }

    fn browse_directory(&mut self) {
        let (tx, rx) = std::sync::mpsc::channel();
        self.picker_rx = Some(rx);
        let seed = self.vm.install_dir.clone();
        std::thread::spawn(move || {
            // rfd blocking dialogs must not run on the UI thread (see rfd docs:
            // macOS async dialogs need NSApplication; blocking-from-thread is
            // the supported pattern for immediate-mode GUIs).
            let picked = rfd::FileDialog::new()
                .set_title("Select install directory")
                .set_directory(if seed.is_empty() { "." } else { &seed })
                .pick_folder()
                .map(|p| p.to_string_lossy().into_owned());
            let _ = tx.send(picked);
        });
    }

    fn poll_events(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.picker_rx {
            if let Ok(Some(dir)) = rx.try_recv() {
                self.vm.install_dir = dir;
                self.picker_rx = None;
            }
        }
        // Collect events in one pass (borrow of self.rx ends immediately),
        // then process — never `take()` the receiver, which would disconnect
        // every future worker event.
        let events: Vec<WorkerEvent> = match &self.rx {
            Some(rx) => rx.try_iter().collect(),
            None => return,
        };
        let mut repaint = false;
        for event in events {
            repaint = true;
            match event {
                WorkerEvent::Line(line) => {
                    // Surface the auth path in the status line: the CLI prints
                    // this before logging in when a saved refresh token is used.
                    if line.text.starts_with("Using saved login token") {
                        self.vm.status_text =
                            "Logged in with saved token — no password needed.".into();
                    }
                    self.vm.append_log(line.text, line.is_error);
                }
                WorkerEvent::Progress(pct, path) => {
                    self.vm.progress = pct;
                    self.vm.progress_text = format!("{pct:.2}%  {path}");
                }
                WorkerEvent::TwoFactorPrompt(prompt) => {
                    self.vm.is_two_factor_visible = true;
                    self.vm.two_factor_prompt = prompt;
                    self.vm.two_factor_code.clear();
                    self.vm.two_factor_focus_pending = true;
                }
                WorkerEvent::Exited(code) => {
                    self.vm.is_downloading = false;
                    self.vm.is_two_factor_visible = false;
                    self.handle.take();
                    self.tx = None;
                    self.rx = None;
                    self.vm.append_log("", false);
                    if code == 0 {
                        self.vm.progress_text = "Complete".into();
                        self.vm.progress = 100.0;
                        self.vm.status_text = "Download finished successfully.".into();
                        self.vm.run_state = RunState::Complete;
                        self.vm.append_log("Done.", false);
                    } else {
                        self.vm.has_error = true;
                        self.vm.progress_text = format!("Exited ({code})");
                        self.vm.status_text = "Download finished with errors.".into();
                        self.vm.run_state = RunState::Failed(format!("exit {code}"));
                    }
                }
            }
        }
        if self.vm.is_downloading {
            repaint = true;
        }
        if repaint {
            ctx.request_repaint_after(std::time::Duration::from_millis(120));
        }
    }
}

impl Default for DepotDownloaderApp {
    fn default() -> Self {
        Self::new()
    }
}

impl eframe::App for DepotDownloaderApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_events(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::containers::panel::Panel::left("nav")
            .resizable(false)
            .default_size(190.0)
            .frame(egui::Frame::default().fill(theme_card_bg()).inner_margin(egui::Margin::same(10)))
            .show(ui, |ui| {
                ui.add_space(6.0);
                ui.label(
                    egui::RichText::new("◆ DepotDownloader")
                        .size(17.0)
                        .strong()
                        .color(theme::accent()),
                );
                ui.label(egui::RichText::new("Rust port · egui + wgpu").size(11.0).color(theme::muted()));
                ui.add_space(14.0);

                if theme::nav_button(ui, "Download", "⬇", self.vm.tab == Tab::Download) {
                    self.vm.tab = Tab::Download;
                }
                if theme::nav_button(ui, "Settings", "⚙", self.vm.tab == Tab::Settings) {
                    self.vm.tab = Tab::Settings;
                }
                if theme::nav_button(ui, "Log", "☰", self.vm.tab == Tab::Log) {
                    self.vm.tab = Tab::Log;
                }

                ui.add_space(14.0);
                let (dot, dot_color) = match (&self.vm.run_state, self.vm.is_downloading) {
                    (_, true) => ("●", theme::accent()),
                    (RunState::Complete, _) => ("●", theme::success()),
                    (RunState::Failed(_), _) => ("●", theme::error()),
                    _ => ("○", theme::muted()),
                };
                ui.horizontal(|ui| {
                    ui.colored_label(dot_color, dot);
                    ui.label(
                        egui::RichText::new(if self.vm.is_downloading { "Downloading" } else { "Idle" })
                            .color(theme::muted()),
                    );
                });
            });

        egui::containers::panel::CentralPanel::default()
            .frame(egui::Frame::default().inner_margin(egui::Margin::same(14)))
            .show(ui, |ui| match self.vm.tab {
                Tab::Download => self.view_download(ui),
                Tab::Settings => self.view_settings(ui),
                Tab::Log => self.view_log(ui),
            });

        self.show_steam_guard_window(ui.ctx());
    }

}

fn theme_card_bg() -> egui::Color32 {
    egui::Color32::from_rgb(0x1b, 0x1e, 0x27)
}

impl DepotDownloaderApp {
    /// Modal popup for pasting the Steam Guard code that arrives by email
    /// (Gmail). Shown whenever the CLI prints a Steam Guard prompt; the
    /// submission is forwarded to the CLI's stdin.
    fn show_steam_guard_window(&mut self, ctx: &egui::Context) {
        if !self.vm.is_two_factor_visible {
            return;
        }
        let mut submitted = false;
        let mut aborted = false;

        egui::Window::new(egui::RichText::new("🔒 Steam Guard code required").strong().size(17.0))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .frame(
                egui::Frame::default()
                    .fill(theme_card_bg())
                    .inner_margin(egui::Margin::same(16))
                    .corner_radius(10.0)
                    .stroke(egui::Stroke::new(1.0, theme::accent())),
            )
            .show(ctx, |ui| {
                ui.label(
                    egui::RichText::new(
                        "Steam sent a login code to your account email.\nOpen Gmail, copy the 5-character code and paste it below.",
                    )
                    .size(13.0)
                    .color(theme::muted()),
                );
                if !self.vm.two_factor_prompt.is_empty() {
                    ui.add_space(6.0);
                    ui.label(
                        egui::RichText::new(&self.vm.two_factor_prompt)
                            .size(12.0)
                            .monospace()
                            .color(theme::muted()),
                    );
                }
                ui.add_space(10.0);

                let code_edit = ui.add(
                    egui::TextEdit::singleline(&mut self.vm.two_factor_code)
                        .hint_text("paste code here (e.g. MB5JX)")
                        .font(egui::FontId::proportional(20.0))
                        .desired_width(260.0)
                        .id(egui::Id::unique("steam_guard_code_field")),
                );
                if self.vm.two_factor_focus_pending {
                    code_edit.request_focus();
                    self.vm.two_factor_focus_pending = false;
                }
                let enter_pressed = code_edit.lost_focus()
                    && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if (ui.add(theme::action_button("Submit code", true, true)).clicked() || enter_pressed)
                    && !self.vm.two_factor_code.trim().is_empty()
                {
                    submitted = true;
                }

                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.add(theme::action_button("Didn't get a code? Abort login", true, false)).clicked() {
                        aborted = true;
                    }
                    ui.label(
                        egui::RichText::new("check Gmail spam too")
                            .size(11.0)
                            .color(theme::muted()),
                    );
                });
            });

        if submitted {
            let code = self.vm.two_factor_code.trim().to_string();
            if let Some(handle) = &self.handle {
                handle.submit_two_factor(&code);
                self.vm.append_log("> [Steam Guard code submitted]", false);
            }
            self.vm.two_factor_code.clear();
            self.vm.is_two_factor_visible = false;
        }
        if aborted {
            // An empty line makes the CLI abort the login (steam-vent's
            // confirmation handler treats empty input as Abort).
            if let Some(handle) = &self.handle {
                handle.submit_two_factor("");
                self.vm.append_log("> [login aborted by user]", false);
            }
            self.vm.is_two_factor_visible = false;
            self.vm.has_error = true;
            self.vm.status_text = "Login aborted: Steam Guard code not provided.".into();
        }
    }

    fn view_download(&mut self, ui: &mut egui::Ui) {
        // The whole view scrolls when the window is small (e.g. tiled by a
        // compositor below our minimum size) instead of clipping fields.
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                self.view_download_inner(ui);
            });
    }

    fn view_download_inner(&mut self, ui: &mut egui::Ui) {
        // Responsive field width: fills the card but leaves room for the
        // label column (and the Browse button on its row).
        let field_w = (ui.available_width() - 130.0).clamp(180.0, 320.0);

        // ── Account card ──
        theme::card().show(ui, |ui| {
            ui.horizontal(|ui| {
                theme::heading(ui, "Account");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.checkbox(&mut self.vm.no_mobile, "Prefer 2FA code");
                    ui.checkbox(&mut self.vm.use_qr_code, "QR login");
                    ui.checkbox(&mut self.vm.remember_password, "Remember password");
                });
            });
            ui.add_space(4.0);
            egui::Grid::new("account_grid").num_columns(2).spacing([12.0, 7.0]).show(ui, |ui| {
                ui.label("Username");
                ui.add(egui::TextEdit::singleline(&mut self.vm.username).desired_width(field_w));
                ui.end_row();
                ui.label("Password");
                ui.add(
                    egui::TextEdit::singleline(&mut self.vm.password)
                        .password(true)
                        .hint_text("optional — leave empty to use the saved login token")
                        .desired_width(field_w),
                );
                ui.end_row();
            });
            if self.vm.use_qr_code {
                ui.label(
                    egui::RichText::new("Scan the QR code printed in the log with the Steam mobile app.")
                        .size(12.0)
                        .color(theme::muted()),
                );
            }
        });

        ui.add_space(10.0);

        // ── Download card ──
        theme::card().show(ui, |ui| {
            theme::heading(ui, "Download");
            // Two columns: the third (hint) column forced horizontal overflow
            // at narrow window sizes, clipping the Browse button.
            egui::Grid::new("dl_grid").num_columns(2).spacing([12.0, 7.0]).show(ui, |ui| {
                ui.label("App ID");
                ui.add(
                    egui::TextEdit::singleline(&mut self.vm.app_id)
                        .hint_text("e.g. 2722710 — from the Steam store URL")
                        .font(egui::FontId::proportional(17.0))
                        .desired_width(field_w),
                );
                ui.end_row();

                ui.label("Depot ID");
                ui.add(
                    egui::TextEdit::singleline(&mut self.vm.depot_id)
                        .hint_text("optional — all depots if empty")
                        .font(egui::FontId::proportional(17.0))
                        .desired_width(field_w),
                );
                ui.end_row();

                ui.label("Branch");
                ui.add(
                    egui::TextEdit::singleline(&mut self.vm.branch)
                        .hint_text("public")
                        .desired_width(field_w),
                );
                ui.end_row();

                ui.label("Install directory");
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    let dir_w = (ui.available_width() - 110.0).clamp(150.0, field_w);
                    ui.add(
                        egui::TextEdit::singleline(&mut self.vm.install_dir)
                            .hint_text("default: ./depots/<depot>/<build>")
                            .desired_width(dir_w),
                    );
                    if ui.button("📁 Browse…").clicked() {
                        self.browse_directory();
                    }
                });
                ui.end_row();
            });
        });

        ui.add_space(10.0);

        // ── Progress card ──
        theme::card().show(ui, |ui| {
            ui.horizontal(|ui| {
                theme::heading(ui, "Progress");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if self.vm.is_downloading {
                        if ui.add(theme::action_button("Cancel", true, false)).clicked() {
                            self.cancel_download();
                        }
                    } else {
                        let enabled = !self.vm.app_id.trim().is_empty();
                        let button = theme::action_button(&self.vm.download_button_text(), enabled, true);
                        ui.add_enabled(enabled, button)
                            .clicked()
                            .then(|| self.start_download());
                    }
                });
            });
            ui.add_space(6.0);
            let bar = egui::ProgressBar::new(self.vm.progress / 100.0)
                .desired_width(ui.available_width())
                .show_percentage()
                .animate(self.vm.is_downloading);
            ui.add(bar);
            ui.label(egui::RichText::new(&self.vm.progress_text).color(theme::muted()));
            if !self.vm.status_text.is_empty() {
                let color = if self.vm.has_error { theme::error() } else { theme::success() };
                ui.label(egui::RichText::new(&self.vm.status_text).color(color));
            }
        });

        ui.add_space(10.0);

        // ── Two-factor card (appears when Steam Guard prompts) ──
        if self.vm.is_two_factor_visible {
            theme::card().show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.colored_label(theme::accent(), "🔒");
                    theme::heading(ui, "Steam Guard");
                });
                ui.label(
                    egui::RichText::new(&self.vm.two_factor_prompt)
                        .size(12.0)
                        .color(theme::muted()),
                );
                ui.horizontal(|ui| {
                    let response = ui.add(
                        egui::TextEdit::singleline(&mut self.vm.two_factor_code)
                            .hint_text("code from email / authenticator")
                            .desired_width(200.0),
                    );
                    let submitted = ui.button("Submit").clicked()
                        || response.lost_focus()
                            && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if submitted {
                        self.submit_two_factor();
                    }
                });
            });
        }
    }

    fn view_settings(&mut self, ui: &mut egui::Ui) {
        theme::card().show(ui, |ui| {
            theme::heading(ui, "Download settings");
            egui::Grid::new("settings_grid").num_columns(2).spacing([12.0, 7.0]).show(ui, |ui| {
                ui.label("OS");
                egui::ComboBox::from_id_salt("os_combo")
                    .selected_text(&self.vm.selected_os)
                    .show_ui(ui, |ui| {
                        for option in &self.vm.os_options {
                            ui.selectable_value(&mut self.vm.selected_os, (*option).to_string(), *option);
                        }
                    });
                ui.end_row();

                ui.label("Architecture");
                egui::ComboBox::from_id_salt("arch_combo")
                    .selected_text(&self.vm.selected_arch)
                    .show_ui(ui, |ui| {
                        for option in &self.vm.arch_options {
                            ui.selectable_value(&mut self.vm.selected_arch, (*option).to_string(), *option);
                        }
                    });
                ui.end_row();

                ui.label("Max parallel downloads");
                ui.add(egui::Slider::new(&mut self.vm.max_downloads, 1.0..=32.0).integer());
                ui.end_row();

                ui.label("Options");
                ui.vertical(|ui| {
                    ui.checkbox(&mut self.vm.validate_files, "Validate existing files (-validate)");
                    ui.checkbox(&mut self.vm.manifest_only, "Manifest only (-manifest-only)");
                });
                ui.end_row();
            });
        });
    }

    fn view_log(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical()
            .stick_to_bottom(true)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for line in &self.vm.log_lines {
                    let color = if line.is_error { theme::error() } else { egui::Color32::from_rgb(0xc8, 0xd0, 0xdc) };
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(line.text.as_str())
                                .monospace()
                                .size(12.5)
                                .color(color),
                        )
                        .wrap_mode(egui::TextWrapMode::Truncate),
                    );
                }
            });
    }
}
