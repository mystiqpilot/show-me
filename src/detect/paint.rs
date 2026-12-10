//! Boxes and their labels drawn into pictures, for the stream. The window
//! draws the same with its own painter (`app.rs`).

use egui::{Rect, pos2, vec2};

use super::{Found, Shown};
use crate::decode::Picture;
use crate::osd;
use crate::overlay::Badge;

/// "person 87 %".
pub fn label_text(shown: &Shown) -> String {
    format!("{} {:.0} %", shown.label, shown.score * 100.0)
}

/// The picture with the boxes in it; line width and lettering follow its height.
pub fn paint(picture: &Picture, found: &Found) -> Option<Picture> {
    if found.boxes.is_empty() {
        return None;
    }
    let (w, h) = (picture.width, picture.height);
    if w < 8 || h < 8 {
        return None;
    }
    let mut out = Picture { width: w, height: h, pixels: picture.pixels.clone() };
    let line = (h as f32 / 360.0).round().max(2.0) as usize;
    let px = (h as f32 / 42.0).max(11.0);
    for shown in &found.boxes {
        let [r, g, b] = shown.colour;
        let colour = egui::Color32::from_rgb(r, g, b);
        let x0 = ((shown.rect[0] * w as f32) as usize).min(w - 1);
        let y0 = ((shown.rect[1] * h as f32) as usize).min(h - 1);
        let x1 = ((shown.rect[2] * w as f32) as usize).clamp(x0, w - 1);
        let y1 = ((shown.rect[3] * h as f32) as usize).clamp(y0, h - 1);
        for t in 0..line {
            for x in x0..=x1 {
                for y in [(y0 + t).min(y1), y1.saturating_sub(t).max(y0)] {
                    out.pixels[y * w + x] = colour;
                }
            }
            for y in y0..=y1 {
                for x in [(x0 + t).min(x1), x1.saturating_sub(t).max(x0)] {
                    out.pixels[y * w + x] = colour;
                }
            }
        }
        let Some(shaped) = osd::shape(&label_text(shown), px) else { continue };
        let pad = (px * 0.3).round();
        let size = vec2(shaped.ink_width + 2.0 * pad, (px * 1.3).round());
        // Above the box, or inside it at the top of the picture.
        let top = if y0 as f32 >= size.y { y0 as f32 - size.y } else { y0 as f32 };
        let left = (x0 as f32).min(w as f32 - size.x).max(0.0);
        let area = Rect::from_min_size(pos2(left, top), size);
        let badge = Badge {
            area,
            radius: 0.0,
            border: 0.0,
            fill: [r, g, b, 255],
            border_color: [r, g, b],
            text_color: [0, 0, 0],
            text_origin: pos2(area.min.x + pad - shaped.ink_left, area.min.y + (px * 1.0).round()),
        };
        osd::paint_badge(&mut out, &badge, &shaped.path);
    }
    Some(out)
}
