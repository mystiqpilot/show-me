use super::*;
use egui::Color32;

#[test]
fn yolo_names_read_as_labels() {
    let labels = yolo_names("{0: 'person', 1: 'bicycle', 3: \"car\"}");
    assert_eq!(labels, ["person", "bicycle", "class 2", "car"]);
}

#[test]
fn preprocessing_follows_the_config() {
    let rtdetr: Value = serde_json::from_str(
        r#"{"do_normalize":false,"do_rescale":true,"rescale_factor":0.00392156862745098,"size":{"height":640,"width":640}}"#,
    )
    .unwrap();
    let p = prepare_of(Some(&rtdetr), None);
    assert_eq!((p.resize, p.mean, p.std), (Resize::Fixed(640, 640), [0.0; 3], [1.0; 3]));
    let detr: Value = serde_json::from_str(
        r#"{"do_normalize":true,"image_mean":[0.485,0.456,0.406],"image_std":[0.229,0.224,0.225],"size":{"longest_edge":1333,"shortest_edge":800}}"#,
    )
    .unwrap();
    let p = prepare_of(Some(&detr), None);
    assert_eq!((p.resize, p.mean[0], p.std[2]), (Resize::Shortest(800, 1333), 0.485, 0.225));
    // Without a preprocessor file, the model's own input size.
    assert_eq!(prepare_of(None, Some((512, 384))).resize, Resize::Fixed(512, 384));
}

fn picture(w: usize, h: usize, f: impl Fn(usize, usize) -> Color32) -> Picture {
    Picture { width: w, height: h, pixels: (0..w * h).map(|i| f(i % w, i / w)).collect() }
}

#[test]
fn letterbox_keeps_the_shape_and_maps_boxes_back() {
    let pic = picture(200, 100, |x, _| if x < 100 { Color32::BLACK } else { Color32::WHITE });
    let p = Prepare { resize: Resize::Letterbox(64, 64), rescale: 1.0 / 255.0, mean: [0.0; 3], std: [1.0; 3] };
    let (data, (w, h), place) = prepare(&pic, &p);
    assert_eq!((w, h), (64, 64));
    // Grey above and below the 64x32 picture, black left, white right.
    let r = |x: usize, y: usize| data[y * 64 + x];
    assert!((r(10, 5) - 114.0 / 255.0).abs() < 1e-3);
    assert!(r(10, 32) < 0.01 && r(54, 32) > 0.99);
    let back = place.back(Detection { rect: [0.0, 16.0, 32.0, 48.0], class: 0, score: 1.0 });
    for (got, want) in back.rect.iter().zip([0.0, 0.0, 0.5, 1.0]) {
        assert!((got - want).abs() < 1e-3, "{:?}", back.rect);
    }
}

#[test]
fn stretched_input_is_normalised_per_channel() {
    let pic = picture(8, 8, |_, _| Color32::from_rgb(255, 0, 128));
    let p = Prepare { resize: Resize::Fixed(4, 4), rescale: 1.0 / 255.0, mean: [0.5; 3], std: [0.5; 3] };
    let (data, _, _) = prepare(&pic, &p);
    assert!((data[0] - 1.0).abs() < 1e-3 && (data[16] + 1.0).abs() < 1e-3 && data[32].abs() < 0.01);
}

#[test]
fn detr_outputs_with_and_without_no_object() {
    // Two queries, two named classes; the second query is weak.
    let boxes = [0.5, 0.5, 0.2, 0.4, 0.1, 0.1, 0.1, 0.1];
    let sigmoid_logits = [-4.0, 3.0, -5.0, -3.0];
    let found = detr(&[1, 2, 2], &sigmoid_logits, &boxes, false, 0.5);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].class, 1);
    assert!((found[0].rect[0] - 0.4).abs() < 1e-6 && (found[0].rect[3] - 0.7).abs() < 1e-6);
    // With a "no object" class: the second query is mostly that, so dropped.
    let softmax_logits = [5.0, 0.0, 0.0, 0.0, 0.0, 6.0];
    let found = detr(&[1, 2, 3], &softmax_logits, &boxes, true, 0.5);
    assert_eq!(found.iter().map(|d| d.class).collect::<Vec<_>>(), [0]);
}

#[test]
fn yolo_raw_boxes_are_read_either_way_round_and_suppressed() {
    // Eight boxes, two classes, [1, 6, 8]: two overlapping class-0 boxes,
    // one class-1 box, five with nothing.
    let mut boxes = vec![[50.0, 50.0, 20.0, 20.0, 0.9, 0.0], [52.0, 50.0, 20.0, 20.0, 0.8, 0.1], [200.0, 200.0, 10.0, 10.0, 0.1, 0.7]];
    boxes.resize(8, [10.0, 10.0, 5.0, 5.0, 0.01, 0.02]);
    let data: Vec<f32> = (0..6).flat_map(|v| boxes.iter().map(move |b| b[v])).collect();
    let raw = yolo_raw(&[1, 6, 8], &data, false, 0.5);
    assert_eq!(raw.len(), 3);
    let kept = nms(raw, 0.5);
    assert_eq!(kept.iter().map(|d| (d.class, d.score)).collect::<Vec<_>>(), [(0, 0.9), (1, 0.7)]);
    assert_eq!(kept[0].rect, [40.0, 40.0, 60.0, 60.0]);
    // The same as [1, 8, 6].
    let rows: Vec<f32> = boxes.iter().flatten().copied().collect();
    assert_eq!(nms(yolo_raw(&[1, 8, 6], &rows, false, 0.5), 0.5).len(), 2);
}

/// Speed of a real model: `SHOWME_TEST_MODEL=<folder> SHOWME_ONNXRUNTIME=<lib>
/// cargo test --release --lib speed -- --ignored --nocapture`.
#[test]
#[ignore]
fn speed() {
    let folder = PathBuf::from(std::env::var("SHOWME_TEST_MODEL").expect("SHOWME_TEST_MODEL"));
    let lib = std::env::var("SHOWME_ONNXRUNTIME").expect("SHOWME_ONNXRUNTIME");
    let environment = ort::init_from(lib).unwrap().build().unwrap();
    let files = Files {
        onnx: folder.join("onnx/model.onnx"),
        config: Some(folder.join("config.json")),
        preprocessor: Some(folder.join("preprocessor_config.json")),
    };
    let pic = picture(1280, 720, |x, y| Color32::from_gray(((x ^ y) & 255) as u8));
    for threads in [1, 2, 3, 6] {
        let mut model = Model::load(&environment, &files, threads).unwrap();
        model.detect(&pic, 0.5).unwrap();
        let start = std::time::Instant::now();
        for _ in 0..5 {
            model.detect(&pic, 0.5).unwrap();
        }
        let t = std::time::Instant::now();
        let _ = prepare(&pic, &model.prepare);
        eprintln!("{threads} threads: {:.0} ms a picture (preparing {:.1} ms)", start.elapsed().as_secs_f32() * 200.0, t.elapsed().as_secs_f32() * 1000.0);
    }
}

#[test]
fn neighbouring_classes_get_different_colours() {
    for class in 0..90 {
        assert_ne!(crate::detect::colour(class), crate::detect::colour(class + 1));
    }
    // cat, remote, couch in COCO.
    let picked = [15, 65, 57].map(crate::detect::colour);
    assert!(picked[0] != picked[1] && picked[1] != picked[2] && picked[0] != picked[2]);
}

/// A real model on a real photo: `SHOWME_TEST_MODEL=<folder>
/// SHOWME_ONNXRUNTIME=<lib> SHOWME_TEST_PHOTO=<jpeg> cargo test --release
/// --lib finds -- --ignored --nocapture`.
#[test]
#[ignore]
fn finds_objects_in_a_photo() {
    let folder = PathBuf::from(std::env::var("SHOWME_TEST_MODEL").expect("SHOWME_TEST_MODEL"));
    let environment = ort::init_from(std::env::var("SHOWME_ONNXRUNTIME").unwrap()).unwrap().build().unwrap();
    let photo = image::open(std::env::var("SHOWME_TEST_PHOTO").unwrap()).unwrap().to_rgba8();
    let pic = picture(photo.width() as usize, photo.height() as usize, |x, y| {
        let p = photo.get_pixel(x as u32, y as u32).0;
        Color32::from_rgb(p[0], p[1], p[2])
    });
    let files = crate::detect::hub::resolve(folder.to_str().unwrap(), "", &mut |_, _, _| {}).unwrap();
    let mut model = Model::load(&environment, &files, 3).unwrap();
    for d in model.detect(&pic, 0.5).unwrap() {
        eprintln!("{} {:.2} {:?}", model.label(d.class), d.score, d.rect.map(|v| (v * 100.0).round() / 100.0));
    }
}
