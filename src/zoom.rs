//! Zooming into the picture with the mouse wheel (on a phone: two fingers).
//!
//! Three ways on a desktop, picked in the menu:
//!
//! - **drag**: the wheel zooms around the pointer, a left drag moves the
//!   zoomed picture (in a frameless window the window then moves with
//!   Ctrl+drag; at 1x a drag still moves the window);
//! - **follow**: the zoomed picture follows the pointer, its edges are the
//!   picture's edges;
//! - **lens**: a round magnifier at the pointer, the rest stays at 1x.
//!
//! A phone has pinch and drag only. The window shows the zoom through the
//! texture's UV rectangle (or a textured circle for the lens); the stream and
//! recordings, when asked, get the same picture painted on the CPU here.

use egui::{Pos2, Rect, Vec2, pos2, vec2};
use serde::{Deserialize, Serialize};

use crate::decode::Picture;

/// Strongest zoom.
pub const MAX: f32 = 8.0;
/// The lens's radius as a share of the picture's height.
pub const LENS_RADIUS: f32 = 0.22;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Zoom around the pointer, drag to move.
    #[default]
    Drag,
    /// The zoomed picture follows the pointer.
    Follow,
    /// A magnifier lens at the pointer.
    Lens,
}

/// The `[zoom]` settings.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub mode: Mode,
    /// The stream shows the zoom as the window does.
    pub in_stream: bool,
    /// Recordings show it too; they are then always re-encoded.
    pub in_recordings: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { mode: Mode::Drag, in_stream: true, in_recordings: false }
    }
}

/// What part of the picture is shown, in picture fractions (0..1 both ways,
/// top left origin). Shared with the stream's and recording's feeds.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Shown {
    #[default]
    Whole,
    /// This part fills the picture's place.
    Crop(Rect),
    /// A circle at `at`, `LENS_RADIUS` of the picture's height, shows its
    /// surroundings `scale` times larger.
    Lens { at: Pos2, scale: f32 },
}

/// The zoom of the window: how much, and which picture point is in the middle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub scale: f32,
    /// In picture fractions.
    pub center: Pos2,
}

impl Default for View {
    fn default() -> Self {
        View { scale: 1.0, center: pos2(0.5, 0.5) }
    }
}

impl View {
    pub fn zoomed(&self) -> bool {
        self.scale > 1.0
    }

    /// The part of the picture shown, in picture fractions.
    pub fn crop(&self) -> Rect {
        let side = 1.0 / self.scale;
        Rect::from_center_size(self.center, vec2(side, side))
    }

    fn set_scale(&mut self, scale: f32) {
        // Close to 1x counts as 1x, so the wheel always finds the way back.
        self.scale = if scale < 1.02 { 1.0 } else { scale.min(MAX) };
    }

    /// Keeps the shown part inside the picture.
    fn clamp(&mut self) {
        let half = 0.5 / self.scale;
        self.center.x = self.center.x.clamp(half, 1.0 - half);
        self.center.y = self.center.y.clamp(half, 1.0 - half);
    }

    /// Zooms by `factor` keeping the picture point under `at` (a fraction of
    /// the shown picture's place) where it is.
    pub fn zoom_at(&mut self, factor: f32, at: Pos2) {
        let crop = self.crop();
        let point = crop.min + at.to_vec2() * crop.width();
        self.set_scale(self.scale * factor);
        let side = 1.0 / self.scale;
        self.center = point - at.to_vec2() * side + vec2(side, side) * 0.5;
        self.clamp();
    }

    /// Moves the zoomed picture with the pointer: `by` is the pointer's move
    /// as a fraction of the picture's place.
    pub fn pan(&mut self, by: Vec2) {
        self.center -= by / self.scale;
        self.clamp();
    }

    /// The pointer at `at` (fraction of the picture's place) picks the part
    /// shown: at an edge, that edge of the picture is shown.
    pub fn follow(&mut self, at: Pos2) {
        let at = pos2(at.x.clamp(0.0, 1.0), at.y.clamp(0.0, 1.0));
        let side = 1.0 / self.scale;
        self.center = pos2(at.x * (1.0 - side), at.y * (1.0 - side)) + vec2(side, side) * 0.5;
        self.clamp();
    }

    /// Sets the strength to `scale` (number keys), around `at` like the wheel.
    pub fn set_at(&mut self, scale: f32, at: Pos2) {
        self.zoom_at(scale / self.scale, at);
    }

    /// Changes only the strength (follow and lens modes).
    pub fn rescale(&mut self, factor: f32) {
        self.set_scale(self.scale * factor);
        self.clamp();
    }
}

/// The zoom factor for a wheel turn of `points` (egui's 50 points per notch
/// gives 1.25x a notch). Up (positive) zooms in.
pub fn wheel_factor(points: f32) -> f32 {
    (points * 0.0045).exp()
}

/// The picture as the window shows it with `shown`, for the stream or a
/// recording. `None` when nothing changes.
pub fn apply(picture: &Picture, shown: &Shown) -> Option<Picture> {
    match *shown {
        Shown::Whole => None,
        Shown::Crop(crop) => Some(crop_scaled(picture, crop)),
        Shown::Lens { at, scale } => Some(lens(picture, at, scale)),
    }
}

/// Where a sample falls between two pixels: both indices and the second's
/// weight out of 256. `pos` is in pixels, pixel centres at +0.5.
fn tap(pos: f32, len: usize) -> (usize, usize, u32) {
    let p = (pos - 0.5).clamp(0.0, (len - 1) as f32);
    let i = p as usize;
    (i, (i + 1).min(len - 1), ((p - i as f32) * 256.0) as u32)
}

fn mix(a: [u8; 4], b: [u8; 4], c: [u8; 4], d: [u8; 4], fx: u32, fy: u32) -> [u8; 4] {
    let mut out = [0u8; 4];
    for k in 0..4 {
        let top = a[k] as u32 * (256 - fx) + b[k] as u32 * fx;
        let bottom = c[k] as u32 * (256 - fx) + d[k] as u32 * fx;
        out[k] = ((top * (256 - fy) + bottom * fy + (1 << 15)) >> 16) as u8;
    }
    out
}

fn sample(src: &[[u8; 4]], w: usize, h: usize, x: f32, y: f32) -> [u8; 4] {
    let (x0, x1, fx) = tap(x, w);
    let (y0, y1, fy) = tap(y, h);
    mix(src[y0 * w + x0], src[y0 * w + x1], src[y1 * w + x0], src[y1 * w + x1], fx, fy)
}

/// `crop` (picture fractions) scaled up to the whole picture size.
fn crop_scaled(picture: &Picture, crop: Rect) -> Picture {
    let (w, h) = (picture.width, picture.height);
    let src: &[[u8; 4]] = bytemuck::cast_slice(&picture.pixels);
    let columns: Vec<_> =
        (0..w).map(|x| tap((crop.min.x + (x as f32 + 0.5) / w as f32 * crop.width()) * w as f32, w)).collect();
    let mut pixels = vec![egui::Color32::BLACK; w * h];
    let out: &mut [[u8; 4]] = bytemuck::cast_slice_mut(&mut pixels);
    for (y, row) in out.chunks_exact_mut(w).enumerate() {
        let (y0, y1, fy) = tap((crop.min.y + (y as f32 + 0.5) / h as f32 * crop.height()) * h as f32, h);
        let (top, bottom) = (&src[y0 * w..y0 * w + w], &src[y1 * w..y1 * w + w]);
        for (cell, &(x0, x1, fx)) in row.iter_mut().zip(&columns) {
            *cell = mix(top[x0], top[x1], bottom[x0], bottom[x1], fx, fy);
        }
    }
    Picture { width: w, height: h, pixels }
}

/// The lens's ring width in pixels for a picture `height` tall.
pub fn ring_width(height: f32) -> f32 {
    (height / 360.0).max(1.0) * 1.5
}

/// The picture with a round magnifier at `at` (picture fractions).
fn lens(picture: &Picture, at: Pos2, scale: f32) -> Picture {
    let (w, h) = (picture.width, picture.height);
    let src: &[[u8; 4]] = bytemuck::cast_slice(&picture.pixels);
    let mut pixels = picture.pixels.clone();
    let out: &mut [[u8; 4]] = bytemuck::cast_slice_mut(&mut pixels);
    let (cx, cy) = (at.x * w as f32, at.y * h as f32);
    let radius = LENS_RADIUS * h as f32;
    let ring = ring_width(h as f32);
    let y_from = (cy - radius).floor().max(0.0) as usize;
    let y_to = ((cy + radius).ceil().max(0.0) as usize).min(h);
    let x_from = (cx - radius).floor().max(0.0) as usize;
    let x_to = ((cx + radius).ceil().max(0.0) as usize).min(w);
    for y in y_from..y_to {
        for x in x_from..x_to {
            let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
            let d = (dx * dx + dy * dy).sqrt();
            if d > radius {
                continue;
            }
            out[y * w + x] = if d > radius - ring {
                LENS_RING
            } else {
                sample(src, w, h, cx + dx / scale, cy + dy / scale)
            };
        }
    }
    Picture { width: w, height: h, pixels }
}

/// The lens's ring colour.
pub const LENS_RING: [u8; 4] = [235, 235, 235, 255];

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Pos2, b: Pos2) -> bool {
        (a - b).length() < 1e-4
    }

    #[test]
    fn zoom_keeps_the_point_under_the_pointer() {
        let mut view = View::default();
        let at = pos2(0.25, 0.75);
        let before = view.crop().min + at.to_vec2() * view.crop().width();
        view.zoom_at(2.0, at);
        let crop = view.crop();
        assert!(close(crop.min + at.to_vec2() * crop.width(), before));
        assert_eq!(view.scale, 2.0);
        // Again, from a zoomed view.
        let at = pos2(0.6, 0.4);
        let before = crop.min + at.to_vec2() * crop.width();
        view.zoom_at(1.5, at);
        let crop = view.crop();
        assert!(close(crop.min + at.to_vec2() * crop.width(), before));
    }

    #[test]
    fn zoom_stays_between_one_and_eight_and_inside_the_picture() {
        let mut view = View::default();
        for _ in 0..40 {
            view.zoom_at(wheel_factor(50.0), pos2(1.0, 0.0));
        }
        assert_eq!(view.scale, MAX);
        let crop = view.crop();
        assert!(crop.min.x >= 0.0 && crop.max.x <= 1.0 + 1e-6 && crop.min.y >= -1e-6);
        assert!((crop.max.x - 1.0).abs() < 1e-5 && crop.min.y.abs() < 1e-5, "{crop:?}");
        for _ in 0..40 {
            view.zoom_at(wheel_factor(-50.0), pos2(0.3, 0.3));
        }
        assert_eq!(view, View::default());
        // Nearly 1x snaps to 1x.
        view.zoom_at(1.3, pos2(0.5, 0.5));
        view.zoom_at(1.0 / 1.29, pos2(0.5, 0.5));
        assert_eq!(view.scale, 1.0);
    }

    #[test]
    fn number_keys_set_the_strength() {
        let mut view = View::default();
        view.set_at(3.0, pos2(0.5, 0.5));
        assert!((view.scale - 3.0).abs() < 1e-5);
        assert!(close(view.center, pos2(0.5, 0.5)));
        view.set_at(8.0, pos2(0.0, 0.0));
        assert!((view.scale - 8.0).abs() < 1e-4);
        view.set_at(1.0, pos2(0.9, 0.1));
        assert_eq!(view, View::default());
    }

    #[test]
    fn wheel_notch_is_a_quarter() {
        assert!((wheel_factor(50.0) - 1.2523).abs() < 1e-3);
        assert!((wheel_factor(50.0) * wheel_factor(-50.0) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn pan_follows_the_drag_and_stops_at_the_edges() {
        let mut view = View { scale: 4.0, center: pos2(0.5, 0.5) };
        // Dragging right by half the picture's place shows what is left of it.
        view.pan(vec2(0.5, 0.0));
        assert!(close(view.center, pos2(0.375, 0.5)));
        view.pan(vec2(10.0, -10.0));
        assert!(close(view.center, pos2(0.125, 0.875)));
        // At 1x nothing moves.
        let mut whole = View::default();
        whole.pan(vec2(0.3, 0.3));
        assert_eq!(whole, View::default());
    }

    #[test]
    fn follow_puts_the_pointer_edge_at_the_picture_edge() {
        let mut view = View { scale: 2.0, center: pos2(0.5, 0.5) };
        view.follow(pos2(0.0, 1.0));
        let crop = view.crop();
        assert!(close(pos2(crop.min.x, crop.max.y), pos2(0.0, 1.0)));
        view.follow(pos2(0.5, 0.5));
        assert!(close(view.center, pos2(0.5, 0.5)));
        view.follow(pos2(1.0, 0.25));
        assert!(close(pos2(view.crop().max.x, view.crop().min.y), pos2(1.0, 0.125)));
        view.rescale(0.1);
        assert_eq!(view, View { scale: 1.0, center: pos2(0.5, 0.5) });
    }

    /// A picture whose pixel at (x, y) holds x in red and y in green.
    fn ramp(w: usize, h: usize) -> Picture {
        let pixels =
            (0..h).flat_map(|y| (0..w).map(move |x| egui::Color32::from_rgb(x as u8, y as u8, 0))).collect();
        Picture { width: w, height: h, pixels }
    }

    #[test]
    fn crop_shows_the_picked_part_at_full_size() {
        let picture = ramp(200, 100);
        let view = View { scale: 2.0, center: pos2(0.75, 0.25) };
        let out = apply(&picture, &Shown::Crop(view.crop())).unwrap();
        assert_eq!((out.width, out.height), (200, 100));
        // Top left of the output is the picture's (100, 0); bottom right (199, 49).
        let first = out.pixels[0];
        assert!((first.r() as i32 - 100).abs() <= 1 && first.g() <= 1, "{first:?}");
        let last = out.pixels[200 * 100 - 1];
        assert!((last.r() as i32 - 199).abs() <= 1 && (last.g() as i32 - 49).abs() <= 1, "{last:?}");
        // Half way across the output is a quarter of the picture further.
        let middle = out.pixels[50 * 200 + 100];
        assert!((middle.r() as i32 - 150).abs() <= 1 && (middle.g() as i32 - 25).abs() <= 1, "{middle:?}");
        assert!(apply(&picture, &Shown::Whole).is_none());
    }

    #[test]
    fn lens_magnifies_inside_and_leaves_the_rest() {
        let picture = ramp(240, 200);
        let out = apply(&picture, &Shown::Lens { at: pos2(0.5, 0.5), scale: 4.0 }).unwrap();
        // Outside the circle: untouched.
        assert_eq!(out.pixels[0], picture.pixels[0]);
        assert_eq!(out.pixels[199 * 240 + 239], picture.pixels[199 * 240 + 239]);
        // 20 px right of the centre shows what is 5 px right of it.
        let p = out.pixels[100 * 240 + 140];
        assert!((p.r() as i32 - 125).abs() <= 1 && (p.g() as i32 - 100).abs() <= 1, "{p:?}");
        // The ring is at the radius (0.22 * 200 = 44 px).
        assert_eq!(out.pixels[100 * 240 + 120 + 43].to_array(), LENS_RING);
    }
}
