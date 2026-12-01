#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod audio;
#[cfg(windows)]
mod virtual_mic;

use std::time::Duration;

use audio::{AudioRoute, AudioStatus, Devices, Endpoint};
use eframe::egui::{self, Color32, Pos2, Rect, Stroke};
use openeq::dsp::{BAND_COUNT, FilterKind, Settings};
use openeq::presets::{self, Preset};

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
            .with_inner_size([820.0, 670.0])
            .with_min_inner_size([500.0, 430.0]),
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
    output: Option<usize>,
    route: Option<AudioRoute>,
    settings: Settings,
    pending_update: bool,
    selected_band: usize,
    presets: Vec<Preset>,
    selected_preset: Option<usize>,
    notice: Option<Result<String, String>>,
}

impl OpenEq {
    fn new() -> Self {
        let mut app = Self {
            devices: None,
            microphone: None,
            output: None,
            route: None,
            settings: Settings::default(),
            pending_update: false,
            selected_band: 0,
            presets: Vec::new(),
            selected_preset: None,
            notice: None,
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
        match Devices::discover() {
            Ok(devices) => {
                self.microphone = None;
                self.output = devices.outputs.iter().position(|endpoint| {
                    endpoint.name.to_ascii_lowercase().contains("cable input")
                });
                self.devices = Some(devices);
                self.notice = naming_notice;
            }
            Err(error) => self.notice = Some(Err(format!("Could not list audio devices: {error}"))),
        }
    }

    fn sample_rate(&self) -> u32 {
        self.route
            .as_ref()
            .map(|route| route.output_rate)
            .or_else(|| {
                let output = self.devices.as_ref()?.outputs.get(self.output?)?;
                output.sample_rate
            })
            .unwrap_or(48_000)
    }

    fn start(&mut self) {
        let Some(devices) = &self.devices else {
            return;
        };
        let Some((input, output)) = self
            .microphone
            .and_then(|index| devices.microphones.get(index))
            .zip(self.output.and_then(|index| devices.outputs.get(index)))
        else {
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
    }

    fn route_controls(&mut self, ui: &mut egui::Ui) {
        let running = self.route.is_some();
        if let Some(devices) = &self.devices {
            ui.add_enabled_ui(!running, |ui| {
                ui.columns(2, |columns| {
                    columns[0].label("Source microphone");
                    device_picker(
                        &mut columns[0],
                        "microphone",
                        &devices.microphones,
                        &mut self.microphone,
                    );
                    columns[1].label("Send audio to");
                    device_picker(
                        &mut columns[1],
                        "output",
                        &devices.outputs,
                        &mut self.output,
                    );
                });
            });
        }

        ui.horizontal_wrapped(|ui| {
            if running {
                if ui.button("Stop audio").clicked() {
                    self.route = None;
                }
            } else if ui
                .add_enabled(
                    self.microphone.is_some() && self.output.is_some(),
                    egui::Button::new("Start audio"),
                )
                .clicked()
            {
                self.start();
            }
            if ui
                .add_enabled(!running, egui::Button::new("Refresh devices"))
                .clicked()
            {
                self.refresh_devices();
            }
            if let Some(route) = &self.route {
                ui.label(format!("{} → {} Hz", route.input_rate, route.output_rate));
            }
        });
        ui.weak(
            "Send to CABLE Input, then select OpenEQ (or CABLE Output) as your microphone in Discord or Zoom.",
        );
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
            self.presets.push(Preset { name, settings });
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

    fn preset_controls(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            let current_name = self
                .selected_preset
                .map(|index| self.presets[index].name.as_str())
                .unwrap_or("Custom");
            let mut requested = None;
            egui::ComboBox::from_id_salt("presets")
                .selected_text(current_name)
                .show_ui(ui, |ui| {
                    for (index, preset) in self.presets.iter().enumerate() {
                        if ui
                            .selectable_label(self.selected_preset == Some(index), &preset.name)
                            .clicked()
                        {
                            requested = Some(index);
                        }
                    }
                    if self.presets.is_empty() {
                        ui.weak("Import a Sonar preset to populate this list.");
                    }
                });
            if let Some(index) = requested
                && let Err(error) = self.select_preset(index)
            {
                self.notice = Some(Err(error));
            }
            if ui.button("Import Sonar…").clicked()
                && let Err(error) = self.import_preset()
            {
                self.notice = Some(Err(format!("Sonar import failed: {error}")));
            }
            if ui.button("Reset EQ").clicked() {
                self.settings = Settings::default();
                self.settings_changed();
            }
        });
    }

    fn settings_changed(&mut self) {
        self.pending_update = true;
        self.selected_preset = None;
    }

    fn equalizer(&mut self, ui: &mut egui::Ui) {
        self.preset_controls(ui);
        let before = self.settings;
        let sample_rate = self.sample_rate();
        let max_frequency = maximum_frequency(sample_rate);
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut self.settings.enabled, "EQ enabled");
            ui.label("Preamp");
            ui.add(
                egui::DragValue::new(&mut self.settings.preamp_db)
                    .range(-30.0..=30.0)
                    .suffix(" dB")
                    .fixed_decimals(1)
                    .speed(0.1),
            );
        });

        draw_response(ui, &mut self.settings, &mut self.selected_band, sample_rate);
        ui.horizontal_wrapped(|ui| {
            for index in 0..BAND_COUNT {
                let label = format!(
                    "{} {}",
                    if self.settings.bands[index].enabled {
                        "●"
                    } else {
                        "○"
                    },
                    index + 1
                );
                ui.selectable_value(&mut self.selected_band, index, label);
            }
        });

        let band = &mut self.settings.bands[self.selected_band];
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut band.enabled, "Band enabled");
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
        if before != self.settings {
            self.settings_changed();
        }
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
            self.route = None;
            self.notice = Some(Err(error.into()));
            return None;
        }
        context.request_repaint_after(Duration::from_millis(80));
        Some(status)
    }
}

impl eframe::App for OpenEq {
    fn update(&mut self, context: &egui::Context, _frame: &mut eframe::Frame) {
        let status = self.check_audio(context);
        egui::CentralPanel::default().show(context, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.heading(egui::RichText::new("OpenEQ").size(30.0).color(ACCENT));
                    ui.weak("Parametric microphone equalizer");
                    ui.add_space(10.0);
                    egui::Frame::group(ui.style()).show(ui, |ui| self.route_controls(ui));
                    ui.add_space(10.0);
                    self.equalizer(ui);
                    if let Some(status) = status {
                        show_audio_status(ui, status);
                    }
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
        self.send_update();
    }
}

fn device_picker(
    ui: &mut egui::Ui,
    id: &str,
    endpoints: &[Endpoint],
    selected: &mut Option<usize>,
) {
    let text = selected
        .and_then(|index| endpoints.get(index))
        .map_or("Select a device", |endpoint| endpoint.name.as_str());
    egui::ComboBox::from_id_salt(id)
        .width(ui.available_width())
        .selected_text(text)
        .show_ui(ui, |ui| {
            for (index, device) in endpoints.iter().enumerate() {
                ui.selectable_value(selected, Some(index), &device.name);
            }
        });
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
            .text(format!("Output peak: {db:+.1} dBFS")),
    );
    ui.weak(format!(
        "Clipped frames: {}  ·  Buffer underruns: {}  ·  Dropped input frames: {}",
        status.clipped, status.underruns, status.dropped
    ));
}
