//! What the desktop window itself shows and does: recording and streaming in
//! its title and icon (the picture stays clean), and moving and resizing a
//! window without the system's frame.

use std::sync::Arc;
use std::time::Duration;

use egui::{CursorIcon, IconData, Pos2, Rect, ResizeDirection};

use crate::engine::StreamState;
use crate::i18n::tr;

/// How long a new stream is called "connecting" before it counts as live.
pub const CONNECTING_FOR: Duration = Duration::from_secs(3);

/// "Show Me 0.6.2".
pub fn app_name() -> String {
    format!("Show Me {}", env!("CARGO_PKG_VERSION"))
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum StreamMark {
    Off,
    Connecting,
    Live,
}

impl StreamMark {
    pub fn of(state: &StreamState) -> StreamMark {
        match state {
            StreamState::Off => StreamMark::Off,
            StreamState::Retrying => StreamMark::Connecting,
            StreamState::On { since } if since.elapsed() < CONNECTING_FOR => StreamMark::Connecting,
            StreamState::On { .. } => StreamMark::Live,
        }
    }
}

/// What the title says: the status first, so that a narrow title bar or a
/// task bar entry still shows it, then the name and version. `dot` is put
/// before "REC": a coloured emoji where the icon cannot change (Wayland).
pub fn title(recording: Option<Duration>, waiting: bool, stream: &StreamState, dot: &str) -> String {
    let mut parts = Vec::new();
    match recording {
        Some(time) => parts.push(format!("{dot} REC {}", clock(time))),
        None if waiting => parts.push(tr("REC paused").to_owned()),
        None => {}
    }
    match stream {
        StreamState::Off => {}
        StreamState::Retrying => parts.push(tr("stream reconnecting…").to_owned()),
        StreamState::On { since } if since.elapsed() < CONNECTING_FOR => {
            parts.push(tr("stream connecting…").to_owned())
        }
        StreamState::On { since } => parts.push(format!("LIVE {}", clock(since.elapsed()))),
    }
    if parts.is_empty() { app_name() } else { format!("{} — {}", parts.join(" · "), app_name()) }
}

pub fn clock(elapsed: Duration) -> String {
    let s = elapsed.as_secs();
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{:02}:{:02}", s / 60, s % 60)
    }
}

/// The window icon in each state, made from the app icon: its dot is grey
/// when nothing records and red while recording; its screen turns green
/// while the stream is live and amber while it connects.
pub struct Icons {
    base: IconData,
    made: Vec<((bool, StreamMark), Arc<IconData>)>,
}

const DARK: [u8; 3] = [0x15, 0x19, 0x1e];
const LIGHT: [u8; 3] = [0xf2, 0xf4, 0xf7];
const RED: [u8; 3] = [0xeb, 0x3c, 0x32];
const GREY: [u8; 3] = [0x7d, 0x84, 0x8c];
const GREEN: [u8; 3] = [0x3d, 0xd6, 0x6f];
const AMBER: [u8; 3] = [0xff, 0xa8, 0x2e];

impl Icons {
    pub fn new(png: &[u8]) -> Option<Icons> {
        let base = eframe::icon_data::from_png_bytes(png).ok()?;
        Some(Icons { base, made: Vec::new() })
    }

    pub fn get(&mut self, recording: bool, stream: StreamMark) -> Arc<IconData> {
        let key = (recording, stream);
        if let Some((_, icon)) = self.made.iter().find(|(k, _)| *k == key) {
            return icon.clone();
        }
        let icon = Arc::new(paint(&self.base, recording, stream));
        self.made.push((key, icon.clone()));
        icon
    }
}

fn paint(base: &IconData, recording: bool, stream: StreamMark) -> IconData {
    let mut icon = base.clone();
    let (w, h) = (icon.width as usize, icon.height as usize);
    let screen = match stream {
        StreamMark::Off => None,
        StreamMark::Connecting => Some(AMBER),
        StreamMark::Live => Some(GREEN),
    };
    if let Some(color) = screen {
        // The screen's outline is the only grey-to-white part: recolour it
        // along the same ramp, edges included.
        for px in icon.rgba.chunks_exact_mut(4) {
            let [r, g, b] = [px[0] as i32, px[1] as i32, px[2] as i32];
            if (r - g).abs() > 14 || (g - b).abs() > 14 || g <= DARK[1] as i32 + 8 {
                continue;
            }
            let t = ((g - DARK[1] as i32) as f32 / (LIGHT[1] as i32 - DARK[1] as i32) as f32).clamp(0.0, 1.0);
            for c in 0..3 {
                px[c] = (DARK[c] as f32 + t * (color[c] as f32 - DARK[c] as f32)).round() as u8;
            }
        }
    }
    // The dot of the drawing (assets/icon/show-me.svg): centre (404, 108),
    // radius 44 inside a 16 wide dark ring, on a 512 square.
    let k = w as f32 / 512.0;
    let (cx, cy) = (404.0 * k, 108.0 * k);
    disc(&mut icon.rgba, w, h, cx, cy, 52.0 * k, DARK);
    disc(&mut icon.rgba, w, h, cx, cy, 44.0 * k, if recording { RED } else { GREY });
    icon
}

/// An anti-aliased filled circle laid over straight-alpha RGBA pixels.
fn disc(rgba: &mut [u8], w: usize, h: usize, cx: f32, cy: f32, radius: f32, color: [u8; 3]) {
    let x0 = (cx - radius - 1.0).floor().max(0.0) as usize;
    let y0 = (cy - radius - 1.0).floor().max(0.0) as usize;
    let x1 = ((cx + radius + 1.0).ceil() as usize).min(w);
    let y1 = ((cy + radius + 1.0).ceil() as usize).min(h);
    for y in y0..y1 {
        for x in x0..x1 {
            let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt();
            let cover = (radius + 0.5 - d).clamp(0.0, 1.0);
            if cover <= 0.0 {
                continue;
            }
            let px = &mut rgba[(y * w + x) * 4..(y * w + x) * 4 + 4];
            let under = px[3] as f32 / 255.0;
            let alpha = cover + under * (1.0 - cover);
            for c in 0..3 {
                let mixed = (color[c] as f32 * cover + px[c] as f32 * under * (1.0 - cover)) / alpha;
                px[c] = mixed.round() as u8;
            }
            px[3] = (alpha * 255.0).round() as u8;
        }
    }
}

/// The edge or corner a press at `pos` resizes a frameless window by:
/// within `grip` of an edge, corners a little wider.
pub fn resize_direction(window: Rect, pos: Pos2, grip: f32) -> Option<ResizeDirection> {
    let (left, right) = (pos.x - window.min.x, window.max.x - pos.x);
    let (top, bottom) = (pos.y - window.min.y, window.max.y - pos.y);
    if left.min(right).min(top).min(bottom) >= grip {
        return None;
    }
    let corner = 2.0 * grip;
    let west = left < corner && left <= right;
    let east = right < corner && right < left;
    let north = top < corner && top <= bottom;
    let south = bottom < corner && bottom < top;
    Some(match (west, east, north, south) {
        (true, _, true, _) => ResizeDirection::NorthWest,
        (_, true, true, _) => ResizeDirection::NorthEast,
        (true, _, _, true) => ResizeDirection::SouthWest,
        (_, true, _, true) => ResizeDirection::SouthEast,
        _ if left < grip => ResizeDirection::West,
        _ if right < grip => ResizeDirection::East,
        _ if top < grip => ResizeDirection::North,
        _ => ResizeDirection::South,
    })
}

pub fn resize_cursor(direction: ResizeDirection) -> CursorIcon {
    match direction {
        ResizeDirection::North => CursorIcon::ResizeNorth,
        ResizeDirection::South => CursorIcon::ResizeSouth,
        ResizeDirection::East => CursorIcon::ResizeEast,
        ResizeDirection::West => CursorIcon::ResizeWest,
        ResizeDirection::NorthEast => CursorIcon::ResizeNorthEast,
        ResizeDirection::SouthEast => CursorIcon::ResizeSouthEast,
        ResizeDirection::NorthWest => CursorIcon::ResizeNorthWest,
        ResizeDirection::SouthWest => CursorIcon::ResizeSouthWest,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::pos2;

    #[test]
    fn title_puts_the_status_before_name_and_version() {
        let name = app_name();
        assert!(name.starts_with("Show Me ") && name.ends_with(env!("CARGO_PKG_VERSION")));
        assert_eq!(title(None, false, &StreamState::Off, "●"), name);
        let t = title(Some(Duration::from_secs(75)), false, &StreamState::Off, "●");
        assert_eq!(t, format!("● REC 01:15 — {name}"));
    }

    #[test]
    fn edges_and_corners_resize_the_frameless_window() {
        let window = Rect::from_min_max(pos2(0.0, 0.0), pos2(800.0, 450.0));
        assert_eq!(resize_direction(window, pos2(400.0, 200.0), 6.0), None);
        assert_eq!(resize_direction(window, pos2(2.0, 200.0), 6.0), Some(ResizeDirection::West));
        assert_eq!(resize_direction(window, pos2(798.0, 200.0), 6.0), Some(ResizeDirection::East));
        assert_eq!(resize_direction(window, pos2(400.0, 449.0), 6.0), Some(ResizeDirection::South));
        assert_eq!(resize_direction(window, pos2(3.0, 9.0), 6.0), Some(ResizeDirection::NorthWest));
        assert_eq!(resize_direction(window, pos2(795.0, 448.0), 6.0), Some(ResizeDirection::SouthEast));
    }

    #[test]
    fn the_icon_dot_is_grey_until_recording() {
        let mut icons = Icons::new(include_bytes!("../assets/icon/show-me-256.png")).unwrap();
        let dot = |icon: &IconData| {
            let (x, y) = (202, 54);
            let i = (y * icon.width as usize + x) * 4;
            [icon.rgba[i], icon.rgba[i + 1], icon.rgba[i + 2]]
        };
        assert_eq!(dot(&icons.get(false, StreamMark::Off)), GREY);
        assert_eq!(dot(&icons.get(true, StreamMark::Off)), RED);
        // The screen outline (left edge, middle) goes green while live.
        let live = icons.get(false, StreamMark::Live);
        let i = (128 * live.width as usize + 46) * 4;
        assert_eq!(&live.rgba[i..i + 3], &GREEN);
        // The app icon's own dot is grey too, yet stays out of that recolouring.
        assert_eq!(dot(&live), GREY);
    }
}
