//! The window. Collection runs on background threads so the window opens at once.

use crate::check::Check;
use crate::collect::{self, Reading};
use crate::data::{self, Facts, Level, Section};
use crate::update::{self, Release};
use eframe::egui::{self, Color32, RichText};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::thread::Thread;
use std::time::{Duration, Instant};

pub const ACCENT: Color32 = Color32::from_rgb(0x12, 0xa5, 0x94);
const HISTORY: usize = 120;

#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Overview,
    Hardware,
    Sensors,
    Health,
    Test,
    About,
}

enum Msg {
    Overview(Vec<Section>, Facts),
    Hardware(Vec<Section>),
    Health(Vec<Section>, Facts),
    Sensors(Vec<Reading>),
    Update(Result<Option<Release>, String>, bool),
    InstallFailed(String),
}

#[derive(Default)]
struct History {
    values: Vec<f32>,
    min: f32,
    max: f32,
}

struct App {
    demo: bool,
    tab: Tab,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    overview: Option<Vec<Section>>,
    hardware: Option<Vec<Section>>,
    health: Option<Vec<Section>>,
    facts: Facts,
    readings: Vec<Reading>,
    history: HashMap<String, History>,
    /// The sensor thread samples only while this is set, so idle costs nothing.
    watch_sensors: Arc<AtomicBool>,
    sensor_thread: Option<Thread>,
    release: Option<Release>,
    show_update: bool,
    installing: bool,
    update_status: String,
    mask: bool,
    search: String,
    status: String,
    changes: Option<Vec<String>>,
    check: Check,
}

pub fn run(demo: bool, start_on_sensors: bool) -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Chip_Spec")
            .with_app_id("Chip_Spec")
            .with_inner_size([940.0, 660.0])
            .with_min_inner_size([620.0, 420.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Chip_Spec",
        options,
        Box::new(move |cc| Ok(Box::new(App::new(cc, demo, start_on_sensors)))),
    )
}

/// One text font instead of egui's four keeps the program small (no emoji glyphs).
fn set_font(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::empty();
    let font = egui::FontData::from_static(include_bytes!("../assets/Ubuntu-Light.ttf"));
    fonts.font_data.insert("ubuntu".into(), Arc::new(font));
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        fonts.families.insert(family, vec!["ubuntu".into()]);
    }
    ctx.set_fonts(fonts);
}

/// Runs `work` off the UI thread and wakes the window with its result.
fn spawn(ctx: &egui::Context, tx: &Sender<Msg>, work: impl FnOnce() -> Msg + Send + 'static) {
    let (ctx, tx) = (ctx.clone(), tx.clone());
    std::thread::spawn(move || {
        if tx.send(work()).is_ok() {
            ctx.request_repaint();
        }
    });
}

fn sensor_thread(ctx: egui::Context, tx: Sender<Msg>, watch: Arc<AtomicBool>, demo: bool) -> Thread {
    let handle = std::thread::spawn(move || {
        let mut sensors = None;
        let mut last = Instant::now();
        let mut tick = 0;
        loop {
            if !watch.load(Ordering::Relaxed) {
                std::thread::park();
                continue;
            }
            tick += 1;
            let readings = if demo {
                collect::demo_readings(tick)
            } else {
                let sensors = sensors.get_or_insert_with(collect::Sensors::new);
                let seconds = last.elapsed().as_secs_f32();
                last = Instant::now();
                sensors.read(seconds)
            };
            if tx.send(Msg::Sensors(readings)).is_err() {
                return;
            }
            ctx.request_repaint();
            std::thread::sleep(Duration::from_secs(1));
        }
    });
    handle.thread().clone()
}

fn config_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    let base = std::env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(not(windows))]
    let base = std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"));
    base.map(|b| b.join("Chip_Spec"))
}

fn downloads_dir() -> Option<PathBuf> {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })?;
    Some(PathBuf::from(home).join("Downloads"))
}

impl App {
    fn new(cc: &eframe::CreationContext, demo: bool, start_on_sensors: bool) -> Self {
        set_font(&cc.egui_ctx);
        cc.egui_ctx.all_styles_mut(|style| {
            style.spacing.item_spacing = egui::vec2(10.0, 8.0);
            style.spacing.button_padding = egui::vec2(12.0, 5.0);
            style.visuals.selection.bg_fill = ACCENT;
            style.visuals.selection.stroke.color = Color32::WHITE;
            style.visuals.hyperlink_color = ACCENT;
        });
        let (tx, rx) = channel();
        let app = App {
            demo,
            tab: if start_on_sensors { Tab::Sensors } else { Tab::Overview },
            tx,
            rx,
            overview: None,
            hardware: None,
            health: None,
            facts: Facts::default(),
            readings: Vec::new(),
            history: HashMap::new(),
            watch_sensors: Arc::new(AtomicBool::new(false)),
            sensor_thread: None,
            release: None,
            show_update: false,
            installing: false,
            update_status: String::new(),
            mask: true,
            search: String::new(),
            status: String::new(),
            changes: None,
            check: Check::default(),
        };
        app.collect(&cc.egui_ctx);
        if !demo {
            app.check_update(&cc.egui_ctx, false);
        }
        app
    }

    fn collect(&self, ctx: &egui::Context) {
        if self.demo {
            let (overview, hardware, health, facts) = collect::demo();
            let _ = self.tx.send(Msg::Overview(overview, facts.clone()));
            let _ = self.tx.send(Msg::Hardware(hardware));
            let _ = self.tx.send(Msg::Health(health, facts));
            return;
        }
        let (ctx2, tx) = (ctx.clone(), self.tx.clone());
        std::thread::spawn(move || {
            let (overview, mut facts) = collect::overview();
            let _ = tx.send(Msg::Overview(overview, facts.clone()));
            ctx2.request_repaint();
            let health = collect::health(&mut facts);
            let _ = tx.send(Msg::Health(health, facts));
            ctx2.request_repaint();
        });
        spawn(ctx, &self.tx, || Msg::Hardware(collect::hardware()));
    }

    fn check_update(&self, ctx: &egui::Context, asked: bool) {
        spawn(ctx, &self.tx, move || Msg::Update(update::check(), asked));
    }

    fn receive(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Overview(s, facts) => {
                    self.overview = Some(s);
                    self.facts = facts;
                }
                Msg::Hardware(s) => self.hardware = Some(s),
                Msg::Health(s, facts) => {
                    self.health = Some(s);
                    self.facts = facts;
                }
                Msg::Sensors(readings) => {
                    for r in &readings {
                        let h = self
                            .history
                            .entry(format!("{}/{}", r.group, r.name))
                            .or_insert_with(|| History {
                                values: Vec::new(),
                                min: r.value,
                                max: r.value,
                            });
                        h.values.push(r.value);
                        if h.values.len() > HISTORY {
                            h.values.remove(0);
                        }
                        h.min = h.min.min(r.value);
                        h.max = h.max.max(r.value);
                    }
                    self.readings = readings;
                }
                Msg::Update(result, asked) => match result {
                    Ok(Some(release)) => {
                        self.update_status = format!("Version {} is available.", release.version);
                        self.release = Some(release);
                        self.show_update = true;
                    }
                    Ok(None) => self.update_status = "You have the latest version.".to_string(),
                    // A failed automatic check (offline, no release yet) stays quiet.
                    Err(e) if asked => self.update_status = format!("Could not check for updates: {e}"),
                    Err(_) => self.update_status.clear(),
                },
                Msg::InstallFailed(e) => {
                    self.installing = false;
                    self.update_status = format!("Update failed: {e}");
                }
            }
        }
    }

    /// All collected sections, for the report and the snapshot.
    fn all_sections(&self) -> Vec<Section> {
        [&self.overview, &self.hardware, &self.health]
            .into_iter()
            .flatten()
            .flatten()
            .cloned()
            .chain(self.check.section())
            .collect()
    }

    fn loaded(&self) -> bool {
        self.overview.is_some() && self.hardware.is_some() && self.health.is_some()
    }

    fn header(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            for (tab, name) in [
                (Tab::Overview, "Overview"),
                (Tab::Hardware, "Hardware"),
                (Tab::Sensors, "Sensors"),
                (Tab::Health, "Health"),
                (Tab::Test, "Test"),
                (Tab::About, "About"),
            ] {
                if ui
                    .selectable_label(self.tab == tab, RichText::new(name).size(15.0))
                    .clicked()
                {
                    self.tab = tab;
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some(release) = &self.release {
                    let label = RichText::new(format!("Update to {}", release.version)).color(Color32::WHITE);
                    if ui.add(egui::Button::new(label).fill(ACCENT)).clicked() {
                        self.show_update = true;
                    }
                }
            });
        });
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Refresh").clicked() {
                    self.collect(ui.ctx());
                }
                if ui
                    .add_enabled(self.loaded(), egui::Button::new("Save report"))
                    .clicked()
                {
                    self.save_report();
                }
                if ui
                    .add_enabled(self.loaded(), egui::Button::new("Copy report"))
                    .clicked()
                {
                    ui.ctx().copy_text(data::report(&self.all_sections(), self.mask));
                    self.status = "Report copied.".to_string();
                }
                ui.checkbox(&mut self.mask, "Hide IDs")
                    .on_hover_text("Hides serial numbers, addresses and owner names, on screen and in reports");
            });
        });
    }

    fn save_report(&mut self) {
        let report = data::report(&self.all_sections(), self.mask);
        self.status = match downloads_dir() {
            Some(dir) => {
                let path = dir.join("Chip_Spec-report.txt");
                match std::fs::write(&path, report) {
                    Ok(()) => format!("Saved to {}", path.display()),
                    Err(e) => format!("Could not save the report: {e}"),
                }
            }
            None => "Could not find your Downloads folder.".to_string(),
        };
    }

    fn snapshot(&mut self, save: bool) {
        let Some(path) = config_dir().map(|d| d.join("snapshot.txt")) else {
            return;
        };
        let now = data::inventory(&self.all_sections());
        if save {
            let written = path
                .parent()
                .map(std::fs::create_dir_all)
                .transpose()
                .and_then(|_| std::fs::write(&path, now));
            self.status = match written {
                Ok(()) => "Snapshot saved. Compare against it later.".to_string(),
                Err(e) => format!("Could not save the snapshot: {e}"),
            };
            self.changes = None;
        } else {
            match std::fs::read_to_string(&path) {
                Ok(old) => self.changes = Some(data::changes(&old, &now)),
                Err(_) => self.status = "No snapshot yet. Save one first.".to_string(),
            }
        }
    }

    fn health_tab(&mut self, ui: &mut egui::Ui) {
        for (level, message) in data::verdicts(&self.facts) {
            let (mark, color) = match level {
                Level::Good => ("Good", ACCENT),
                Level::Warn => ("Watch", Color32::from_rgb(0xd9, 0x8a, 0x00)),
                Level::Bad => ("Problem", Color32::from_rgb(0xd1, 0x34, 0x38)),
            };
            ui.horizontal(|ui| {
                ui.add_sized(
                    [64.0, 18.0],
                    egui::Label::new(RichText::new(mark).color(color).strong()),
                );
                ui.label(message);
            });
        }
        ui.add_space(8.0);
        card(ui, &data::ai_readiness(&self.facts), false);
        match &self.health {
            Some(sections) => sections.iter().for_each(|s| card(ui, s, self.mask)),
            None => loading(ui),
        }

        ui.add_space(8.0);
        ui.heading("Has anything changed?");
        ui.label("Save a snapshot of this computer's parts, then compare later to spot swapped or missing hardware.");
        let ready = self.loaded() && !self.demo;
        ui.horizontal(|ui| {
            if ui.add_enabled(ready, egui::Button::new("Save snapshot")).clicked() {
                self.snapshot(true);
            }
            if ui.add_enabled(ready, egui::Button::new("Compare")).clicked() {
                self.snapshot(false);
            }
        });
        match &self.changes {
            Some(c) if c.is_empty() => {
                ui.label("No hardware changes since the snapshot.");
            }
            Some(c) => c.iter().for_each(|line| {
                ui.monospace(line);
            }),
            None => {}
        }
    }

    fn sensors_tab(&mut self, ui: &mut egui::Ui) {
        if self.readings.is_empty() {
            return loading(ui);
        }
        let mut groups: Vec<&str> = self.readings.iter().map(|r| r.group).collect();
        groups.dedup();
        for group in groups {
            ui.add_space(6.0);
            ui.heading(group);
            egui::Grid::new(group)
                .num_columns(4)
                .striped(true)
                .spacing([18.0, 6.0])
                .show(ui, |ui| {
                    for r in self.readings.iter().filter(|r| r.group == group) {
                        name_cell(ui, 190.0, RichText::new(&r.name));
                        ui.add_sized([130.0, 18.0], egui::Label::new(RichText::new(&r.shown).strong()));
                        if let Some(h) = self.history.get(&format!("{}/{}", r.group, r.name)) {
                            sparkline(ui, h);
                            if r.group == "Temperatures" {
                                ui.weak(format!("min {:.0}  max {:.0}", h.min, h.max));
                            }
                        }
                        ui.end_row();
                    }
                });
        }
        if !self.readings.iter().any(|r| r.group == "Temperatures") {
            ui.add_space(10.0);
            ui.weak("This computer does not expose temperature sensors to apps.");
        }
        if !self.readings.iter().any(|r| r.group == "Fans") {
            ui.add_space(6.0);
            ui.weak("No fan speeds are exposed: the computer is fanless, or its system only shares them with a kernel driver.");
        }
    }

    fn about_tab(&mut self, ui: &mut egui::Ui) {
        ui.add_space(30.0);
        ui.vertical_centered(|ui| {
            ui.heading(RichText::new("Chip_Spec").size(32.0).color(ACCENT));
            ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
            ui.add_space(14.0);
            ui.label(
                RichText::new("An NRVL Product. Created by NRVL in NRVL Labs.")
                    .size(16.0)
                    .strong(),
            );
            ui.add_space(14.0);
            ui.hyperlink_to("Source code and releases", "https://github.com/princenrvl/Chip_Spec");
            ui.add_space(14.0);
            if ui.button("Check for updates").clicked() {
                self.update_status = "Checking...".to_string();
                self.check_update(ui.ctx(), true);
            }
            ui.label(&self.update_status);
        });
    }

    fn update_window(&mut self, ctx: &egui::Context) {
        let Some(release) = self.release.clone() else { return };
        if !self.show_update {
            return;
        }
        egui::Window::new(format!("Version {} is available", release.version))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.set_width(420.0);
                ui.strong("What's new");
                egui::ScrollArea::vertical()
                    .max_height(240.0)
                    .show(ui, |ui| ui.label(&release.notes));
                ui.separator();
                if self.installing {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Downloading and checking. Chip_Spec will restart by itself.");
                    });
                    return;
                }
                if self.update_status.starts_with("Update failed") {
                    ui.colored_label(Color32::from_rgb(0xd1, 0x34, 0x38), &self.update_status);
                }
                ui.horizontal(|ui| {
                    if ui.button("Update and restart").clicked() {
                        self.installing = true;
                        let release = release.clone();
                        spawn(ui.ctx(), &self.tx, move || {
                            // Only returns when it fails: success restarts the app.
                            Msg::InstallFailed(update::install(&release).err().unwrap_or_default())
                        });
                    }
                    if ui.button("Later").clicked() {
                        self.show_update = false;
                    }
                });
            });
    }
}

fn loading(ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.spinner();
        ui.label("Reading your computer...");
    });
}

/// A fixed-width, left-aligned first column, so cards line up.
fn name_cell(ui: &mut egui::Ui, width: f32, text: RichText) {
    ui.allocate_ui_with_layout(
        egui::vec2(width, 18.0),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_min_width(width);
            ui.add(egui::Label::new(text).truncate());
        },
    );
}

fn card(ui: &mut egui::Ui, section: &Section, mask: bool) {
    let hidden;
    let section = if mask {
        hidden = data::masked(section);
        &hidden
    } else {
        section
    };
    egui::Frame::group(ui.style())
        .corner_radius(8)
        .inner_margin(12)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(&section.title).strong().color(ACCENT));
            egui::Grid::new(ui.next_auto_id())
                .num_columns(2)
                .spacing([16.0, 4.0])
                .show(ui, |ui| {
                    for (key, value) in &section.rows {
                        name_cell(ui, 180.0, RichText::new(key).weak());
                        ui.add(egui::Label::new(value).wrap());
                        ui.end_row();
                    }
                });
        });
}

fn sparkline(ui: &mut egui::Ui, h: &History) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(160.0, 18.0), egui::Sense::hover());
    let low = h.values.iter().copied().fold(f32::MAX, f32::min);
    let high = h.values.iter().copied().fold(f32::MIN, f32::max);
    let span = (high - low).max(1.0);
    let step = rect.width() / (HISTORY - 1) as f32;
    let points: Vec<egui::Pos2> = h
        .values
        .iter()
        .enumerate()
        .map(|(i, v)| {
            egui::pos2(
                rect.left() + i as f32 * step,
                rect.bottom() - (v - low) / span * rect.height(),
            )
        })
        .collect();
    ui.painter()
        .add(egui::Shape::line(points, egui::Stroke::new(1.5, ACCENT)));
}

impl eframe::App for App {
    fn logic(&mut self, _: &egui::Context, _: &mut eframe::Frame) {
        self.receive();
    }

    fn raw_input_hook(&mut self, _: &egui::Context, input: &mut egui::RawInput) {
        self.check.capture(input);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        if self.tab != Tab::Test {
            self.check.stop();
        } else if self.check.screen_test(ui) {
            return;
        }
        let watching = self.tab == Tab::Sensors;
        if self.watch_sensors.swap(watching, Ordering::Relaxed) != watching && watching {
            self.wake_sensors(ui.ctx());
        }

        egui::Panel::top("tabs").show(ui, |ui| {
            ui.add_space(6.0);
            self.header(ui);
            ui.add_space(4.0);
        });
        if !self.status.is_empty() {
            egui::Panel::bottom("status").show(ui, |ui| ui.weak(&self.status));
        }
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt(self.tab as u8)
                .auto_shrink(false)
                .show(ui, |ui| match self.tab {
                    Tab::Overview => match &self.overview {
                        Some(sections) => sections.iter().for_each(|s| card(ui, s, self.mask)),
                        None => loading(ui),
                    },
                    Tab::Hardware => match &self.hardware {
                        Some(sections) => {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.search)
                                    .hint_text("Search hardware")
                                    .desired_width(260.0),
                            );
                            let needle = self.search.to_lowercase();
                            let found = |s: &&Section| {
                                needle.is_empty()
                                    || s.title.to_lowercase().contains(&needle)
                                    || s.rows.iter().any(|(k, v)| {
                                        k.to_lowercase().contains(&needle) || v.to_lowercase().contains(&needle)
                                    })
                            };
                            sections.iter().filter(found).for_each(|s| card(ui, s, self.mask));
                        }
                        None => loading(ui),
                    },
                    Tab::Sensors => self.sensors_tab(ui),
                    Tab::Health => self.health_tab(ui),
                    Tab::Test => self.check.ui(ui),
                    Tab::About => self.about_tab(ui),
                });
        });
        let ctx = ui.ctx().clone();
        self.update_window(&ctx);
    }
}

impl App {
    /// Starts the sensor thread on first use and wakes it afterwards.
    fn wake_sensors(&mut self, ctx: &egui::Context) {
        self.sensor_thread
            .get_or_insert_with(|| sensor_thread(ctx.clone(), self.tx.clone(), self.watch_sensors.clone(), self.demo))
            .unpark();
    }
}
