//! The window: the picture, a right-click (on a phone: long-press) menu and
//! a few overlays. No panels.

#[cfg(not(target_os = "android"))]
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[cfg(not(target_os = "android"))]
use crossbeam_channel::Receiver;
use egui::{Align2, Color32, FontId, Key, Pos2, Rect, Sense, TextureOptions, Vec2, pos2, vec2};

use crate::config::{Aspect, AutoRecord, Clock, Config, Corner, Overlay, Quality};
use crate::effect::Effect;
use crate::engine::{Cmd, Engine, Status, StreamState, VideoFrame};
use crate::look::{Look, Palette};
use crate::overlay;
use crate::platform::{self, PromptState};

const TOAST_TIME: Duration = Duration::from_secs(4);
const CURSOR_HIDE_AFTER: Duration = Duration::from_millis(2500);
const RED: Color32 = Color32::from_rgb(235, 60, 50);

/// Bitrates offered in the menu, kbit/s; 1500 is the default (the stream lab's
/// pick for links that slow down), others go through the dialog.
const BITRATES: [u32; 5] = [1000, 1500, 2000, 2500, 3500];

struct StreamDraft {
    url: String,
    key: String,
    kbps: u32,
}

/// Which text a native text dialog on a phone is for.
#[derive(Clone, Copy)]
enum PromptTarget {
    OverlayText,
    StreamUrl,
    StreamKey,
}

/// What a text field wants asked: target, dialog title, current value, hidden.
type Ask = Option<(PromptTarget, &'static str, String, bool)>;

pub struct App {
    engine: Engine,
    texture: Option<egui::TextureHandle>,
    picture_size: [usize; 2],
    have_picture: bool,
    /// The custom shader on the window's GPU, and the shader generation it
    /// could not be built for (not tried again).
    effect: Option<Effect>,
    effect_failed: Option<u64>,
    /// The effect's output as egui knows it, with the shader generation and
    /// texture version it was registered for.
    effect_texture: Option<(egui::TextureId, (u64, u64))>,
    showing_effect: bool,
    /// Capture-to-draw delay, smoothed, in milliseconds.
    latency_ms: f32,
    last_pointer_move: Instant,
    stream_dialog: Option<StreamDraft>,
    /// The badge being edited; shown live on the picture until "Done".
    overlay_dialog: Option<Overlay>,
    /// Brightness and contrast are being set; changes show at once and are
    /// saved on "Done".
    picture_dialog: bool,
    /// A native text dialog that is open on a phone.
    pending_prompt: Option<(PromptTarget, platform::Prompt)>,
    #[cfg(not(target_os = "android"))]
    folder_pick: Option<Receiver<Option<PathBuf>>>,
}

impl App {
    pub fn new(engine: Engine) -> Self {
        App {
            engine,
            texture: None,
            picture_size: [0, 0],
            have_picture: false,
            effect: None,
            effect_failed: None,
            effect_texture: None,
            showing_effect: false,
            latency_ms: 0.0,
            last_pointer_move: Instant::now(),
            stream_dialog: None,
            overlay_dialog: None,
            picture_dialog: false,
            pending_prompt: None,
            #[cfg(not(target_os = "android"))]
            folder_pick: None,
        }
    }

    fn take_new_picture(&mut self, ctx: &egui::Context, window: &eframe::Frame) {
        let Some(frame) = self.engine.shared.picture.lock().unwrap().take() else { return };
        let latency = frame.ts.elapsed().as_secs_f32() * 1000.0;
        self.latency_ms =
            if self.latency_ms == 0.0 { latency } else { self.latency_ms * 0.9 + latency * 0.1 };
        let size = [frame.picture.width, frame.picture.height];
        self.showing_effect = self.run_effect(window, &frame);
        if self.showing_effect {
            self.picture_size = size;
            self.have_picture = true;
            return;
        }
        // The stream's feed may still hold the picture: then it is copied.
        let pixels = std::sync::Arc::try_unwrap(frame.picture).map_or_else(|p| p.pixels.clone(), |p| p.pixels);
        let image = egui::ColorImage::new(size, pixels);
        match &mut self.texture {
            Some(texture) => texture.set(image, TextureOptions::LINEAR),
            None => self.texture = Some(ctx.load_texture("video", image, TextureOptions::LINEAR)),
        }
        self.picture_size = size;
        self.have_picture = true;
    }

    /// Runs the custom shader over the picture on the window's GPU. False
    /// when there is none or it cannot run here: the picture is then shown
    /// as it is.
    fn run_effect(&mut self, window: &eframe::Frame, frame: &VideoFrame) -> bool {
        let shader = self.engine.shared.shader.lock().unwrap().clone();
        let (Some(shader), Some(gpu)) = (shader, window.wgpu_render_state()) else {
            self.effect = None;
            return false;
        };
        if self.effect.as_ref().is_none_or(|e| e.generation() != shader.generation) {
            self.effect = None;
            if self.effect_failed == Some(shader.generation) {
                return false;
            }
            match Effect::new(&gpu.device, &shader) {
                Ok(effect) => self.effect = Some(effect),
                Err(e) => {
                    log::warn!("shader: {e}");
                    self.effect_failed = Some(shader.generation);
                    self.engine.shared.status.lock().unwrap().toast = Some((Instant::now(), e));
                    return false;
                }
            }
        }
        let Some(effect) = self.effect.as_mut() else { return false };
        let mouse = *self.engine.shared.mouse.lock().unwrap();
        let output = effect.run(&gpu.device, &gpu.queue, &frame.picture, frame.ts, mouse).clone();
        let key = (shader.generation, effect.version);
        if self.effect_texture.is_none_or(|(_, k)| k != key) {
            let view = output.create_view(&Default::default());
            let mut renderer = gpu.renderer.write();
            let id = match self.effect_texture {
                Some((id, _)) => {
                    renderer.update_egui_texture_from_wgpu_texture(&gpu.device, &view, wgpu::FilterMode::Linear, id);
                    id
                }
                None => renderer.register_native_texture(&gpu.device, &view, wgpu::FilterMode::Linear),
            };
            self.effect_texture = Some((id, key));
        }
        true
    }

    /// The pointer over the picture, for a shader's `iMouse`: where the left
    /// button went down and where it is while held, in picture pixels.
    fn track_mouse(&self, ctx: &egui::Context, picture: Rect) {
        if !self.showing_effect || self.dialog_open() || ctx.any_popup_open() {
            return;
        }
        let (pos, down, pressed) =
            ctx.input(|i| (i.pointer.latest_pos(), i.pointer.primary_down(), i.pointer.primary_pressed()));
        let [w, h] = self.picture_size.map(|v| v as f32);
        let to_pixels = |p: Pos2| {
            let r = (p - picture.min) / picture.size();
            (r.x.clamp(0.0, 1.0) * w, r.y.clamp(0.0, 1.0) * h)
        };
        let mut mouse = self.engine.shared.mouse.lock().unwrap();
        let Some(pos) = pos else {
            mouse.down = false;
            return;
        };
        if pressed && picture.contains(pos) {
            (mouse.click_x, mouse.click_y) = to_pixels(pos);
            mouse.down = true;
        }
        if mouse.down {
            if down {
                (mouse.x, mouse.y) = to_pixels(pos);
            } else {
                mouse.down = false;
            }
        }
    }

    fn toggle_fullscreen(ctx: &egui::Context) {
        let now = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!now));
    }

    fn shortcuts(&mut self, ctx: &egui::Context, config: &Config) {
        if ctx.egui_wants_keyboard_input() || self.dialog_open() {
            return;
        }
        let pressed = |key| ctx.input(|i| i.key_pressed(key) && i.modifiers.is_none());
        if pressed(Key::F11) || pressed(Key::F) {
            Self::toggle_fullscreen(ctx);
        }
        if pressed(Key::Escape) && ctx.input(|i| i.viewport().fullscreen.unwrap_or(false)) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        }
        if pressed(Key::R) {
            self.engine.send(Cmd::ToggleRecord);
        }
        if pressed(Key::S) {
            self.engine.send(Cmd::Split);
        }
        if pressed(Key::I) {
            let show = !config.show_stats;
            self.engine.configure(|c| c.show_stats = show);
        }
        if pressed(Key::O) {
            self.toggle_overlay(config);
        }
        if pressed(Key::T) {
            let palette = config.look.palette.next();
            self.engine.configure(|c| c.look.palette = palette);
        }
    }

    fn dialog_open(&self) -> bool {
        self.stream_dialog.is_some() || self.overlay_dialog.is_some() || self.picture_dialog
    }

    /// Shows or hides the OSD on screen. With nothing to show yet the
    /// settings open instead.
    fn toggle_overlay(&mut self, config: &Config) {
        if config.overlay.text.trim().is_empty() && config.overlay.clock == Clock::Off {
            self.overlay_dialog = Some(Overlay { show: true, ..config.overlay.clone() });
        } else {
            let show = !config.overlay.show;
            self.engine.configure(|c| c.overlay.show = show);
        }
    }

    /// The menu, scrolling where the screen is lower than it (a phone held
    /// sideways).
    fn menu(&mut self, ui: &mut egui::Ui, status: &Status, config: &Config) {
        let room = ui.ctx().content_rect().height() - 24.0;
        egui::ScrollArea::vertical().max_height(room).show(ui, |ui| self.menu_items(ui, status, config));
    }

    fn menu_items(&mut self, ui: &mut egui::Ui, status: &Status, config: &Config) {
        ui.set_min_width(230.0);
        let recording = status.recording.is_some();
        let can_record = status.ffmpeg_found && (status.device.is_some() || recording);

        let label = if recording { "Stop recording" } else { "Record" };
        if ui.add_enabled(can_record, menu_item(label, "R")).clicked() {
            self.engine.send(Cmd::ToggleRecord);
            ui.close();
        }
        if ui.add_enabled(recording, menu_item("Split now", "S")).clicked() {
            self.engine.send(Cmd::Split);
            ui.close();
        }
        if !status.ffmpeg_found {
            ui.weak("ffmpeg not found: no recording");
        }

        ui.menu_button("Auto record", |ui| {
            let choices = [
                (AutoRecord::Off, "Off"),
                (AutoRecord::Connect, "While the device is connected"),
                (AutoRecord::Signal, "One file per flight (by signal)"),
            ];
            for (value, text) in choices {
                if ui.radio(config.auto_record == value, text).clicked() {
                    self.engine.configure(|c| c.auto_record = value);
                    ui.close();
                }
            }
        });
        ui.menu_button("Split every", |ui| {
            for minutes in [0u32, 1, 2, 3, 5, 10, 15, 30] {
                let text = if minutes == 0 { "Off".to_owned() } else { format!("{minutes} min") };
                if ui.radio(config.split_minutes == minutes, text).clicked() {
                    self.engine.configure(|c| c.split_minutes = minutes);
                    ui.close();
                }
            }
        });
        ui.menu_button("Quality", |ui| {
            let choices =
                [(Quality::H264, "Compact (H.264)"), (Quality::Original, "Original (MJPEG, large files)")];
            for (value, text) in choices {
                if ui.radio(config.quality == value, text).clicked() {
                    self.engine.configure(|c| c.quality = value);
                    ui.close();
                }
            }
        });
        // No sound on a phone yet: the bundled ffmpeg has no audio input there.
        #[cfg(not(target_os = "android"))]
        ui.menu_button("Sound", |ui| {
            if ui.radio(config.audio.is_empty(), "None").clicked() {
                self.engine.configure(|c| c.audio.clear());
                ui.close();
            }
            for device in &status.audio_devices {
                if ui.radio(config.audio == device.id, &device.label).clicked() {
                    let id = device.id.clone();
                    self.engine.configure(|c| c.audio = id);
                    ui.close();
                }
            }
        });
        #[cfg(not(target_os = "android"))]
        {
            if ui.button("Recordings folder…").clicked() {
                self.pick_folder(ui.ctx(), config);
                ui.close();
            }
            if ui.button("Open recordings folder").clicked() {
                let dir = config.record_dir();
                let _ = std::fs::create_dir_all(&dir);
                let _ = open::that_detached(&dir);
                ui.close();
            }
        }
        #[cfg(target_os = "android")]
        ui.weak(format!("Saved to {}", config.record_dir().display()));

        ui.separator();
        let streaming = status.stream != StreamState::Off;
        let label = if streaming { "Stop streaming" } else { "Start streaming" };
        if ui.add_enabled(status.ffmpeg_found, egui::Button::new(label)).clicked() {
            self.engine.send(Cmd::ToggleStream);
            ui.close();
        }
        ui.menu_button("Stream settings", |ui| {
            if ui.button("Server and key…").clicked() {
                self.stream_dialog = Some(StreamDraft {
                    url: config.stream_url.clone(),
                    key: config.stream_key.clone(),
                    kbps: config.stream_kbps,
                });
                ui.close();
            }
            ui.separator();
            ui.weak("Bitrate");
            let mut rates = BITRATES.to_vec();
            if !rates.contains(&config.stream_kbps) {
                rates.push(config.stream_kbps);
                rates.sort_unstable();
            }
            for kbps in rates {
                if ui.radio(config.stream_kbps == kbps, format!("{kbps} kbit/s")).clicked() {
                    self.engine.configure(|c| c.stream_kbps = kbps);
                    ui.close();
                }
            }
            ui.weak("Lower keeps the picture moving\non a weak link. A running stream\nreconnects at the new rate.");
        });

        ui.separator();
        ui.menu_button("Device", |ui| {
            if status.devices.is_empty() {
                ui.weak("No video device found");
            }
            let current = status.device.as_ref().map(|d| d.name.as_str());
            for device in &status.devices {
                if ui.radio(current == Some(device.name.as_str()), &device.name).clicked() {
                    let name = device.name.clone();
                    self.engine.configure(|c| {
                        if c.device != name {
                            c.device = name;
                            c.mode.clear();
                        }
                    });
                    ui.close();
                }
            }
        });
        ui.menu_button("Format", |ui| {
            if ui.radio(config.mode.is_empty(), "Auto").clicked() {
                self.engine.configure(|c| c.mode.clear());
                ui.close();
            }
            egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                for mode in &status.modes {
                    let chosen = !config.mode.is_empty() && status.mode == Some(*mode);
                    if ui.radio(chosen, mode.label()).clicked() {
                        let key = mode.key();
                        self.engine.configure(|c| c.mode = key);
                        ui.close();
                    }
                }
            });
        });
        ui.menu_button("Aspect", |ui| {
            let choices = [(Aspect::Auto, "Auto"), (Aspect::FourThree, "4:3"), (Aspect::SixteenNine, "16:9")];
            for (value, text) in choices {
                if ui.radio(config.aspect == value, text).clicked() {
                    self.engine.configure(|c| c.aspect = value);
                    ui.close();
                }
            }
        });
        ui.menu_button("Picture", |ui| {
            if ui.button("Brightness and contrast…").clicked() {
                self.picture_dialog = true;
                ui.close();
            }
            ui.menu_button("Thermal palette", |ui| {
                for palette in Palette::ALL {
                    let label = if palette == Palette::Off { "Off" } else { palette.label() };
                    let button = egui::Button::selectable(config.look.palette == palette, label);
                    let button = if platform::TOUCH { button } else { button.shortcut_text("T") };
                    if ui.add(button).clicked() {
                        self.engine.configure(|c| c.look.palette = palette);
                        ui.close();
                    }
                }
            });
            ui.menu_button("Shader", |ui| {
                if ui.radio(config.shader.is_empty(), "None").clicked() {
                    self.engine.configure(|c| c.shader.clear());
                    ui.close();
                }
                egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                    for name in &status.shaders {
                        if ui.radio(config.shader == *name, name).clicked() {
                            let name = name.clone();
                            self.engine.configure(|c| c.shader = name);
                            ui.close();
                        }
                    }
                });
                #[cfg(not(target_os = "android"))]
                {
                    ui.separator();
                    if ui.button("Open shaders folder").clicked() {
                        if let Some(dir) = crate::shader::dir() {
                            let _ = std::fs::create_dir_all(&dir);
                            let _ = open::that_detached(&dir);
                        }
                        ui.close();
                    }
                }
            });
        });
        let has_osd = !config.overlay.text.trim().is_empty() || config.overlay.clock != Clock::Off;
        let shown = config.overlay.show && has_osd;
        let label = if shown { "Hide overlay" } else { "Show overlay" };
        if ui.add(menu_item(label, "O")).clicked() {
            self.toggle_overlay(config);
            ui.close();
        }
        if ui.button("Overlay settings…").clicked() {
            self.overlay_dialog = Some(config.overlay.clone());
            ui.close();
        }
        // A phone app is always full screen and is left with the system's keys.
        if !platform::TOUCH {
            let fullscreen = ui.ctx().input(|i| i.viewport().fullscreen.unwrap_or(false));
            let label = if fullscreen { "Leave full screen" } else { "Full screen" };
            if ui.add(menu_item(label, "F11")).clicked() {
                Self::toggle_fullscreen(ui.ctx());
                ui.close();
            }
        }
        let label = if config.show_stats { "Hide statistics" } else { "Show statistics" };
        if ui.add(menu_item(label, "I")).clicked() {
            let show = !config.show_stats;
            self.engine.configure(|c| c.show_stats = show);
            ui.close();
        }

        if !platform::TOUCH {
            ui.separator();
            if ui.button("Quit").clicked() {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    /// Takes the answer of a native text dialog into the dialog it was for.
    fn poll_prompt(&mut self) {
        let Some((target, prompt)) = &self.pending_prompt else { return };
        let (target, state) = (*target, prompt.poll());
        let text = match state {
            PromptState::Open => return,
            PromptState::Cancelled => None,
            PromptState::Done(text) => Some(text),
        };
        self.pending_prompt = None;
        let Some(text) = text else { return };
        match target {
            PromptTarget::OverlayText => {
                if let Some(draft) = &mut self.overlay_dialog {
                    draft.text = text;
                }
            }
            PromptTarget::StreamUrl => {
                if let Some(draft) = &mut self.stream_dialog {
                    draft.url = text;
                }
            }
            PromptTarget::StreamKey => {
                if let Some(draft) = &mut self.stream_dialog {
                    draft.key = text;
                }
            }
        }
    }

    /// The folder dialog runs on its own thread so the picture keeps moving.
    #[cfg(not(target_os = "android"))]
    fn pick_folder(&mut self, ctx: &egui::Context, config: &Config) {
        if self.folder_pick.is_some() {
            return;
        }
        let (tx, rx) = crossbeam_channel::bounded(1);
        let start = config.record_dir();
        let ctx = ctx.clone();
        let spawned = std::thread::Builder::new().name("folder-dialog".into()).spawn(move || {
            let _ = std::fs::create_dir_all(&start);
            let picked =
                rfd::FileDialog::new().set_title("Recordings folder").set_directory(&start).pick_folder();
            let _ = tx.send(picked);
            ctx.request_repaint();
        });
        if spawned.is_ok() {
            self.folder_pick = Some(rx);
        }
    }

    #[cfg(not(target_os = "android"))]
    fn poll_folder_pick(&mut self) {
        let Some(rx) = &self.folder_pick else { return };
        match rx.try_recv() {
            Ok(picked) => {
                if let Some(dir) = picked {
                    let dir = dir.to_string_lossy().into_owned();
                    self.engine.configure(|c| c.record_dir = dir);
                }
                self.folder_pick = None;
            }
            Err(crossbeam_channel::TryRecvError::Disconnected) => self.folder_pick = None,
            Err(crossbeam_channel::TryRecvError::Empty) => {}
        }
    }

    fn stream_dialog(&mut self, ctx: &egui::Context) {
        let Some(draft) = &mut self.stream_dialog else { return };
        let mut save = false;
        let mut close = false;
        let mut ask: Ask = None;
        let (anchor, offset, _) = dialog_place(ctx);
        egui::Window::new("Stream settings")
            .title_bar(!platform::TOUCH)
            .collapsible(false)
            .resizable(false)
            .anchor(anchor, offset)
            .show(ctx, |ui| {
                egui::Grid::new("stream-grid").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                    ui.label("Server");
                    if text_field(ui, &mut draft.url, "rtmps://a.rtmps.youtube.com/live2", false, 340.0) {
                        ask = Some((PromptTarget::StreamUrl, "Server", draft.url.clone(), false));
                    }
                    ui.end_row();
                    ui.label("Stream key");
                    if text_field(ui, &mut draft.key, "", true, 340.0) {
                        ask = Some((PromptTarget::StreamKey, "Stream key", draft.key.clone(), true));
                    }
                    ui.end_row();
                    ui.label("Bitrate");
                    ui.add(
                        egui::DragValue::new(&mut draft.kbps).range(500..=20_000).speed(50).suffix(" kbit/s"),
                    );
                    ui.end_row();
                });
                ui.add_space(4.0);
                ui.weak(
                    "Sent as 720p at up to 30 fps. 1500 kbit/s keeps the picture moving on\n\
                     weak satellite and mobile links; up to 2500 is sharper on good ones.",
                );
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    save = ui.button("Save").clicked();
                    close = ui.button("Cancel").clicked();
                });
            });
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            close = true;
        }
        if save {
            let (url, key, kbps) = (draft.url.trim().to_owned(), draft.key.trim().to_owned(), draft.kbps);
            self.engine.configure(|c| {
                c.stream_url = url;
                c.stream_key = key;
                c.stream_kbps = kbps;
            });
        }
        if save || close {
            self.stream_dialog = None;
        }
        if let Some((target, title, value, password)) = ask
            && let Some(prompt) = platform::prompt_text(title, &value, password)
        {
            self.pending_prompt = Some((target, prompt));
        }
    }

    /// The badge's settings. Every change shows on the picture at once and
    /// is saved when the dialog closes.
    fn overlay_dialog(&mut self, ctx: &egui::Context) {
        let Some(draft) = &mut self.overlay_dialog else { return };
        let mut done = false;
        let mut ask: Ask = None;
        let (anchor, offset, room) = dialog_place(ctx);
        egui::Window::new("Overlay")
            .title_bar(!platform::TOUCH)
            .collapsible(false)
            .resizable(false)
            .anchor(anchor, offset)
            .show(ctx, |ui| {
                // The fields scroll where the screen is lower than they are;
                // the buttons under them always stay in reach.
                egui::ScrollArea::vertical().max_height(room).show(ui, |ui| {
                    ui.checkbox(&mut draft.show, "Show on screen");
                    ui.checkbox(&mut draft.in_stream, "Show in the stream");
                    ui.add_space(4.0);
                    egui::Grid::new("overlay-grid").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                        ui.label("Text");
                        if text_field(ui, &mut draft.text, "Callsign", false, 260.0) {
                            ask = Some((PromptTarget::OverlayText, "Callsign", draft.text.clone(), false));
                        }
                        ui.end_row();
                        ui.label("Corner");
                        egui::ComboBox::from_id_salt("overlay-corner")
                            .selected_text(draft.position.label())
                            .show_ui(ui, |ui| {
                                for corner in Corner::ALL {
                                    ui.selectable_value(&mut draft.position, corner, corner.label());
                                }
                            });
                        ui.end_row();
                        ui.label("Clock");
                        ui.horizontal(|ui| {
                            egui::ComboBox::from_id_salt("overlay-clock")
                                .selected_text(draft.clock.label())
                                .show_ui(ui, |ui| {
                                    for clock in Clock::ALL {
                                        ui.selectable_value(&mut draft.clock, clock, clock.label());
                                    }
                                });
                            ui.add_enabled_ui(draft.clock != Clock::Off, |ui| {
                                egui::ComboBox::from_id_salt("overlay-clock-corner")
                                    .selected_text(draft.clock_position.label())
                                    .show_ui(ui, |ui| {
                                        for corner in Corner::ALL {
                                            ui.selectable_value(&mut draft.clock_position, corner, corner.label());
                                        }
                                    });
                            });
                        });
                        ui.end_row();
                        ui.label("Size");
                        ui.add(egui::Slider::new(&mut draft.size, 3.0..=25.0).fixed_decimals(1).suffix(" %"));
                        ui.end_row();
                        ui.label("Background opacity");
                        ui.add(
                            egui::Slider::new(&mut draft.opacity, 0.0..=100.0).fixed_decimals(1).suffix(" %"),
                        );
                        ui.end_row();
                        ui.label("Corner rounding");
                        ui.add(egui::Slider::new(&mut draft.radius, 0.0..=114.0).step_by(1.0).suffix(" px"));
                        ui.end_row();
                        ui.label("Border width");
                        ui.add(egui::Slider::new(&mut draft.border, 0.0..=30.0).step_by(0.5).suffix(" px"));
                        ui.end_row();
                        ui.label("Colours");
                        ui.horizontal(|ui| {
                            color_button(ui, &mut draft.text_color, "Text");
                            color_button(ui, &mut draft.bg_color, "Background");
                            color_button(ui, &mut draft.border_color, "Border");
                        });
                        ui.end_row();
                    });
                    ui.add_space(6.0);
                    ui.label("Recordings");
                    ui.checkbox(&mut draft.subtitles, "Subtitle file next to each recording")
                        .on_hover_text("Video players show it over the video and can switch it off.");
                    ui.checkbox(&mut draft.in_recordings, "Burn into recordings")
                        .on_hover_text("Recordings are then always re-encoded, also with Original quality.");
                    ui.add_space(4.0);
                    ui.weak("The stream carries the OSD as the window shows it, brightness, contrast and palette too. Recordings keep the camera's picture.");
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    done = ui.button("Done").clicked();
                    if ui.button("Reset to defaults").clicked() {
                        draft.reset_look();
                    }
                });
            });
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            done = true;
        }
        if done {
            let overlay = draft.clone();
            self.engine.configure(|c| c.overlay = overlay);
            self.overlay_dialog = None;
        }
        if let Some((target, title, value, password)) = ask
            && let Some(prompt) = platform::prompt_text(title, &value, password)
        {
            self.pending_prompt = Some((target, prompt));
        }
    }

    /// Brightness and contrast. The picture follows the sliders at once;
    /// the settings file is written when the dialog closes.
    fn picture_dialog(&mut self, ctx: &egui::Context, config: &Config) {
        if !self.picture_dialog {
            return;
        }
        let mut look = config.look;
        let mut done = false;
        let (anchor, offset, _) = dialog_place(ctx);
        egui::Window::new("Picture")
            .title_bar(!platform::TOUCH)
            .collapsible(false)
            .resizable(false)
            .anchor(anchor, offset)
            .show(ctx, |ui| {
                egui::Grid::new("picture-grid").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                    ui.label("Brightness");
                    ui.add(egui::Slider::new(&mut look.brightness, -100.0..=100.0).step_by(1.0));
                    ui.end_row();
                    ui.label("Contrast");
                    ui.add(egui::Slider::new(&mut look.contrast, -100.0..=100.0).step_by(1.0));
                    ui.end_row();
                });
                ui.add_space(4.0);
                ui.weak("Window and stream; recordings keep the camera's picture.");
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    done = ui.button("Done").clicked();
                    if ui.button("Reset").clicked() {
                        look = Look { palette: look.palette, ..Look::default() };
                    }
                });
            });
        if look != config.look {
            self.engine.configure_live(|c| c.look = look);
        }
        if done || ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.engine.save_config();
            self.picture_dialog = false;
        }
    }

    /// The app's own tags. `badge` is the area of the user's badge, which
    /// they step aside for.
    fn overlays(
        &self,
        painter: &egui::Painter,
        rect: Rect,
        badges: &[Rect],
        status: &Status,
        config: &Config,
    ) {
        let margin = 12.0;
        let gap = 6.0;
        // Top edge for a tag that would otherwise sit in `area`.
        let below_badge = |area: Rect| {
            badges
                .iter()
                .filter(|badge| badge.expand(gap).intersects(area))
                .map(|badge| badge.max.y + gap)
                .fold(area.min.y, f32::max)
        };
        // Next free line of the left column, under the REC tag if it is shown.
        let mut left_top = rect.min.y + margin;

        if let Some(rec) = &status.recording {
            let text = format!("REC {}", clock(rec.since.elapsed()));
            let font = FontId::proportional(18.0);
            let galley = painter.layout_no_wrap(text, font, Color32::WHITE);
            let size = galley.size() + vec2(38.0, 10.0);
            let tag = Rect::from_min_size(rect.min + vec2(margin, margin), size);
            let tag = tag.translate(vec2(0.0, below_badge(tag) - tag.min.y));
            painter.rect_filled(tag, 5.0, Color32::from_black_alpha(160));
            // The dot blinks once a second.
            let lit = rec.since.elapsed().subsec_millis() < 600;
            let dot = if lit { RED } else { RED.gamma_multiply(0.35) };
            painter.circle_filled(pos2(tag.min.x + 15.0, tag.center().y), 6.5, dot);
            painter.galley(tag.min + vec2(28.0, 5.0), galley, Color32::WHITE);
            left_top = tag.max.y + 6.0;
        }

        let stream_text = match &status.stream {
            StreamState::Off => None,
            StreamState::Retrying => Some(("RECONNECTING…".to_owned(), Color32::YELLOW)),
            StreamState::On { since } if since.elapsed() < Duration::from_secs(3) => {
                Some(("CONNECTING…".to_owned(), Color32::YELLOW))
            }
            StreamState::On { since } => {
                Some((format!("LIVE {}", clock(since.elapsed())), Color32::from_rgb(120, 230, 120)))
            }
        };
        if let Some((text, color)) = stream_text {
            let corner = pos2(rect.max.x - margin, rect.min.y + margin);
            let space = Rect::from_min_max(corner - vec2(200.0, 0.0), corner + vec2(0.0, 32.0));
            let at = pos2(corner.x, below_badge(space));
            tag(painter, Align2::RIGHT_TOP, at, &text, color, 18.0);
        }

        let mut bottom = rect.max.y - margin;
        // Messages appear bottom centre; a wide badge there lifts them.
        let message_space = Rect::from_center_size(pos2(rect.center().x, bottom - 30.0), vec2(420.0, 60.0));
        for badge in badges.iter().filter(|badge| badge.intersects(message_space)) {
            bottom = bottom.min(badge.min.y - gap);
        }
        if let Some((when, text)) = &status.toast
            && when.elapsed() < TOAST_TIME
        {
            let at = pos2(rect.center().x, bottom);
            let drawn = tag(painter, Align2::CENTER_BOTTOM, at, text, Color32::WHITE, 16.0);
            bottom = drawn.min.y - 6.0;
        }
        let waiting = status.device.is_some()
            && self.have_picture
            && !status.signal_live
            && config.auto_record == AutoRecord::Signal
            && status.recording.is_none();
        if waiting {
            let at = pos2(rect.center().x, bottom);
            tag(
                painter,
                Align2::CENTER_BOTTOM,
                at,
                "No signal: waiting for a picture",
                Color32::LIGHT_GRAY,
                15.0,
            );
        }

        if config.show_stats {
            let mut lines = Vec::new();
            if let (Some(device), Some(mode)) = (&status.device, &status.mode) {
                lines.push(device.name.clone());
                lines.push(format!("{}   measured {:.1} fps", mode.label(), status.fps));
                lines.push(format!(
                    "capture to screen {:.0} ms   decode {:.1} ms",
                    self.latency_ms, status.decode_ms
                ));
                let m = &status.metrics;
                lines.push(format!(
                    "signal {}   spread {:.1}  motion {:.2}  noise {:.1}  match {:.2}",
                    if status.signal_live { "live" } else { "none" },
                    m.spread,
                    m.motion,
                    m.noise,
                    m.matching
                ));
            }
            if let Some(rec) = &status.recording {
                lines.push(format!("recording {}", rec.file));
            }
            lines.push(format!("encoder {}   dropped {}", status.encoder, status.dropped));
            let at = pos2(rect.min.x + margin, left_top);
            let font = FontId::monospace(13.0);
            let galley = painter.layout_no_wrap(lines.join("\n"), font, Color32::WHITE);
            let size = galley.size() + vec2(16.0, 10.0);
            let area = Align2::LEFT_TOP.anchor_size(at, size);
            let area = area.translate(vec2(0.0, below_badge(area) - area.min.y));
            painter.rect_filled(area, 5.0, Color32::from_black_alpha(170));
            painter.galley(area.min + vec2(8.0, 5.0), galley, Color32::WHITE);
        }
    }
}

impl eframe::App for App {
    // eframe keeps the window's place, size and full-screen state between
    // runs (desktop builds have its "persistence" feature). Nothing else of
    // egui's state is kept: settings live in the settings file.
    fn persist_egui_memory(&self) -> bool {
        false
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let status = self.engine.shared.status.lock().unwrap().clone();
        let config = self.engine.shared.config.lock().unwrap().clone();

        self.take_new_picture(&ctx, frame);
        if status.device.is_none() {
            self.have_picture = false;
        }
        #[cfg(not(target_os = "android"))]
        self.poll_folder_pick();
        self.poll_prompt();
        self.shortcuts(&ctx, &config);

        let rect = ui.max_rect();
        let response = ui.interact(rect, egui::Id::unique("video"), Sense::click());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, Color32::BLACK);

        // Where the picture is; the whole window while there is none.
        let mut picture = rect;
        let texture = if self.showing_effect {
            self.effect_texture.map(|(id, _)| id)
        } else {
            self.texture.as_ref().map(|t| t.id())
        };
        match (texture, self.have_picture) {
            (Some(texture), true) => {
                let aspect = display_aspect(config.aspect, self.picture_size);
                let width = rect.width().min(rect.height() * aspect);
                let target = Rect::from_center_size(rect.center(), vec2(width, width / aspect));
                let uv = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
                painter.image(texture, target, uv, Color32::WHITE);
                picture = target;
            }
            _ => {
                let text = if !status.message.is_empty() {
                    status.message.as_str()
                } else if status.device.is_some() {
                    "Starting the video…"
                } else {
                    "Looking for a video device…"
                };
                painter.text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    text,
                    FontId::proportional(22.0),
                    Color32::from_gray(200),
                );
                painter.text(
                    rect.center() + vec2(0.0, 34.0),
                    Align2::CENTER_CENTER,
                    if platform::TOUCH { "Touch and hold for the menu" } else { "Right-click for the menu" },
                    FontId::proportional(14.0),
                    Color32::from_gray(120),
                );
            }
        }
        self.track_mouse(&ctx, picture);
        // The badge being edited is shown as it is typed.
        let badges = overlay::draw(&painter, picture, self.overlay_dialog.as_ref().unwrap_or(&config.overlay));
        self.overlays(&painter, rect, &badges, &status, &config);

        if response.double_clicked() && !platform::TOUCH {
            Self::toggle_fullscreen(&ctx);
        }
        if response.secondary_clicked() {
            self.engine.send(Cmd::Rescan);
        }
        response.context_menu(|ui| self.menu(ui, &status, &config));
        self.stream_dialog(&ctx);
        self.overlay_dialog(&ctx);
        self.picture_dialog(&ctx, &config);

        // Hide the pointer over a full-screen picture once it rests.
        let moved = ctx.input(|i| i.pointer.delta() != Vec2::ZERO || i.pointer.any_down());
        if moved {
            self.last_pointer_move = Instant::now();
        }
        let fullscreen = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
        let idle = self.last_pointer_move.elapsed() > CURSOR_HIDE_AFTER;
        if fullscreen && idle && !ctx.any_popup_open() && !self.dialog_open() {
            ctx.set_cursor_icon(egui::CursorIcon::None);
        }

        // Clocks and messages must move on even without new video frames.
        ctx.request_repaint_after(Duration::from_millis(250));
    }

    fn on_exit(&mut self) {
        // Waits until open recordings are complete files.
        self.engine.shutdown();
    }
}

/// Width divided by height as the picture should be shown.
fn display_aspect(aspect: Aspect, size: [usize; 2]) -> f32 {
    match aspect {
        Aspect::FourThree => 4.0 / 3.0,
        Aspect::SixteenNine => 16.0 / 9.0,
        Aspect::Auto => {
            let [w, h] = size;
            // Digitised analog video has non-square pixels: these are 4:3 pictures.
            if w == 720 && (h == 576 || h == 480) {
                4.0 / 3.0
            } else if w > 0 && h > 0 {
                w as f32 / h as f32
            } else {
                16.0 / 9.0
            }
        }
    }
}

fn clock(elapsed: Duration) -> String {
    let s = elapsed.as_secs();
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{:02}:{:02}", s / 60, s % 60)
    }
}

/// Where a settings dialog goes and how tall its fields may be. Centred on a
/// desktop. On a phone at the right edge, so the left of the picture (and a
/// badge there) stays in view.
fn dialog_place(ctx: &egui::Context) -> (Align2, Vec2, f32) {
    let height = ctx.content_rect().height();
    if platform::TOUCH {
        (Align2::RIGHT_CENTER, vec2(-8.0, 0.0), height - 96.0)
    } else {
        (Align2::CENTER_CENTER, Vec2::ZERO, height - 140.0)
    }
}

/// A menu row; the key that does the same is shown where there is a keyboard.
fn menu_item<'a>(label: &'a str, key: &'a str) -> egui::Button<'a> {
    let button = egui::Button::new(label);
    if platform::TOUCH { button } else { button.shortcut_text(key) }
}

/// A line of text: an ordinary field on a desktop; on a phone a button with
/// the value, because the phone's keyboard only works in the system's own
/// dialog. Returns true when that dialog should open.
fn text_field(ui: &mut egui::Ui, value: &mut String, hint: &str, password: bool, width: f32) -> bool {
    if !platform::TOUCH {
        ui.add(egui::TextEdit::singleline(value).hint_text(hint).password(password).desired_width(width));
        return false;
    }
    let shown = if value.is_empty() {
        hint.to_owned()
    } else if password {
        "•".repeat(value.chars().count().min(24))
    } else {
        value.clone()
    };
    ui.add_sized([width, ui.spacing().interact_size.y], egui::Button::new(shown)).clicked()
}

/// A colour button with its name, for a colour kept as `#rrggbb` text.
fn color_button(ui: &mut egui::Ui, value: &mut String, name: &str) {
    let mut rgb = overlay::parse_color(value).unwrap_or([255, 255, 255]);
    if egui::color_picker::color_edit_button_srgb(ui, &mut rgb).changed() {
        *value = overlay::format_color(rgb);
    }
    ui.label(name);
}

/// Text on a dark rounded background; returns the area it took.
fn tag(painter: &egui::Painter, anchor: Align2, at: Pos2, text: &str, color: Color32, size: f32) -> Rect {
    let galley = painter.layout_no_wrap(text.to_owned(), FontId::proportional(size), color);
    let area = anchor.anchor_size(at, galley.size() + vec2(16.0, 8.0));
    painter.rect_filled(area, 5.0, Color32::from_black_alpha(160));
    painter.galley(area.min + vec2(8.0, 4.0), galley, color);
    area
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analog_capture_sizes_are_shown_as_four_by_three() {
        assert_eq!(display_aspect(Aspect::Auto, [720, 576]), 4.0 / 3.0);
        assert_eq!(display_aspect(Aspect::Auto, [720, 480]), 4.0 / 3.0);
        assert_eq!(display_aspect(Aspect::Auto, [1280, 720]), 16.0 / 9.0);
        assert_eq!(display_aspect(Aspect::SixteenNine, [640, 480]), 16.0 / 9.0);
    }

    #[test]
    fn clock_switches_to_hours() {
        assert_eq!(clock(Duration::from_secs(75)), "01:15");
        assert_eq!(clock(Duration::from_secs(3725)), "1:02:05");
    }
}
