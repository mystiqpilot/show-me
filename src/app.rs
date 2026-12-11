//! The window: the picture, a right-click (on a phone: long-press) menu and
//! a few overlays. No panels.

#[cfg(not(target_os = "android"))]
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[cfg(not(target_os = "android"))]
use crossbeam_channel::Receiver;
use egui::{Align2, Color32, FontId, Key, Pos2, Rect, Sense, Stroke, StrokeKind, TextureOptions, Vec2, pos2, vec2};

use crate::config::{Aspect, AutoRecord, Clock, Config, Corner, Overlay, Quality};
use crate::chain::{self, Chain, Tools};
use crate::engine::{self, Cmd, Engine, Status, StreamState, VideoFrame};
use crate::feed::FREEZE_AFTER;
use crate::i18n::{self, Lang, tr};
use crate::icons;
use crate::images::{self, Images};
use crate::osd;
use crate::look::{Look, Palette};
use crate::overlay;
use crate::platform::{self, PromptState};
use crate::titlebar::{self, StreamMark, clock};
use crate::zoom::{self, Shown, View};

const TOAST_TIME: Duration = Duration::from_secs(4);
const CURSOR_HIDE_AFTER: Duration = Duration::from_millis(2500);
const RED: Color32 = Color32::from_rgb(235, 60, 50);
const AMBER: Color32 = Color32::from_rgb(255, 176, 46);
const LIVE_GREEN: Color32 = Color32::from_rgb(120, 230, 120);
/// How long the zoom strength shows after it changed.
const ZOOM_NOTE_TIME: Duration = Duration::from_millis(1200);
/// Keys 1 to 8 pick that zoom strength, 0 goes back to 1x.
const ZOOM_KEYS: [(Key, f32); 9] = [
    (Key::Num0, 1.0),
    (Key::Num1, 1.0),
    (Key::Num2, 2.0),
    (Key::Num3, 3.0),
    (Key::Num4, 4.0),
    (Key::Num5, 5.0),
    (Key::Num6, 6.0),
    (Key::Num7, 7.0),
    (Key::Num8, 8.0),
];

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
    DetectModel,
    DetectClasses,
}

/// The detection dialog's fields until they are saved.
struct DetectDraft {
    model: String,
    classes: String,
    score: f32,
}

/// An image file being picked: a desktop's file dialog on its own thread,
/// or the phone's picker.
enum ImagePick {
    #[cfg(not(target_os = "android"))]
    Dialog(Receiver<Option<PathBuf>>),
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    System(platform::ImagePick),
}

/// What a text field wants asked: target, dialog title, current value, hidden.
type Ask = Option<(PromptTarget, &'static str, String, bool)>;

/// What the desktop window was last told, so that commands go out only on change.
#[cfg(not(target_os = "android"))]
struct WindowState {
    title: String,
    icon: Option<(bool, StreamMark)>,
    icons: Option<titlebar::Icons>,
    /// Wayland lets an app change neither its icon nor its window level:
    /// the title then carries a red dot, and "Always on top" is not offered.
    wayland: bool,
    frameless: bool,
    on_top: bool,
    /// A press on a frameless window's edge started a resize; no drag
    /// until the button is up again.
    resizing: bool,
    /// A move or resize was handed to the system, which keeps the button's
    /// release from the app: egui is told the button went up, or it would
    /// take the next press for the same drag (no new move, a stray pan).
    release_owed: bool,
}

pub struct App {
    engine: Engine,
    texture: Option<egui::TextureHandle>,
    picture_size: [usize; 2],
    /// A picture is there to show: the newest, or the last one, frozen.
    have_picture: bool,
    /// When the newest picture came; much later, the picture is frozen.
    last_picture_at: Instant,
    #[cfg(not(target_os = "android"))]
    window: WindowState,
    /// The picture tools and the custom shader on the window's GPU.
    chain: Option<Chain>,
    /// The chain's output as egui knows it, with the texture version it was
    /// registered for.
    effect_texture: Option<(egui::TextureId, u64)>,
    showing_effect: bool,
    /// Focus assist: the best sharpness since it was turned on (or the
    /// meter was clicked), and the statistics generation last counted.
    focus_best: f32,
    focus_seen: u64,
    /// Capture-to-draw delay, smoothed, in milliseconds.
    latency_ms: f32,
    /// The wheel zoom, the mode it was made in, and when its strength last changed.
    zoom: View,
    zoom_mode: zoom::Mode,
    zoom_note: Option<Instant>,
    /// What the window shows of the picture this frame.
    shown: Shown,
    last_pointer_move: Instant,
    stream_dialog: Option<StreamDraft>,
    /// The badge being edited; shown live on the picture until "Done".
    overlay_dialog: Option<Overlay>,
    /// Brightness, contrast and anti-haze are being set; changes show at
    /// once and are saved on "Done".
    picture_dialog: bool,
    detect_dialog: Option<DetectDraft>,
    /// The images dialog is open: images on the picture can be moved and
    /// resized, the zoom and the frameless window's drag rest meanwhile.
    images_dialog: bool,
    /// The image being arranged, by index.
    selected_image: Option<usize>,
    /// An image file being picked.
    image_pick: Option<ImagePick>,
    /// The images as egui textures, by path, with the file generation they show.
    image_textures: std::collections::HashMap<String, (u64, egui::TextureHandle)>,
    /// A native text dialog that is open on a phone.
    pending_prompt: Option<(PromptTarget, platform::Prompt)>,
    #[cfg(not(target_os = "android"))]
    folder_pick: Option<Receiver<Option<PathBuf>>>,
}

impl App {
    pub fn new(engine: Engine) -> Self {
        #[cfg(not(target_os = "android"))]
        let window = {
            let config = engine.shared.config.lock().unwrap();
            WindowState {
                title: titlebar::app_name(),
                icon: None,
                icons: titlebar::Icons::new(include_bytes!("../assets/icon/show-me-256.png")),
                wayland: cfg!(target_os = "linux")
                    && std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()),
                frameless: config.frameless,
                on_top: config.always_on_top,
                resizing: false,
                release_owed: false,
            }
        };
        App {
            engine,
            texture: None,
            picture_size: [0, 0],
            have_picture: false,
            last_picture_at: Instant::now(),
            #[cfg(not(target_os = "android"))]
            window,
            chain: None,
            effect_texture: None,
            showing_effect: false,
            focus_best: 0.0,
            focus_seen: 0,
            latency_ms: 0.0,
            zoom: View::default(),
            zoom_mode: zoom::Mode::default(),
            zoom_note: None,
            shown: Shown::Whole,
            last_pointer_move: Instant::now(),
            stream_dialog: None,
            overlay_dialog: None,
            picture_dialog: false,
            detect_dialog: None,
            images_dialog: false,
            selected_image: None,
            image_pick: None,
            image_textures: Default::default(),
            pending_prompt: None,
            #[cfg(not(target_os = "android"))]
            folder_pick: None,
        }
    }

    fn take_new_picture(&mut self, ctx: &egui::Context, window: &eframe::Frame, config: &Config) {
        let Some(frame) = self.engine.shared.picture.lock().unwrap().take() else { return };
        self.last_picture_at = Instant::now();
        let latency = frame.ts.elapsed().as_secs_f32() * 1000.0;
        self.latency_ms =
            if self.latency_ms == 0.0 { latency } else { self.latency_ms * 0.9 + latency * 0.1 };
        let size = [frame.picture.width, frame.picture.height];
        self.showing_effect = self.run_chain(window, &frame, config);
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

    /// Runs the picture tools and the custom shader over the picture on the
    /// window's GPU. False when there is nothing to run or it cannot run
    /// here: the picture is then shown as it is.
    fn run_chain(&mut self, window: &eframe::Frame, frame: &VideoFrame, config: &Config) -> bool {
        let shader = self.engine.shared.shader.lock().unwrap().clone();
        let tools = Tools::of(config);
        let gpu = window.wgpu_render_state();
        let (true, Some(gpu)) = (Chain::wanted(&tools, shader.as_ref()), gpu) else {
            self.chain = None;
            return false;
        };
        let stats = self.engine.shared.stats.lock().unwrap().clone();
        let mouse = *self.engine.shared.mouse.lock().unwrap();
        let chain = self.chain.get_or_insert_with(|| Chain::new(&gpu.device, &gpu.adapter));
        let frame = chain::Frame {
            picture: &frame.picture,
            ts: frame.ts,
            tools,
            stats: stats.as_deref(),
            shader: shader.as_ref(),
            mouse,
        };
        let output = chain.run(&gpu.device, &gpu.queue, &frame).cloned();
        if let Some(e) = chain.error.take() {
            self.engine.shared.status.lock().unwrap().toast = Some((Instant::now(), e));
        }
        let Some(output) = output else { return false };
        let version = chain.version;
        if self.effect_texture.is_none_or(|(_, v)| v != version) {
            let view = output.create_view(&Default::default());
            let mut renderer = gpu.renderer.write();
            let id = match self.effect_texture {
                Some((id, _)) => {
                    renderer.update_egui_texture_from_wgpu_texture(&gpu.device, &view, wgpu::FilterMode::Linear, id);
                    id
                }
                None => renderer.register_native_texture(&gpu.device, &view, wgpu::FilterMode::Linear),
            };
            self.effect_texture = Some((id, version));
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
        let crop = match self.shown {
            Shown::Crop(crop) => crop,
            _ => Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
        };
        let to_pixels = |p: Pos2| {
            let r = ((p - picture.min) / picture.size()).clamp(Vec2::ZERO, Vec2::splat(1.0));
            let r = crop.min + r * crop.size();
            (r.x * w, r.y * h)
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

    fn shortcuts(&mut self, ctx: &egui::Context, status: &Status, config: &Config) {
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
        if pressed(Key::L) {
            self.toggle_stream(status, config);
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
        if pressed(Key::P) {
            self.toggle_focus(config);
        }
        if pressed(Key::D) {
            let on = !config.detect.on;
            self.engine.configure(|c| c.detect.on = on);
        }
        if pressed(Key::M) {
            let mode = config.motion.mode.next();
            self.engine.configure(|c| c.motion.mode = mode);
        }
        if pressed(Key::H) {
            let strength = config.haze.next();
            self.engine.configure(|c| c.haze.strength = strength);
        }
        if pressed(Key::B) && !platform::TOUCH {
            let frameless = !config.frameless;
            self.engine.configure(|c| c.frameless = frameless);
        }
    }

    /// Starts or stops the stream. With no server set yet, its settings
    /// open instead, so the key and the menu never fail without a word.
    fn toggle_stream(&mut self, status: &Status, config: &Config) {
        let off = status.stream == StreamState::Off;
        if needs_stream_settings(off, status.ffmpeg_found, &config.stream_url) {
            self.open_stream_dialog(config);
        } else {
            self.engine.send(Cmd::ToggleStream);
        }
    }

    fn toggle_focus(&mut self, config: &Config) {
        let on = !config.focus.on;
        self.focus_best = 0.0;
        self.engine.configure(|c| c.focus.on = on);
    }

    /// Focus assist's meter, bottom left, and marks around the part it
    /// measures. Returns the meter's area: a click there starts the best
    /// value over.
    fn draw_focus(&mut self, painter: &egui::Painter, picture: Rect, badges: &[Rect], config: &Config) -> Option<Rect> {
        if !config.focus.on || !self.have_picture {
            return None;
        }
        // The measured part is the middle of what the window shows.
        let area = Rect::from_center_size(picture.center(), picture.size() * crate::focus::REGION);
        let mark = 0.12 * area.width().min(area.height());
        for (corner, dx, dy) in [
            (area.left_top(), 1.0, 1.0),
            (area.right_top(), -1.0, 1.0),
            (area.left_bottom(), 1.0, -1.0),
            (area.right_bottom(), -1.0, -1.0),
        ] {
            let line = [corner + vec2(dx * mark, 0.0), corner, corner + vec2(0.0, dy * mark)];
            painter.line(line.to_vec(), Stroke::new(4.0, Color32::from_black_alpha(140)));
            painter.line(line.to_vec(), Stroke::new(2.0, Color32::WHITE));
        }

        let stats = self.engine.shared.stats.lock().unwrap().clone();
        let size = (self.picture_size[0], self.picture_size[1]);
        let Some((generation, focus)) =
            stats.and_then(|s| s.focus.filter(|f| f.source == size).map(|f| (s.generation, f)))
        else {
            return None;
        };
        if generation != self.focus_seen {
            self.focus_seen = generation;
            self.focus_best = self.focus_best.max(focus.sharpness);
        }
        let best = self.focus_best.max(1e-3);
        let share = (focus.sharpness / best).clamp(0.0, 1.0);

        let scale = if platform::TOUCH { 1.4 } else { 1.0 };
        let font = FontId::proportional(14.0 * scale);
        let text = format!("{}  {:.0}", tr("Focus"), focus.sharpness);
        let galley = painter.layout_no_wrap(text, font.clone(), Color32::WHITE);
        let best_text = tr("best {n}").replace("{n}", &format!("{best:.0}"));
        let best_galley = painter.layout_no_wrap(best_text, FontId::proportional(12.0 * scale), Color32::from_gray(190));
        let bar = vec2(200.0 * scale, 8.0 * scale);
        let size = vec2(bar.x + 20.0, galley.size().y + bar.y + 22.0);
        let mut meter = Rect::from_min_size(pos2(picture.min.x + 12.0, picture.max.y - 12.0 - size.y), size);
        // Above an OSD badge in that corner.
        for badge in badges {
            if badge.expand(6.0).intersects(meter) {
                meter = meter.translate(vec2(0.0, badge.min.y - 6.0 - meter.max.y));
            }
        }
        painter.rect_filled(meter, 6.0, Color32::from_black_alpha(170));
        painter.galley(meter.min + vec2(10.0, 6.0), galley.clone(), Color32::WHITE);
        painter.galley(
            pos2(meter.max.x - 10.0 - best_galley.size().x, meter.min.y + 6.0 + galley.size().y - best_galley.size().y),
            best_galley,
            Color32::from_gray(190),
        );
        let track = Rect::from_min_size(pos2(meter.min.x + 10.0, meter.max.y - 10.0 - bar.y), bar);
        painter.rect_filled(track, 3.0, Color32::from_gray(60));
        // Green within a few percent of the best: that is the focus to keep.
        let colour = if share > 0.95 { Color32::from_rgb(60, 220, 90) } else { AMBER };
        painter.rect_filled(Rect::from_min_size(track.min, vec2(bar.x * share, bar.y)), 3.0, colour);
        Some(meter)
    }

    fn open_stream_dialog(&mut self, config: &Config) {
        self.stream_dialog =
            Some(StreamDraft { url: config.stream_url.clone(), key: config.stream_key.clone(), kbps: config.stream_kbps });
    }

    /// The zoom mode in use: a phone has pinch and drag only.
    fn zoom_mode(config: &Config) -> zoom::Mode {
        if platform::TOUCH { zoom::Mode::Drag } else { config.zoom.mode }
    }

    /// Whether a left drag on the picture moves the zoomed picture (instead
    /// of a frameless window).
    fn drag_pans(&self, ctx: &egui::Context, config: &Config) -> bool {
        let ctrl = ctx.input(|i| i.modifiers.ctrl);
        drag_pans(Self::zoom_mode(config), self.zoom.zoomed(), config.frameless && !platform::TOUCH, ctrl)
    }

    /// Wheel, number keys, pinch and drag on the picture, placed at
    /// `picture`. Sets what the window (and the stream, if asked) shows.
    fn zoom_input(&mut self, ctx: &egui::Context, response: &egui::Response, picture: Rect, config: &Config) {
        let mode = Self::zoom_mode(config);
        if mode != self.zoom_mode {
            self.zoom = View::default();
            self.zoom_mode = mode;
        }
        let before = self.zoom.scale;
        let hover = ctx.input(|i| i.pointer.hover_pos()).filter(|p| picture.contains(*p));
        let fraction = |p: Pos2| ((p - picture.min) / picture.size()).to_pos2();
        let at = hover.map_or(pos2(0.5, 0.5), fraction);
        let free = self.have_picture && !self.dialog_open() && !ctx.any_popup_open();
        if free && hover.is_some() {
            let points: f32 = ctx.input(|i| {
                i.events
                    .iter()
                    .map(|e| match e {
                        egui::Event::MouseWheel { unit, delta, .. } => match unit {
                            egui::MouseWheelUnit::Point => delta.y,
                            egui::MouseWheelUnit::Line => delta.y * 50.0,
                            egui::MouseWheelUnit::Page => delta.y * picture.height(),
                        },
                        _ => 0.0,
                    })
                    .sum()
            });
            if points != 0.0 {
                let factor = zoom::wheel_factor(points);
                match mode {
                    zoom::Mode::Drag => self.zoom.zoom_at(factor, at),
                    _ => self.zoom.rescale(factor),
                }
            }
        }
        if free
            && !ctx.egui_wants_keyboard_input()
            && let Some(scale) = ctx.input(zoom_key)
        {
            match mode {
                zoom::Mode::Drag => self.zoom.set_at(scale, at),
                _ => self.zoom.rescale(scale / self.zoom.scale),
            }
        }
        if free {
            if let Some(touch) = ctx.input(|i| i.multi_touch()) {
                self.zoom.zoom_at(touch.zoom_delta, fraction(touch.center_pos));
                self.zoom.pan(touch.translation_delta / picture.size());
            } else if response.dragged_by(egui::PointerButton::Primary) && self.drag_pans(ctx, config) {
                #[cfg(not(target_os = "android"))]
                let resizing = self.window.resizing;
                #[cfg(target_os = "android")]
                let resizing = false;
                if !resizing {
                    self.zoom.pan(response.drag_delta() / picture.size());
                }
            }
        }
        if !platform::TOUCH && free && hover.is_some() && self.drag_pans(ctx, config) {
            let held = response.dragged_by(egui::PointerButton::Primary);
            ctx.set_cursor_icon(if held { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Grab });
        }
        if mode == zoom::Mode::Follow
            && let Some(p) = hover
        {
            self.zoom.follow(fraction(p));
        }
        if self.zoom.scale != before {
            self.zoom_note = Some(Instant::now());
        }
        self.shown = match mode {
            _ if !self.zoom.zoomed() || !self.have_picture => Shown::Whole,
            zoom::Mode::Drag | zoom::Mode::Follow => Shown::Crop(self.zoom.crop()),
            zoom::Mode::Lens => hover.map_or(Shown::Whole, |p| Shown::Lens { at: fraction(p), scale: self.zoom.scale }),
        };
        let mut shared = self.engine.shared.zoom.lock().unwrap();
        if *shared != self.shown {
            *shared = self.shown;
        }
    }

    fn dialog_open(&self) -> bool {
        self.stream_dialog.is_some() || self.overlay_dialog.is_some() || self.picture_dialog || self.images_dialog || self.detect_dialog.is_some()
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

        let (glyph, label) = if recording { (icons::STOP, tr("Stop recording")) } else { (icons::RECORD, tr("Record")) };
        if ui.add_enabled(can_record, menu_item((icons::icon(glyph).color(icons::RED), label), "R")).clicked() {
            self.engine.send(Cmd::ToggleRecord);
            ui.close();
        }
        if ui.add_enabled(recording, menu_item(row(icons::SCISSORS, tr("Split now")), "S")).clicked() {
            self.engine.send(Cmd::Split);
            ui.close();
        }
        if !status.ffmpeg_found {
            ui.weak(tr("ffmpeg not found: no recording"));
        }

        ui.menu_button(row(icons::MAGIC_WAND, tr("Auto record")), |ui| {
            let choices = [
                (AutoRecord::Off, tr("Off")),
                (AutoRecord::Connect, tr("While the device is connected")),
                (AutoRecord::Signal, tr("One file per flight (by signal)")),
            ];
            for (value, text) in choices {
                if ui.radio(config.auto_record == value, text).clicked() {
                    self.engine.configure(|c| c.auto_record = value);
                    ui.close();
                }
            }
        });
        ui.menu_button(row(icons::TIMER, tr("Split every")), |ui| {
            for minutes in [0u32, 1, 2, 3, 5, 10, 15, 30] {
                let text = if minutes == 0 { tr("Off").to_owned() } else { tr("{n} min").replace("{n}", &minutes.to_string()) };
                if ui.radio(config.split_minutes == minutes, text).clicked() {
                    self.engine.configure(|c| c.split_minutes = minutes);
                    ui.close();
                }
            }
        });
        ui.menu_button(row(icons::FILM_STRIP, tr("Quality")), |ui| {
            let choices =
                [(Quality::H264, tr("Compact (H.264)")), (Quality::Original, tr("Original (MJPEG, large files)"))];
            for (value, text) in choices {
                if ui.radio(config.quality == value, text).clicked() {
                    self.engine.configure(|c| c.quality = value);
                    ui.close();
                }
            }
        });
        // No sound on a phone yet: the bundled ffmpeg has no audio input there.
        #[cfg(not(target_os = "android"))]
        ui.menu_button(row(icons::MICROPHONE, tr("Sound")), |ui| {
            if ui.radio(config.audio.is_empty(), tr("None")).clicked() {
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
            if ui.button(row(icons::FOLDER, tr("Recordings folder…"))).clicked() {
                self.pick_folder(ui.ctx(), config);
                ui.close();
            }
            if ui.button(row(icons::FOLDER_OPEN, tr("Open recordings folder"))).clicked() {
                let dir = config.record_dir();
                let _ = std::fs::create_dir_all(&dir);
                let _ = open::that_detached(&dir);
                ui.close();
            }
        }
        #[cfg(target_os = "android")]
        ui.weak(tr("Saved to {path}").replace("{path}", &config.record_dir().display().to_string()));

        ui.separator();
        let streaming = status.stream != StreamState::Off;
        let (glyph, label) =
            if streaming { (icons::STOP_CIRCLE, tr("Stop streaming")) } else { (icons::BROADCAST, tr("Start streaming")) };
        if ui.add_enabled(status.ffmpeg_found, menu_item(row(glyph, label), "L")).clicked() {
            self.toggle_stream(status, config);
            ui.close();
        }
        ui.menu_button(row(icons::SLIDERS, tr("Stream settings")), |ui| {
            if ui.button(tr("Server and key…")).clicked() {
                self.open_stream_dialog(config);
                ui.close();
            }
            ui.separator();
            ui.weak(tr("Bitrate"));
            let mut rates = BITRATES.to_vec();
            if !rates.contains(&config.stream_kbps) {
                rates.push(config.stream_kbps);
                rates.sort_unstable();
            }
            for kbps in rates {
                if ui.radio(config.stream_kbps == kbps, tr("{n} kbit/s").replace("{n}", &kbps.to_string())).clicked() {
                    self.engine.configure(|c| c.stream_kbps = kbps);
                    ui.close();
                }
            }
            ui.weak(tr("Lower keeps the picture moving\non a weak link. A running stream\nreconnects at the new rate."));
        });

        ui.separator();
        ui.menu_button(row(icons::WEBCAM, tr("Device")), |ui| {
            if status.devices.is_empty() {
                ui.weak(tr("No video device found"));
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
        ui.menu_button(row(icons::FILM_SLATE, tr("Format")), |ui| {
            if ui.radio(config.mode.is_empty(), tr("Auto")).clicked() {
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
        ui.menu_button(row(icons::FRAME_CORNERS, tr("Aspect")), |ui| {
            let choices = [(Aspect::Auto, tr("Auto")), (Aspect::FourThree, "4:3"), (Aspect::SixteenNine, "16:9")];
            for (value, text) in choices {
                if ui.radio(config.aspect == value, text).clicked() {
                    self.engine.configure(|c| c.aspect = value);
                    ui.close();
                }
            }
        });
        ui.menu_button(row(icons::PALETTE, tr("Picture")), |ui| {
            if ui.button(tr("Picture settings…")).clicked() {
                self.picture_dialog = true;
                ui.close();
            }
            ui.menu_button(tr("Thermal palette"), |ui| {
                for palette in Palette::ALL {
                    let label = palette_name(palette);
                    let button = egui::Button::selectable(config.look.palette == palette, label);
                    let button = if platform::TOUCH { button } else { button.shortcut_text("T") };
                    if ui.add(button).clicked() {
                        self.engine.configure(|c| c.look.palette = palette);
                        ui.close();
                    }
                }
            });
            ui.menu_button(tr("Shader"), |ui| {
                if ui.radio(config.shader.is_empty(), tr("None")).clicked() {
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
                    if ui.button(tr("Open shaders folder")).clicked() {
                        if let Some(dir) = crate::shader::dir() {
                            let _ = std::fs::create_dir_all(&dir);
                            let _ = open::that_detached(&dir);
                        }
                        ui.close();
                    }
                }
            });
            let label = if config.focus.on { tr("Focus assist: on") } else { tr("Focus assist") };
            let button = egui::Button::selectable(config.focus.on, label);
            let button = if platform::TOUCH { button } else { button.shortcut_text("P") };
            if ui.add(button).clicked() {
                self.toggle_focus(config);
                ui.close();
            }
            ui.menu_button(tr("Peaking colour"), |ui| {
                for colour in crate::focus::Colour::ALL {
                    if ui.radio(config.focus.colour == colour, colour.label()).clicked() {
                        self.engine.configure(|c| c.focus.colour = colour);
                        ui.close();
                    }
                }
            });
            ui.menu_button(tr("Anti-haze"), |ui| {
                for strength in crate::haze::Settings::PRESETS {
                    let label = if strength == 0.0 { tr("Off").to_owned() } else { format!("{strength:.0} %") };
                    let chosen = (config.haze.strength - strength).abs() < 0.5;
                    let button = egui::Button::selectable(chosen, label);
                    let button = if platform::TOUCH { button } else { button.shortcut_text("H") };
                    if ui.add(button).clicked() {
                        self.engine.configure(|c| c.haze.strength = strength);
                        ui.close();
                    }
                }
                ui.weak(tr("Takes the veil off, then brings\nup local contrast. Window and stream."));
            });
            ui.menu_button(tr("Motion"), |ui| {
                for mode in crate::motion::Mode::ALL {
                    let button = egui::Button::selectable(config.motion.mode == mode, mode.label());
                    let button = if platform::TOUCH { button } else { button.shortcut_text("M") };
                    if ui.add(button).clicked() {
                        self.engine.configure(|c| c.motion.mode = mode);
                        ui.close();
                    }
                }
                ui.weak(tr("For a camera standing still.\nStrength: Picture settings."));
            });
            ui.menu_button(tr("Zoom"), |ui| self.zoom_menu(ui, config));
        });
        // Submenus keep the menu short enough for a small window.
        ui.menu_button(row(icons::BOUNDING_BOX, tr("Detection")), |ui| {
            let detect = &config.detect;
            if ui.add(egui::Button::selectable(detect.on, tr("Detect objects")).shortcut_text(if platform::TOUCH { "" } else { "D" })).clicked() {
                let on = !detect.on;
                self.engine.configure(|c| c.detect.on = on);
                ui.close();
            }
            let (mut in_window, mut in_stream) = (detect.in_window, detect.in_stream);
            if ui.checkbox(&mut in_window, tr("Boxes in the window")).changed() {
                self.engine.configure(|c| c.detect.in_window = in_window);
            }
            if ui.checkbox(&mut in_stream, tr("Boxes in the stream")).changed() {
                self.engine.configure(|c| c.detect.in_stream = in_stream);
            }
            let mut sound = detect.sound;
            if ui.checkbox(&mut sound, tr("Sound on detection")).changed() {
                self.engine.configure(|c| c.detect.sound = sound);
            }
            if ui.button(tr("Detection settings…")).clicked() {
                self.detect_dialog =
                    Some(DetectDraft { model: detect.model.clone(), classes: detect.classes.clone(), score: detect.score });
                ui.close();
            }
            ui.weak(detect.model.as_str());
        });
        ui.menu_button(row(icons::BADGE, tr("Overlay")), |ui| {
            let has_osd = !config.overlay.text.trim().is_empty() || config.overlay.clock != Clock::Off;
            let shown = config.overlay.show && has_osd;
            let label = if shown { tr("Hide overlay") } else { tr("Show overlay") };
            if ui.add(menu_item(label, "O")).clicked() {
                self.toggle_overlay(config);
                ui.close();
            }
            if ui.button(tr("Overlay settings…")).clicked() {
                self.overlay_dialog = Some(config.overlay.clone());
                ui.close();
            }
            if ui.button(tr("Images…")).clicked() {
                self.images_dialog = true;
                self.selected_image = None;
                ui.close();
            }
        });
        // A phone app is always full screen and is left with the system's keys.
        if !platform::TOUCH {
            ui.menu_button(row(icons::APP_WINDOW, tr("Window")), |ui| {
                let fullscreen = ui.ctx().input(|i| i.viewport().fullscreen.unwrap_or(false));
                let label = if fullscreen { tr("Leave full screen") } else { tr("Full screen") };
                if ui.add(menu_item(label, "F11")).clicked() {
                    Self::toggle_fullscreen(ui.ctx());
                    ui.close();
                }
                #[cfg(not(target_os = "android"))]
                self.window_menu(ui, config, fullscreen);
            });
        }
        let label = if config.show_stats { tr("Hide statistics") } else { tr("Show statistics") };
        if ui.add(menu_item(row(icons::CHART_BAR, label), "I")).clicked() {
            let show = !config.show_stats;
            self.engine.configure(|c| c.show_stats = show);
            ui.close();
        }

        ui.menu_button((icons::icon(icons::TRANSLATE).color(icons::VIOLET), tr("Language")), |ui| {
            for (lang, name) in [(Lang::Uk, "Українська"), (Lang::En, "English")] {
                if ui.radio(i18n::current() == lang, name).clicked() {
                    i18n::set(lang);
                    self.engine.configure(|c| c.language = lang.setting().into());
                    ui.close();
                }
            }
        });

        if !platform::TOUCH {
            ui.separator();
            if ui.button(row(icons::SIGN_OUT, tr("Quit"))).clicked() {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    fn zoom_menu(&mut self, ui: &mut egui::Ui, config: &Config) {
        if !platform::TOUCH {
            let modes = [
                (zoom::Mode::Drag, tr("Drag to move")),
                (zoom::Mode::Follow, tr("Follows the pointer")),
                (zoom::Mode::Lens, tr("Magnifier lens")),
            ];
            for (mode, text) in modes {
                if ui.radio(config.zoom.mode == mode, text).clicked() {
                    self.engine.configure(|c| c.zoom.mode = mode);
                    ui.close();
                }
            }
            ui.separator();
        }
        let mut in_stream = config.zoom.in_stream;
        if ui.checkbox(&mut in_stream, tr("Zoom in the stream")).clicked() {
            self.engine.configure(|c| c.zoom.in_stream = in_stream);
            ui.close();
        }
        let mut in_recordings = config.zoom.in_recordings;
        let check = ui
            .checkbox(&mut in_recordings, tr("Zoom in recordings"))
            .on_hover_text(tr("Recordings are then always re-encoded, also with Original quality."));
        if check.clicked() {
            self.engine.configure(|c| c.zoom.in_recordings = in_recordings);
            ui.close();
        }
        if ui.add_enabled(self.zoom.zoomed(), menu_item(tr("Reset zoom"), "0")).clicked() {
            self.zoom = View::default();
            self.zoom_note = Some(Instant::now());
            ui.close();
        }
        ui.weak(if platform::TOUCH {
            tr("Two fingers zoom, a drag moves the picture.")
        } else {
            tr("Mouse wheel or keys 1–8 zoom.")
        });
    }

    /// Opens the file dialog (desktop) or the system's picker (phone).
    fn start_image_pick(&mut self, ctx: &egui::Context) {
        if self.image_pick.is_some() {
            return;
        }
        if let Some(pick) = platform::pick_image() {
            self.image_pick = Some(ImagePick::System(pick));
            return;
        }
        #[cfg(not(target_os = "android"))]
        {
            let (tx, rx) = crossbeam_channel::bounded(1);
            let ctx = ctx.clone();
            let spawned = std::thread::Builder::new().name("image-dialog".into()).spawn(move || {
                let picked = rfd::FileDialog::new()
                    .set_title("Image")
                    .add_filter("PNG, JPEG, WebP", &["png", "jpg", "jpeg", "webp"])
                    .pick_file();
                let _ = tx.send(picked);
                ctx.request_repaint();
            });
            if spawned.is_ok() {
                self.image_pick = Some(ImagePick::Dialog(rx));
            }
        }
        #[cfg(target_os = "android")]
        let _ = ctx;
    }

    /// A picked image joins the list, in the middle of the picture.
    fn poll_image_pick(&mut self, config: &Config) {
        let picked: Option<Option<String>> = match &self.image_pick {
            None => return,
            #[cfg(not(target_os = "android"))]
            Some(ImagePick::Dialog(rx)) => match rx.try_recv() {
                Ok(path) => Some(path.map(|p| p.to_string_lossy().into_owned())),
                Err(crossbeam_channel::TryRecvError::Disconnected) => Some(None),
                Err(crossbeam_channel::TryRecvError::Empty) => None,
            },
            Some(ImagePick::System(pick)) => match pick.poll() {
                PromptState::Open => None,
                PromptState::Cancelled => Some(None),
                PromptState::Done(path) => Some(Some(path)),
            },
        };
        let Some(picked) = picked else { return };
        self.image_pick = None;
        let Some(path) = picked else { return };
        if images::load(std::path::Path::new(&path)).is_none() {
            self.engine.shared.status.lock().unwrap().toast =
                Some((Instant::now(), tr("Cannot read this image").to_owned()));
            return;
        }
        let mut list = config.images.clone();
        list.items.push(images::new_item(path));
        self.selected_image = Some(list.items.len() - 1);
        self.save_images(list);
    }

    fn save_images(&self, list: Images) {
        if self.images_dialog {
            // Saved when the dialog closes, shown everywhere at once.
            self.engine.configure_live(|c| c.images = list);
        } else {
            self.engine.configure(|c| c.images = list);
        }
    }

    /// While the dialog is open: a drag on an image moves it, the wheel or
    /// two fingers over it resize it.
    fn arrange_input(&mut self, ctx: &egui::Context, response: &egui::Response, picture: Rect, config: &Config) {
        if !self.images_dialog || !self.have_picture || ctx.any_popup_open() {
            return;
        }
        let mut list = config.images.clone();
        let (hover, pressed) = ctx.input(|i| (i.pointer.hover_pos(), i.pointer.primary_pressed()));
        // The pointer over the dialog is the dialog's.
        let hover = hover.filter(|_| response.hovered() || response.dragged());
        if pressed && let Some(at) = hover {
            self.selected_image = list.hit(picture, at).or(self.selected_image.filter(|_| !picture.contains(at)));
        }
        let hovered = hover.and_then(|at| list.hit(picture, at));
        let Some(index) = self.selected_image.filter(|&i| i < list.items.len()) else {
            if hovered.is_some() {
                ctx.set_cursor_icon(egui::CursorIcon::Grab);
            }
            return;
        };
        let mut changed = false;
        if response.dragged_by(egui::PointerButton::Primary) && ctx.input(|i| i.multi_touch().is_none()) {
            list.items[index].shift(response.drag_delta() / picture.size());
            ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
            changed = true;
        } else if hovered.is_some() {
            ctx.set_cursor_icon(egui::CursorIcon::Grab);
        }
        let points: f32 = ctx.input(|i| {
            i.events
                .iter()
                .map(|e| match e {
                    egui::Event::MouseWheel { unit, delta, .. } => match unit {
                        egui::MouseWheelUnit::Point => delta.y,
                        egui::MouseWheelUnit::Line => delta.y * 50.0,
                        egui::MouseWheelUnit::Page => delta.y * picture.height(),
                    },
                    _ => 0.0,
                })
                .sum()
        });
        if points != 0.0 && hovered == Some(index) {
            list.items[index].resize(zoom::wheel_factor(points));
            changed = true;
        }
        if let Some(touch) = ctx.input(|i| i.multi_touch()) {
            list.items[index].resize(touch.zoom_delta);
            list.items[index].shift(touch.translation_delta / picture.size());
            changed = true;
        }
        if changed {
            self.engine.configure_live(|c| c.images = list);
        }
    }

    /// The user's images over the picture; the one being arranged outlined.
    fn draw_images(&mut self, painter: &egui::Painter, picture: Rect, config: &Config) {
        if !self.have_picture || !(config.images.show || self.images_dialog) {
            return;
        }
        let painter = painter.with_clip_rect(picture);
        let mut used = Vec::new();
        for (index, item) in config.images.items.iter().enumerate() {
            if !item.show && !self.images_dialog {
                continue;
            }
            let Some(image) = images::load(std::path::Path::new(&item.path)) else { continue };
            let entry = self.image_textures.get(&item.path).filter(|(generation, _)| *generation == image.generation);
            let texture = match entry {
                Some((_, texture)) => texture.id(),
                None => {
                    let color = egui::ColorImage::from_rgba_unmultiplied(
                        [image.width, image.height],
                        bytemuck::cast_slice(&image.rgba),
                    );
                    let handle = painter.ctx().load_texture(format!("image:{}", item.path), color, TextureOptions::LINEAR);
                    let id = handle.id();
                    self.image_textures.insert(item.path.clone(), (image.generation, handle));
                    id
                }
            };
            used.push(item.path.clone());
            let rect = item.rect(picture, [image.width, image.height]);
            let opacity = if item.show { item.opacity.clamp(0.0, 100.0) / 100.0 } else { 0.25 };
            let tint = Color32::from_white_alpha((opacity * 255.0).round() as u8);
            painter.image(texture, rect, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), tint);
            if self.images_dialog && self.selected_image == Some(index) {
                painter.rect_stroke(rect, 0.0, Stroke::new(2.0, AMBER), StrokeKind::Outside);
            }
        }
        if !self.images_dialog {
            self.image_textures.retain(|path, _| used.contains(path));
        }
    }

    /// The list of images, where they show, and adding or removing them.
    /// Changes show at once; the settings file is written when it closes.
    fn images_dialog(&mut self, ctx: &egui::Context, config: &Config) {
        if !self.images_dialog {
            return;
        }
        let mut list = config.images.clone();
        let mut done = false;
        let mut add = false;
        let mut remove = None;
        let window = egui::Window::new(tr("Images")).title_bar(!platform::TOUCH).collapsible(false).resizable(false);
        // Beside the picture rather than over its middle, where images go.
        let window = if platform::TOUCH {
            window.anchor(Align2::RIGHT_TOP, vec2(-8.0, 8.0))
        } else {
            window.default_pos(ctx.content_rect().right_top() + vec2(-330.0, 30.0))
        };
        window.show(ctx, |ui| {
            ui.checkbox(&mut list.show, tr("Show on screen"));
            ui.checkbox(&mut list.in_stream, tr("Show in the stream"));
            ui.checkbox(&mut list.in_recordings, tr("Burn into recordings"))
                .on_hover_text(tr("Recordings are then always re-encoded, also with Original quality."));
            ui.separator();
            if list.items.is_empty() {
                ui.weak(tr("No images yet."));
            }
            egui::ScrollArea::vertical().max_height((ctx.content_rect().height() - 260.0).max(80.0)).show(ui, |ui| {
                for (index, item) in list.items.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut item.show, "");
                        let selected = self.selected_image == Some(index);
                        let mut name = item.name();
                        if name.chars().count() > 22 {
                            name = name.chars().take(21).collect::<String>() + "…";
                        }
                        if ui.selectable_label(selected, name).clicked() {
                            self.selected_image = Some(index);
                        }
                        if images::load(std::path::Path::new(&item.path)).is_none() {
                            ui.colored_label(AMBER, tr("cannot read"));
                        }
                    });
                    if self.selected_image == Some(index) {
                        ui.horizontal(|ui| {
                            ui.label(tr("Opacity"));
                            ui.add(egui::Slider::new(&mut item.opacity, 0.0..=100.0).step_by(1.0).suffix(" %"));
                        });
                        ui.horizontal(|ui| {
                            ui.label(tr("Size"));
                            let mut percent = item.width * 100.0;
                            let slider = egui::Slider::new(&mut percent, images::MIN_WIDTH * 100.0..=images::MAX_WIDTH * 100.0)
                                .step_by(0.5)
                                .suffix(" %");
                            if ui.add(slider).changed() {
                                item.width = percent / 100.0;
                            }
                            if ui.button(tr("Remove")).clicked() {
                                remove = Some(index);
                            }
                        });
                    }
                }
            });
            ui.add_space(4.0);
            ui.weak(if platform::TOUCH {
                tr("Drag an image to move it, two fingers resize it.")
            } else {
                tr("Drag an image on the picture to move it; the mouse wheel over it changes its size.")
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                add = ui.add_enabled(self.image_pick.is_none(), egui::Button::new(tr("Add image…"))).clicked();
                done = ui.button(tr("Done")).clicked();
            });
        });
        if let Some(index) = remove {
            list.items.remove(index);
            self.selected_image = None;
        }
        if list != config.images {
            self.engine.configure_live(|c| c.images = list);
        }
        if add {
            self.start_image_pick(ctx);
        }
        if done || ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.engine.save_config();
            self.images_dialog = false;
            self.selected_image = None;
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
            PromptTarget::DetectModel => {
                if let Some(draft) = &mut self.detect_dialog {
                    draft.model = text;
                }
            }
            PromptTarget::DetectClasses => {
                if let Some(draft) = &mut self.detect_dialog {
                    draft.classes = text;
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
        egui::Window::new(tr("Stream settings"))
            .title_bar(!platform::TOUCH)
            .collapsible(false)
            .resizable(false)
            .anchor(anchor, offset)
            .show(ctx, |ui| {
                egui::Grid::new("stream-grid").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                    ui.label(tr("Server"));
                    if text_field(ui, &mut draft.url, "rtmps://a.rtmps.youtube.com/live2", false, 340.0) {
                        ask = Some((PromptTarget::StreamUrl, tr("Server"), draft.url.clone(), false));
                    }
                    ui.end_row();
                    ui.label(tr("Stream key"));
                    if text_field(ui, &mut draft.key, "", true, 340.0) {
                        ask = Some((PromptTarget::StreamKey, tr("Stream key"), draft.key.clone(), true));
                    }
                    ui.end_row();
                    ui.label(tr("Bitrate"));
                    ui.add(
                        egui::DragValue::new(&mut draft.kbps).range(500..=20_000).speed(50).suffix(tr(" kbit/s")),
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
                    save = ui.button(tr("Save")).clicked();
                    close = ui.button(tr("Cancel")).clicked();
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

    /// The model, which classes to show and the least score.
    fn detect_dialog(&mut self, ctx: &egui::Context) {
        let Some(draft) = &mut self.detect_dialog else { return };
        let (mut save, mut close) = (false, false);
        let mut ask: Ask = None;
        let state = self.engine.shared.detect.state.lock().unwrap().clone();
        let (anchor, offset, _) = dialog_place(ctx);
        egui::Window::new(tr("Detection"))
            .title_bar(!platform::TOUCH)
            .collapsible(false)
            .resizable(false)
            .anchor(anchor, offset)
            .show(ctx, |ui| {
                egui::Grid::new("detect-grid").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                    ui.label(tr("Model"));
                    ui.horizontal(|ui| {
                        if text_field(ui, &mut draft.model, crate::detect::DEFAULT_MODEL, false, 300.0) {
                            ask = Some((PromptTarget::DetectModel, tr("Model"), draft.model.clone(), false));
                        }
                        if ui.button(tr("Default")).clicked() {
                            draft.model = crate::detect::DEFAULT_MODEL.into();
                        }
                    });
                    ui.end_row();
                    ui.label(tr("Show"));
                    if text_field(ui, &mut draft.classes, tr("everything, or e.g. person, car"), false, 300.0) {
                        ask = Some((PromptTarget::DetectClasses, tr("Show"), draft.classes.clone(), false));
                    }
                    ui.end_row();
                    ui.label(tr("Least score"));
                    ui.add(egui::Slider::new(&mut draft.score, 5.0..=95.0).step_by(1.0).fixed_decimals(0).suffix(" %"));
                    ui.end_row();
                });
                ui.add_space(4.0);
                ui.weak(tr("A Hugging Face model id (owner/name) with ONNX files,\nor a .onnx file. Downloaded once, then kept."));
                if let Some(text) = detect_state_text(&state) {
                    ui.add_space(4.0);
                    ui.label(text);
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    save = ui.button(tr("Save")).clicked();
                    close = ui.button(tr("Cancel")).clicked();
                });
            });
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            close = true;
        }
        if save {
            let model = draft.model.trim().to_owned();
            let model = if model.is_empty() { crate::detect::DEFAULT_MODEL.to_owned() } else { model };
            let (classes, score) = (draft.classes.trim().to_owned(), draft.score);
            self.engine.configure(|c| {
                c.detect.model = model;
                c.detect.classes = classes;
                c.detect.score = score;
                c.detect.on = true;
            });
        }
        if save || close {
            self.detect_dialog = None;
        }
        if let Some((target, title, value, password)) = ask
            && let Some(prompt) = platform::prompt_text(title, &value, password)
        {
            self.pending_prompt = Some((target, prompt));
        }
    }

    /// Boxes around what detection found, and what it is doing while it has
    /// nothing to show (loading, downloading, an error).
    fn draw_detections(&self, painter: &egui::Painter, picture: Rect, config: &Config) {
        let detect = &config.detect;
        if !detect.on || !self.have_picture {
            return;
        }
        let scale = if platform::TOUCH { 1.4 } else { 1.0 };
        let state = self.engine.shared.detect.state.lock().unwrap().clone();
        if let Some(text) = detect_state_text(&state).filter(|_| !matches!(state, crate::detect::State::Ready { .. })) {
            let galley = painter.layout(text, FontId::proportional(13.0 * scale), Color32::WHITE, picture.width() * 0.8);
            let at = pos2(picture.center().x - galley.size().x / 2.0, picture.min.y + 12.0);
            let back = Rect::from_min_size(at, galley.size()).expand(6.0);
            painter.rect_filled(back, 4.0, Color32::from_black_alpha(170));
            painter.galley(at, galley, Color32::WHITE);
        }
        if !detect.in_window {
            return;
        }
        let found = self.engine.shared.detect.found.lock().unwrap().clone();
        let size = (self.picture_size[0], self.picture_size[1]);
        let Some(found) = crate::detect::fresh(found, size) else { return };
        let crop = match self.shown {
            Shown::Crop(crop) => crop,
            _ => Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
        };
        let to_screen = |x: f32, y: f32| {
            pos2(
                picture.min.x + (x - crop.min.x) / crop.width() * picture.width(),
                picture.min.y + (y - crop.min.y) / crop.height() * picture.height(),
            )
        };
        let painter = painter.with_clip_rect(picture);
        for shown in &found.boxes {
            let [r, g, b] = shown.colour;
            let colour = Color32::from_rgb(r, g, b);
            let area = Rect::from_min_max(to_screen(shown.rect[0], shown.rect[1]), to_screen(shown.rect[2], shown.rect[3]));
            painter.rect_stroke(area, 0.0, Stroke::new(2.0 * scale, colour), StrokeKind::Inside);
            let text = crate::detect::paint::label_text(shown);
            let galley = painter.layout_no_wrap(text, FontId::proportional(13.0 * scale), Color32::BLACK);
            let size = galley.size() + vec2(8.0, 2.0);
            let top = if area.min.y - size.y >= picture.min.y { area.min.y - size.y } else { area.min.y };
            let label = Rect::from_min_size(pos2(area.min.x.max(picture.min.x), top), size);
            painter.rect_filled(label, 0.0, colour);
            painter.galley(label.min + vec2(4.0, 1.0), galley, Color32::BLACK);
        }
    }

    /// The badge's settings. Every change shows on the picture at once and
    /// is saved when the dialog closes.
    fn overlay_dialog(&mut self, ctx: &egui::Context) {
        let Some(draft) = &mut self.overlay_dialog else { return };
        let mut done = false;
        let mut ask: Ask = None;
        let (anchor, offset, room) = dialog_place(ctx);
        egui::Window::new(tr("Overlay"))
            .title_bar(!platform::TOUCH)
            .collapsible(false)
            .resizable(false)
            .anchor(anchor, offset)
            .show(ctx, |ui| {
                // The fields scroll where the screen is lower than they are;
                // the buttons under them always stay in reach.
                egui::ScrollArea::vertical().max_height(room).show(ui, |ui| {
                    ui.checkbox(&mut draft.show, tr("Show on screen"));
                    ui.checkbox(&mut draft.in_stream, tr("Show in the stream"));
                    ui.add_space(4.0);
                    egui::Grid::new("overlay-grid").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                        ui.label(tr("Text"));
                        if text_field(ui, &mut draft.text, tr("Callsign"), false, 260.0) {
                            ask = Some((PromptTarget::OverlayText, tr("Callsign"), draft.text.clone(), false));
                        }
                        ui.end_row();
                        ui.label(tr("Corner"));
                        egui::ComboBox::from_id_salt("overlay-corner")
                            .selected_text(draft.position.label())
                            .show_ui(ui, |ui| {
                                for corner in Corner::ALL {
                                    ui.selectable_value(&mut draft.position, corner, corner.label());
                                }
                            });
                        ui.end_row();
                        ui.label(tr("Clock"));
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
                        ui.label(tr("Size"));
                        ui.add(egui::Slider::new(&mut draft.size, 3.0..=25.0).fixed_decimals(1).suffix(" %"));
                        ui.end_row();
                        ui.label(tr("Background opacity"));
                        ui.add(
                            egui::Slider::new(&mut draft.opacity, 0.0..=100.0).fixed_decimals(1).suffix(" %"),
                        );
                        ui.end_row();
                        ui.label(tr("Corner rounding"));
                        ui.add(egui::Slider::new(&mut draft.radius, 0.0..=114.0).step_by(1.0).suffix(" px"));
                        ui.end_row();
                        ui.label(tr("Border width"));
                        ui.add(egui::Slider::new(&mut draft.border, 0.0..=30.0).step_by(0.5).suffix(" px"));
                        ui.end_row();
                        ui.label(tr("Colours"));
                        ui.horizontal(|ui| {
                            color_button(ui, &mut draft.text_color, tr("Text"));
                            color_button(ui, &mut draft.bg_color, tr("Background"));
                            color_button(ui, &mut draft.border_color, tr("Border"));
                        });
                        ui.end_row();
                    });
                    ui.add_space(6.0);
                    ui.label(tr("Recordings"));
                    ui.checkbox(&mut draft.subtitles, tr("Subtitle file next to each recording"))
                        .on_hover_text(tr("Video players show it over the video and can switch it off."));
                    ui.checkbox(&mut draft.in_recordings, tr("Burn into recordings"))
                        .on_hover_text(tr("Recordings are then always re-encoded, also with Original quality."));
                    ui.add_space(4.0);
                    ui.weak(tr("The stream carries the OSD as the window shows it, brightness, contrast and palette too. Recordings keep the camera's picture."));
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    done = ui.button(tr("Done")).clicked();
                    if ui.button(tr("Reset to defaults")).clicked() {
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

    /// Brightness, contrast, anti-haze and motion strength. The picture follows the sliders at once;
    /// the settings file is written when the dialog closes.
    fn picture_dialog(&mut self, ctx: &egui::Context, config: &Config) {
        if !self.picture_dialog {
            return;
        }
        let mut look = config.look;
        let mut haze = config.haze;
        let mut motion = config.motion;
        let mut done = false;
        let (anchor, offset, _) = dialog_place(ctx);
        egui::Window::new(tr("Picture"))
            .title_bar(!platform::TOUCH)
            .collapsible(false)
            .resizable(false)
            .anchor(anchor, offset)
            .show(ctx, |ui| {
                egui::Grid::new("picture-grid").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                    ui.label(tr("Brightness"));
                    ui.add(egui::Slider::new(&mut look.brightness, -100.0..=100.0).step_by(1.0));
                    ui.end_row();
                    ui.label(tr("Contrast"));
                    ui.add(egui::Slider::new(&mut look.contrast, -100.0..=100.0).step_by(1.0));
                    ui.end_row();
                    ui.label(tr("Anti-haze"));
                    ui.add(egui::Slider::new(&mut haze.strength, 0.0..=100.0).step_by(1.0).fixed_decimals(0).suffix(" %"));
                    ui.end_row();
                    ui.label(tr("Motion"));
                    ui.add(egui::Slider::new(&mut motion.strength, 0.0..=100.0).step_by(1.0).fixed_decimals(0).suffix(" %"));
                    ui.end_row();
                });
                ui.add_space(4.0);
                ui.weak(tr("Window and stream; recordings keep the camera's picture."));
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    done = ui.button(tr("Done")).clicked();
                    if ui.button(tr("Reset")).clicked() {
                        look = Look { palette: look.palette, ..Look::default() };
                        haze = Default::default();
                        motion.strength = crate::motion::Settings::default().strength;
                    }
                });
            });
        if look != config.look || haze != config.haze || motion != config.motion {
            self.engine.configure_live(|c| {
                c.look = look;
                c.haze = haze;
                c.motion.strength = motion.strength;
            });
        }
        if done || ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.engine.save_config();
            self.picture_dialog = false;
        }
    }

    /// The app's own tags. `badges` are the areas of the user's badges,
    /// which they step aside for. On a desktop recording and streaming show
    /// in the title bar, so the picture carries them only in full screen, as
    /// a small corner mark; a phone has no title bar and keeps the tags.
    /// `frozen` is how long the picture shown has not changed.
    #[allow(clippy::too_many_arguments)]
    fn overlays(
        &self,
        painter: &egui::Painter,
        rect: Rect,
        picture: Rect,
        badges: &[Rect],
        status: &Status,
        config: &Config,
        frozen: Option<Duration>,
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

        let fullscreen = painter.ctx().input(|i| i.viewport().fullscreen.unwrap_or(false));
        if cfg!(target_os = "android") {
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
                StreamState::Retrying => Some((tr("RECONNECTING…").to_owned(), Color32::YELLOW)),
                StreamState::On { since } if since.elapsed() < titlebar::CONNECTING_FOR => {
                    Some((tr("CONNECTING…").to_owned(), Color32::YELLOW))
                }
                StreamState::On { since } => Some((format!("LIVE {}", clock(since.elapsed())), LIVE_GREEN)),
            };
            if let Some((text, color)) = stream_text {
                let corner = pos2(rect.max.x - margin, rect.min.y + margin);
                let space = Rect::from_min_max(corner - vec2(200.0, 0.0), corner + vec2(0.0, 32.0));
                let at = pos2(corner.x, below_badge(space));
                tag(painter, Align2::RIGHT_TOP, at, &text, color, 18.0);
            }
        } else if fullscreen {
            // The title bar is hidden: a small dot (recording) and LIVE mark.
            let mut right = rect.max.x - margin;
            let top = rect.min.y + margin;
            let space = Rect::from_min_max(pos2(right - 90.0, top), pos2(right, top + 20.0));
            let y = below_badge(space) + 10.0;
            if status.recording.is_some() || status.recording_waits {
                let at = pos2(right - 8.0, y);
                painter.circle_filled(at, 8.0, Color32::from_black_alpha(150));
                if status.recording.is_some() {
                    painter.circle_filled(at, 6.0, RED);
                } else {
                    painter.circle_stroke(at, 5.0, Stroke::new(1.5, Color32::GRAY));
                }
                right -= 24.0;
            }
            match StreamMark::of(&status.stream) {
                StreamMark::Off => {}
                StreamMark::Connecting => {
                    tag(painter, Align2::RIGHT_CENTER, pos2(right, y), "LIVE", Color32::YELLOW, 13.0);
                }
                StreamMark::Live => {
                    tag(painter, Align2::RIGHT_CENTER, pos2(right, y), "LIVE", LIVE_GREEN, 13.0);
                }
            }
        }

        if let Some(still) = frozen {
            painter.rect_stroke(picture, 0.0, Stroke::new(3.0, AMBER), StrokeKind::Inside);
            let mut lines = vec![(osd::frozen_text(still), AMBER, 18.0)];
            let why = if status.device.is_some() {
                tr("The device sends no pictures").to_owned()
            } else {
                status.message.clone()
            };
            if !why.is_empty() {
                lines.push((why, Color32::from_gray(220), 15.0));
            }
            if status.recording_waits {
                lines.push((tr("The recording goes on in a new file when the device is back").to_owned(), Color32::from_gray(220), 15.0));
            }
            let space = Rect::from_center_size(pos2(picture.center().x, picture.min.y + 40.0), vec2(460.0, 60.0));
            let mut y = below_badge(space).max(picture.min.y + margin);
            for (text, color, size) in lines {
                let drawn = tag(painter, Align2::CENTER_TOP, pos2(picture.center().x, y), &text, color, size);
                y = drawn.max.y + 4.0;
            }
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
                tr("No signal: waiting for a picture"),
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

#[cfg(not(target_os = "android"))]
impl App {
    /// Recording and streaming in the window's title and icon; the frame
    /// and window level as the settings say.
    fn window_chrome(&mut self, ctx: &egui::Context, status: &Status, config: &Config) {
        let w = &mut self.window;
        let dot = if w.wayland { "🔴" } else { "●" };
        let recording = status.recording.as_ref().map(|r| r.since.elapsed());
        let title = titlebar::title(recording, status.recording_waits, &status.stream, dot);
        if title != w.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            w.title = title;
        }
        let key = (status.recording.is_some(), StreamMark::of(&status.stream));
        if w.icon != Some(key)
            && let Some(icons) = w.icons.as_mut()
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::Icon(Some(icons.get(key.0, key.1))));
            w.icon = Some(key);
        }
        if config.frameless != w.frameless {
            ctx.send_viewport_cmd(egui::ViewportCommand::Decorations(!config.frameless));
            w.frameless = config.frameless;
        }
        if config.always_on_top != w.on_top && !w.wayland {
            let level = if config.always_on_top { egui::WindowLevel::AlwaysOnTop } else { egui::WindowLevel::Normal };
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(level));
            w.on_top = config.always_on_top;
        }
    }

    /// A window without a frame is moved by dragging the picture and resized
    /// at its edges, like a video player's. Zoomed in with the drag mode, a
    /// drag moves the picture instead and Ctrl+drag the window.
    fn frameless_input(&mut self, ctx: &egui::Context, response: &egui::Response, config: &Config) {
        let (fullscreen, maximized, down, pressed, pos) = ctx.input(|i| {
            (
                i.viewport().fullscreen.unwrap_or(false),
                i.viewport().maximized.unwrap_or(false),
                i.pointer.primary_down(),
                i.pointer.primary_pressed(),
                i.pointer.hover_pos(),
            )
        });
        // A resize lasts until the button is let go, or until the next press:
        // on Wayland the system takes the pointer for the resize, so the app
        // may never see that button let go.
        if !down || pressed {
            self.window.resizing = false;
        }
        if !config.frameless || fullscreen || self.dialog_open() || ctx.any_popup_open() {
            return;
        }
        let edge = pos.filter(|_| !maximized).and_then(|p| titlebar::resize_direction(ctx.content_rect(), p, 6.0));
        if let Some(direction) = edge {
            ctx.set_cursor_icon(titlebar::resize_cursor(direction));
            if pressed {
                log::debug!("window: resize by {direction:?}");
                ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(direction));
                self.window.resizing = true;
                self.window.release_owed = true;
            }
        } else if response.drag_started_by(egui::PointerButton::Primary)
            && !self.window.resizing
            && !self.drag_pans(ctx, config)
        {
            log::debug!("window: move");
            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
            self.window.release_owed = true;
        }
    }

    fn window_menu(&mut self, ui: &mut egui::Ui, config: &Config, fullscreen: bool) {
        let label = if config.frameless { tr("Show window frame") } else { tr("Hide window frame") };
        if ui.add(menu_item(label, "B")).clicked() {
            let frameless = !config.frameless;
            self.engine.configure(|c| c.frameless = frameless);
            ui.close();
        }
        if !self.window.wayland {
            let mut on_top = config.always_on_top;
            if ui.checkbox(&mut on_top, tr("Always on top")).clicked() {
                self.engine.configure(|c| c.always_on_top = on_top);
                ui.close();
            }
        }
        // Takes the black bars away: the window's height follows the picture.
        let maximized = ui.ctx().input(|i| i.viewport().maximized.unwrap_or(false));
        let can_fit = self.have_picture && !fullscreen && !maximized;
        if ui.add_enabled(can_fit, egui::Button::new(tr("Fit window to picture"))).clicked() {
            let aspect = display_aspect(config.aspect, self.picture_size);
            let width = ui.ctx().content_rect().width();
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::InnerSize(vec2(width, (width / aspect).round())));
            ui.close();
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

    #[cfg(not(target_os = "android"))]
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        if std::mem::take(&mut self.window.release_owed) {
            let (pos, modifiers) = ctx.input(|i| (i.pointer.latest_pos().unwrap_or_default(), i.modifiers));
            let release = egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers };
            raw_input.events.insert(0, release);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let status = self.engine.shared.status.lock().unwrap().clone();
        let config = self.engine.shared.config.lock().unwrap().clone();

        self.take_new_picture(&ctx, frame, &config);
        // Without new pictures (device pulled, stalled) the last one stays,
        // marked as frozen.
        let frame_time = if status.fps > 1.0 { Duration::from_secs_f32(3.0 / status.fps) } else { Duration::ZERO };
        let still = self.last_picture_at.elapsed();
        let frozen = (self.have_picture && (status.device.is_none() || still > FREEZE_AFTER.max(frame_time)))
            .then_some(still);
        #[cfg(not(target_os = "android"))]
        self.window_chrome(&ctx, &status, &config);
        #[cfg(not(target_os = "android"))]
        self.poll_folder_pick();
        self.poll_prompt();
        self.poll_image_pick(&config);
        self.shortcuts(&ctx, &status, &config);

        let rect = ui.max_rect();
        let response = ui.interact(rect, egui::Id::unique("video"), Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, Color32::BLACK);

        // Where the picture is; the whole window while there is none.
        let mut picture = rect;
        let texture = if self.showing_effect {
            self.effect_texture.map(|(id, _)| id)
        } else {
            self.texture.as_ref().map(|t| t.id())
        };
        if self.have_picture {
            let aspect = display_aspect(config.aspect, self.picture_size);
            let width = rect.width().min(rect.height() * aspect);
            picture = Rect::from_center_size(rect.center(), vec2(width, width / aspect));
        }
        self.zoom_input(&ctx, &response, picture, &config);
        match (texture, self.have_picture) {
            (Some(texture), true) => {
                let whole = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
                let uv = if let Shown::Crop(crop) = self.shown { crop } else { whole };
                painter.image(texture, picture, uv, Color32::WHITE);
                if let Shown::Lens { at, scale } = self.shown {
                    draw_lens(&painter.with_clip_rect(picture), texture, picture, at, scale);
                }
            }
            _ => {
                let text = if !status.message.is_empty() {
                    status.message.as_str()
                } else if status.device.is_some() {
                    tr("Starting the video…")
                } else {
                    tr("Looking for a video device…")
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
                    if platform::TOUCH { tr("Touch and hold for the menu") } else { tr("Right-click for the menu") },
                    FontId::proportional(14.0),
                    Color32::from_gray(120),
                );
            }
        }
        self.arrange_input(&ctx, &response, picture, &config);
        // Read again: arranging may have moved an image this frame.
        let config = if self.images_dialog { self.engine.shared.config.lock().unwrap().clone() } else { config };
        self.draw_images(&painter, picture, &config);
        self.track_mouse(&ctx, picture);
        // The badge being edited is shown as it is typed.
        // Boxes under the OSD, as in the stream.
        self.draw_detections(&painter, picture, &config);
        let badges = overlay::draw(&painter, picture, self.overlay_dialog.as_ref().unwrap_or(&config.overlay));
        self.overlays(&painter, rect, picture, &badges, &status, &config, frozen);
        let meter = self.draw_focus(&painter, picture, &badges, &config);
        if let (Some(meter), true) = (meter, response.clicked())
            && ctx.input(|i| i.pointer.interact_pos()).is_some_and(|p| meter.contains(p))
        {
            self.focus_best = 0.0;
        }
        if let Some(when) = self.zoom_note.filter(|t| t.elapsed() < ZOOM_NOTE_TIME) {
            let text = format!("{:.1}×", self.zoom.scale);
            tag(&painter, Align2::RIGHT_BOTTOM, rect.max - vec2(12.0, 12.0), &text, Color32::WHITE, 16.0);
            ctx.request_repaint_after(ZOOM_NOTE_TIME.saturating_sub(when.elapsed()));
        }
        #[cfg(not(target_os = "android"))]
        self.frameless_input(&ctx, &response, &config);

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
        self.detect_dialog(&ctx);
        self.images_dialog(&ctx, &config);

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

/// A thermal palette's name in the interface language.
fn palette_name(palette: Palette) -> &'static str {
    match palette {
        Palette::Off => tr("Off"),
        Palette::WhiteHot => tr("White hot"),
        Palette::BlackHot => tr("Black hot"),
        Palette::Ironbow => tr("Ironbow"),
        Palette::Rainbow => tr("Rainbow"),
        Palette::RainbowHc => tr("Rainbow HC"),
        Palette::Lava => tr("Lava"),
        Palette::Arctic => tr("Arctic"),
        Palette::Sepia => tr("Sepia"),
    }
}

/// The zoom strength a number key pressed this frame asks for.
fn zoom_key(input: &egui::InputState) -> Option<f32> {
    ZOOM_KEYS.iter().find(|(key, _)| input.key_pressed(*key) && input.modifiers.is_none()).map(|&(_, scale)| scale)
}

/// Whether "start streaming" (`L` or the menu) opens the stream settings
/// instead: no server is set yet. Stopping always works; without ffmpeg the
/// engine says what is missing.
fn needs_stream_settings(stream_off: bool, ffmpeg_found: bool, url: &str) -> bool {
    stream_off && ffmpeg_found && !engine::stream_url_ok(url)
}

/// The rule between the zoom and a frameless window's move: a left drag pans
/// only in the drag mode while zoomed in; in a frameless window Ctrl+drag
/// then still moves the window. At 1x (and in the other modes) a drag moves
/// the frameless window as always. Edges resize in every case (checked first).
fn drag_pans(mode: zoom::Mode, zoomed: bool, frameless: bool, ctrl: bool) -> bool {
    mode == zoom::Mode::Drag && zoomed && !(frameless && ctrl)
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

/// A main menu row's label with its icon in front.
fn row(glyph: char, label: &str) -> (egui::RichText, &str) {
    (icons::icon(glyph), label)
}

/// A menu row; the key that does the same is shown where there is a keyboard.
fn menu_item<'a>(label: impl egui::IntoAtoms<'a>, key: &'a str) -> egui::Button<'a> {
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

/// What detection is doing, in words; `None` when it is off.
fn detect_state_text(state: &crate::detect::State) -> Option<String> {
    use crate::detect::State;
    Some(match state {
        State::Off => return None,
        State::Loading => tr("Loading the detection model…").to_owned(),
        State::Downloading { file, done, total } => {
            let how_far = if *total > 0 { format!("{} %", done * 100 / total) } else { format!("{} MB", done >> 20) };
            format!("{} {file}: {how_far}", tr("Downloading"))
        }
        State::Ready { classes, ms } => {
            tr("{n} classes, {ms} ms a picture").replace("{n}", &classes.to_string()).replace("{ms}", &format!("{ms:.0}"))
        }
        State::Failed(why) => format!("{}: {why}", tr("Detection")),
    })
}

/// A colour button with its name, for a colour kept as `#rrggbb` text.
fn color_button(ui: &mut egui::Ui, value: &mut String, name: &str) {
    let mut rgb = overlay::parse_color(value).unwrap_or([255, 255, 255]);
    if egui::color_picker::color_edit_button_srgb(ui, &mut rgb).changed() {
        *value = overlay::format_color(rgb);
    }
    ui.label(name);
}

/// The magnifier lens: a circle at `at` (picture fractions) of the picture
/// placed at `picture`, showing its surroundings `scale` times larger.
fn draw_lens(painter: &egui::Painter, texture: egui::TextureId, picture: Rect, at: Pos2, scale: f32) {
    const SIDES: u32 = 72;
    let center = picture.min + at.to_vec2() * picture.size();
    let radius = zoom::LENS_RADIUS * picture.height();
    let mut mesh = egui::Mesh::with_texture(texture);
    let vertex = |pos: Pos2, uv: Pos2| egui::epaint::Vertex { pos, uv, color: Color32::WHITE };
    mesh.vertices.push(vertex(center, at));
    for side in 0..SIDES {
        let angle = side as f32 / SIDES as f32 * std::f32::consts::TAU;
        let dir = vec2(angle.cos(), angle.sin());
        mesh.vertices.push(vertex(center + dir * radius, at + dir * radius / scale / picture.size()));
        mesh.indices.extend([0, side + 1, (side + 1) % SIDES + 1]);
    }
    painter.add(egui::Shape::mesh(mesh));
    let ring = zoom::ring_width(picture.height());
    let [r, g, b, _] = zoom::LENS_RING;
    painter.circle_stroke(center, radius - ring / 2.0, Stroke::new(ring, Color32::from_rgb(r, g, b)));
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

    /// Runs one egui pass with `keys` pressed and returns what `zoom_key` saw.
    fn zoom_key_for(keys: &[(Key, egui::Modifiers)]) -> Option<f32> {
        let ctx = egui::Context::default();
        let events = keys
            .iter()
            .flat_map(|&(key, modifiers)| {
                let key = egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers };
                [egui::Event::ModifiersChanged(modifiers), key]
            })
            .collect();
        let input = egui::RawInput { events, ..Default::default() };
        let mut seen = None;
        ctx.run_ui(input, |ui| seen = ui.input(zoom_key)).textures_delta.clear();
        seen
    }

    #[test]
    fn number_keys_pick_the_zoom() {
        let none = egui::Modifiers::NONE;
        assert_eq!(zoom_key_for(&[(Key::Num1, none)]), Some(1.0));
        assert_eq!(zoom_key_for(&[(Key::Num4, none)]), Some(4.0));
        assert_eq!(zoom_key_for(&[(Key::Num8, none)]), Some(8.0));
        assert_eq!(zoom_key_for(&[(Key::Num0, none)]), Some(1.0));
        assert_eq!(zoom_key_for(&[(Key::Num9, none)]), None);
        assert_eq!(zoom_key_for(&[(Key::L, none)]), None);
        // With a modifier the key is someone else's (Ctrl+1 and the like).
        assert_eq!(zoom_key_for(&[(Key::Num2, egui::Modifiers::CTRL)]), None);
        assert_eq!(zoom_key_for(&[]), None);
    }

    #[test]
    fn stream_key_opens_the_settings_without_a_server() {
        assert!(needs_stream_settings(true, true, ""));
        assert!(needs_stream_settings(true, true, "  example.com/live "));
        assert!(!needs_stream_settings(true, true, "rtmps://a.example/live2"));
        assert!(!needs_stream_settings(true, true, " rtmp://127.0.0.1/live"));
        // Stopping never opens anything; no ffmpeg is reported by the engine.
        assert!(!needs_stream_settings(false, true, ""));
        assert!(!needs_stream_settings(true, false, ""));
    }

    #[test]
    fn a_drag_pans_only_when_zoomed_in_drag_mode() {
        use zoom::Mode::*;
        // At 1x a frameless window moves as before.
        assert!(!drag_pans(Drag, false, true, false));
        // Zoomed: the drag pans, Ctrl+drag moves the frameless window.
        assert!(drag_pans(Drag, true, true, false));
        assert!(!drag_pans(Drag, true, true, true));
        // A framed window has nothing to move: Ctrl does not matter.
        assert!(drag_pans(Drag, true, false, true));
        // Follow and lens never pan by drag.
        assert!(!drag_pans(Follow, true, true, false));
        assert!(!drag_pans(Lens, true, false, false));
    }

    #[test]
    fn analog_capture_sizes_are_shown_as_four_by_three() {
        assert_eq!(display_aspect(Aspect::Auto, [720, 576]), 4.0 / 3.0);
        assert_eq!(display_aspect(Aspect::Auto, [720, 480]), 4.0 / 3.0);
        assert_eq!(display_aspect(Aspect::Auto, [1280, 720]), 16.0 / 9.0);
        assert_eq!(display_aspect(Aspect::SixteenNine, [640, 480]), 16.0 / 9.0);
    }
}
