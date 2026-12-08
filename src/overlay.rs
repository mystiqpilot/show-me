//! The OSD: a callsign badge in a corner of the picture, and a clock in the
//! same style if wanted.
//!
//! The window draws it over the video with egui; `osd.rs` paints the same
//! layout into stream frames (and recordings, if asked).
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
pub(crate) static FONT: &[u8] = include_bytes!("../assets/fonts/FiraSans-ExtraBold.ttf");

/// Makes the badge font known to egui. Characters it lacks fall back to the
/// app's normal fonts.
pub fn install_font(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(FAMILY.to_owned(), Arc::new(FontData::from_static(FONT)));
    let mut chain = vec![FAMILY.to_owned()];
    chain.extend(fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default());
    fonts.families.insert(FontFamily::Name(FAMILY.into()), chain);
    crate::icons::add_font(&mut fonts);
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
    FontId::new(font_px(k), FontFamily::Name(FAMILY.into()))
}

/// Font size in pixels at scale `k`.
pub fn font_px(k: f32) -> f32 {
    FONT_SIZE * k
}

/// The badge's scale (1 = the template's 228 px) in a picture `picture_height`
/// tall, or `None` when no badge is shown there.
pub fn scale(picture_height: f32, overlay: &Overlay) -> Option<f32> {
    if !overlay.show || picture_height < 40.0 {
        return None;
    }
    let height = (picture_height * overlay.size.clamp(2.0, 40.0) / 100.0).max(14.0);
    Some(height / TEMPLATE_HEIGHT)
}

/// How one badge is laid out and painted, in the picture's own units:
/// window points on screen, pixels in a frame.
pub struct Badge {
    pub area: Rect,
    pub radius: f32,
    pub border: f32,
    /// Background, not premultiplied.
    pub fill: [u8; 4],
    pub border_color: [u8; 3],
    pub text_color: [u8; 3],
    /// Where the text's baseline starts, so that the painted text (whose
    /// left edge is `ink_left` from that start) is centred in the badge.
    pub text_origin: Pos2,
}

/// The text a badge is sized for: digits count as zeros, so that a clock's
/// badge keeps its width from one second to the next.
pub fn sizing_text(text: &str) -> String {
    text.chars().map(|c| if c.is_ascii_digit() { '0' } else { c }).collect()
}

/// Places a badge whose text, set at `font_px(k)`, paints from `ink_left`
/// to `ink_left + ink_width` (from where the baseline starts). The badge is
/// sized for `box_width` of text, at least the painted width.
#[allow(clippy::too_many_arguments)]
pub fn place(
    picture: Rect,
    corner: Corner,
    overlay: &Overlay,
    k: f32,
    ink_left: f32,
    ink_width: f32,
    box_width: f32,
) -> Badge {
    let border = overlay.border.clamp(0.0, 30.0);
    let size = badge_size(ink_width.max(box_width), border, k);
    let margin = picture.height() * MARGIN;
    let x = match corner {
        Corner::TopLeft | Corner::BottomLeft => picture.min.x + margin,
        Corner::TopRight | Corner::BottomRight => picture.max.x - margin - size.x,
    };
    let y = match corner {
        Corner::TopLeft | Corner::TopRight => picture.min.y + margin,
        Corner::BottomLeft | Corner::BottomRight => picture.max.y - margin - size.y,
    };
    let area = Rect::from_min_size(Pos2::new(x.round(), y.round()), size);
    let [r, g, b] = parse_color(&overlay.bg_color).unwrap_or([0, 0, 0]);
    let alpha = (overlay.opacity.clamp(0.0, 100.0) / 100.0 * 255.0).round() as u8;
    // The painted text, not its advance box, is centred, as in the template.
    let text_origin = Pos2::new(area.center().x - ink_width / 2.0 - ink_left, area.min.y + BASELINE * k);
    Badge {
        area,
        radius: (overlay.radius.clamp(0.0, TEMPLATE_HEIGHT / 2.0) * k).min(size.y / 2.0),
        border: border * k,
        fill: [r, g, b, alpha],
        border_color: parse_color(&overlay.border_color).unwrap_or([0xff, 0x00, 0x00]),
        text_color: parse_color(&overlay.text_color).unwrap_or([0xff, 0xff, 0x00]),
        text_origin,
    }
}

/// The texts the OSD shows and their corners: the callsign badge, and the
/// clock when it is switched on. `now` is the local time to show.
pub fn items(overlay: &Overlay, now: chrono::NaiveDateTime) -> Vec<(String, Corner)> {
    let mut items = Vec::new();
    let text = overlay.text.trim();
    if !text.is_empty() {
        items.push((text.to_owned(), overlay.position));
    }
    if let Some(format) = overlay.clock.format() {
        items.push((now.format(format).to_string(), overlay.clock_position));
    }
    items
}

/// Draws the OSD into its corners of `picture`. Returns the areas it
/// covers.
pub fn draw(painter: &egui::Painter, picture: Rect, overlay: &Overlay) -> Vec<Rect> {
    let Some(k) = scale(picture.height(), overlay) else { return Vec::new() };
    let mut areas = Vec::new();
    for (text, corner) in items(overlay, chrono::Local::now().naive_local()) {
        let probe = color(&overlay.text_color, [0xff, 0xff, 0x00]);
        let sizing = sizing_text(&text);
        let box_width = if sizing == text {
            0.0
        } else {
            ink(&painter.layout_no_wrap(sizing, font(k), probe)).map_or(0.0, |i| i.width)
        };
        let galley = painter.layout_no_wrap(text, font(k), probe);
        let Some(ink) = ink(&galley) else { continue };
        // The galley's own baseline sits `ink.baseline` below its top.
        let badge = place(picture, corner, overlay, k, ink.left, ink.width, box_width);
        let [r, g, b, a] = badge.fill;
        let [br, bg, bb] = badge.border_color;
        painter.rect(
            badge.area,
            CornerRadius::same(badge.radius.round().min(255.0) as u8),
            Color32::from_rgba_unmultiplied(r, g, b, a),
            Stroke::new(badge.border, Color32::from_rgb(br, bg, bb)),
            StrokeKind::Inside,
        );
        let [tr, tg, tb] = badge.text_color;
        let origin = Pos2::new(badge.text_origin.x, badge.text_origin.y - ink.baseline);
        painter.galley(origin, galley, Color32::from_rgb(tr, tg, tb));
        areas.push(badge.area);
    }
    areas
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
