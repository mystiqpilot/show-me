//! The OSD painted into frames: the badges the window draws (callsign,
//! clock), rendered on the CPU with the same font, shaping and layout, so
//! the stream shows what the pilot sees.
//!
//! Frames for ffmpeg are turned into NV12 here as well. The OSD is laid
//! over the converted frame block by block: only the few pixels under a
//! badge are composited, the rest of the picture is never copied.

use std::time::Duration;

use egui::{Pos2, Rect, pos2, vec2};
use skrifa::instance::{LocationRef, Size};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::{FontRef, GlyphId, MetadataProvider};
use vello_cpu::color::{AlphaColor, Srgb};
use vello_cpu::kurbo::{Affine, BezPath, PathEl, RoundedRect, Shape, Stroke};
use vello_cpu::{Pixmap, RenderContext, Resources};
use yuv::{BufferStoreMut, YuvBiPlanarImageMut, YuvConversionMode, YuvRange, YuvStandardMatrix};

use crate::config::{Corner, Overlay};
use crate::decode::Picture;
use crate::i18n::tr;
use crate::overlay::{self, Badge};

/// "Picture frozen for 12 s": the window and a held stream say it alike.
pub fn frozen_text(frozen: Duration) -> String {
    let s = frozen.as_secs();
    let time = if s < 60 {
        tr("{n} s").replace("{n}", &s.to_string())
    } else {
        crate::titlebar::clock(frozen)
    };
    tr("Picture frozen for {time}").replace("{time}", &time)
}

/// The mark of a frozen picture in a held stream: a thin amber frame and a
/// small note at the top, quiet enough not to alarm viewers.
fn frozen_layers(width: usize, height: usize, text: &str) -> Vec<Layer> {
    const AMBER: [u8; 3] = [255, 176, 46];
    let (w, h) = (width as f32, height as f32);
    let line = (h / 240.0).max(2.0).round();
    let strip = |area: Rect| Badge {
        area,
        radius: 0.0,
        border: 0.0,
        fill: [AMBER[0], AMBER[1], AMBER[2], 190],
        border_color: AMBER,
        text_color: AMBER,
        text_origin: Pos2::ZERO,
    };
    let mut badges = vec![
        (strip(Rect::from_min_max(pos2(0.0, 0.0), pos2(w, line))), BezPath::new()),
        (strip(Rect::from_min_max(pos2(0.0, h - line), pos2(w, h))), BezPath::new()),
        (strip(Rect::from_min_max(pos2(0.0, line), pos2(line, h - line))), BezPath::new()),
        (strip(Rect::from_min_max(pos2(w - line, line), pos2(w, h - line))), BezPath::new()),
    ];
    let px = (h * 0.032).max(12.0);
    if let Some(shaped) = shape(text, px) {
        let width = shape(&overlay::sizing_text(text), px).map_or(shaped.ink_width, |s| s.ink_width);
        let size = vec2(width + px * 1.2, px * 1.6);
        let area = Rect::from_center_size(pos2(w / 2.0, line + px * 0.6 + size.y / 2.0), size);
        let origin = pos2(area.center().x - shaped.ink_left - shaped.ink_width / 2.0, area.center().y + px * 0.35);
        let note = Badge {
            area,
            radius: size.y / 2.0,
            border: 0.0,
            fill: [0, 0, 0, 140],
            border_color: AMBER,
            text_color: [255, 206, 120],
            text_origin: origin,
        };
        badges.push((note, shaped.path));
    }
    badges.iter().filter_map(|(badge, path)| render(badge, path, width, height)).collect()
}

/// A text set in the badge font: its outline with the baseline starting at
/// (0, 0), y downwards, in pixels.
pub struct Shaped {
    pub path: BezPath,
    /// Painted extent, measured from where the baseline starts.
    pub ink_left: f32,
    pub ink_width: f32,
}

struct PathPen<'a> {
    path: &'a mut BezPath,
    x: f64,
    y: f64,
}

impl OutlinePen for PathPen<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        self.path.move_to((self.x + x as f64, self.y - y as f64));
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.path.line_to((self.x + x as f64, self.y - y as f64));
    }

    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        self.path
            .quad_to((self.x + cx0 as f64, self.y - cy0 as f64), (self.x + x as f64, self.y - y as f64));
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.path.curve_to(
            (self.x + cx0 as f64, self.y - cy0 as f64),
            (self.x + cx1 as f64, self.y - cy1 as f64),
            (self.x + x as f64, self.y - y as f64),
        );
    }

    fn close(&mut self) {
        self.path.close_path();
    }
}

/// Shapes `text` at `px` pixels per em: kerning and ligatures as egui does
/// them (both use harfrust on the same font). Characters the badge font
/// lacks come out as its empty-box glyph.
pub fn shape(text: &str, px: f32) -> Option<Shaped> {
    let font = FontRef::new(overlay::FONT).ok()?;
    let upem = font.metrics(Size::unscaled(), LocationRef::default()).units_per_em as f32;
    if upem <= 0.0 || px <= 0.0 {
        return None;
    }
    let scale = px / upem;
    let data = harfrust::ShaperData::new(&font);
    let shaper = data.shaper(&font).build();
    let mut buffer = harfrust::UnicodeBuffer::new();
    buffer.push_str(text);
    buffer.guess_segment_properties();
    let glyphs = shaper.shape(buffer, harfrust::ShapeOptions::new());

    let outlines = font.outline_glyphs();
    let settings = || DrawSettings::unhinted(Size::new(px), LocationRef::default());
    let mut path = BezPath::new();
    let mut x = 0.0f32;
    for (info, pos) in glyphs.glyph_infos().iter().zip(glyphs.glyph_positions()) {
        if let Some(glyph) = outlines.get(GlyphId::new(info.glyph_id)) {
            let mut pen = PathPen {
                path: &mut path,
                x: (x + pos.x_offset as f32 * scale) as f64,
                y: -(pos.y_offset as f32 * scale) as f64,
            };
            let _ = glyph.draw(settings(), &mut pen);
        }
        x += pos.x_advance as f32 * scale;
    }
    let bounds = path.bounding_box();
    (bounds.width() > 0.0).then(|| Shaped { ink_left: bounds.x0 as f32, ink_width: bounds.width() as f32, path })
}

/// Lays out the OSD for a picture `width` x `height` pixels: one badge per
/// item, with its shaped text.
pub fn layout(width: usize, height: usize, overlay: &Overlay, items: &[(String, Corner)]) -> Vec<(Badge, Shaped)> {
    let Some(k) = overlay::scale(height as f32, overlay) else { return Vec::new() };
    let picture = Rect::from_min_size(Pos2::ZERO, vec2(width as f32, height as f32));
    items
        .iter()
        .filter_map(|(text, corner)| {
            let px = overlay::font_px(k);
            let shaped = shape(text, px)?;
            let sizing = overlay::sizing_text(text);
            let box_width = if sizing == *text { 0.0 } else { shape(&sizing, px).map_or(0.0, |s| s.ink_width) };
            let badge =
                overlay::place(picture, *corner, overlay, k, shaped.ink_left, shaped.ink_width, box_width);
            Some((badge, shaped))
        })
        .collect()
}

/// The badge font's line metrics as subtitle renderers use them: Windows
/// ascent and descent, and units per em.
pub fn win_metrics() -> Option<(f32, f32, f32)> {
    use skrifa::raw::TableProvider;
    let font = FontRef::new(overlay::FONT).ok()?;
    let os2 = font.os2().ok()?;
    let upem = font.head().ok()?.units_per_em() as f32;
    Some((os2.us_win_ascent() as f32, os2.us_win_descent() as f32, upem))
}

/// One painted badge: premultiplied RGBA pixels at a place in the picture.
/// Places and sizes are even, so the block maps onto whole NV12 chroma cells.
struct Layer {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    pixels: Vec<[u8; 4]>,
}

fn rgba(c: [u8; 3], a: u8) -> AlphaColor<Srgb> {
    AlphaColor::from_rgba8(c[0], c[1], c[2], a)
}

fn render(badge: &Badge, text: &BezPath, width: usize, height: usize) -> Option<Layer> {
    let a = badge.area;
    let x0 = (a.min.x.floor().max(0.0) as usize) & !1;
    let y0 = (a.min.y.floor().max(0.0) as usize) & !1;
    let x1 = ((a.max.x.ceil().max(0.0) as usize + 1) & !1).min(width & !1);
    let y1 = ((a.max.y.ceil().max(0.0) as usize + 1) & !1).min(height & !1);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let (w, h) = (x1 - x0, y1 - y0);
    let mut ctx = RenderContext::new(u16::try_from(w).ok()?, u16::try_from(h).ok()?);
    let shift = Affine::translate((-(x0 as f64), -(y0 as f64)));
    ctx.set_transform(shift);

    let rect = |inset: f64, radius: f64| {
        RoundedRect::new(
            a.min.x as f64 + inset,
            a.min.y as f64 + inset,
            a.max.x as f64 - inset,
            a.max.y as f64 - inset,
            radius.max(0.0),
        )
        .to_path(0.05)
    };
    let [r, g, b, alpha] = badge.fill;
    ctx.set_paint(rgba([r, g, b], alpha));
    ctx.fill_path(&rect(0.0, badge.radius as f64));
    if badge.border > 0.0 {
        // Inside the edge, as the window draws it.
        let half = badge.border as f64 / 2.0;
        ctx.set_stroke(Stroke::new(badge.border as f64));
        ctx.set_paint(rgba(badge.border_color, 255));
        ctx.stroke_path(&rect(half, badge.radius as f64 - half));
    }
    ctx.set_transform(shift * Affine::translate((badge.text_origin.x as f64, badge.text_origin.y as f64)));
    ctx.set_paint(rgba(badge.text_color, 255));
    ctx.fill_path(text);
    ctx.flush();

    let mut pixmap = Pixmap::new(w as u16, h as u16);
    ctx.render(&mut pixmap, &mut Resources::new());
    let pixels = pixmap.data().iter().map(|p| [p.r, p.g, p.b, p.a]).collect();
    Some(Layer { x: x0, y: y0, w, h, pixels })
}

/// Paints one badge with its text into an opaque picture (detection labels).
pub fn paint_badge(picture: &mut Picture, badge: &Badge, text: &BezPath) {
    let (w, h) = (picture.width, picture.height);
    if let Some(layer) = render(badge, text, w, h) {
        let dst: &mut [[u8; 4]] = bytemuck::cast_slice_mut(&mut picture.pixels);
        composite(&layer, dst, w, layer.x, layer.y);
    }
}

/// Puts `layer` over opaque pixels: `out = src + dst * (1 - src alpha)`.
fn composite(layer: &Layer, dst: &mut [[u8; 4]], dst_width: usize, dst_x: usize, dst_y: usize) {
    for row in 0..layer.h {
        let src = &layer.pixels[row * layer.w..(row + 1) * layer.w];
        let start = (dst_y + row) * dst_width + dst_x;
        for (d, s) in dst[start..start + layer.w].iter_mut().zip(src) {
            let keep = 255 - s[3] as u32;
            for c in 0..3 {
                d[c] = (s[c] as u32 + (d[c] as u32 * keep + 127) / 255).min(255) as u8;
            }
        }
    }
}

/// Paints the OSD into frames and converts them for ffmpeg. Keeps the
/// rendered badges until the picture size, the settings or a text change
/// (the clock: once a second).
#[derive(Default)]
pub struct Painter {
    key: Option<(usize, usize, Overlay, Vec<(String, Corner)>, Option<String>)>,
    layers: Vec<Layer>,
}

impl Painter {
    fn update(
        &mut self,
        width: usize,
        height: usize,
        overlay: &Overlay,
        now: chrono::NaiveDateTime,
        frozen: Option<Duration>,
    ) {
        let items = if overlay.show { overlay::items(overlay, now) } else { Vec::new() };
        let key = (width, height, overlay.clone(), items, frozen.map(frozen_text));
        if self.key.as_ref() == Some(&key) {
            return;
        }
        self.layers = layout(width, height, overlay, &key.3)
            .iter()
            .filter_map(|(badge, shaped)| render(badge, &shaped.path, width, height))
            .collect();
        if let Some(text) = &key.4 {
            self.layers.extend(frozen_layers(width, height, text));
        }
        self.key = Some(key);
    }

    /// The picture with the OSD (if `overlay.show`) as an NV12 frame of even
    /// size: the last column or row of an odd-sized picture is left out.
    /// `frozen` (how long the picture has not changed) adds the frozen mark.
    pub fn nv12(
        &mut self,
        picture: &Picture,
        overlay: &Overlay,
        now: chrono::NaiveDateTime,
        frozen: Option<Duration>,
    ) -> (u32, u32, Vec<u8>) {
        let (w, h) = (picture.width & !1, picture.height & !1);
        self.update(w, h, overlay, now, frozen);
        let mut out = vec![0u8; w * h * 3 / 2];
        let src: &[u8] = bytemuck::cast_slice(&picture.pixels);
        let matrix = matrix_for(h);
        convert(&mut out, w, h, src, picture.width * 4, matrix);

        for layer in &self.layers {
            // The picture under the badge, with the badge on it, converted
            // on its own and copied into place.
            let mut block = vec![[0u8; 4]; layer.w * layer.h];
            for row in 0..layer.h {
                let from = (layer.y + row) * picture.width + layer.x;
                let cells: &[[u8; 4]] = bytemuck::cast_slice(&picture.pixels[from..from + layer.w]);
                block[row * layer.w..(row + 1) * layer.w].copy_from_slice(cells);
            }
            composite(layer, &mut block, layer.w, 0, 0);
            let mut small = vec![0u8; layer.w * layer.h * 3 / 2];
            convert(&mut small, layer.w, layer.h, bytemuck::cast_slice(&block), layer.w * 4, matrix);
            let (y_big, uv_big) = out.split_at_mut(w * h);
            let (y_small, uv_small) = small.split_at(layer.w * layer.h);
            for row in 0..layer.h {
                let at = (layer.y + row) * w + layer.x;
                y_big[at..at + layer.w].copy_from_slice(&y_small[row * layer.w..(row + 1) * layer.w]);
            }
            for row in 0..layer.h / 2 {
                let at = (layer.y / 2 + row) * w + layer.x;
                uv_big[at..at + layer.w].copy_from_slice(&uv_small[row * layer.w..(row + 1) * layer.w]);
            }
        }
        (w as u32, h as u32, out)
    }
}

/// The colour matrix a player assumes for a picture this tall when the
/// stream does not say: BT.709 for HD, BT.601 below. Decoding uses the same.
fn matrix_for(height: usize) -> YuvStandardMatrix {
    if height > 576 { YuvStandardMatrix::Bt709 } else { YuvStandardMatrix::Bt601 }
}

fn convert(out: &mut [u8], w: usize, h: usize, rgba: &[u8], stride: usize, matrix: YuvStandardMatrix) {
    let (y_plane, uv_plane) = out.split_at_mut(w * h);
    let mut image = YuvBiPlanarImageMut {
        y_plane: BufferStoreMut::Borrowed(y_plane),
        y_stride: w as u32,
        uv_plane: BufferStoreMut::Borrowed(uv_plane),
        uv_stride: w as u32,
        width: w as u32,
        height: h as u32,
    };
    if let Err(e) =
        yuv::rgba_to_yuv_nv12(&mut image, rgba, stride as u32, YuvRange::Limited, matrix, YuvConversionMode::Balanced)
    {
        log::warn!("frame not converted: {e:?}");
    }
}

/// The OSD's outline commands, for the subtitle file: the badge's shapes
/// and text as ASS drawing paths, in units of 1/4 pixel (`\p3`).
pub fn ass_path(path: &BezPath, dx: f32, dy: f32) -> String {
    let q = |v: f64, d: f32| ((v + d as f64) * 4.0).round() as i64;
    let mut out = String::new();
    let mut last = (0.0, 0.0);
    for el in path.elements() {
        match *el {
            PathEl::MoveTo(p) => {
                out.push_str(&format!("m {} {} ", q(p.x, dx), q(p.y, dy)));
                last = (p.x, p.y);
            }
            PathEl::LineTo(p) => {
                out.push_str(&format!("l {} {} ", q(p.x, dx), q(p.y, dy)));
                last = (p.x, p.y);
            }
            PathEl::QuadTo(c, p) => {
                // As a cubic: control points two thirds of the way to `c`.
                let c1 = (last.0 + 2.0 / 3.0 * (c.x - last.0), last.1 + 2.0 / 3.0 * (c.y - last.1));
                let c2 = (p.x + 2.0 / 3.0 * (c.x - p.x), p.y + 2.0 / 3.0 * (c.y - p.y));
                out.push_str(&format!(
                    "b {} {} {} {} {} {} ",
                    q(c1.0, dx),
                    q(c1.1, dy),
                    q(c2.0, dx),
                    q(c2.1, dy),
                    q(p.x, dx),
                    q(p.y, dy)
                ));
                last = (p.x, p.y);
            }
            PathEl::CurveTo(c1, c2, p) => {
                out.push_str(&format!(
                    "b {} {} {} {} {} {} ",
                    q(c1.x, dx),
                    q(c1.y, dy),
                    q(c2.x, dx),
                    q(c2.y, dy),
                    q(p.x, dx),
                    q(p.y, dy)
                ));
                last = (p.x, p.y);
            }
            PathEl::ClosePath => {}
        }
    }
    out.trim_end().to_owned()
}

/// A rounded rectangle as a closed path; `reverse` runs it the other way
/// round, which cuts it out of a shape drawn the normal way.
pub fn rounded_rect(area: Rect, inset: f32, radius: f32, reverse: bool) -> BezPath {
    let r = RoundedRect::new(
        (area.min.x + inset) as f64,
        (area.min.y + inset) as f64,
        (area.max.x - inset) as f64,
        (area.max.y - inset) as f64,
        radius.max(0.0) as f64,
    );
    let path = r.to_path(0.05);
    if reverse { path.reverse_subpaths() } else { path }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Color32;

    #[test]
    fn text_is_shaped_with_the_fonts_own_measures() {
        // "H" is 661 units wide with 54 units of space on each side, at
        // 1000 units per em (see overlay.rs).
        let shaped = shape("HHHH", 1000.0).expect("painted text");
        let expected = 3.0 * 661.0 + (661.0 - 2.0 * 54.0);
        assert!((shaped.ink_width - expected).abs() < 2.0, "{}", shaped.ink_width);
        assert!((shaped.ink_left - 54.0).abs() < 1.0, "{}", shaped.ink_left);
        let top = shaped.path.bounding_box().y0;
        assert!((top + 695.0).abs() < 2.0, "cap height {top}");
        assert!(shape("   ", 50.0).is_none());
    }

    fn picture(w: usize, h: usize, c: Color32) -> Picture {
        Picture { width: w, height: h, pixels: vec![c; w * h] }
    }

    fn overlay() -> Overlay {
        Overlay { text: "Тест 07".into(), ..Overlay::default() }
    }

    fn now() -> chrono::NaiveDateTime {
        chrono::NaiveDate::from_ymd_opt(2026, 1, 2).unwrap().and_hms_opt(3, 4, 5).unwrap()
    }

    #[test]
    fn plain_grey_converts_to_its_nv12_levels() {
        let mut painter = Painter::default();
        let off = Overlay { show: false, ..overlay() };
        let (w, h, data) = painter.nv12(&picture(65, 41, Color32::from_gray(128)), &off, now(), None);
        assert_eq!((w, h), (64, 40));
        assert_eq!(data.len(), 64 * 40 * 3 / 2);
        // Limited range: grey 128 is about 126 in luma, chroma stays neutral.
        assert!(data[..64 * 40].iter().all(|&y| (124..=128).contains(&y)), "{}", data[0]);
        assert!(data[64 * 40..].iter().all(|&c| (126..=130).contains(&c)), "{}", data[64 * 40]);
    }

    #[test]
    fn the_badge_lands_in_its_corner_in_its_colours() {
        let mut painter = Painter::default();
        let (w, h, data) = painter.nv12(&picture(1280, 720, Color32::from_gray(128)), &overlay(), now(), None);
        let (w, h) = (w as usize, h as usize);
        let k = overlay::scale(720.0, &overlay()).unwrap();
        let badge = &layout(w, h, &overlay(), &overlay::items(&overlay(), now()))[0].0;
        // Top left by default; the far corner keeps the plain picture.
        assert!(badge.area.min.x < 40.0 && badge.area.min.y < 40.0);
        assert!((badge.area.height() - overlay::TEMPLATE_HEIGHT * k).abs() < 0.5);
        let y_at = |x: usize, y: usize| data[y * w + x];
        assert!((124..=128).contains(&y_at(w - 10, h - 10)));
        // The red border: dark-ish luma, strong red chroma (V high).
        let bx = badge.area.min.x as usize + 1;
        let by = badge.area.center().y as usize & !1;
        let v = data[w * h + (by / 2) * w + (bx & !1) + 1];
        assert!(v > 200, "V {v}");
        // Inside, the semi-transparent black background darkens the grey.
        let inside = y_at(badge.area.min.x as usize + 12, badge.area.min.y as usize + 12);
        assert!(inside < 80, "{inside}");
    }

    #[test]
    fn a_held_frame_gets_an_amber_outline_and_a_note() {
        assert_eq!(frozen_text(Duration::from_millis(4600)), "Picture frozen for 4 s");
        assert_eq!(frozen_text(Duration::from_secs(75)), "Picture frozen for 01:15");
        let mut painter = Painter::default();
        let off = Overlay { show: false, ..overlay() };
        let grey = picture(1280, 720, Color32::from_gray(128));
        let (w, h, plain) = painter.nv12(&grey, &off, now(), None);
        let (_, _, held) = painter.nv12(&grey, &off, now(), Some(Duration::from_secs(4)));
        let (w, h) = (w as usize, h as usize);
        let luma = |d: &[u8], x: usize, y: usize| d[y * w + x];
        let cb = |d: &[u8], x: usize, y: usize| d[w * h + (y / 2) * w + (x & !1)];
        // Amber on all four edges: brighter, and Cb well below neutral.
        for (x, y) in [(w / 3, 0), (w / 3, h - 1), (0, h / 2), (w - 1, h / 2)] {
            assert!(luma(&held, x, y) > luma(&plain, x, y) + 20, "luma at {x},{y}");
            assert!(cb(&held, x, y) < 100, "Cb at {x},{y}: {}", cb(&held, x, y));
        }
        // The middle keeps the picture; the note darkens the top centre.
        assert_eq!(luma(&held, w / 3, h / 2), luma(&plain, w / 3, h / 2));
        let darker = (w / 2 - 60..w / 2 + 60).any(|x| luma(&held, x, 34) + 30 < luma(&plain, x, 34));
        assert!(darker, "no note at the top");
    }

    #[test]
    fn the_clock_gets_a_badge_of_its_own() {
        let clocked = Overlay { clock: crate::config::Clock::Time, ..overlay() };
        let items = overlay::items(&clocked, now());
        assert_eq!(items[1], ("03:04:05".to_owned(), Corner::TopRight));
        let badges = layout(1280, 720, &clocked, &items);
        assert_eq!(badges.len(), 2);
        assert!(badges[1].0.area.max.x > 1200.0);
    }

    #[test]
    fn outlines_become_ass_drawing_commands() {
        let shaped = shape("I", 100.0).unwrap();
        let text = ass_path(&shaped.path, 10.0, 20.0);
        assert!(text.starts_with("m "), "{text}");
        assert!(text.contains(" l ") || text.contains(" b "));
        let rr = rounded_rect(Rect::from_min_size(Pos2::ZERO, vec2(100.0, 50.0)), 0.0, 10.0, false);
        assert!(ass_path(&rr, 0.0, 0.0).contains(" b "));
    }
}
