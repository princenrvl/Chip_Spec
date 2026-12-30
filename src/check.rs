//! Hands-on tests for someone buying a used computer: screen, keyboard, pointer, speakers, microphone.
//! Nothing is recorded or saved: the microphone only drives a level meter.

use crate::data::Section;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use eframe::egui::{self, Color32, Key, RichText, ViewportCommand};
use std::collections::HashSet;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const NAMES: [&str; 5] = ["Screen", "Keyboard", "Mouse or trackpad", "Speakers", "Microphone"];
const COLORS: [Color32; 5] = [
    Color32::BLACK,
    Color32::WHITE,
    Color32::RED,
    Color32::GREEN,
    Color32::BLUE,
];
const RATE: u32 = 44_100;

#[derive(Default)]
pub struct Check {
    results: [Option<bool>; 5],
    /// Colour being shown, and whether the window was already full screen.
    screen: Option<(usize, bool)>,
    keys_on: bool,
    pressed: HashSet<Key>,
    pointer: [bool; 4],
    output_name: Option<String>,
    mic: Option<Mic>,
    mic_error: String,
}

struct Mic {
    _stream: cpal::Stream,
    name: String,
    /// Loudest sample since the last frame, and since the start, as `f32` bits.
    level: Arc<AtomicU32>,
    peak: Arc<AtomicU32>,
    started: Instant,
    shown: f32,
}

impl Check {
    /// The results for the report, once anything has been marked.
    pub fn section(&self) -> Option<Section> {
        self.results.iter().any(Option::is_some).then(|| {
            let mut s = Section::new("Used computer check");
            for (name, result) in NAMES.iter().zip(self.results) {
                s.row(*name, verdict(result));
            }
            s
        })
    }

    /// Releases the microphone and keyboard when the tab is left.
    pub fn stop(&mut self) {
        self.mic = None;
        self.keys_on = false;
        // The default speaker may change while the tab is away.
        self.output_name = None;
    }

    /// While the keyboard test runs, every key belongs to it and presses nothing else.
    pub fn capture(&mut self, input: &mut egui::RawInput) {
        if !self.keys_on {
            return;
        }
        input.events.retain(|event| match event {
            egui::Event::Key {
                key,
                physical_key,
                pressed,
                ..
            } => {
                if *pressed {
                    self.pressed.insert(physical_key.unwrap_or(*key));
                }
                false
            }
            egui::Event::Text(_) | egui::Event::Copy | egui::Event::Cut | egui::Event::Paste(_) => false,
            _ => true,
        });
    }

    /// Draws the full-screen colour test. Returns false when it is not running.
    pub fn screen_test(&mut self, ui: &mut egui::Ui) -> bool {
        let Some((index, was_full)) = self.screen else {
            return false;
        };
        let ctx = ui.ctx().clone();
        let (next, quit) = ctx.input(|i| {
            (
                i.pointer.any_click() || i.key_pressed(Key::Space) || i.key_pressed(Key::ArrowRight),
                i.key_pressed(Key::Escape),
            )
        });
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(COLORS[index]))
            .show(ui, |ui| {
                if index == 0 {
                    ui.colored_label(
                        Color32::DARK_GRAY,
                        "Click for the next colour. Esc stops. Look for dots that differ.",
                    );
                }
            });
        if quit || (next && index + 1 == COLORS.len()) {
            self.screen = None;
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(was_full));
        } else if next {
            self.screen = Some((index + 1, was_full));
            ctx.request_repaint();
        }
        true
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        ui.label("Checking a used computer? Try each part, then mark it. Results are added to the report.");
        self.block(
            ui,
            0,
            "Shows plain colours full screen, on this monitor only.",
            |check, ui| {
                if ui.button("Start screen test").clicked() {
                    let full = ui.ctx().input(|i| i.viewport().fullscreen.unwrap_or(false));
                    check.keys_on = false;
                    check.screen = Some((0, full));
                    ui.ctx().send_viewport_cmd(ViewportCommand::Fullscreen(true));
                }
            },
        );
        self.block(
            ui,
            1,
            "Press every key; it lights up. Fn and keys the system reserves (such as media keys) cannot be seen. Quit shortcuts still quit.",
            Check::keyboard,
        );
        self.block(
            ui,
            2,
            "Left click, right click, middle click and scroll inside the box.",
            Check::pointer,
        );
        self.block(ui, 3, "Plays a short tone on one side at a time.", Check::speakers);
        self.block(
            ui,
            4,
            "Speak and watch the bar move. Nothing is recorded.",
            Check::microphone,
        );
    }

    fn block(&mut self, ui: &mut egui::Ui, at: usize, help: &str, body: impl FnOnce(&mut Self, &mut egui::Ui)) {
        egui::Frame::group(ui.style())
            .corner_radius(8)
            .inner_margin(12)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new(NAMES[at]).strong());
                    ui.weak(verdict(self.results[at]));
                });
                ui.weak(help);
                body(self, ui);
                ui.horizontal(|ui| {
                    if ui.button("Works").clicked() {
                        self.results[at] = Some(true);
                    }
                    if ui.button("Has a problem").clicked() {
                        self.results[at] = Some(false);
                    }
                });
            });
    }

    fn keyboard(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let label = if self.keys_on {
                "Stop keyboard test"
            } else {
                "Start keyboard test"
            };
            if ui.button(label).clicked() {
                self.keys_on = !self.keys_on;
                self.pressed.clear();
            }
            if self.keys_on {
                ui.label(format!("{} keys seen", self.pressed.len()));
            }
        });
        if !self.keys_on {
            return;
        }
        let command = if cfg!(target_os = "macos") { "Cmd" } else { "Win" };
        use Key::*;
        let rows: [&[(&str, Key)]; 6] = [
            &[
                ("Esc", Escape),
                ("F1", F1),
                ("F2", F2),
                ("F3", F3),
                ("F4", F4),
                ("F5", F5),
                ("F6", F6),
                ("F7", F7),
                ("F8", F8),
                ("F9", F9),
                ("F10", F10),
                ("F11", F11),
                ("F12", F12),
            ],
            &[
                ("`", Backtick),
                ("1", Num1),
                ("2", Num2),
                ("3", Num3),
                ("4", Num4),
                ("5", Num5),
                ("6", Num6),
                ("7", Num7),
                ("8", Num8),
                ("9", Num9),
                ("0", Num0),
                ("-", Minus),
                ("=", Equals),
                ("Backspace", Backspace),
            ],
            &[
                ("Tab", Tab),
                ("Q", Q),
                ("W", W),
                ("E", E),
                ("R", R),
                ("T", T),
                ("Y", Y),
                ("U", U),
                ("I", I),
                ("O", O),
                ("P", P),
                ("[", OpenBracket),
                ("]", CloseBracket),
                ("\\", Backslash),
            ],
            &[
                ("Caps", CapsLock),
                ("A", A),
                ("S", S),
                ("D", D),
                ("F", F),
                ("G", G),
                ("H", H),
                ("J", J),
                ("K", K),
                ("L", L),
                (";", Semicolon),
                ("'", Quote),
                ("Enter", Enter),
            ],
            &[
                ("Shift", ShiftLeft),
                ("Z", Z),
                ("X", X),
                ("C", C),
                ("V", V),
                ("B", B),
                ("N", N),
                ("M", M),
                (",", Comma),
                (".", Period),
                ("/", Slash),
                ("Shift", ShiftRight),
            ],
            &[
                ("Ctrl", ControlLeft),
                ("Alt", AltLeft),
                (command, SuperLeft),
                ("Space", Space),
                (command, SuperRight),
                ("Alt", AltRight),
                ("Ctrl", ControlRight),
                ("Left", ArrowLeft),
                ("Up", ArrowUp),
                ("Down", ArrowDown),
                ("Right", ArrowRight),
            ],
        ];
        ui.spacing_mut().item_spacing = egui::vec2(3.0, 3.0);
        ui.spacing_mut().button_padding = egui::vec2(5.0, 3.0);
        for row in rows {
            ui.horizontal_wrapped(|ui| {
                for (name, key) in row {
                    let seen = self.pressed.contains(key);
                    let text = RichText::new(*name).size(12.0);
                    let text = if seen { text.color(Color32::WHITE) } else { text };
                    let fill = if seen {
                        crate::ui::ACCENT
                    } else {
                        ui.visuals().faint_bg_color
                    };
                    ui.add(egui::Label::new(text.background_color(fill)).selectable(false));
                    ui.add_space(4.0);
                }
            });
        }
    }

    fn pointer(&mut self, ui: &mut egui::Ui) {
        let (rect, response) = ui.allocate_exact_size(egui::vec2(260.0, 70.0), egui::Sense::click());
        ui.painter().rect_stroke(
            rect,
            6.0,
            ui.visuals().widgets.noninteractive.bg_stroke,
            egui::StrokeKind::Inside,
        );
        let scrolled = response.hovered() && ui.input(|i| i.smooth_scroll_delta != egui::Vec2::ZERO);
        let now = [
            response.clicked(),
            response.secondary_clicked(),
            response.middle_clicked(),
            scrolled,
        ];
        for (seen, now) in self.pointer.iter_mut().zip(now) {
            *seen |= now;
        }
        let list: Vec<String> = ["Left", "Right", "Middle", "Scroll"]
            .iter()
            .zip(self.pointer)
            .map(|(name, seen)| format!("{name}: {}", if seen { "yes" } else { "not yet" }))
            .collect();
        ui.label(list.join("    "));
    }

    fn speakers(&mut self, ui: &mut egui::Ui) {
        let name = self.output_name.get_or_insert_with(|| {
            let device = cpal::default_host().default_output_device();
            device
                .and_then(|d| d.description().ok())
                .map(|d| d.name().to_string())
                .unwrap_or_default()
        });
        if !name.is_empty() {
            ui.label(format!("Playing through: {name}"));
        }
        ui.horizontal(|ui| {
            if ui.button("Play left").clicked() {
                play(true);
            }
            if ui.button("Play right").clicked() {
                play(false);
            }
        });
    }

    fn microphone(&mut self, ui: &mut egui::Ui) {
        if ui
            .button(if self.mic.is_some() {
                "Stop microphone"
            } else {
                "Start microphone"
            })
            .clicked()
        {
            self.mic_error.clear();
            self.mic = match self.mic.take() {
                Some(_) => None,
                None => listen()
                    .map_err(|e| self.mic_error = format!("Could not open the microphone: {e}"))
                    .ok(),
            };
        }
        if let Some(mic) = &mut self.mic {
            let level = f32::from_bits(mic.level.swap(0, Ordering::Relaxed));
            mic.shown = level.max(mic.shown * 0.8);
            ui.label(format!("Listening to: {}", mic.name));
            ui.add(
                egui::ProgressBar::new(mic.shown.sqrt().min(1.0))
                    .desired_width(260.0)
                    .fill(crate::ui::ACCENT),
            );
            if mic.started.elapsed() > Duration::from_secs(3) && f32::from_bits(mic.peak.load(Ordering::Relaxed)) == 0.0
            {
                ui.label("Only silence so far. Allow microphone access for Chip_Spec in the system privacy settings.");
            }
            ui.ctx().request_repaint_after(Duration::from_millis(80));
        }
        if !self.mic_error.is_empty() {
            ui.label(&self.mic_error);
        }
    }
}

fn verdict(result: Option<bool>) -> &'static str {
    match result {
        Some(true) => "Passed",
        Some(false) => "Failed",
        None => "Not tested",
    }
}

fn listen() -> Result<Mic, cpal::Error> {
    let device = cpal::default_host()
        .default_input_device()
        .ok_or_else(|| cpal::Error::new(cpal::ErrorKind::DeviceNotAvailable))?;
    let name = device.description().map(|d| d.name().to_string()).unwrap_or_default();
    let config = device.default_input_config()?;
    let (level, peak) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicU32::new(0)));
    let (l, p) = (level.clone(), peak.clone());
    // Positive floats compare the same as their bit patterns, so `fetch_max` works on them.
    let heard = move |sample: f32| {
        l.fetch_max(sample.abs().to_bits(), Ordering::Relaxed);
        p.fetch_max(sample.abs().to_bits(), Ordering::Relaxed);
    };
    let stream = match config.sample_format() {
        cpal::SampleFormat::F32 => open::<f32>(&device, config.config(), heard),
        cpal::SampleFormat::I16 => open::<i16>(&device, config.config(), heard),
        cpal::SampleFormat::I32 => open::<i32>(&device, config.config(), heard),
        cpal::SampleFormat::U16 => open::<u16>(&device, config.config(), heard),
        _ => Err(cpal::Error::new(cpal::ErrorKind::UnsupportedConfig)),
    }?;
    stream.play()?;
    Ok(Mic {
        _stream: stream,
        name,
        level,
        peak,
        started: Instant::now(),
        shown: 0.0,
    })
}

fn open<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    heard: impl Fn(f32) + Send + 'static,
) -> Result<cpal::Stream, cpal::Error>
where
    T: cpal::SizedSample,
    f32: cpal::FromSample<T>,
{
    let data = move |samples: &[T], _: &cpal::InputCallbackInfo| {
        samples
            .iter()
            .for_each(|s| heard(<f32 as cpal::FromSample<T>>::from_sample_(*s)));
    };
    device.build_input_stream(config, data, |_| {}, None)
}

/// One second of 440 Hz in a single stereo channel, as a WAV file.
fn tone(left: bool) -> Vec<u8> {
    let data_len = RATE * 4;
    let mut wav = Vec::with_capacity(44 + data_len as usize);
    wav.extend(b"RIFF");
    wav.extend((36 + data_len).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    for field in [1u16, 2] {
        wav.extend(field.to_le_bytes());
    }
    wav.extend(RATE.to_le_bytes());
    wav.extend((RATE * 4).to_le_bytes());
    for field in [4u16, 16] {
        wav.extend(field.to_le_bytes());
    }
    wav.extend(b"data");
    wav.extend(data_len.to_le_bytes());
    for n in 0..RATE {
        // Fade the ends so the tone does not click.
        let fade = (n.min(RATE - n) as f32 / 2000.0).min(1.0);
        let t = n as f32 / RATE as f32;
        let sample = ((t * 440.0 * std::f32::consts::TAU).sin() * fade * 9000.0) as i16;
        let pair = if left { [sample, 0] } else { [0, sample] };
        for value in pair {
            wav.extend(value.to_le_bytes());
        }
    }
    wav
}

/// Plays through the system's own player, so no audio output code is needed.
#[cfg(target_os = "macos")]
fn play(left: bool) {
    std::thread::spawn(move || {
        // One file per side and click, so quick clicks cannot swap or delete each other's tone.
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("chip_spec_tone_{}_{n}.wav", std::process::id()));
        if std::fs::write(&path, tone(left)).is_ok() {
            let _ = std::process::Command::new("/usr/bin/afplay").arg(&path).status();
            let _ = std::fs::remove_file(&path);
        }
    });
}

#[cfg(windows)]
fn play(left: bool) {
    use windows_sys::Win32::Media::Audio::{PlaySoundW, SND_MEMORY, SND_SYNC};
    std::thread::spawn(move || {
        let wav = tone(left);
        // SAFETY: with SND_MEMORY the pointer is a complete WAV image, alive until the synchronous call returns.
        unsafe { PlaySoundW(wav.as_ptr().cast(), std::ptr::null_mut(), SND_MEMORY | SND_SYNC) };
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tone_uses_one_channel() {
        let loud = |wav: &[u8], offset: usize| wav[44..].chunks(4).any(|f| f[offset] != 0 || f[offset + 1] != 0);
        let left = tone(true);
        assert_eq!(left.len(), 44 + RATE as usize * 4);
        assert!(loud(&left, 0) && !loud(&left, 2));
        let right = tone(false);
        assert!(!loud(&right, 0) && loud(&right, 2));
    }

    #[test]
    fn results_reach_the_report_only_once_marked() {
        let mut check = Check::default();
        assert!(check.section().is_none());
        check.results[0] = Some(false);
        assert_eq!(check.section().unwrap().rows[0].1, "Failed");
    }
}
