#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod audio;
#[cfg(windows)]
mod tray;
#[cfg(windows)]
mod virtual_mic;

use std::time::Duration;

use audio::{AudioRoute, AudioStatus, Devices, Endpoint, is_system_input, unique_device_index};
use eframe::egui::{self, Color32, Pos2, Rect, Stroke};
use openeq::dsp::{BAND_COUNT, FilterKind, Settings};
use openeq::presets::{self, Preset, PresetSource};

const ACCENT: Color32 = Color32::from_rgb(96, 214, 183);
const PLOT_FLOOR: f64 = -24.0;
const PLOT_CEILING: f64 = 24.0;

fn main() -> eframe::Result {
    #[cfg(windows)]
    if std::env::args_os().nth(1).as_deref()
        == Some(std::ffi::OsStr::new("--name-virtual-microphone"))
    {
        if virtual_mic::name_virtual_microphone().is_err() {
            std::process::exit(1);
        }
        return Ok(());
    }

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([860.0, 720.0])
            .with_min_inner_size([560.0, 520.0]),
        ..Default::default()
    };
    eframe::run_native(
        "OpenEQ",
        options,
        Box::new(|context| {
            context.egui_ctx.set_visuals(egui::Visuals::dark());
            Ok(Box::new(OpenEq::new()))
        }),
    )
}

struct OpenEq {
    devices: Option<Devices>,
    microphone: Option<usize>,
    virtual_output: Option<String>,
    route: Option<AudioRoute>,
    settings: Settings,
    pending_update: bool,
    selected_band: usize,
    show_advanced: bool,
    presets: Vec<Preset>,
    selected_preset: Option<usize>,
    notice: Option<Result<String, String>>,
    #[cfg(windows)]
    tray: Option<tray::Tray>,
    quitting: bool,
    hide_next_frame: bool,
    hidden_window: bool,
}

impl OpenEq {
    fn new() -> Self {
        let mut presets = presets::built_in();
        presets.extend(presets::installed_sonar_presets());
        let mut app = Self {
            devices: None,
            microphone: None,
            virtual_output: None,
            route: None,
            settings: Settings::default(),
            pending_update: false,
            selected_band: 0,
            show_advanced: true,
            presets,
            selected_preset: Some(0),
            notice: None,
            #[cfg(windows)]
            tray: tray::Tray::new(false),
            quitting: false,
            hide_next_frame: false,
            hidden_window: false,
        };
        app.refresh_devices();
        app
    }

    fn refresh_devices(&mut self) {
        #[cfg(windows)]
        let naming_notice = virtual_mic::name_virtual_microphone()
            .err()
            .map(|error| Err(format!("Could not name the OpenEQ microphone: {error}")));
        #[cfg(not(windows))]
        let naming_notice = None;
        #[cfg(windows)]
        {
            self.virtual_output = virtual_mic::virtual_output_name();
        }
        match Devices::discover() {
            Ok(mut devices) => {
                let previous = self
                    .microphone
                    .and_then(|index| self.devices.as_ref()?.microphones.get(index))
                    .map(|endpoint| endpoint.name.clone());
                devices.microphones.retain(|endpoint| {
                    !is_system_input(&endpoint.name) && !is_virtual_microphone(&endpoint.name)
                });
                self.microphone = previous
                    .and_then(|name| {
                        devices
                            .microphones
                            .iter()
                            .position(|endpoint| endpoint.name == name)
                    })
                    .or_else(|| default_microphone(&devices.microphones));
                self.devices = Some(devices);
                self.notice = naming_notice;
            }
            Err(error) => self.notice = Some(Err(format!("Could not list audio devices: {error}"))),
        }
    }

    fn virtual_output_index(&self) -> Option<usize> {
        let name = self.virtual_output.as_deref()?;
        unique_device_index(
            self.devices
                .as_ref()?
                .outputs
                .iter()
                .map(|endpoint| endpoint.name.as_str()),
            name,
        )
    }

    fn sample_rate(&self) -> u32 {
        self.route
            .as_ref()
            .map(|route| route.output_rate)
            .or_else(|| {
                let output = self
                    .devices
                    .as_ref()?
                    .outputs
                    .get(self.virtual_output_index()?)?;
                output.sample_rate
            })
            .unwrap_or(48_000)
    }

    fn start(&mut self) {
        let Some(devices) = &self.devices else {
            return;
        };
        let Some(input) = self
            .microphone
            .and_then(|index| devices.microphones.get(index))
        else {
            return;
        };
        let Some(output) = self
            .virtual_output_index()
            .and_then(|index| devices.outputs.get(index))
        else {
            self.notice = Some(Err(
                "OpenEQ's audio route is not available. Install VB-CABLE, then select Refresh."
                    .into(),
            ));
            return;
        };
        match AudioRoute::start(input, output, self.settings) {
            Ok(route) => {
                self.route = Some(route);
                self.pending_update = false;
                self.notice = None;
            }
            Err(error) => self.notice = Some(Err(error)),
        }
        #[cfg(windows)]
        if let Some(tray) = &self.tray {
            tray.set_running(self.route.is_some());
        }
    }

    fn stop(&mut self) {
        self.route = None;
        #[cfg(windows)]
        if let Some(tray) = &self.tray {
            tray.set_running(false);
        }
    }

    fn status_panel(&mut self, ui: &mut egui::Ui, status: Option<AudioStatus>) {
        let running = self.route.is_some();
        let ready = self.microphone.is_some() && self.virtual_output.is_some();
        egui::Frame::group(ui.style())
            .inner_margin(16.0)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let (dot, title, detail) = if running {
                        (
                            ACCENT,
                            "OpenEQ is live",
                            "Your voice is being sent to Discord, Zoom, and other apps.",
                        )
                    } else if !ready {
                        (
                            ui.visuals().warn_fg_color,
                            "Set up needed",
                            "Install VB-CABLE and select your microphone to start.",
                        )
                    } else {
                        (
                            ui.visuals().weak_text_color(),
                            "Ready to start",
                            "Pick a voice preset below, then press Start.",
                        )
                    };
                    let (dot_rect, _) =
                        ui.allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::hover());
                    ui.painter().circle_filled(dot_rect.center(), 6.0, dot);
                    ui.vertical(|ui| {
                        ui.label(egui::RichText::new(title).strong().size(17.0));
                        ui.weak(detail);
                    });
                });
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if running {
                        if ui
                            .add(
                                egui::Button::new("Stop sending audio")
                                    .min_size(egui::vec2(ui.available_width(), 38.0)),
                            )
                            .clicked()
                        {
                            self.stop();
                        }
                    } else {
                        let button = egui::Button::new(
                            egui::RichText::new("Start OpenEQ")
                                .strong()
                                .color(Color32::from_rgb(12, 26, 22)),
                        )
                        .min_size(egui::vec2(ui.available_width(), 38.0))
                        .fill(ACCENT);
                        if ui.add_enabled(ready, button).clicked() {
                            self.start();
                        }
                    }
                });
                if let Some(status) = status {
                    ui.add_space(10.0);
                    show_audio_status(ui, status);
                }
            });
    }

    fn microphone_step(&mut self, ui: &mut egui::Ui) {
        step_heading(ui, 1, "Your microphone", "The physical mic you speak into.");
        let running = self.route.is_some();
        ui.add_enabled_ui(!running, |ui| {
            if let Some(devices) = &self.devices {
                let selected = self
                    .microphone
                    .and_then(|index| devices.microphones.get(index))
                    .map_or("Select your microphone", |endpoint| endpoint.name.as_str());
                egui::ComboBox::from_id_salt("microphone")
                    .width(ui.available_width())
                    .selected_text(selected)
                    .show_ui(ui, |ui| {
                        for (index, device) in devices.microphones.iter().enumerate() {
                            ui.selectable_value(
                                &mut self.microphone,
                                Some(index),
                                clean_device_name(&device.name),
                            );
                        }
                    });
            }
            ui.horizontal(|ui| {
                if ui.button("Refresh devices").clicked() {
                    self.refresh_devices();
                }
                if running {
                    ui.weak("Stop OpenEQ to change the microphone.");
                }
            });
        });
    }

    fn preset_step(&mut self, ui: &mut egui::Ui) {
        step_heading(
            ui,
            2,
            "Your voice",
            "Choose how you want to sound. No EQ knowledge needed.",
        );
        ui.horizontal_wrapped(|ui| {
            let mut requested = self.selected_preset;
            for (index, preset) in self.presets.iter().enumerate() {
                if preset.source != PresetSource::BuiltIn {
                    continue;
                }
                let selected = self.selected_preset == Some(index);
                if ui
                    .add(
                        egui::Button::new(&preset.name)
                            .selected(selected)
                            .min_size(egui::vec2(0.0, 32.0)),
                    )
                    .clicked()
                {
                    requested = Some(index);
                }
            }
            if let Some(index) = requested
                && Some(index) != self.selected_preset
                && let Err(error) = self.select_preset(index)
            {
                self.notice = Some(Err(error));
            }
        });
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            let mut source = None;
            egui::ComboBox::from_id_salt("sonar-presets")
                .selected_text(
                    self.selected_preset
                        .filter(|index| self.presets[*index].source == PresetSource::Sonar)
                        .map_or("SteelSeries Sonar presets", |index| {
                            self.presets[index].name.as_str()
                        }),
                )
                .show_ui(ui, |ui| {
                    for (index, preset) in self.presets.iter().enumerate() {
                        if preset.source == PresetSource::Sonar
                            && ui
                                .selectable_label(self.selected_preset == Some(index), &preset.name)
                                .clicked()
                        {
                            source = Some(index);
                        }
                    }
                });
            if let Some(index) = source
                && let Err(error) = self.select_preset(index)
            {
                self.notice = Some(Err(error));
            }
            if ui.button("Import Sonar…").clicked()
                && let Err(error) = self.import_preset()
            {
                self.notice = Some(Err(format!("Sonar import failed: {error}")));
            }
        });
    }

    fn output_step(&mut self, ui: &mut egui::Ui) {
        step_heading(
            ui,
            3,
            "Use it in other apps",
            "OpenEQ sends your voice through a virtual microphone.",
        );
        let available = self.virtual_output.is_some();
        ui.horizontal_wrapped(|ui| {
            if available {
                ui.label(egui::RichText::new("Ready").strong().color(ACCENT));
                ui.label("· In Discord, Zoom, or OBS choose");
                ui.code("OpenEQ");
                ui.label("as the microphone.");
            } else {
                ui.label(egui::RichText::new("Setup needed").strong().color(ui.visuals().warn_fg_color));
                ui.label("· VB-CABLE is not installed. Run the OpenEQ installer or install it from VB-Audio.");
            }
        });
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            if ui.button("Check for other apps").clicked() {
                #[cfg(windows)]
                {
                    self.notice =
                        Some(virtual_mic::repair_names().map_err(|error| error.to_string()));
                }
                self.refresh_devices();
            }
            if self.route.is_some() {
                ui.weak(
                    "Keep OpenEQ running while you talk. Closing the window keeps it in the tray.",
                );
            }
        });
    }

    fn advanced_eq(&mut self, ui: &mut egui::Ui) {
        let before = self.settings;
        let sample_rate = self.sample_rate();
        let max_frequency = maximum_frequency(sample_rate);
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut self.settings.enabled, "Equalizer on");
            ui.label("Volume trim");
            ui.add(
                egui::DragValue::new(&mut self.settings.preamp_db)
                    .range(-30.0..=30.0)
                    .suffix(" dB")
                    .fixed_decimals(1)
                    .speed(0.1),
            );
            ui.weak("Lower it if the meter hits the top.");
        });

        draw_response(ui, &mut self.settings, &mut self.selected_band, sample_rate);
        ui.horizontal_wrapped(|ui| {
            for index in 0..BAND_COUNT {
                let label = format!(
                    "{} {}",
                    if self.settings.bands[index].enabled {
                        "on"
                    } else {
                        "off"
                    },
                    index + 1
                );
                ui.selectable_value(&mut self.selected_band, index, label);
            }
        });

        let band = &mut self.settings.bands[self.selected_band];
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut band.enabled, "Band on");
            egui::ComboBox::from_id_salt("filter_type")
                .selected_text(band.kind.label())
                .show_ui(ui, |ui| {
                    for kind in FilterKind::ALL {
                        ui.selectable_value(&mut band.kind, kind, kind.label());
                    }
                });
            ui.add(
                egui::DragValue::new(&mut band.frequency_hz)
                    .range(1.0..=max_frequency.max(1.0))
                    .clamp_existing_to_range(false)
                    .suffix(" Hz")
                    .speed(1.0),
            );
            ui.add_enabled(
                band.kind.uses_gain(),
                egui::DragValue::new(&mut band.gain_db)
                    .range(-30.0..=30.0)
                    .suffix(" dB")
                    .fixed_decimals(1)
                    .speed(0.1),
            );
            ui.add(
                egui::DragValue::new(&mut band.q)
                    .range(0.01..=100.0)
                    .prefix("Q ")
                    .fixed_decimals(3)
                    .speed(0.01),
            );
        });
        ui.weak(
            "Tip: drag the dots on the graph. A narrow Q only changes a small frequency range.",
        );
        if before != self.settings {
            self.settings_changed();
        }
    }

    fn import_preset(&mut self) -> Result<(), String> {
        let Some(path) = rfd::FileDialog::new()
            .add_filter(
                "Sonar preset or database",
                &["json", "db", "sqlite", "sqlite3"],
            )
            .pick_file()
        else {
            return Ok(());
        };
        if path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
        {
            let name = path.file_stem().map_or_else(
                || "Imported preset".into(),
                |name| name.to_string_lossy().into_owned(),
            );
            let json = std::fs::read_to_string(&path).map_err(|error| error.to_string())?;
            let settings = presets::from_sonar_json(&json)?;
            settings.design(self.sample_rate())?;
            self.presets.push(Preset {
                name,
                settings,
                source: PresetSource::Imported,
            });
            self.select_preset(self.presets.len() - 1)?;
            return Ok(());
        }
        let imported = presets::from_sonar_database(&path).map_err(|error| error.to_string())?;
        let count = imported.presets.len();
        let first = self.presets.len();
        self.presets.extend(imported.presets);
        if count > 0 {
            self.select_preset(first)?;
        }
        self.notice = Some(Ok(format!(
            "Imported {count} microphone presets; skipped {} incompatible records.",
            imported.skipped
        )));
        Ok(())
    }

    fn select_preset(&mut self, index: usize) -> Result<(), String> {
        let settings = self.presets[index].settings;
        settings.design(self.sample_rate())?;
        self.settings = settings;
        self.selected_preset = Some(index);
        self.pending_update = true;
        self.notice = None;
        Ok(())
    }

    fn settings_changed(&mut self) {
        self.pending_update = true;
        self.selected_preset = None;
    }

    fn send_update(&mut self) {
        let Some(route) = &mut self.route else {
            return;
        };
        if self.pending_update {
            match self.settings.design(route.output_rate) {
                Ok(design) => self.pending_update = !route.try_update(design),
                Err(_) => self.pending_update = false,
            }
        }
    }

    fn check_audio(&mut self, context: &egui::Context) -> Option<AudioStatus> {
        let status = self.route.as_ref()?.status();
        if let Some(error) = status.error {
            self.stop();
            self.notice = Some(Err(error.into()));
            return None;
        }
        context.request_repaint_after(Duration::from_millis(80));
        Some(status)
    }

    fn has_tray(&self) -> bool {
        #[cfg(windows)]
        {
            self.tray.is_some()
        }
        #[cfg(not(windows))]
        {
            false
        }
    }

    fn hidden(&self) -> bool {
        self.hidden_window
    }
    #[cfg(windows)]
    fn handle_tray(&mut self, context: &egui::Context) {
        while let Some(command) = tray::poll() {
            match command {
                tray::TrayCommand::Show => {
                    self.hidden_window = false;
                    context.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    context.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
                tray::TrayCommand::Toggle => {
                    if self.route.is_some() {
                        self.stop();
                    } else {
                        self.start();
                    }
                }
                tray::TrayCommand::Repair => {
                    self.notice =
                        Some(virtual_mic::repair_names().map_err(|error| error.to_string()));
                    self.refresh_devices();
                }
                tray::TrayCommand::Quit => {
                    self.quitting = true;
                    context.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
    }
}

impl eframe::App for OpenEq {
    fn update(&mut self, context: &egui::Context, _frame: &mut eframe::Frame) {
        #[cfg(windows)]
        self.handle_tray(context);
        if self.hidden() {
            context.request_repaint_after(Duration::from_millis(250));
            return;
        }
        if !self.quitting
            && context.input(|input| input.viewport().close_requested())
            && self.has_tray()
        {
            context.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.hide_next_frame = true;
            context.request_repaint();
        }
        if std::mem::take(&mut self.hide_next_frame) {
            self.hidden_window = true;
            context.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }
        let status = self.check_audio(context);
        egui::CentralPanel::default().show(context, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.heading(egui::RichText::new("OpenEQ").size(30.0).color(ACCENT));
                    ui.weak("Better microphone sound in three simple steps.");
                    ui.add_space(12.0);
                    self.status_panel(ui, status);
                    ui.add_space(14.0);
                    self.microphone_step(ui);
                    ui.add_space(14.0);
                    self.preset_step(ui);
                    ui.add_space(14.0);
                    self.output_step(ui);
                    ui.add_space(14.0);
                    let response = egui::CollapsingHeader::new("Advanced EQ")
                        .default_open(self.show_advanced)
                        .show(ui, |ui| self.advanced_eq(ui));
                    self.show_advanced = response.openness > 0.5;
                    if let Err(error) = self.settings.design(self.sample_rate()) {
                        ui.colored_label(ui.visuals().error_fg_color, error);
                    }
                    match &self.notice {
                        Some(Ok(message)) => {
                            ui.label(message);
                        }
                        Some(Err(message)) => {
                            ui.colored_label(ui.visuals().error_fg_color, message);
                        }
                        None => {}
                    }
                });
        });
        #[cfg(not(windows))]
        {
            let _ = &self.quitting;
        }
        self.send_update();
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.quitting = true;
    }
}

fn step_heading(ui: &mut egui::Ui, number: usize, title: &str, hint: &str) {
    ui.horizontal(|ui| {
        let (badge, _) = ui.allocate_exact_size(egui::vec2(22.0, 22.0), egui::Sense::hover());
        ui.painter()
            .circle_filled(badge.center(), 11.0, ACCENT.gamma_multiply(0.22));
        ui.painter().text(
            badge.center(),
            egui::Align2::CENTER_CENTER,
            number.to_string(),
            egui::FontId::proportional(12.0),
            ACCENT,
        );
        ui.label(egui::RichText::new(title).strong().size(17.0));
    });
    ui.weak(hint);
    ui.add_space(6.0);
}

fn is_virtual_microphone(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.contains("vb-audio") || name.contains("cable output") || name.contains("openeq")
}

fn clean_device_name(name: &str) -> &str {
    name.split(" (").next().map_or(name, |short| short.trim())
}

fn default_microphone(endpoints: &[Endpoint]) -> Option<usize> {
    endpoints
        .iter()
        .position(|endpoint| {
            let name = endpoint.name.to_ascii_lowercase();
            name.contains("microphone") || name.contains("mic")
        })
        .or(if endpoints.is_empty() { None } else { Some(0) })
}

fn maximum_frequency(sample_rate: u32) -> f64 {
    (f64::from(sample_rate) * 0.4995).min(20_000.0)
}

fn draw_response(
    ui: &mut egui::Ui,
    settings: &mut Settings,
    selected: &mut usize,
    sample_rate: u32,
) {
    let min_freq: f64 = 20.0;
    let max_freq = maximum_frequency(sample_rate);
    if max_freq <= min_freq {
        return;
    }
    let (response, painter) = ui.allocate_painter(
        egui::vec2(ui.available_width(), 248.0),
        egui::Sense::click_and_drag(),
    );
    let plot = Rect::from_min_max(
        response.rect.min + egui::vec2(42.0, 12.0),
        response.rect.max - egui::vec2(16.0, 26.0),
    );
    let log_span = (max_freq / min_freq).ln();
    let x = |frequency: f64| {
        plot.left() + plot.width() * ((frequency / min_freq).ln() / log_span).clamp(0.0, 1.0) as f32
    };
    let y = |gain: f64| {
        let fraction =
            (gain.clamp(PLOT_FLOOR, PLOT_CEILING) - PLOT_FLOOR) / (PLOT_CEILING - PLOT_FLOOR);
        plot.bottom() - plot.height() * fraction as f32
    };
    let marker = |frequency, gain| Pos2::new(x(frequency), y(gain));
    let marker_gain = |band: &openeq::dsp::Band| {
        if band.kind.uses_gain() {
            band.gain_db
        } else {
            0.0
        }
    };

    painter.rect_filled(response.rect, 6.0, ui.visuals().extreme_bg_color);
    let text_color = ui.visuals().weak_text_color();
    let grid = Stroke::new(1.0_f32, ui.visuals().widgets.noninteractive.bg_stroke.color);
    let font = egui::FontId::monospace(10.0);
    for (frequency, label) in [
        (20.0, "20"),
        (50.0, "50"),
        (100.0, "100"),
        (200.0, "200"),
        (500.0, "500"),
        (1_000.0, "1k"),
        (2_000.0, "2k"),
        (5_000.0, "5k"),
        (10_000.0, "10k"),
        (20_000.0, "20k"),
    ] {
        if frequency <= max_freq {
            let column = x(frequency);
            painter.vline(column, plot.y_range(), grid);
            painter.text(
                Pos2::new(column, plot.bottom() + 6.0),
                egui::Align2::CENTER_TOP,
                label,
                font.clone(),
                text_color,
            );
        }
    }
    for gain in [-24, -12, 0, 12, 24] {
        let row = y(f64::from(gain));
        painter.hline(plot.x_range(), row, grid);
        painter.text(
            Pos2::new(plot.left() - 6.0, row),
            egui::Align2::RIGHT_CENTER,
            format!("{gain:+}"),
            font.clone(),
            text_color,
        );
    }

    let active_drag = ui.make_persistent_id("dragged_band");
    if response.drag_started() || response.clicked() {
        let start = ui
            .input(|input| input.pointer.press_origin())
            .or(response.interact_pointer_pos());
        let hit = start.and_then(|position| {
            settings
                .bands
                .iter()
                .enumerate()
                .filter_map(|(index, band)| {
                    let distance = marker(band.frequency_hz, marker_gain(band)).distance(position);
                    (distance <= 15.0).then_some((index, distance))
                })
                .min_by(|left, right| left.1.total_cmp(&right.1))
                .map(|(index, _)| index)
        });
        ui.data_mut(|data| data.insert_temp(active_drag, hit));
        if let Some(index) = hit {
            *selected = index;
        }
    }
    if response.dragged()
        && let Some(index) = ui
            .data(|data| data.get_temp::<Option<usize>>(active_drag))
            .flatten()
        && let Some(position) = response.interact_pointer_pos()
    {
        let band = &mut settings.bands[index];
        let horizontal = ((position.x - plot.left()) / plot.width()).clamp(0.0, 1.0);
        band.frequency_hz = (min_freq * (f64::from(horizontal) * log_span).exp())
            .round()
            .min(max_freq);
        if band.kind.uses_gain() {
            let vertical = ((plot.bottom() - position.y) / plot.height()).clamp(0.0, 1.0);
            let gain = PLOT_FLOOR + f64::from(vertical) * (PLOT_CEILING - PLOT_FLOOR);
            band.gain_db = (10.0 * gain).round() / 10.0;
        }
    }

    if let Ok(design) = settings.design(sample_rate) {
        let points: Vec<_> = (0..=360)
            .map(|step| {
                let frequency = min_freq * (f64::from(step) / 360.0 * log_span).exp();
                let gain = design.response_db(frequency);
                marker(frequency, gain)
            })
            .collect();
        painter.add(egui::Shape::line(points, Stroke::new(2.0_f32, ACCENT)));
    }
    for (index, band) in settings.bands.iter().enumerate() {
        let position = marker(band.frequency_hz, marker_gain(band));
        let color = if band.enabled { ACCENT } else { text_color };
        let radius = if index == *selected { 8.0 } else { 5.0 };
        painter.circle_filled(position, radius, color);
        if index == *selected {
            painter.text(
                position,
                egui::Align2::CENTER_CENTER,
                index + 1,
                font.clone(),
                Color32::BLACK,
            );
        }
    }
}

fn show_audio_status(ui: &mut egui::Ui, status: AudioStatus) {
    let db = 20.0 * status.peak.max(0.001).log10();
    ui.add(
        egui::ProgressBar::new(((db + 60.0) / 60.0).clamp(0.0, 1.0))
            .fill(if db >= 0.0 {
                ui.visuals().error_fg_color
            } else {
                ACCENT
            })
            .text(format!("Your voice level: {db:+.1} dBFS")),
    );
    if status.clipped > 0 || status.underruns > 0 || status.dropped > 0 {
        ui.weak(format!(
            "Clipped frames: {}  ·  Buffer underruns: {}  ·  Dropped input frames: {}",
            status.clipped, status.underruns, status.dropped
        ));
    }
}
