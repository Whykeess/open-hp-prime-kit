//! Native cross-platform desktop UI (`eframe` / `egui`) for HP Prime G1 & G2.

use crate::hpfile::{
    encode_utf16le, extract_source_text, inspect_file, lint_ppl_source, output_filename_for,
    prepare_file_for_send, scaffold_app_bundle, InspectedFile, PplLintIssue, PreparedSendFile,
    PrimeFileType,
};
use crate::protocol::{PrimeClient, ReceivedVar};
use crate::transport::{
    diagnose_no_device_hint, enumerate_devices, HidapiTransport, PrimeDeviceInfo,
};
use eframe::egui;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

const WINDOW_ICON_PNG: &[u8] = include_bytes!("../assets/icon-256.png");

fn load_window_icon() -> Option<egui::IconData> {
    let img = image::load_from_memory(WINDOW_ICON_PNG).ok()?.into_rgba8();
    let (width, height) = img.dimensions();
    Some(egui::IconData {
        rgba: img.into_raw(),
        width,
        height,
    })
}

enum WorkerEvent {
    DevicesScanned(Result<Vec<PrimeDeviceInfo>, String>, Option<String>),
    ReadyPing(Result<usize, String>),
    InfoFetched(Result<Vec<String>, String>),
    ClockSynced(Result<(), String>),
    FileSent(Result<String, String>),
    FileDownloaded(Result<(String, PathBuf, bool), String>),
    ChatSent(Result<usize, String>),
    KeySent(Result<(&'static str, u8), String>),
    ScreenCaptured(Result<(Vec<u8>, u8), String>),
    BackupCompleted(Result<(usize, PathBuf), String>),
    ExplorerLoaded(Result<Vec<ReceivedVar>, String>),
}

type WorkerJob = Box<dyn FnOnce(&Sender<WorkerEvent>) + Send + 'static>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GuiTheme {
    Dark,
    Light,
}

impl GuiTheme {
    fn label(self) -> &'static str {
        match self {
            Self::Dark => "Dark",
            Self::Light => "Light",
        }
    }

    fn toggled(self) -> Self {
        match self {
            Self::Dark => Self::Light,
            Self::Light => Self::Dark,
        }
    }

    fn lint_ok_color(self) -> egui::Color32 {
        match self {
            Self::Dark => egui::Color32::from_rgb(74, 222, 128),
            Self::Light => egui::Color32::from_rgb(21, 128, 61),
        }
    }

    fn lint_err_color(self) -> egui::Color32 {
        match self {
            Self::Dark => egui::Color32::from_rgb(248, 113, 113),
            Self::Light => egui::Color32::from_rgb(185, 28, 28),
        }
    }

    fn primary_fill(self) -> egui::Color32 {
        match self {
            Self::Dark => egui::Color32::from_rgb(14, 116, 144),
            Self::Light => egui::Color32::from_rgb(2, 132, 199),
        }
    }

    fn status_connected(self) -> egui::Color32 {
        match self {
            Self::Dark => egui::Color32::from_rgb(34, 197, 94),
            Self::Light => egui::Color32::from_rgb(22, 163, 74),
        }
    }

    fn status_disconnected(self) -> egui::Color32 {
        match self {
            Self::Dark => egui::Color32::from_rgb(148, 163, 184),
            Self::Light => egui::Color32::from_rgb(100, 116, 139),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyStyle {
    Normal,
    Accent,
    ShiftBlue,
    AlphaOrange,
}

struct KeypadButton {
    label: &'static str,
    code: u8,
    style: KeyStyle,
}

const PRIME_KEYPAD: &[&[KeypadButton]] = &[
    &[
        KeypadButton {
            label: "Apps",
            code: 0,
            style: KeyStyle::Normal,
        },
        KeypadButton {
            label: "Symb",
            code: 1,
            style: KeyStyle::Normal,
        },
        KeypadButton {
            label: "Plot",
            code: 6,
            style: KeyStyle::Normal,
        },
        KeypadButton {
            label: "Num",
            code: 11,
            style: KeyStyle::Normal,
        },
        KeypadButton {
            label: "View",
            code: 9,
            style: KeyStyle::Normal,
        },
    ],
    &[
        KeypadButton {
            label: "Home",
            code: 5,
            style: KeyStyle::Accent,
        },
        KeypadButton {
            label: "Up",
            code: 2,
            style: KeyStyle::Normal,
        },
        KeypadButton {
            label: "CAS",
            code: 10,
            style: KeyStyle::Normal,
        },
        KeypadButton {
            label: "Menu",
            code: 13,
            style: KeyStyle::Normal,
        },
        KeypadButton {
            label: "Vars",
            code: 14,
            style: KeyStyle::Normal,
        },
    ],
    &[
        KeypadButton {
            label: "Left",
            code: 7,
            style: KeyStyle::Normal,
        },
        KeypadButton {
            label: "Down",
            code: 12,
            style: KeyStyle::Normal,
        },
        KeypadButton {
            label: "Right",
            code: 8,
            style: KeyStyle::Normal,
        },
        KeypadButton {
            label: "Esc",
            code: 4,
            style: KeyStyle::Accent,
        },
        KeypadButton {
            label: "Help",
            code: 3,
            style: KeyStyle::Normal,
        },
    ],
    &[
        KeypadButton {
            label: "Tmplt",
            code: 16,
            style: KeyStyle::Normal,
        },
        KeypadButton {
            label: "Var X",
            code: 17,
            style: KeyStyle::Normal,
        },
        KeypadButton {
            label: "Back",
            code: 19,
            style: KeyStyle::Normal,
        },
        KeypadButton {
            label: "Alpha",
            code: 36,
            style: KeyStyle::AlphaOrange,
        },
        KeypadButton {
            label: "Shift",
            code: 41,
            style: KeyStyle::ShiftBlue,
        },
    ],
    &[
        KeypadButton {
            label: "7",
            code: 32,
            style: KeyStyle::Normal,
        },
        KeypadButton {
            label: "8",
            code: 33,
            style: KeyStyle::Normal,
        },
        KeypadButton {
            label: "9",
            code: 34,
            style: KeyStyle::Normal,
        },
        KeypadButton {
            label: "/",
            code: 35,
            style: KeyStyle::Normal,
        },
        KeypadButton {
            label: "x^2",
            code: 26,
            style: KeyStyle::Normal,
        },
    ],
    &[
        KeypadButton {
            label: "4",
            code: 37,
            style: KeyStyle::Normal,
        },
        KeypadButton {
            label: "5",
            code: 38,
            style: KeyStyle::Normal,
        },
        KeypadButton {
            label: "6",
            code: 39,
            style: KeyStyle::Normal,
        },
        KeypadButton {
            label: "*",
            code: 40,
            style: KeyStyle::Normal,
        },
        KeypadButton {
            label: "Enter",
            code: 30,
            style: KeyStyle::Accent,
        },
    ],
    &[
        KeypadButton {
            label: "1",
            code: 42,
            style: KeyStyle::Normal,
        },
        KeypadButton {
            label: "2",
            code: 43,
            style: KeyStyle::Normal,
        },
        KeypadButton {
            label: "3",
            code: 44,
            style: KeyStyle::Normal,
        },
        KeypadButton {
            label: "-",
            code: 45,
            style: KeyStyle::Normal,
        },
        KeypadButton {
            label: "EEX",
            code: 31,
            style: KeyStyle::Normal,
        },
    ],
    &[
        KeypadButton {
            label: "0",
            code: 47,
            style: KeyStyle::Normal,
        },
        KeypadButton {
            label: ".",
            code: 48,
            style: KeyStyle::Normal,
        },
        KeypadButton {
            label: "+/-",
            code: 27,
            style: KeyStyle::Normal,
        },
        KeypadButton {
            label: "+",
            code: 49,
            style: KeyStyle::Normal,
        },
        KeypadButton {
            label: "On",
            code: 46,
            style: KeyStyle::Accent,
        },
    ],
];

fn primary_button(theme: GuiTheme, label: &str) -> egui::Button<'_> {
    egui::Button::new(egui::RichText::new(label).color(egui::Color32::WHITE))
        .fill(theme.primary_fill())
}

fn apply_hp_prime_style(ctx: &egui::Context, theme: GuiTheme) {
    ctx.style_mut(|style| {
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(8.0, 4.0);
    });

    let rounding = egui::Rounding::same(5.0);
    match theme {
        GuiTheme::Dark => {
            let mut visuals = egui::Visuals::dark();
            let charcoal = egui::Color32::from_rgb(17, 20, 24);
            let panel = egui::Color32::from_rgb(24, 28, 34);
            let bezel = egui::Color32::from_rgb(35, 41, 50);
            let cyan = egui::Color32::from_rgb(56, 189, 248);

            visuals.window_fill = charcoal;
            visuals.panel_fill = panel;
            visuals.extreme_bg_color = egui::Color32::from_rgb(12, 15, 19);
            visuals.faint_bg_color = bezel;
            visuals.selection.bg_fill = cyan.gamma_multiply(0.32);
            visuals.selection.stroke = egui::Stroke::new(1.0_f32, cyan);
            visuals.widgets.noninteractive.bg_stroke =
                egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(42, 49, 60));
            visuals.widgets.inactive.bg_fill = bezel;
            visuals.widgets.inactive.bg_stroke =
                egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(51, 60, 74));
            visuals.widgets.hovered.bg_fill = egui::Color32::from_rgb(47, 56, 68);
            visuals.widgets.active.bg_fill = cyan.gamma_multiply(0.45);
            visuals.widgets.hovered.fg_stroke = egui::Stroke::new(1.0_f32, egui::Color32::WHITE);
            visuals.widgets.noninteractive.rounding = rounding;
            visuals.widgets.inactive.rounding = rounding;
            visuals.widgets.hovered.rounding = rounding;
            visuals.widgets.active.rounding = rounding;
            visuals.hyperlink_color = cyan;
            ctx.set_visuals(visuals);
        }
        GuiTheme::Light => {
            let mut visuals = egui::Visuals::light();
            let slate_bg = egui::Color32::from_rgb(241, 245, 249);
            let panel = egui::Color32::from_rgb(248, 250, 252);
            let bezel = egui::Color32::from_rgb(226, 232, 240);
            let hp_blue = egui::Color32::from_rgb(2, 132, 199);

            visuals.window_fill = slate_bg;
            visuals.panel_fill = panel;
            visuals.extreme_bg_color = egui::Color32::from_rgb(255, 255, 255);
            visuals.faint_bg_color = bezel;
            visuals.selection.bg_fill = hp_blue.gamma_multiply(0.22);
            visuals.selection.stroke = egui::Stroke::new(1.0_f32, hp_blue);
            visuals.widgets.noninteractive.bg_stroke =
                egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(203, 213, 225));
            visuals.widgets.inactive.bg_fill = bezel;
            visuals.widgets.inactive.bg_stroke =
                egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(186, 198, 212));
            visuals.widgets.hovered.bg_fill = egui::Color32::from_rgb(203, 213, 225);
            visuals.widgets.hovered.bg_stroke =
                egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(148, 163, 184));
            visuals.widgets.active.bg_fill = hp_blue.gamma_multiply(0.35);
            visuals.widgets.noninteractive.rounding = rounding;
            visuals.widgets.inactive.rounding = rounding;
            visuals.widgets.hovered.rounding = rounding;
            visuals.widgets.active.rounding = rounding;
            visuals.hyperlink_color = hp_blue;
            ctx.set_visuals(visuals);
        }
    }
}

/// Launch the native cross-platform desktop window.
pub fn run_gui(initial_file: Option<PathBuf>) -> anyhow::Result<()> {
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1120.0, 720.0])
        .with_min_inner_size([860.0, 540.0])
        .with_title("Open HP Prime Kit");
    if let Some(icon) = load_window_icon() {
        viewport = viewport.with_icon(Arc::new(icon));
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "Open HP Prime Kit",
        options,
        Box::new(move |cc| Ok(Box::new(PrimeApp::new(cc.egui_ctx.clone(), initial_file)))),
    )
    .map_err(|e| anyhow::anyhow!("GUI error: {e}"))
}

struct PrimeApp {
    devices: Vec<PrimeDeviceInfo>,
    selected_idx: usize,
    selected_file: Option<PathBuf>,
    inspected: Option<InspectedFile>,
    override_name: String,
    override_type_idx: usize,
    download_name: String,
    download_type_idx: usize,
    chat_message: String,
    explorer_items: Vec<ReceivedVar>,
    explorer_selected: Option<usize>,
    explorer_filter: String,
    show_builtin_apps: bool,
    editor_name: String,
    editor_type_idx: usize,
    editor_text: String,
    lint_issues: Vec<PplLintIssue>,
    live_monitor: bool,
    show_keypad: bool,
    theme: GuiTheme,
    last_monitor_poll: Instant,
    screen_bytes: Option<Vec<u8>>,
    screen_texture: Option<egui::TextureHandle>,
    logs: Vec<String>,
    busy: bool,
    rx: Receiver<WorkerEvent>,
    job_tx: Sender<WorkerJob>,
}

const FILE_TYPE_CHOICES: &[(Option<PrimeFileType>, &str)] = &[
    (None, "Auto (from extension)"),
    (Some(PrimeFileType::Program), "Program (.hpprgm)"),
    (Some(PrimeFileType::App), "App (.hpapp)"),
    (Some(PrimeFileType::Note), "Note (.hpnote)"),
    (Some(PrimeFileType::List), "List (.hplist)"),
    (Some(PrimeFileType::Matrix), "Matrix (.hpmatrix)"),
    (Some(PrimeFileType::Complex), "Complex (.hpcomplex)"),
    (Some(PrimeFileType::Real), "Real (.hpreal)"),
];

const DOWNLOAD_TYPE_CHOICES: &[(PrimeFileType, &str)] = &[
    (PrimeFileType::Program, "Program (.hpprgm)"),
    (PrimeFileType::App, "App (.hpapp)"),
    (PrimeFileType::Note, "Note (.hpnote)"),
    (PrimeFileType::List, "List (.hplist)"),
    (PrimeFileType::Matrix, "Matrix (.hpmatrix)"),
    (PrimeFileType::Complex, "Complex (.hpcomplex)"),
    (PrimeFileType::Real, "Real (.hpreal)"),
];

impl PrimeApp {
    fn new(egui_ctx: egui::Context, initial_file: Option<PathBuf>) -> Self {
        let initial_theme = GuiTheme::Dark;
        apply_hp_prime_style(&egui_ctx, initial_theme);
        let (ev_tx, rx) = mpsc::channel();
        let (job_tx, job_rx) = mpsc::channel::<WorkerJob>();

        // Keep ALL hidapi calls on one dedicated long-lived thread so macOS IOHIDManager's
        // cached CFRunLoopRef never outlives an ephemeral worker thread.
        thread::Builder::new()
            .name("hp-prime-hid".into())
            .spawn(move || {
                while let Ok(job) = job_rx.recv() {
                    job(&ev_tx);
                    egui_ctx.request_repaint();
                }
            })
            .expect("spawn persistent HID worker thread");

        let mut app = Self {
            devices: Vec::new(),
            selected_idx: 0,
            selected_file: None,
            inspected: None,
            override_name: String::new(),
            override_type_idx: 0,
            download_name: String::new(),
            download_type_idx: 0,
            chat_message: String::new(),
            explorer_items: Vec::new(),
            explorer_selected: None,
            explorer_filter: String::new(),
            show_builtin_apps: false,
            editor_name: String::new(),
            editor_type_idx: 0,
            editor_text: String::new(),
            lint_issues: Vec::new(),
            live_monitor: false,
            show_keypad: false,
            theme: initial_theme,
            last_monitor_poll: Instant::now(),
            screen_bytes: None,
            screen_texture: None,
            logs: vec!["Open HP Prime Kit initialized. Scanning USB HID...".into()],
            busy: false,
            rx,
            job_tx,
        };
        if let Some(path) = initial_file {
            app.load_file(path);
        }
        app.scan_devices();
        app
    }

    fn log(&mut self, msg: impl Into<String>) {
        self.logs.push(msg.into());
        if self.logs.len() > 200 {
            let drain = self.logs.len() - 200;
            self.logs.drain(..drain);
        }
    }

    fn load_file(&mut self, path: PathBuf) {
        self.selected_file = Some(path.clone());
        match inspect_file(&path, FILE_TYPE_CHOICES[self.override_type_idx].0) {
            Ok(info) => {
                self.override_name = info.calc_name.clone();
                let fmt_desc = info.format.describe();
                self.log(format!(
                    "Loaded {} ({} bytes, {}, type={})",
                    path.display(),
                    info.total_bytes,
                    fmt_desc,
                    info.file_type
                ));
                if let Some(src) = &info.extracted_source {
                    self.editor_name = info.calc_name.clone();
                    if let Some(idx) = DOWNLOAD_TYPE_CHOICES
                        .iter()
                        .position(|(t, _)| *t == info.file_type)
                    {
                        self.editor_type_idx = idx;
                    }
                    self.editor_text = src.clone();
                    self.refresh_lint();
                }
                self.inspected = Some(info);
            }
            Err(e) => {
                self.inspected = None;
                self.log(format!("Error inspecting file: {e}"));
            }
        }
    }

    fn refresh_lint(&mut self) {
        let ftype = DOWNLOAD_TYPE_CHOICES[self.editor_type_idx].0;
        if matches!(ftype, PrimeFileType::Program | PrimeFileType::AppProgram)
            && !self.editor_text.trim().is_empty()
        {
            self.lint_issues = lint_ppl_source(&self.editor_text);
        } else {
            self.lint_issues.clear();
        }
    }

    fn select_explorer_item(&mut self, idx: usize) {
        let Some(var) = self.explorer_items.get(idx) else {
            return;
        };
        self.explorer_selected = Some(idx);
        self.download_name = var.name.clone();
        if let Some(tidx) = DOWNLOAD_TYPE_CHOICES
            .iter()
            .position(|(t, _)| *t == var.file_type)
        {
            self.download_type_idx = tidx;
            self.editor_type_idx = tidx;
        }
        self.editor_name = var.name.clone();
        if let Some(src) = extract_source_text(&var.data, var.file_type) {
            self.editor_text = src;
        } else {
            self.editor_text.clear();
        }
        self.refresh_lint();
    }

    fn selected_serial(&self) -> Option<String> {
        self.devices
            .get(self.selected_idx)
            .and_then(|d| d.serial_number.clone())
    }

    fn selected_pid(&self) -> Option<u16> {
        self.devices.get(self.selected_idx).map(|d| d.product_id)
    }

    fn scan_devices(&mut self) {
        self.busy = true;
        let _ = self.job_tx.send(Box::new(|tx| {
            let res = enumerate_devices().map_err(|e| e.to_string());
            let hint = match &res {
                Ok(devs) if devs.is_empty() => diagnose_no_device_hint(),
                _ => None,
            };
            let _ = tx.send(WorkerEvent::DevicesScanned(res, hint));
        }));
    }

    fn spawn_usb<F>(&mut self, f: F)
    where
        F: FnOnce(&mut PrimeClient<HidapiTransport>, &Sender<WorkerEvent>) + Send + 'static,
    {
        self.busy = true;
        let pid = self.selected_pid();
        let serial = self.selected_serial();
        let _ = self.job_tx.send(Box::new(move |tx| {
            match HidapiTransport::open(pid, serial.as_deref(), None) {
                Ok(transport) => {
                    let mut client = PrimeClient::new(transport);
                    f(&mut client, tx);
                }
                Err(e) => {
                    let _ = tx.send(WorkerEvent::ReadyPing(Err(e.to_string())));
                }
            }
        }));
    }

    fn poll_events(&mut self, ctx: &egui::Context) {
        while let Ok(ev) = self.rx.try_recv() {
            self.busy = false;
            match ev {
                WorkerEvent::DevicesScanned(Ok(list), hint) => {
                    if list.is_empty() {
                        self.log("No HP Prime connected over USB HID.");
                        if let Some(h) = hint {
                            self.log(h);
                        }
                    } else {
                        for d in &list {
                            self.log(format!(
                                "Found {} [03F0:{:04X}, IN={}B OUT={}B, S/N={}]",
                                d.model.display_name(),
                                d.product_id,
                                d.report_sizes.input_bytes,
                                d.report_sizes.output_bytes,
                                d.serial_number.as_deref().unwrap_or("none")
                            ));
                        }
                    }
                    self.devices = list;
                    self.selected_idx = 0;
                }
                WorkerEvent::DevicesScanned(Err(e), _)
                | WorkerEvent::ReadyPing(Err(e))
                | WorkerEvent::InfoFetched(Err(e))
                | WorkerEvent::ClockSynced(Err(e))
                | WorkerEvent::FileSent(Err(e))
                | WorkerEvent::FileDownloaded(Err(e))
                | WorkerEvent::ChatSent(Err(e))
                | WorkerEvent::KeySent(Err(e))
                | WorkerEvent::ScreenCaptured(Err(e))
                | WorkerEvent::BackupCompleted(Err(e))
                | WorkerEvent::ExplorerLoaded(Err(e)) => {
                    self.live_monitor = false;
                    self.log(format!("USB Error: {e}"));
                }
                WorkerEvent::KeySent(Ok((label, code))) => {
                    self.log(format!("Sent remote key '{label}' (0x{code:02X})."));
                }
                WorkerEvent::ReadyPing(Ok(n)) => {
                    self.log(format!("Calculator ready ({n} byte ack)."));
                }
                WorkerEvent::InfoFetched(Ok(lines)) => {
                    if lines.is_empty() {
                        self.log("Device info received (no printable strings).");
                    } else {
                        self.log(format!("Device info: {}", lines.join(" | ")));
                    }
                }
                WorkerEvent::ClockSynced(Ok(())) => {
                    self.log("Calculator date & time synchronized.");
                }
                WorkerEvent::FileSent(Ok(name)) => {
                    self.log(format!("Sent '{name}' to HP Prime successfully."));
                }
                WorkerEvent::FileDownloaded(Ok((name, path, crc_valid))) => {
                    let crc_note = if crc_valid { "" } else { " [CRC mismatch]" };
                    self.log(format!(
                        "Downloaded '{name}' to {}{crc_note}",
                        path.display()
                    ));
                    self.load_file(path);
                }
                WorkerEvent::ChatSent(Ok(bytes)) => {
                    self.log(format!("Sent chat message ({bytes} bytes)."));
                    self.chat_message.clear();
                }
                WorkerEvent::ScreenCaptured(Ok((bytes, fmt))) => {
                    if !self.live_monitor {
                        self.log(format!(
                            "Captured screenshot ({} bytes, format={fmt}).",
                            bytes.len()
                        ));
                    }
                    if let Ok(img) = image::load_from_memory(&bytes) {
                        let rgba = img.to_rgba8();
                        let size = [rgba.width() as usize, rgba.height() as usize];
                        let color = egui::ColorImage::from_rgba_unmultiplied(size, &rgba);
                        self.screen_texture = Some(ctx.load_texture(
                            "prime_screen",
                            color,
                            egui::TextureOptions::LINEAR,
                        ));
                    }
                    self.screen_bytes = Some(bytes);
                }
                WorkerEvent::BackupCompleted(Ok((count, dir))) => {
                    self.log(format!("Saved {count} items to {}.", dir.display()));
                }
                WorkerEvent::ExplorerLoaded(Ok(mut items)) => {
                    items.sort_by(|a, b| {
                        let a_sys = a.name.starts_with('&');
                        let b_sys = b.name.starts_with('&');
                        a_sys
                            .cmp(&b_sys)
                            .then_with(|| a.file_type.to_string().cmp(&b.file_type.to_string()))
                            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                    });
                    self.log(format!("Loaded {} calculator objects.", items.len()));
                    self.explorer_items = items;
                    self.explorer_selected = None;
                }
            }
        }
    }

    fn render_explorer_panel(&mut self, ctx: &egui::Context) {
        let has_dev = !self.devices.is_empty() && !self.busy;
        egui::SidePanel::left("explorer_panel")
            .resizable(true)
            .default_width(240.0)
            .min_width(180.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.heading("Calculator");
                    if ui
                        .add_enabled(has_dev, egui::Button::new("Refresh"))
                        .clicked()
                    {
                        self.spawn_usb(|client, tx| {
                            let res = client.recv_backup().map_err(|e| e.to_string());
                            let _ = tx.send(WorkerEvent::ExplorerLoaded(res));
                        });
                    }
                });
                ui.horizontal(|ui| {
                    let filter_w = (ui.available_width() - 78.0).max(80.0);
                    ui.add(
                        egui::TextEdit::singleline(&mut self.explorer_filter)
                            .desired_width(filter_w)
                            .hint_text("Filter..."),
                    );
                    ui.checkbox(&mut self.show_builtin_apps, "Built-in")
                        .on_hover_text("Show built-in system apps (&Function, &Geometry, etc.)");
                });
                ui.separator();

                let filter = self.explorer_filter.trim().to_ascii_lowercase();
                let mut clicked_idx = None;
                egui::ScrollArea::vertical()
                    .id_salt("explorer_scroll")
                    .max_height(ui.available_height() - 36.0)
                    .show(ui, |ui| {
                        if self.explorer_items.is_empty() {
                            ui.label("Click 'Refresh' when connected to browse Notes, Programs, Apps, and Vars.");
                        }
                        for (idx, var) in self.explorer_items.iter().enumerate() {
                            if !self.show_builtin_apps && var.name.starts_with('&') {
                                continue;
                            }
                            if !filter.is_empty()
                                && !var.name.to_ascii_lowercase().contains(&filter)
                            {
                                continue;
                            }
                            let selected = self.explorer_selected == Some(idx);
                            let label = format!(
                                "[{}] {} ({} B)",
                                var.file_type,
                                var.name,
                                var.data.len()
                            );
                            if ui.selectable_label(selected, label).clicked() {
                                clicked_idx = Some(idx);
                            }
                        }
                    });

                if let Some(idx) = clicked_idx {
                    self.select_explorer_item(idx);
                }

                if let Some(idx) = self.explorer_selected {
                    if let Some(var) = self.explorer_items.get(idx) {
                        ui.separator();
                        if ui.button("Save Raw Bytes...").clicked() {
                            let suggested = output_filename_for(&var.name, var.file_type);
                            if let Some(dest) = rfd::FileDialog::new()
                                .set_file_name(&suggested)
                                .save_file()
                            {
                                match std::fs::write(&dest, &var.data) {
                                    Ok(()) => {
                                        self.log(format!("Saved {}", dest.display()));
                                    }
                                    Err(e) => self.log(format!("Save error: {e}")),
                                }
                            }
                        }
                    }
                }
            });
    }

    fn render_screen_panel(&mut self, ctx: &egui::Context) {
        let has_dev = !self.devices.is_empty() && !self.busy;
        let accent_fill = match self.theme {
            GuiTheme::Dark => egui::Color32::from_rgb(24, 62, 86),
            GuiTheme::Light => egui::Color32::from_rgb(186, 230, 253),
        };
        let shift_fill = match self.theme {
            GuiTheme::Dark => egui::Color32::from_rgb(30, 64, 175),
            GuiTheme::Light => egui::Color32::from_rgb(191, 219, 254),
        };
        let alpha_fill = match self.theme {
            GuiTheme::Dark => egui::Color32::from_rgb(154, 52, 18),
            GuiTheme::Light => egui::Color32::from_rgb(254, 215, 170),
        };
        let lcd_bg = match self.theme {
            GuiTheme::Dark => egui::Color32::from_rgb(12, 16, 22),
            GuiTheme::Light => egui::Color32::from_rgb(226, 232, 240),
        };

        egui::SidePanel::right("screen_panel")
            .resizable(true)
            .default_width(292.0)
            .min_width(260.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.heading("Screen Capture");
                    let can_mon = !self.devices.is_empty();
                    if ui
                        .add_enabled(can_mon, egui::Checkbox::new(&mut self.live_monitor, "Live"))
                        .on_hover_text("Auto-refresh screen every 1.5 s")
                        .changed()
                        && self.live_monitor
                    {
                        self.last_monitor_poll = Instant::now() - Duration::from_secs(5);
                    }
                });

                egui::ScrollArea::vertical()
                    .id_salt("right_panel_scroll")
                    .show(ui, |ui| {
                        if let Some(tex) = &self.screen_texture {
                            let avail_w = ui.available_width().min(272.0);
                            let scale = (avail_w / tex.size_vec2().x).min(1.0);
                            ui.image((tex.id(), tex.size_vec2() * scale));
                        } else {
                            let preview_w = ui.available_width().clamp(220.0, 272.0);
                            let preview_h = preview_w * 0.75;
                            let (rect, _) = ui.allocate_exact_size(
                                egui::vec2(preview_w, preview_h),
                                egui::Sense::hover(),
                            );
                            let stroke = ui.visuals().widgets.inactive.bg_stroke;
                            ui.painter()
                                .rect(rect, egui::Rounding::same(6.0), lcd_bg, stroke);
                            ui.painter().text(
                                rect.center(),
                                egui::Align2::CENTER_CENTER,
                                "320x240 Display\nConnect HP Prime & click\n'Screenshot'",
                                egui::FontId::proportional(13.0),
                                ui.visuals().weak_text_color(),
                            );
                        }

                        if let Some(bytes) = &self.screen_bytes {
                            ui.add_space(4.0);
                            if ui.button("Save Image...").clicked() {
                                if let Some(dest) = rfd::FileDialog::new()
                                    .set_file_name("hp-prime-screen.png")
                                    .save_file()
                                {
                                    if let Err(e) = std::fs::write(&dest, bytes) {
                                        self.log(format!("Save failed: {e}"));
                                    } else {
                                        self.log(format!("Saved screenshot to {}", dest.display()));
                                    }
                                }
                            }
                        }

                        if self.show_keypad {
                            ui.add_space(6.0);
                            ui.separator();
                            ui.horizontal(|ui| {
                                ui.heading("Virtual Keypad");
                                ui.weak("Experimental").on_hover_text(
                                    "Remote key injection via opcode 0xEC (hardware acceptance unverified)",
                                );
                            });
                            let btn_w = ((ui.available_width() - 16.0) / 5.0).max(40.0);
                            egui::Grid::new("prime_keypad_grid")
                                .spacing([4.0, 4.0])
                                .show(ui, |ui| {
                                    for row in PRIME_KEYPAD {
                                        for key in *row {
                                            let mut button = egui::Button::new(
                                                egui::RichText::new(key.label).size(11.5),
                                            )
                                            .min_size(egui::vec2(btn_w, 24.0));
                                            match key.style {
                                                KeyStyle::Normal => {}
                                                KeyStyle::Accent => {
                                                    button = button.fill(accent_fill);
                                                }
                                                KeyStyle::ShiftBlue => {
                                                    button = button.fill(shift_fill);
                                                }
                                                KeyStyle::AlphaOrange => {
                                                    button = button.fill(alpha_fill);
                                                }
                                            }
                                            if ui
                                                .add_enabled(has_dev, button)
                                                .on_hover_text(format!(
                                                    "Send key '{}' (0x{:02X})",
                                                    key.label, key.code
                                                ))
                                                .clicked()
                                            {
                                                let code = key.code;
                                                let label = key.label;
                                                self.spawn_usb(move |client, tx| {
                                                    let res = client
                                                        .send_key(code)
                                                        .map(|()| (label, code))
                                                        .map_err(|e| e.to_string());
                                                    let _ = tx.send(WorkerEvent::KeySent(res));
                                                });
                                            }
                                        }
                                        ui.end_row();
                                    }
                                });
                        }
                    });
            });
    }

    fn render_editor_section(&mut self, ui: &mut egui::Ui) {
        let has_dev = !self.devices.is_empty() && !self.busy;
        ui.separator();
        ui.heading("Note / HP PPL Editor & Linter");
        ui.horizontal_wrapped(|ui| {
            ui.label("Name:");
            ui.add(
                egui::TextEdit::singleline(&mut self.editor_name)
                    .desired_width(130.0)
                    .hint_text("e.g. MyProg"),
            );
            let old_idx = self.editor_type_idx;
            egui::ComboBox::from_id_salt("editor_type_box")
                .selected_text(DOWNLOAD_TYPE_CHOICES[self.editor_type_idx].1)
                .show_ui(ui, |ui| {
                    for (idx, (_, name)) in DOWNLOAD_TYPE_CHOICES.iter().enumerate() {
                        ui.selectable_value(&mut self.editor_type_idx, idx, *name);
                    }
                });
            if self.editor_type_idx != old_idx {
                self.refresh_lint();
            }

            let can_save = !self.editor_name.trim().is_empty();
            if ui
                .add_enabled(can_save, egui::Button::new("Save..."))
                .clicked()
            {
                let ftype = DOWNLOAD_TYPE_CHOICES[self.editor_type_idx].0;
                let suggested = output_filename_for(self.editor_name.trim(), ftype);
                if let Some(dest) = rfd::FileDialog::new().set_file_name(&suggested).save_file() {
                    let bytes = encode_utf16le(&self.editor_text);
                    match std::fs::write(&dest, bytes) {
                        Ok(()) => self.log(format!("Saved editor buffer to {}", dest.display())),
                        Err(e) => self.log(format!("Save failed: {e}")),
                    }
                }
            }

            let can_send = has_dev && !self.editor_name.trim().is_empty();
            let send_btn = if can_send {
                primary_button(self.theme, "Send Editor to Calc")
            } else {
                egui::Button::new("Send Editor to Calc")
            };
            if ui.add_enabled(can_send, send_btn).clicked() {
                let calc_name = self.editor_name.trim().to_string();
                let file_type = DOWNLOAD_TYPE_CHOICES[self.editor_type_idx].0;
                let data = encode_utf16le(&self.editor_text);
                let prepared = PreparedSendFile {
                    calc_name: calc_name.clone(),
                    file_type,
                    data,
                };
                self.spawn_usb(move |client, tx| {
                    let res = client
                        .send_file(&prepared)
                        .map(|()| calc_name)
                        .map_err(|e| e.to_string());
                    let _ = tx.send(WorkerEvent::FileSent(res));
                });
            }
        });

        let edit_ftype = DOWNLOAD_TYPE_CHOICES[self.editor_type_idx].0;
        if matches!(
            edit_ftype,
            PrimeFileType::Program | PrimeFileType::AppProgram
        ) && !self.editor_text.trim().is_empty()
        {
            if self.lint_issues.is_empty() {
                ui.colored_label(self.theme.lint_ok_color(), "HP PPL lint: 0 issues");
            } else {
                let err_color = self.theme.lint_err_color();
                ui.colored_label(
                    err_color,
                    format!("HP PPL lint: {} issue(s)", self.lint_issues.len()),
                );
                egui::ScrollArea::vertical()
                    .id_salt("lint_issues_scroll")
                    .max_height(76.0)
                    .show(ui, |ui| {
                        for issue in &self.lint_issues {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(format!("• {issue}"))
                                        .color(err_color)
                                        .small(),
                                )
                                .wrap(),
                            );
                        }
                    });
            }
        }

        let resp = egui::ScrollArea::vertical()
            .id_salt("editor_scroll")
            .max_height(250.0)
            .show(ui, |ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut self.editor_text)
                        .code_editor()
                        .desired_rows(12)
                        .desired_width(f32::INFINITY),
                )
            });
        if resp.inner.changed() {
            self.refresh_lint();
        }
    }
}

impl eframe::App for PrimeApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_events(ctx);

        // Support drag-and-drop onto the window
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        if let Some(first) = dropped.into_iter().next() {
            self.load_file(first);
        }

        egui::TopBottomPanel::top("toolbar").show(ctx, |ui| {
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                let connected = !self.devices.is_empty();
                let dot_color = if connected {
                    self.theme.status_connected()
                } else {
                    self.theme.status_disconnected()
                };
                let (dot_rect, _) =
                    ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                ui.painter()
                    .circle_filled(dot_rect.center(), 4.0, dot_color);

                if self.devices.is_empty() {
                    ui.weak("No calculator");
                } else if self.devices.len() == 1 {
                    let d = &self.devices[0];
                    ui.label(format!(
                        "{} (0x{:04X})",
                        d.model.display_name(),
                        d.product_id
                    ));
                } else {
                    let label = self
                        .devices
                        .get(self.selected_idx)
                        .map(|d| format!("{} (0x{:04X})", d.model.display_name(), d.product_id))
                        .unwrap_or_else(|| "Select calculator".into());
                    egui::ComboBox::from_id_salt("device_picker")
                        .selected_text(label)
                        .show_ui(ui, |ui| {
                            for (idx, dev) in self.devices.iter().enumerate() {
                                let text = format!(
                                    "{} (IN {}B / OUT {}B)",
                                    dev.model.display_name(),
                                    dev.report_sizes.input_bytes,
                                    dev.report_sizes.output_bytes
                                );
                                ui.selectable_value(&mut self.selected_idx, idx, text);
                            }
                        });
                }

                let scan_btn = if !connected && !self.busy {
                    primary_button(self.theme, "Scan USB")
                } else {
                    egui::Button::new("Scan USB")
                };
                if ui.add_enabled(!self.busy, scan_btn).clicked() {
                    self.scan_devices();
                }

                let has_dev = connected && !self.busy;
                if ui.add_enabled(has_dev, egui::Button::new("Ping")).clicked() {
                    self.spawn_usb(|client, tx| {
                        let res = client
                            .check_ready()
                            .map(|b| b.len())
                            .map_err(|e| e.to_string());
                        let _ = tx.send(WorkerEvent::ReadyPing(res));
                    });
                }
                if ui.add_enabled(has_dev, egui::Button::new("Info")).clicked() {
                    self.spawn_usb(|client, tx| {
                        let res = client
                            .get_info()
                            .map(|i| i.strings)
                            .map_err(|e| e.to_string());
                        let _ = tx.send(WorkerEvent::InfoFetched(res));
                    });
                }
                if ui
                    .add_enabled(has_dev, egui::Button::new("Sync Clock"))
                    .clicked()
                {
                    self.spawn_usb(|client, tx| {
                        let res = client.sync_date_time_now().map_err(|e| e.to_string());
                        let _ = tx.send(WorkerEvent::ClockSynced(res));
                    });
                }
                if ui
                    .add_enabled(has_dev, egui::Button::new("Screenshot"))
                    .clicked()
                {
                    self.spawn_usb(|client, tx| {
                        let res = client
                            .recv_screen(10)
                            .map(|s| (s.payload, s.format_code))
                            .map_err(|e| e.to_string());
                        let _ = tx.send(WorkerEvent::ScreenCaptured(res));
                    });
                }
                if ui
                    .add_enabled(has_dev, egui::Button::new("Backup..."))
                    .clicked()
                {
                    if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                        self.spawn_usb(move |client, tx| {
                            let res = (|| -> Result<(usize, PathBuf), String> {
                                let vars = client.recv_backup().map_err(|e| e.to_string())?;
                                std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
                                for v in &vars {
                                    let out = dir.join(output_filename_for(&v.name, v.file_type));
                                    std::fs::write(out, &v.data).map_err(|e| e.to_string())?;
                                }
                                Ok((vars.len(), dir))
                            })();
                            let _ = tx.send(WorkerEvent::BackupCompleted(res));
                        });
                    }
                }

                if ui
                    .selectable_label(self.show_keypad, "Keypad")
                    .on_hover_text("Show/hide experimental Virtual Keypad (0xEC)")
                    .clicked()
                {
                    self.show_keypad = !self.show_keypad;
                }

                if ui
                    .button(self.theme.label())
                    .on_hover_text("Toggle Dark / Light theme")
                    .clicked()
                {
                    self.theme = self.theme.toggled();
                    apply_hp_prime_style(ctx, self.theme);
                }

                if self.busy {
                    ui.spinner();
                }
            });
            ui.add_space(4.0);
        });

        egui::TopBottomPanel::bottom("log_panel")
            .resizable(true)
            .min_height(110.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Activity Log");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_enabled(!self.logs.is_empty(), egui::Button::new("Clear"))
                            .clicked()
                        {
                            self.logs.clear();
                        }
                        if ui
                            .add_enabled(!self.logs.is_empty(), egui::Button::new("Copy"))
                            .clicked()
                        {
                            ctx.copy_text(self.logs.join("\n"));
                        }
                    });
                });
                egui::ScrollArea::vertical()
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        for line in &self.logs {
                            ui.monospace(line);
                        }
                    });
            });

        self.render_screen_panel(ctx);
        self.render_explorer_panel(ctx);

        if self.live_monitor {
            ctx.request_repaint_after(Duration::from_millis(500));
            if !self.busy
                && !self.devices.is_empty()
                && self.last_monitor_poll.elapsed() >= Duration::from_millis(1500)
            {
                self.last_monitor_poll = Instant::now();
                self.spawn_usb(|client, tx| {
                    let res = client
                        .recv_screen(10)
                        .map(|s| (s.payload, s.format_code))
                        .map_err(|e| e.to_string());
                    let _ = tx.send(WorkerEvent::ScreenCaptured(res));
                });
            }
        }

        egui::CentralPanel::default().show(ctx, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("central_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.heading("Send & Inspect File");
                    ui.weak(
                        "Drop a file or .hpappdir folder (.hpprgm, .hpnote, .hpapp, .ppl, .hpppl).",
                    );
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Choose File...").clicked() {
                            if let Some(path) = rfd::FileDialog::new()
                                .add_filter(
                                    "HP Prime Files",
                                    &[
                                        "hpprgm", "hpapp", "hpappdir", "hpnote", "hplist",
                                        "hpmatrix", "ppl", "hpppl", "txt",
                                    ],
                                )
                                .pick_file()
                            {
                                self.load_file(path);
                            }
                        }
                        if ui.button("Choose .hpappdir Folder...").clicked() {
                            if let Some(path) = rfd::FileDialog::new().pick_folder() {
                                self.load_file(path);
                            }
                        }
                        if ui.button("New App...").clicked() {
                            if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                                let base_name = if self.editor_name.trim().is_empty() {
                                    "NewPrimeApp".to_string()
                                } else {
                                    self.editor_name.trim().to_string()
                                };
                                match scaffold_app_bundle(&folder, &base_name) {
                                    Ok(appdir) => {
                                        self.log(format!("Scaffolded {}", appdir.display()));
                                        self.load_file(appdir);
                                    }
                                    Err(e) => self.log(format!("Scaffold failed: {e}")),
                                }
                            }
                        }
                    });

                    if let Some(p) = &self.selected_file {
                        ui.add_space(4.0);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(p.display().to_string()).monospace(),
                            )
                            .wrap(),
                        );
                    }

                    if self.selected_file.is_some() {
                        ui.add_space(6.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Calculator name:");
                            ui.add(
                                egui::TextEdit::singleline(&mut self.override_name)
                                    .desired_width(140.0),
                            );
                            egui::ComboBox::from_id_salt("file_type_box")
                                .selected_text(FILE_TYPE_CHOICES[self.override_type_idx].1)
                                .show_ui(ui, |ui| {
                                    for (idx, (_, name)) in FILE_TYPE_CHOICES.iter().enumerate() {
                                        ui.selectable_value(&mut self.override_type_idx, idx, *name);
                                    }
                                });
                            let can_send = !self.devices.is_empty() && !self.busy;
                            let send_btn = if can_send {
                                primary_button(self.theme, "Send to Calculator")
                            } else {
                                egui::Button::new("Send to Calculator")
                            };
                            if ui.add_enabled(can_send, send_btn).clicked() {
                                if let Some(path) = self.selected_file.clone() {
                                    let name_override = (!self.override_name.trim().is_empty())
                                        .then(|| self.override_name.trim().to_string());
                                    let type_override = FILE_TYPE_CHOICES[self.override_type_idx].0;
                                    self.spawn_usb(move |client, tx| {
                                        let res = (|| -> Result<String, String> {
                                            let prepared = prepare_file_for_send(
                                                &path,
                                                name_override.as_deref(),
                                                type_override,
                                                false,
                                            )
                                            .map_err(|e| e.to_string())?;
                                            let sent_name = prepared.calc_name.clone();
                                            client
                                                .send_file(&prepared)
                                                .map_err(|e| e.to_string())?;
                                            Ok(sent_name)
                                        })();
                                        let _ = tx.send(WorkerEvent::FileSent(res));
                                    });
                                }
                            }
                        });
                    }

                    if let Some(info) = &self.inspected {
                        ui.separator();
                        ui.label(format!(
                            "Type: {} | Size: {} bytes | Format: {}",
                            info.file_type,
                            info.total_bytes,
                            info.format.describe()
                        ));
                    }

                    self.render_editor_section(ui);

                    let has_dev = !self.devices.is_empty() && !self.busy;
                    ui.separator();
                    ui.heading("Get Object & Send Message");
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Object name:");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.download_name)
                                .desired_width(140.0)
                                .hint_text("e.g. MYPROG"),
                        );
                        egui::ComboBox::from_id_salt("download_type_box")
                            .selected_text(DOWNLOAD_TYPE_CHOICES[self.download_type_idx].1)
                            .show_ui(ui, |ui| {
                                for (idx, (_, name)) in DOWNLOAD_TYPE_CHOICES.iter().enumerate() {
                                    ui.selectable_value(&mut self.download_type_idx, idx, *name);
                                }
                            });
                        let can_download = has_dev && !self.download_name.trim().is_empty();
                        if ui
                            .add_enabled(can_download, egui::Button::new("Download..."))
                            .clicked()
                        {
                            let calc_name = self.download_name.trim().to_string();
                            let file_type = DOWNLOAD_TYPE_CHOICES[self.download_type_idx].0;
                            let suggested = output_filename_for(&calc_name, file_type);
                            if let Some(dest) =
                                rfd::FileDialog::new().set_file_name(&suggested).save_file()
                            {
                                self.spawn_usb(move |client, tx| {
                                    let res = (|| -> Result<(String, PathBuf, bool), String> {
                                        let var = client
                                            .recv_file(&calc_name, file_type)
                                            .map_err(|e| e.to_string())?
                                            .ok_or_else(|| {
                                                format!(
                                                    "Object '{calc_name}' was not found on calculator"
                                                )
                                            })?;
                                        std::fs::write(&dest, &var.data)
                                            .map_err(|e| e.to_string())?;
                                        Ok((var.name, dest, var.crc_valid))
                                    })();
                                    let _ = tx.send(WorkerEvent::FileDownloaded(res));
                                });
                            }
                        }
                    });

                    ui.horizontal_wrapped(|ui| {
                        ui.label("Chat message:");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.chat_message)
                                .desired_width(240.0)
                                .hint_text("Send banner text to calculator"),
                        );
                        let can_chat = has_dev && !self.chat_message.trim().is_empty();
                        if ui
                            .add_enabled(can_chat, egui::Button::new("Send Chat"))
                            .clicked()
                        {
                            let msg = self.chat_message.clone();
                            self.spawn_usb(move |client, tx| {
                                let len = msg.len();
                                let res = client
                                    .send_chat(&msg)
                                    .map(|()| len)
                                    .map_err(|e| e.to_string());
                                let _ = tx.send(WorkerEvent::ChatSent(res));
                            });
                        }
                    });
                });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn window_icon_decodes_cleanly() {
        let icon = load_window_icon().expect("embedded icon-256.png should decode");
        assert_eq!((icon.width, icon.height), (256, 256));
        assert_eq!(icon.rgba.len(), 256 * 256 * 4);
    }

    #[test]
    fn virtual_keypad_codes_are_valid_and_unique() {
        let mut seen = BTreeSet::new();
        for row in PRIME_KEYPAD {
            assert_eq!(row.len(), 5);
            for key in *row {
                assert!(
                    key.code <= 49,
                    "keycode {} ('{}') exceeds 0..=49 matrix",
                    key.code,
                    key.label
                );
                assert!(
                    seen.insert(key.code),
                    "duplicate keycode {} in keypad grid",
                    key.code
                );
            }
        }
        assert!(seen.contains(&5)); // Home
        assert!(seen.contains(&30)); // Enter
        assert!(seen.contains(&4)); // Esc
    }
}
