//! The on-screen badge: a callsign in the corner of the picture.
//!
//! It is drawn by the window over the video and exists only there. Recordings
//! and the stream are made from the camera's own frames, so they stay clean.
//!
//! The badge follows the callsign badge template: Fira Sans ExtraBold on a
//! rounded, semi-transparent background with a border. All measures below are
//! the template's, in pixels of its 228 px tall PNG (200 DPI), and are scaled
//! to the size the badge has on screen. Keep them equal to the template.

use std::sync::Arc;

use egui::epaint::text::{FontData, FontDefinitions};
use egui::{Color32, CornerRadius, FontFamily, FontId, Galley, Pos2, Rect, Stroke, StrokeKind, Vec2, vec2};

use crate::config::{Corner, Overlay};

const PX_PER_MM: f32 = 200.0 / 25.4;
/// Height of every badge in the template.
pub const TEMPLATE_HEIGHT: f32 = 228.0;
const FONT_SIZE: f32 = 14.6353 * PX_PER_MM;
/// Text baseline, measured from the top edge.
const BASELINE: f32 = 18.977 * PX_PER_MM;
/// Gap between the outer edge and the painted text on each side.
const SIDE_PAD: f32 = 31.0;
/// The template's border width; a wider border pushes the text inwards.
pub const DEFAULT_BORDER: f32 = 10.5;

/// Distance of the badge from the picture's edges, as a share of its height.
const MARGIN: f32 = 0.03;
const FAMILY: &str = "badge";
static FONT: &[u8] = include_bytes!("../assets/fonts/FiraSans-ExtraBold.ttf");

/// Makes the badge font known to egui. Characters it lacks fall back to the
/// app's normal fonts.
pub fn install_font(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(FAMILY.to_owned(), Arc::new(FontData::from_static(FONT)));
    let mut chain = vec![FAMILY.to_owned()];
    chain.extend(fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default());
    fonts.families.insert(FontFamily::Name(FAMILY.into()), chain);
    ctx.set_fonts(fonts);
}

/// `#rrggbb` to a colour.
pub fn parse_color(text: &str) -> Option<[u8; 3]> {
    let hex = text.trim().strip_prefix('#')?;
    if hex.len() != 6 || !hex.is_ascii() {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
    Some([byte(0)?, byte(2)?, byte(4)?])
}

pub fn format_color(rgb: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2])
}

fn color(text: &str, fallback: [u8; 3]) -> Color32 {
    let [r, g, b] = parse_color(text).unwrap_or(fallback);
    Color32::from_rgb(r, g, b)
}

/// Where the painted text sits inside its laid-out galley.
struct Ink {
    left: f32,
    width: f32,
    baseline: f32,
}

fn ink(galley: &Galley) -> Option<Ink> {
    let placed = galley.rows.first()?;
    let (mut left, mut right) = (f32::MAX, f32::MIN);
    let mut baseline = 0.0;
    for glyph in &placed.row.glyphs {
        if glyph.uv_rect.is_nothing() {
            continue; // spaces paint nothing
        }
        let x = glyph.pos.x + glyph.uv_rect.offset.x;
        left = left.min(x);
        right = right.max(x + glyph.uv_rect.size.x);
        baseline = placed.pos.y + glyph.pos.y;
    }
    (right > left).then_some(Ink { left: placed.pos.x + left, width: right - left, baseline })
}

/// Size of the badge at scale `k` (1 = the template's 228 px) for a text
/// whose painted width is `ink_width`.
fn badge_size(ink_width: f32, border: f32, k: f32) -> Vec2 {
    let height = TEMPLATE_HEIGHT * k;
    let pad = (SIDE_PAD + (border - DEFAULT_BORDER).max(0.0)) * k;
    vec2((ink_width + 2.0 * pad).max(height), height)
}

fn font(k: f32) -> FontId {
    FontId::new(FONT_SIZE * k, FontFamily::Name(FAMILY.into()))
}

/// Draws the badge into its corner of `picture`. Returns the area it covers,
/// or `None` when there is nothing to show.
pub fn draw(painter: &egui::Painter, picture: Rect, overlay: &Overlay) -> Option<Rect> {
    let text = overlay.text.trim();
    if !overlay.show || text.is_empty() || picture.height() < 40.0 {
        return None;
    }
    let height = (picture.height() * overlay.size.clamp(2.0, 40.0) / 100.0).max(14.0);
    let k = height / TEMPLATE_HEIGHT;
    let border = overlay.border.clamp(0.0, 30.0);

    let text_color = color(&overlay.text_color, [0xff, 0xff, 0x00]);
    let galley = painter.layout_no_wrap(text.to_owned(), font(k), text_color);
    let ink = ink(&galley)?;
    let size = badge_size(ink.width, border, k);

    let margin = picture.height() * MARGIN;
    let x = match overlay.position {
        Corner::TopLeft | Corner::BottomLeft => picture.min.x + margin,
        Corner::TopRight | Corner::BottomRight => picture.max.x - margin - size.x,
    };
    let y = match overlay.position {
        Corner::TopLeft | Corner::TopRight => picture.min.y + margin,
        Corner::BottomLeft | Corner::BottomRight => picture.max.y - margin - size.y,
    };
    let area = Rect::from_min_size(Pos2::new(x.round(), y.round()), size);

    let [r, g, b] = parse_color(&overlay.bg_color).unwrap_or([0, 0, 0]);
    let alpha = (overlay.opacity.clamp(0.0, 100.0) / 100.0 * 255.0).round() as u8;
    let radius = (overlay.radius.clamp(0.0, TEMPLATE_HEIGHT / 2.0) * k).min(height / 2.0);
    painter.rect(
        area,
        CornerRadius::same(radius.round().min(255.0) as u8),
        Color32::from_rgba_unmultiplied(r, g, b, alpha),
        Stroke::new(border * k, color(&overlay.border_color, [0xff, 0x00, 0x00])),
        StrokeKind::Inside,
    );

    // The painted text, not its advance box, is centred, as in the template.
    let origin =
        Pos2::new(area.center().x - ink.width / 2.0 - ink.left, area.min.y + BASELINE * k - ink.baseline);
    painter.galley(origin, galley, text_color);
    Some(area)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_are_read_and_written_as_hex() {
        assert_eq!(parse_color("#ffff00"), Some([255, 255, 0]));
        assert_eq!(parse_color(" #1A2b3C "), Some([0x1a, 0x2b, 0x3c]));
        assert_eq!(parse_color("ffff00"), None);
        assert_eq!(parse_color("#fff"), None);
        assert_eq!(parse_color("#ггггшш"), None);
        assert_eq!(format_color([255, 0, 10]), "#ff000a");
    }

    #[test]
    fn badge_is_never_narrower_than_tall_and_grows_with_a_wide_border() {
        assert_eq!(badge_size(60.0, 10.5, 1.0), vec2(228.0, 228.0));
        assert_eq!(badge_size(400.0, 10.5, 1.0), vec2(462.0, 228.0));
        assert_eq!(badge_size(400.0, 20.5, 1.0), vec2(482.0, 228.0));
        assert_eq!(badge_size(200.0, 10.5, 0.5), vec2(231.0, 114.0));
    }

    /// The text must land where the template puts it. Checked against the
    /// font's own numbers: "H" is 661 units wide with 54 units of space on
    /// each side and 695 units tall, at 1000 units per em.
    #[test]
    fn text_is_laid_out_at_the_template_size_and_baseline() {
        let ctx = egui::Context::default();
        install_font(&ctx);
        // epaint panics when an unapplied texture update is dropped.
        ctx.run_ui(egui::RawInput::default(), |_| {}).textures_delta.clear();

        let galley = ctx.fonts_mut(|f| f.layout_no_wrap("HHHH".to_owned(), font(1.0), Color32::WHITE));
        let ink = ink(&galley).expect("painted text");
        let em = FONT_SIZE / 1000.0;
        let expected_width = (3.0 * 661.0 + (661.0 - 2.0 * 54.0)) * em;
        assert!((ink.width - expected_width).abs() < 3.0, "{} vs {expected_width}", ink.width);
        assert!((ink.left - 54.0 * em).abs() < 2.0, "left {}", ink.left);

        // Top of the letters = baseline - cap height.
        let glyph = &galley.rows[0].row.glyphs[0];
        let top = galley.rows[0].pos.y + glyph.pos.y + glyph.uv_rect.offset.y;
        assert!((ink.baseline - top - 695.0 * em).abs() < 2.5, "cap height {}", ink.baseline - top);
    }

    #[test]
    fn cyrillic_callsigns_use_the_badge_font() {
        let ctx = egui::Context::default();
        install_font(&ctx);
        // epaint panics when an unapplied texture update is dropped.
        ctx.run_ui(egui::RawInput::default(), |_| {}).textures_delta.clear();
        // "І" (U+0406) is 293 units wide in Fira Sans ExtraBold; the fallback
        // fonts would give another width.
        let galley = ctx.fonts_mut(|f| f.layout_no_wrap("І".to_owned(), font(1.0), Color32::WHITE));
        let advance = galley.rows[0].row.glyphs[0].advance_width;
        assert!((advance - 293.0 * FONT_SIZE / 1000.0).abs() < 1.0, "{advance}");
    }
}
