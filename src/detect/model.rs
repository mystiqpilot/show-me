//! One detection model in ONNX Runtime: its input prepared from a picture
//! and its outputs read as boxes. Two families of output are understood:
//!
//! - the Hugging Face object-detection layout (DETR, RT-DETR, D-FINE,
//!   YOLOS, ...): `logits` and `pred_boxes` (centre and size, 0 to 1), with
//!   `config.json`'s labels and `preprocessor_config.json`'s size and
//!   normalisation;
//! - YOLO exports: one output of boxes in input pixels, either raw (centre,
//!   size and a score per class, then non-maximum suppression) or end to end
//!   (corners, score, class), labels from the model's `names` metadata.

use std::path::{Path, PathBuf};

use ort::environment::Environment;
use ort::session::Session;
use ort::session::builder::GraphOptimizationLevel;
use ort::value::Tensor;
use serde_json::Value;

use crate::decode::Picture;

/// A found object: corners as shares (0 to 1) of the picture's width and
/// height, its class and score.
#[derive(Clone, Debug, PartialEq)]
pub struct Detection {
    pub rect: [f32; 4],
    pub class: usize,
    pub score: f32,
}

/// A model's files on disk.
#[derive(Clone, Debug, Default)]
pub struct Files {
    pub onnx: PathBuf,
    pub config: Option<PathBuf>,
    pub preprocessor: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Resize {
    /// To exactly this size, stretched.
    Fixed(usize, usize),
    /// The short side to the first, the long side at most the second.
    Shortest(usize, usize),
    /// Into this size keeping the shape, the rest grey (YOLO).
    Letterbox(usize, usize),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    /// `logits` and `pred_boxes`; `softmax` when the last class is "no object".
    Detr { softmax: bool },
    /// Centre, size and per-class scores (after an objectness when `objectness`).
    YoloRaw { objectness: bool },
    /// Corners, score, class.
    YoloEnd,
}

#[derive(Clone, Debug, PartialEq)]
struct Prepare {
    resize: Resize,
    rescale: f32,
    mean: [f32; 3],
    std: [f32; 3],
}

pub struct Model {
    session: Session,
    kind: Kind,
    prepare: Prepare,
    input: String,
    mask: Option<String>,
    outputs: Vec<String>,
    pub labels: Vec<String>,
}

fn read_json(path: Option<&Path>) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(path?).ok()?).ok()
}

/// `{"0": "person", ...}` as a list; gaps get "class N".
fn labels_of(map: &serde_json::Map<String, Value>) -> Vec<String> {
    let pairs: Vec<(usize, String)> = map
        .iter()
        .filter_map(|(k, v)| Some((k.trim().parse().ok()?, v.as_str()?.to_owned())))
        .collect();
    let n = pairs.iter().map(|(i, _)| i + 1).max().unwrap_or(0);
    let mut labels: Vec<String> = (0..n).map(|i| format!("class {i}")).collect();
    for (i, name) in pairs {
        labels[i] = name;
    }
    labels
}

/// YOLO's `names` metadata, a Python dict: `{0: 'person', 1: 'bicycle'}`.
pub(crate) fn yolo_names(text: &str) -> Vec<String> {
    let mut map = serde_json::Map::new();
    for item in text.trim().trim_start_matches('{').trim_end_matches('}').split(", ") {
        if let Some((k, v)) = item.split_once(':') {
            let v = v.trim().trim_matches(|c| c == '\'' || c == '"');
            map.insert(k.trim().to_owned(), Value::String(v.to_owned()));
        }
    }
    labels_of(&map)
}

fn prepare_of(pre: Option<&Value>, input_size: Option<(usize, usize)>) -> Prepare {
    let f = |v: Option<&Value>| v.and_then(Value::as_f64).map(|x| x as f32);
    let three = |v: Option<&Value>, default: [f32; 3]| {
        v.and_then(Value::as_array)
            .filter(|a| a.len() == 3)
            .map_or(default, |a| [0, 1, 2].map(|i| a[i].as_f64().unwrap_or(default[i] as f64) as f32))
    };
    let flag = |key: &str, default: bool| pre.and_then(|p| p.get(key)).and_then(Value::as_bool).unwrap_or(default);
    let size = pre.and_then(|p| p.get("size"));
    let get = |key: &str| size.and_then(|s| s.get(key)).and_then(Value::as_u64).map(|x| x as usize);
    let resize = match (get("height"), get("width"), get("shortest_edge"), get("longest_edge")) {
        (Some(h), Some(w), _, _) => Resize::Fixed(w, h),
        (_, _, Some(s), l) => Resize::Shortest(s, l.unwrap_or(s * 1333 / 800)),
        (_, _, None, Some(l)) => Resize::Shortest(l, l),
        _ => match input_size {
            Some((w, h)) => Resize::Fixed(w, h),
            None => Resize::Fixed(640, 640),
        },
    };
    let rescale = if flag("do_rescale", true) {
        f(pre.and_then(|p| p.get("rescale_factor"))).unwrap_or(1.0 / 255.0)
    } else {
        1.0
    };
    let (mean, std) = if flag("do_normalize", false) {
        (three(pre.and_then(|p| p.get("image_mean")), [0.485, 0.456, 0.406]), three(pre.and_then(|p| p.get("image_std")), [0.229, 0.224, 0.225]))
    } else {
        ([0.0; 3], [1.0; 3])
    };
    Prepare { resize, rescale, mean, std }
}

impl Model {
    pub fn load(environment: &Environment, files: &Files, threads: usize) -> Result<Model, String> {
        log::debug!("detection: loading {}", files.onnx.display());
        let session = Session::builder(environment)
            .and_then(|b| b.with_optimization_level(GraphOptimizationLevel::Level3).map_err(Into::into))
            .and_then(|b| b.with_intra_threads(threads).map_err(Into::into))
            // Waiting threads sleep instead of spinning, which would take
            // the cores the live picture needs.
            .and_then(|b| b.with_intra_op_spinning(false).map_err(Into::into))
            .and_then(|b| b.with_inter_op_spinning(false).map_err(Into::into))
            .and_then(|mut b| b.commit_from_file(&files.onnx))
            .map_err(|e| format!("{}: {e}", files.onnx.display()))?;
        let names = |list: &[ort::value::Outlet]| list.iter().map(|o| o.name().to_owned()).collect::<Vec<_>>();
        let inputs = names(session.inputs());
        let outputs = names(session.outputs());
        let shape_of = |o: &ort::value::Outlet| o.dtype().tensor_shape().map(|s| s.to_vec()).unwrap_or_default();
        let input = inputs
            .iter()
            .find(|n| *n == "pixel_values" || *n == "images")
            .or_else(|| inputs.first())
            .cloned()
            .ok_or("the model has no input")?;
        let mask = inputs.iter().find(|n| *n == "pixel_mask").cloned();
        let input_shape = session.inputs().iter().find(|o| o.name() == input).map(shape_of).unwrap_or_default();
        let input_size = (input_shape.len() == 4 && input_shape[2] > 0 && input_shape[3] > 0)
            .then(|| (input_shape[3] as usize, input_shape[2] as usize));

        let config = read_json(files.config.as_deref());
        let pre = read_json(files.preprocessor.as_deref());
        let mut labels = config
            .as_ref()
            .and_then(|c| c.get("id2label"))
            .and_then(Value::as_object)
            .map(labels_of)
            .unwrap_or_default();
        let (kind, prepare);
        if outputs.iter().any(|n| n == "logits") && outputs.iter().any(|n| n == "pred_boxes") {
            let classes = session.outputs().iter().find(|o| o.name() == "logits").map(shape_of).and_then(|s| s.last().copied());
            // DETR and YOLOS score one class more than they name: "no object".
            let softmax = classes.is_some_and(|c| c > 0 && labels.len() + 1 == c as usize);
            kind = Kind::Detr { softmax };
            prepare = prepare_of(pre.as_ref(), input_size);
        } else if outputs.len() == 1 {
            if labels.is_empty()
                && let Ok(meta) = session.metadata()
                && let Some(names) = meta.custom("names")
            {
                labels = yolo_names(&names);
            }
            let shape = session.outputs().first().map(shape_of).unwrap_or_default();
            kind = if shape.last() == Some(&6) {
                Kind::YoloEnd
            } else {
                let rows = shape.get(1).copied().unwrap_or(-1).min(shape.get(2).copied().unwrap_or(-1));
                Kind::YoloRaw { objectness: !labels.is_empty() && rows == 5 + labels.len() as i64 }
            };
            let (w, h) = input_size.unwrap_or((640, 640));
            prepare = Prepare { resize: Resize::Letterbox(w, h), rescale: 1.0 / 255.0, mean: [0.0; 3], std: [1.0; 3] };
        } else {
            return Err(format!(
                "outputs {} are not a detector's this program knows (logits and pred_boxes, or one YOLO output)",
                outputs.join(", ")
            ));
        }
        log::info!("detection model {}: {kind:?}, {prepare:?}, {} classes", files.onnx.display(), labels.len());
        Ok(Model { session, kind, prepare, input, mask, outputs, labels })
    }

    pub fn label(&self, class: usize) -> String {
        self.labels.get(class).cloned().unwrap_or_else(|| format!("class {class}"))
    }

    /// The objects found with at least `threshold` score.
    pub fn detect(&mut self, picture: &Picture, threshold: f32) -> Result<Vec<Detection>, String> {
        let (pixels, (w, h), place) = prepare(picture, &self.prepare);
        let tensor = Tensor::from_array(([1usize, 3, h, w], pixels)).map_err(|e| e.to_string())?;
        let outputs = if let Some(mask) = &self.mask {
            let ones = Tensor::from_array(([1usize, h, w], vec![1i64; w * h])).map_err(|e| e.to_string())?;
            self.session.run(ort::inputs![self.input.as_str() => tensor, mask.as_str() => ones])
        } else {
            self.session.run(ort::inputs![self.input.as_str() => tensor])
        }
        .map_err(|e| e.to_string())?;
        let read = |name: &str| -> Result<(Vec<i64>, Vec<f32>), String> {
            let (shape, data) = outputs[name].try_extract_tensor::<f32>().map_err(|e| e.to_string())?;
            Ok((shape.to_vec(), data.to_vec()))
        };
        let found = match self.kind {
            Kind::Detr { softmax } => {
                let (shape, logits) = read("logits")?;
                let (_, boxes) = read("pred_boxes")?;
                // Mostly one query per object, but some models give near
                // copies of a box.
                nms(detr(&shape, &logits, &boxes, softmax, threshold), 0.7)
            }
            Kind::YoloRaw { objectness } => {
                let (shape, data) = read(&self.outputs[0])?;
                let raw = yolo_raw(&shape, &data, objectness, threshold);
                nms(raw, 0.5).into_iter().map(|d| place.back(d)).collect()
            }
            Kind::YoloEnd => {
                let (shape, data) = read(&self.outputs[0])?;
                yolo_end(&shape, &data, threshold).into_iter().map(|d| place.back(d)).collect()
            }
        };
        Ok(found)
    }
}

/// Where the picture went in a letterboxed input, to map boxes in input
/// pixels back to shares of the picture.
#[derive(Clone, Copy, Debug)]
struct Place {
    scale: f32,
    pad: (f32, f32),
    picture: (f32, f32),
}

impl Place {
    fn back(&self, mut d: Detection) -> Detection {
        for (i, v) in d.rect.iter_mut().enumerate() {
            let (pad, size) = if i % 2 == 0 { (self.pad.0, self.picture.0) } else { (self.pad.1, self.picture.1) };
            *v = ((*v - pad) / self.scale / size).clamp(0.0, 1.0);
        }
        d
    }
}

/// The picture as the model's input: planes of R, G, B, resized bilinearly.
fn prepare(picture: &Picture, p: &Prepare) -> (Vec<f32>, (usize, usize), Place) {
    let (pw, ph) = (picture.width.max(1), picture.height.max(1));
    let (w, h, scale, pad) = match p.resize {
        Resize::Fixed(w, h) => (w, h, 1.0, (0.0, 0.0)),
        Resize::Shortest(short, long) => {
            let mut k = short as f32 / pw.min(ph) as f32;
            if pw.max(ph) as f32 * k > long as f32 {
                k = long as f32 / pw.max(ph) as f32;
            }
            ((pw as f32 * k).round() as usize, (ph as f32 * k).round() as usize, 1.0, (0.0, 0.0))
        }
        Resize::Letterbox(w, h) => {
            let k = (w as f32 / pw as f32).min(h as f32 / ph as f32);
            let (iw, ih) = (pw as f32 * k, ph as f32 * k);
            (w, h, k, ((w as f32 - iw) / 2.0, (h as f32 - ih) / 2.0))
        }
    };
    let (w, h) = (w.max(1), h.max(1));
    // Source pixels per input pixel, along each axis.
    let (sx, sy) = match p.resize {
        Resize::Letterbox(..) => (1.0 / scale, 1.0 / scale),
        _ => (pw as f32 / w as f32, ph as f32 / h as f32),
    };
    let plane = w * h;
    let mut out = vec![0.0f32; 3 * plane];
    let grey = [114.0f32; 3];
    let src = &picture.pixels;
    for y in 0..h {
        let fy = (y as f32 + 0.5 - pad.1) * sy - 0.5;
        for x in 0..w {
            let fx = (x as f32 + 0.5 - pad.0) * sx - 0.5;
            let rgb = if fx < -0.5 || fy < -0.5 || fx > pw as f32 - 0.5 || fy > ph as f32 - 0.5 {
                grey
            } else {
                let (x0, y0) = (fx.floor().max(0.0) as usize, fy.floor().max(0.0) as usize);
                let (x1, y1) = ((x0 + 1).min(pw - 1), (y0 + 1).min(ph - 1));
                let (ax, ay) = ((fx - x0 as f32).clamp(0.0, 1.0), (fy - y0 as f32).clamp(0.0, 1.0));
                let at = |x: usize, y: usize| src[y * pw + x].to_array();
                let (a, b, c, d) = (at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1));
                [0, 1, 2].map(|i| {
                    let top = a[i] as f32 + (b[i] as f32 - a[i] as f32) * ax;
                    let bottom = c[i] as f32 + (d[i] as f32 - c[i] as f32) * ax;
                    top + (bottom - top) * ay
                })
            };
            for i in 0..3 {
                out[i * plane + y * w + x] = (rgb[i] * p.rescale - p.mean[i]) / p.std[i];
            }
        }
    }
    (out, (w, h), Place { scale, pad, picture: (pw as f32, ph as f32) })
}

fn sigmoid(x: f32) -> f32 {
    1.0 / (1.0 + (-x).exp())
}

fn corners(cx: f32, cy: f32, w: f32, h: f32) -> [f32; 4] {
    [cx - w / 2.0, cy - h / 2.0, cx + w / 2.0, cy + h / 2.0]
}

fn detr(shape: &[i64], logits: &[f32], boxes: &[f32], softmax: bool, threshold: f32) -> Vec<Detection> {
    let (Some(&queries), Some(&classes)) = (shape.get(1), shape.get(2)) else { return Vec::new() };
    let (queries, classes) = (queries as usize, classes as usize);
    let mut found = Vec::new();
    for q in 0..queries.min(boxes.len() / 4) {
        let row = &logits[q * classes..(q + 1) * classes];
        let named = if softmax { classes - 1 } else { classes };
        let (class, best) = row[..named].iter().enumerate().fold((0, f32::MIN), |m, (i, &v)| if v > m.1 { (i, v) } else { m });
        let score = if softmax {
            let max = row.iter().copied().fold(f32::MIN, f32::max);
            let sum: f32 = row.iter().map(|v| (v - max).exp()).sum();
            (best - max).exp() / sum
        } else {
            sigmoid(best)
        };
        if score >= threshold {
            let b = &boxes[q * 4..q * 4 + 4];
            let rect = corners(b[0], b[1], b[2], b[3]).map(|v| v.clamp(0.0, 1.0));
            found.push(Detection { rect, class, score });
        }
    }
    found
}

fn yolo_raw(shape: &[i64], data: &[f32], objectness: bool, threshold: f32) -> Vec<Detection> {
    let (Some(&a), Some(&b)) = (shape.get(1), shape.get(2)) else { return Vec::new() };
    let (a, b) = (a as usize, b as usize);
    // Usually [1, 4 + classes, boxes]; some exports put the boxes first.
    let (values, count, at): (usize, usize, Box<dyn Fn(usize, usize) -> f32>) = if a < b {
        (a, b, Box::new(move |v, i| data[v * b + i]))
    } else {
        (b, a, Box::new(move |v, i| data[i * b + v]))
    };
    let first = if objectness { 5 } else { 4 };
    let mut found = Vec::new();
    for i in 0..count {
        let (class, mut score) = (first..values).map(|v| (v - first, at(v, i))).fold((0, f32::MIN), |m, x| if x.1 > m.1 { x } else { m });
        if objectness {
            score *= at(4, i);
        }
        if score >= threshold {
            found.push(Detection { rect: corners(at(0, i), at(1, i), at(2, i), at(3, i)), class, score });
        }
    }
    found
}

fn yolo_end(shape: &[i64], data: &[f32], threshold: f32) -> Vec<Detection> {
    let rows = shape.get(1).copied().unwrap_or(0) as usize;
    (0..rows.min(data.len() / 6))
        .map(|i| &data[i * 6..i * 6 + 6])
        .filter(|r| r[4] >= threshold)
        .map(|r| Detection { rect: [r[0], r[1], r[2], r[3]], class: r[5].max(0.0) as usize, score: r[4] })
        .collect()
}

fn iou(a: &[f32; 4], b: &[f32; 4]) -> f32 {
    let w = (a[2].min(b[2]) - a[0].max(b[0])).max(0.0);
    let h = (a[3].min(b[3]) - a[1].max(b[1])).max(0.0);
    let inter = w * h;
    let area = |r: &[f32; 4]| (r[2] - r[0]).max(0.0) * (r[3] - r[1]).max(0.0);
    inter / (area(a) + area(b) - inter).max(1e-6)
}

/// Keeps the best of boxes of one class that overlap more than `limit`.
fn nms(mut found: Vec<Detection>, limit: f32) -> Vec<Detection> {
    found.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut kept: Vec<Detection> = Vec::new();
    for d in found {
        if kept.iter().all(|k| k.class != d.class || iou(&k.rect, &d.rect) < limit) {
            kept.push(d);
        }
        if kept.len() >= 300 {
            break;
        }
    }
    kept
}

#[cfg(test)]
mod tests;
