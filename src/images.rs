//! The user's own pictures over the video: logos, crosshairs, frames.
//!
//! Each image is placed freely: its centre in picture fractions and its
//! width as a share of the picture's width (the height follows the image's
//! own shape). The window draws them as textures; the stream and recordings,
//! when their switches say so, get them painted in here on the CPU. They sit
//! over the zoomed picture and under the OSD badges, and are never zoomed.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;

use egui::{Pos2, Rect, Vec2, vec2};
use serde::{Deserialize, Serialize};

use crate::decode::Picture;

/// Smallest and largest width, as a share of the picture's width.
pub const MIN_WIDTH: f32 = 0.02;
pub const MAX_WIDTH: f32 = 1.0;

/// One image on the picture.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Item {
    /// The image file (PNG, JPEG or WebP).
    pub path: String,
    pub show: bool,
    /// Centre, in fractions of the picture (0..1 from the top left).
    pub x: f32,
    pub y: f32,
    /// Width as a share of the picture's width.
    pub width: f32,
    /// Opacity in percent.
    pub opacity: f32,
}

impl Default for Item {
    fn default() -> Self {
        Item { path: String::new(), show: true, x: 0.5, y: 0.5, width: 0.25, opacity: 100.0 }
    }
}

impl Item {
    /// The image's area in a picture placed at `picture`, for an image
    /// `size` pixels big.
    pub fn rect(&self, picture: Rect, size: [usize; 2]) -> Rect {
        let width = self.width * picture.width();
        let height = if size[0] > 0 { width * size[1] as f32 / size[0] as f32 } else { width };
        let center = picture.min + vec2(self.x, self.y) * picture.size();
        Rect::from_center_size(center, vec2(width, height))
    }

    /// Moves the image by `by`, a fraction of the picture; its centre stays
    /// on the picture.
    pub fn shift(&mut self, by: Vec2) {
        self.x = (self.x + by.x).clamp(0.0, 1.0);
        self.y = (self.y + by.y).clamp(0.0, 1.0);
    }

    /// Makes the image `factor` times as big.
    pub fn resize(&mut self, factor: f32) {
        self.width = (self.width * factor).clamp(MIN_WIDTH, MAX_WIDTH);
    }

    pub fn name(&self) -> String {
        Path::new(&self.path).file_name().map_or_else(|| self.path.clone(), |n| n.to_string_lossy().into_owned())
    }
}

/// The `[images]` settings: where they show, and the images.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Images {
    /// On the screen.
    pub show: bool,
    /// Painted into the stream.
    pub in_stream: bool,
    /// Painted into recordings; they are then always re-encoded.
    pub in_recordings: bool,
    pub items: Vec<Item>,
}

impl Default for Images {
    fn default() -> Self {
        Images { show: true, in_stream: true, in_recordings: false, items: Vec::new() }
    }
}

impl Images {
    /// The images an output with this switch shows; empty when none.
    pub fn for_output(&self, on: bool) -> Vec<Item> {
        if on { self.items.iter().filter(|i| i.show && !i.path.is_empty()).cloned().collect() } else { Vec::new() }
    }

    /// The topmost image with something visible at `at` (later ones lie on
    /// top). Clear parts let the press through to the images below, so a
    /// crosshair over the whole picture does not hide a logo under it.
    pub fn hit(&self, picture: Rect, at: Pos2) -> Option<usize> {
        self.items.iter().enumerate().rev().find_map(|(index, item)| {
            let image = load(Path::new(&item.path))?;
            let rect = item.rect(picture, [image.width, image.height]);
            (rect.contains(at) && visible_near(&image, rect, at)).then_some(index)
        })
    }
}

/// Screen points around the pointer that still count as on the image:
/// thin lines can be caught.
const GRAB_REACH: f32 = 8.0;

/// Whether the image shown at `rect` has a visible pixel within reach of `at`.
fn visible_near(image: &Decoded, rect: Rect, at: Pos2) -> bool {
    let per_point = image.width as f32 / rect.width().max(1.0);
    let (cx, cy) = ((at.x - rect.min.x) * per_point, (at.y - rect.min.y) * per_point);
    let reach = GRAB_REACH * per_point;
    let clampx = |v: f32| (v.max(0.0) as usize).min(image.width - 1);
    let clampy = |v: f32| (v.max(0.0) as usize).min(image.height - 1);
    let (x0, x1, y0, y1) = (clampx(cx - reach), clampx(cx + reach), clampy(cy - reach), clampy(cy + reach));
    // A coarse grid is enough to find a line; big images are not scanned whole.
    let step = (((x1 - x0).max(y1 - y0)) / 24).max(1);
    (y0..=y1).step_by(step).any(|y| (x0..=x1).step_by(step).any(|x| image.rgba[y * image.width + x][3] > 24))
}

/// A decoded image: straight (not premultiplied) RGBA.
pub struct Decoded {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<[u8; 4]>,
    /// Changes whenever the file is read anew.
    pub generation: u64,
}

struct Cached {
    modified: Option<SystemTime>,
    image: Option<Arc<Decoded>>,
}

fn cache() -> &'static Mutex<HashMap<PathBuf, Cached>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, Cached>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// Largest side an image is kept at: bigger ones are scaled down once.
const MAX_SIDE: u32 = 4096;

fn decode(path: &Path) -> Option<Decoded> {
    let image = match image::ImageReader::open(path).and_then(|r| r.with_guessed_format()) {
        Ok(reader) => match reader.decode() {
            Ok(image) => image,
            Err(e) => {
                log::warn!("image {}: {e}", path.display());
                return None;
            }
        },
        Err(e) => {
            log::warn!("image {}: {e}", path.display());
            return None;
        }
    };
    let image = if image.width().max(image.height()) > MAX_SIDE {
        image.resize(MAX_SIDE, MAX_SIDE, image::imageops::FilterType::Triangle)
    } else {
        image
    };
    let rgba = image.into_rgba8();
    let (width, height) = (rgba.width() as usize, rgba.height() as usize);
    if width == 0 || height == 0 {
        return None;
    }
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let generation = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    Some(Decoded { width, height, rgba: bytemuck::cast_vec(rgba.into_raw()), generation })
}

/// The image at `path`, decoded once and read again when the file changes.
/// `None` when it cannot be read.
pub fn load(path: &Path) -> Option<Arc<Decoded>> {
    let modified = std::fs::metadata(path).and_then(|m| m.modified()).ok();
    let mut cache = cache().lock().unwrap();
    if let Some(cached) = cache.get(path)
        && cached.modified == modified
    {
        return cached.image.clone();
    }
    let image = modified.and_then(|_| decode(path)).map(Arc::new);
    cache.insert(path.to_owned(), Cached { modified, image: image.clone() });
    image
}

/// Paints images into pictures, keeping each one scaled to the size it was
/// last needed at.
#[derive(Default)]
pub struct Painter {
    scaled: HashMap<(u64, usize, usize), Vec<[u8; 4]>>,
}

impl Painter {
    /// `picture` with `items` painted in; `None` when there is nothing to paint.
    pub fn paint(&mut self, picture: &Picture, items: &[Item]) -> Option<Picture> {
        let placed: Vec<_> = items
            .iter()
            .filter_map(|item| Some((item, load(Path::new(&item.path))?)))
            .collect();
        if placed.is_empty() {
            return None;
        }
        let (pw, ph) = (picture.width, picture.height);
        let mut pixels = picture.pixels.clone();
        let dst: &mut [[u8; 4]] = bytemuck::cast_slice_mut(&mut pixels);
        let mut used = Vec::new();
        for (item, image) in placed {
            let area = item.rect(Rect::from_min_size(Pos2::ZERO, vec2(pw as f32, ph as f32)), [image.width, image.height]);
            let (w, h) = (area.width().round() as usize, area.height().round() as usize);
            if w == 0 || h == 0 {
                continue;
            }
            let key = (image.generation, w, h);
            let scaled = self.scaled.entry(key).or_insert_with(|| scale(&image, w, h));
            used.push(key);
            let alpha = (item.opacity.clamp(0.0, 100.0) / 100.0 * 256.0) as u32;
            let (x0, y0) = (area.min.x.round() as i64, area.min.y.round() as i64);
            for row in 0..h {
                let y = y0 + row as i64;
                if y < 0 || y >= ph as i64 {
                    continue;
                }
                for col in 0..w {
                    let x = x0 + col as i64;
                    if x < 0 || x >= pw as i64 {
                        continue;
                    }
                    // Premultiplied: colour and coverage both take the opacity.
                    let s = scaled[row * w + col];
                    let a = s[3] as u32 * alpha / 256;
                    if a == 0 {
                        continue;
                    }
                    let d = &mut dst[y as usize * pw + x as usize];
                    for k in 0..3 {
                        let over = s[k] as u32 * alpha / 256;
                        d[k] = (over + (d[k] as u32 * (255 - a) + 127) / 255).min(255) as u8;
                    }
                }
            }
        }
        // Sizes no longer in use go.
        self.scaled.retain(|key, _| used.contains(key));
        Some(Picture { width: pw, height: ph, pixels })
    }
}

/// The image scaled to `w`×`h`, premultiplied: mixed that way, the colour of
/// fully transparent pixels cannot bleed into the edges.
fn scale(image: &Decoded, w: usize, h: usize) -> Vec<[u8; 4]> {
    let premultiplied: Vec<u8> = image
        .rgba
        .iter()
        .flat_map(|&[r, g, b, a]| {
            let m = |c: u8| ((c as u32 * a as u32 + 127) / 255) as u8;
            [m(r), m(g), m(b), a]
        })
        .collect();
    let source = image::RgbaImage::from_raw(image.width as u32, image.height as u32, premultiplied).expect("sizes match");
    let resized = image::imageops::resize(&source, w as u32, h as u32, image::imageops::FilterType::Triangle);
    bytemuck::cast_vec(resized.into_raw())
}

/// Where an image added through the menu starts: middle, a quarter wide.
pub fn new_item(path: String) -> Item {
    Item { path, ..Item::default() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::pos2;

    fn write_png(path: &Path, w: u32, h: u32, rgba: [u8; 4]) {
        let image = image::RgbaImage::from_pixel(w, h, image::Rgba(rgba));
        image.save(path).unwrap();
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("showme-images-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(name)
    }

    #[test]
    fn jpeg_and_webp_are_read_too() {
        for name in ["photo.jpg", "logo.webp"] {
            let path = temp(name);
            image::RgbImage::from_pixel(6, 3, image::Rgb([200, 100, 50])).save(&path).unwrap();
            let image = load(&path).unwrap_or_else(|| panic!("{name} not read"));
            assert_eq!((image.width, image.height), (6, 3));
            let [r, g, b, a] = image.rgba[0];
            assert!(r.abs_diff(200) < 8 && g.abs_diff(100) < 8 && b.abs_diff(50) < 8 && a == 255, "{name}: {:?}", image.rgba[0]);
        }
        // Not an image at all.
        let text = temp("notes.png");
        std::fs::write(&text, "not a picture").unwrap();
        assert!(load(&text).is_none());
    }

    #[test]
    fn placement_follows_the_picture_and_the_images_shape() {
        let item = Item { x: 0.25, y: 0.5, width: 0.5, ..Item::default() };
        let picture = Rect::from_min_size(pos2(100.0, 50.0), vec2(800.0, 400.0));
        // A 2:1 image half the picture wide is 400×200, centred at (300, 250).
        let rect = item.rect(picture, [200, 100]);
        assert_eq!(rect, Rect::from_center_size(pos2(300.0, 250.0), vec2(400.0, 200.0)));
    }

    #[test]
    fn moving_and_resizing_stay_in_bounds() {
        let mut item = Item::default();
        item.shift(vec2(0.3, -0.2));
        assert!((item.x - 0.8).abs() < 1e-6 && (item.y - 0.3).abs() < 1e-6);
        item.shift(vec2(5.0, -5.0));
        assert_eq!((item.x, item.y), (1.0, 0.0));
        item.resize(100.0);
        assert_eq!(item.width, MAX_WIDTH);
        item.resize(0.0001);
        assert_eq!(item.width, MIN_WIDTH);
    }

    #[test]
    fn an_image_is_painted_where_it_is_placed_with_its_opacity() {
        let path = temp("red.png");
        write_png(&path, 10, 10, [255, 0, 0, 255]);
        let picture = Picture { width: 100, height: 50, pixels: vec![egui::Color32::from_rgb(0, 0, 255); 5000] };
        // 20 % of 100 px wide = 20×20, centred at (25, 25).
        let item = Item { path: path.to_string_lossy().into(), x: 0.25, y: 0.5, width: 0.2, opacity: 50.0, show: true };
        let mut painter = Painter::default();
        let out = painter.paint(&picture, &[item]).unwrap();
        let at = |x: usize, y: usize| out.pixels[y * 100 + x];
        let inside = at(25, 25);
        assert!((inside.r() as i32 - 128).abs() <= 2 && (inside.b() as i32 - 127).abs() <= 2, "{inside:?}");
        assert_eq!(at(5, 25), egui::Color32::from_rgb(0, 0, 255));
        assert_eq!(at(25, 5), egui::Color32::from_rgb(0, 0, 255));
        // Nothing readable, nothing painted.
        let missing = Item { path: temp("none.png").to_string_lossy().into(), ..Item::default() };
        assert!(painter.paint(&picture, &[missing]).is_none());
    }

    #[test]
    fn transparent_parts_leave_the_picture_and_edges_are_clipped() {
        let path = temp("clear.png");
        write_png(&path, 4, 4, [255, 255, 255, 0]);
        let picture = Picture { width: 40, height: 40, pixels: vec![egui::Color32::from_rgb(10, 20, 30); 1600] };
        // Centred on the corner: three quarters fall outside.
        let item = Item { path: path.to_string_lossy().into(), x: 0.0, y: 0.0, width: 0.5, ..Item::default() };
        let out = Painter::default().paint(&picture, &[item]).unwrap();
        assert!(out.pixels.iter().all(|p| *p == egui::Color32::from_rgb(10, 20, 30)));
    }

    #[test]
    fn a_changed_file_is_read_again_and_hits_find_the_top_image() {
        let path = temp("changing.png");
        write_png(&path, 8, 4, [0, 255, 0, 255]);
        let first = load(&path).unwrap();
        assert_eq!((first.width, first.height), (8, 4));
        std::thread::sleep(std::time::Duration::from_millis(20));
        write_png(&path, 4, 4, [0, 255, 0, 255]);
        // Some file systems keep whole seconds: make the change visible.
        let later = SystemTime::now() + std::time::Duration::from_secs(2);
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(later).unwrap();
        let second = load(&path).unwrap();
        assert_eq!((second.width, second.height), (4, 4));
        assert_ne!(first.generation, second.generation);

        let other = temp("other.png");
        write_png(&other, 4, 4, [0, 0, 0, 255]);
        let images = Images {
            items: vec![
                Item { path: path.to_string_lossy().into(), x: 0.5, y: 0.5, width: 0.5, ..Item::default() },
                Item { path: other.to_string_lossy().into(), x: 0.5, y: 0.5, width: 0.2, ..Item::default() },
            ],
            ..Images::default()
        };
        let picture = Rect::from_min_size(Pos2::ZERO, vec2(100.0, 100.0));
        assert_eq!(images.hit(picture, pos2(50.0, 50.0)), Some(1));
        assert_eq!(images.hit(picture, pos2(30.0, 50.0)), Some(0));
        assert_eq!(images.hit(picture, pos2(5.0, 5.0)), None);

        // A clear image over everything with one thin line: only the line
        // (and a few points around it) catches the press.
        let line = temp("line.png");
        let mut clear = image::RgbaImage::from_pixel(100, 100, image::Rgba([0, 0, 0, 0]));
        for y in 0..100 {
            clear.put_pixel(80, y, image::Rgba([0, 255, 0, 255]));
        }
        clear.save(&line).unwrap();
        let mut images = images;
        images.items.push(Item { path: line.to_string_lossy().into(), width: 1.0, ..Item::default() });
        assert_eq!(images.hit(picture, pos2(50.0, 50.0)), Some(1), "clear parts let the press through");
        assert_eq!(images.hit(picture, pos2(80.5, 10.0)), Some(2));
        assert_eq!(images.hit(picture, pos2(86.0, 10.0)), Some(2), "within reach of the line");
        assert_eq!(images.hit(picture, pos2(95.0, 10.0)), None);
    }
}
