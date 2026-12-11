use super::*;
use crate::shader::{self, Kind};
use egui::Color32;

fn gpu() -> Option<Headless> {
    match Headless::new() {
        Ok(gpu) => Some(gpu),
        Err(e) => {
            eprintln!("no GPU here: skipped ({e})");
            None
        }
    }
}

fn frame<'a>(picture: &'a Picture, tools: Tools, stats: Option<&'a Stats>, shader: Option<&'a Arc<Compiled>>) -> Frame<'a> {
    Frame { picture, ts: Instant::now(), tools, stats, shader, mouse: Mouse::default() }
}

fn compiled(name: &str, source: &str) -> Arc<Compiled> {
    let module = shader::compile(name, source).expect("compiles");
    Arc::new(Compiled { name: name.into(), kind: Kind::of(name).unwrap(), module, generation: 1 })
}

/// The bytes that come out are the values the shader wrote, and the
/// picture's top row is the top row for WGSL and the bottom-up row 0 of
/// GLSL's flipped input; nothing is gamma-converted on the way.
#[test]
fn a_user_shader_writes_the_values_as_given() {
    let Some(mut gpu) = gpu() else { return };
    let (w, h) = (64usize, 4usize);
    let mut pixels = vec![Color32::from_rgb(10, 20, 30); w * h];
    pixels[..w].fill(Color32::from_rgb(200, 100, 50)); // top row
    let picture = Picture { width: w, height: h, pixels };

    let glsl = compiled(
        "probe.glsl",
        "void mainImage(out vec4 c, in vec2 p) {\n\
         vec3 t = texture(iChannel0, p / iResolution.xy).rgb;\n\
         c = p.y < 1.0 ? vec4(0.2, 0.4, 1.0, 1.0) : vec4(t, 1.0);\n}",
    );
    let out = gpu.process(&frame(&picture, Tools::default(), None, Some(&glsl))).expect("runs");
    // fragCoord.y < 1 is the bottom row on Shadertoy.
    assert_eq!(out.pixels[(h - 1) * w + 5], Color32::from_rgb(51, 102, 255));
    // The top row is still the picture's top row.
    assert_eq!(out.pixels[5], Color32::from_rgb(200, 100, 50));
    assert_eq!(out.pixels[w + 5], Color32::from_rgb(10, 20, 30));

    let wgsl = compiled(
        "probe.wgsl",
        "fn main_image(p: vec2f) -> vec4f {\n\
         let t = textureSampleLevel(channel0, channel0_sampler, p / inputs.resolution.xy, 0.0).rgb;\n\
         if (p.y < 1.0) { return vec4f(t, 1.0); }\n\
         return vec4f(0.2, 0.4, 1.0, 1.0);\n}",
    );
    let out = gpu.process(&frame(&picture, Tools::default(), None, Some(&wgsl))).expect("runs");
    assert_eq!(out.pixels[5], Color32::from_rgb(200, 100, 50));
    assert_eq!(out.pixels[(h - 1) * w + 5], Color32::from_rgb(51, 102, 255));
}

/// A test card under a grey-blue veil: bars of grey steps with fine lines,
/// mixed 60 % with the haze colour, and a little noise.
pub(crate) fn hazy_card(w: usize, h: usize) -> Picture {
    let haze = [170.0, 180.0, 190.0];
    let mut seed = 7u32;
    let mut pixels = Vec::with_capacity(w * h);
    for y in 0..h {
        for x in 0..w {
            let bar = (x * 8 / w) as f32 / 7.0;
            let line = if (x / 3 + y / 40) % 2 == 0 { 0.15 } else { 0.0 };
            let v = (bar * 0.8 + line).min(1.0) * 255.0;
            let colour = [v * 0.9, v, v * 0.8];
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let n = ((seed >> 16) % 5) as f32 - 2.0;
            let c = |i: usize| (colour[i] * 0.4 + haze[i] * 0.6 + n).clamp(0.0, 255.0) as u8;
            pixels.push(Color32::from_rgb(c(0), c(1), c(2)));
        }
    }
    Picture { width: w, height: h, pixels }
}

/// Spread of brightness: the standard deviation over the picture.
pub(crate) fn spread(picture: &Picture) -> f32 {
    let lumas: Vec<f32> = picture
        .pixels
        .iter()
        .map(|p| crate::haze::luma([p.r() as f32, p.g() as f32, p.b() as f32]))
        .collect();
    let mean = lumas.iter().sum::<f32>() / lumas.len() as f32;
    (lumas.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / lumas.len() as f32).sqrt()
}

#[test]
fn anti_haze_brings_the_contrast_back_on_the_gpu() {
    let Some(mut gpu) = gpu() else { return };
    let picture = hazy_card(320, 240);
    let mut estimator = crate::haze::Estimator::default();
    let stats = Stats { generation: 1, haze: estimator.update(&picture, 0.8), focus: None };
    let tools = Tools { haze: 0.8, ..Tools::default() };
    let out = gpu.process(&frame(&picture, tools, Some(&stats), None)).expect("runs");
    let (before, after) = (spread(&picture), spread(&out));
    assert!(after > before * 1.6, "spread {before} -> {after}");

    // Statistics made for another size are not used: nothing to do.
    let other = hazy_card(160, 120);
    assert!(gpu.process(&frame(&other, tools, Some(&stats), None)).is_none());
    // Without the tool, none either.
    assert!(gpu.process(&frame(&picture, Tools::default(), Some(&stats), None)).is_none());
}

/// Grey stripes on grey, sharp on the left half and blurred on the right.
fn half_sharp(w: usize, h: usize) -> Picture {
    let level = |x: usize| if (x / 8) % 2 == 0 { 60.0 } else { 200.0 };
    let row: Vec<u8> = (0..w)
        .map(|x| {
            if x < w / 2 {
                level(x) as u8
            } else {
                let (a, b) = (x.saturating_sub(4), (x + 4).min(w - 1));
                ((a..=b).map(level).sum::<f32>() / (b - a + 1) as f32) as u8
            }
        })
        .collect();
    Picture { width: w, height: h, pixels: (0..w * h).map(|i| Color32::from_gray(row[i % w])).collect() }
}

#[test]
fn peaking_paints_the_sharp_edges_only() {
    let Some(mut gpu) = gpu() else { return };
    let picture = half_sharp(256, 64);
    let focus = crate::focus::measure(&picture, crate::focus::region(crate::zoom::Shown::Whole), 0.0);
    let stats = Stats { generation: 1, haze: None, focus };
    let tools = Tools { peaking: Some([1.0, 0.0, 0.0]), ..Tools::default() };
    let out = gpu.process(&frame(&picture, tools, Some(&stats), None)).expect("runs");
    let red = |range: std::ops::Range<usize>| {
        out.pixels
            .chunks(256)
            .flat_map(|row| row[range.clone()].iter())
            .filter(|p| p.r() > 200 && p.g() < 80 && p.b() < 80)
            .count()
    };
    let (sharp, soft) = (red(4..124), red(132..252));
    assert!(sharp > 1000, "sharp half: {sharp}");
    assert!(soft < sharp / 20, "soft half: {soft}, sharp half: {sharp}");
    // Away from the edges the picture is as it was.
    assert_eq!(out.pixels[64 * 20 + 3], picture.pixels[64 * 20 + 3]);
}

/// A grey scene with a slightly noisy texture and a light square at `x`.
fn scene(x: usize, seed: u32) -> Picture {
    let (w, h) = (160, 96);
    let mut state = seed.wrapping_mul(2654435761).max(1);
    let pixels = (0..w * h)
        .map(|i| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            let (px, py) = (i % w, i / w);
            let base = 90 + ((px / 10 + py / 10) % 2) as u8 * 30 + (state % 5) as u8;
            if (x..x + 16).contains(&px) && (40..56).contains(&py) { Color32::from_gray(220) } else { Color32::from_gray(base) }
        })
        .collect();
    Picture { width: w, height: h, pixels }
}

fn motion(mode: crate::motion::Mode) -> Tools {
    Tools { motion: crate::motion::Settings { mode, ..Default::default() }, ..Tools::default() }
}

#[test]
fn motion_highlight_marks_what_moved_only() {
    let Some(mut gpu) = gpu() else { return };
    let tools = motion(crate::motion::Mode::Highlight);
    let start = Instant::now();
    let step = std::time::Duration::from_millis(33);
    // Two seconds of a still scene with its noise, then the square moves.
    for i in 0..60 {
        let picture = scene(20, i);
        let f = Frame { ts: start + step * i, ..frame(&picture, tools, None, None) };
        gpu.process(&f).expect("runs");
    }
    let moved = scene(90, 99);
    let out = gpu.process(&Frame { ts: start + step * 60, ..frame(&moved, tools, None, None) }).expect("runs");
    let yellow = |p: &Color32| p.r() > 150 && p.g() > 130 && p.b() < 90;
    let count = |xs: std::ops::Range<usize>, ys: std::ops::Range<usize>| {
        ys.flat_map(|y| xs.clone().map(move |x| (x, y))).filter(|&(x, y)| yellow(&out.pixels[y * 160 + x])).count()
    };
    // Where it is now and where it was both differ from the background.
    assert!(count(92..104, 42..54) > 100, "new place: {}", count(92..104, 42..54));
    assert!(count(22..34, 42..54) > 100, "old place: {}", count(22..34, 42..54));
    // The still, noisy rest is left alone.
    assert!(count(120..160, 0..30) < 20, "still part: {}", count(120..160, 0..30));
}

#[test]
fn motion_magnify_leaves_a_still_picture_alone_and_raises_a_slow_change() {
    let Some(mut gpu) = gpu() else { return };
    let tools = motion(crate::motion::Mode::Magnify);
    let start = Instant::now();
    let step = std::time::Duration::from_millis(33);
    let flat = |v: u8| Picture { width: 64, height: 64, pixels: vec![Color32::from_gray(v); 64 * 64] };
    let mut last = None;
    for i in 0..30 {
        let still = flat(120);
        last = gpu.process(&Frame { ts: start + step * i, ..frame(&still, tools, None, None) });
    }
    assert_eq!(last.expect("runs").pixels[32 * 64 + 32].r(), 120);
    // Then the brightness rises by 8 steps within a tenth of a second: the
    // band-pass sees it and the output moves by much more than 8.
    let mut out = None;
    for i in 30..33 {
        let brighter = flat(128);
        out = gpu.process(&Frame { ts: start + step * i, ..frame(&brighter, tools, None, None) });
    }
    let v = out.expect("runs").pixels[32 * 64 + 32].r();
    assert!(v > 140, "magnified to {v}");
}

/// The window knows the chain's output texture by its version, and a new
/// chain is made whenever a tool is turned on after all were off. If the new
/// chain's first texture had the old one's number, the window would go on
/// showing the old texture's last picture: a frozen frame.
#[test]
fn a_new_chain_never_reuses_an_old_chains_texture_version() {
    let (Some(mut one), Some(mut two)) = (gpu(), gpu()) else { return };
    let picture = half_sharp(64, 16);
    let tools = Tools { peaking: Some([1.0, 0.0, 0.0]), ..Tools::default() };
    one.process(&frame(&picture, tools, None, None)).expect("runs");
    two.process(&frame(&picture, tools, None, None)).expect("runs");
    assert_ne!(one.chain.version, two.chain.version);
}
