//! Custom picture effects: fragment shaders from the `shaders` folder next to
//! the settings file, run on the GPU for the window and for the stream.
//!
//! Two kinds of file:
//!
//! - `.glsl`: a single-pass Shadertoy "Image" shader. `mainImage(out vec4
//!   fragColor, in vec2 fragCoord)` with `iChannel0` (the camera), `iResolution`,
//!   `iTime`, `iTimeDelta`, `iFrame`, `iFrameRate`, `iMouse` and `iDate`, and
//!   Shadertoy's conventions: `fragCoord` from the bottom left, the picture
//!   upright when sampled at `fragCoord / iResolution.xy`.
//! - `.wgsl`: `fn main_image(frag_coord: vec2f) -> vec4f` with `channel0`,
//!   `channel0_sampler` and `inputs` (the same values), wgpu's conventions:
//!   coordinates from the top left.
//!
//! Both are compiled here on the CPU, so a mistake comes back as a message
//! with its line number instead of reaching the GPU.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Instant;

use chrono::{Datelike, Timelike};

use crate::look::Palette;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Glsl,
    Wgsl,
}

impl Kind {
    pub fn of(name: &str) -> Option<Kind> {
        let ext = Path::new(name).extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "glsl" | "frag" => Some(Kind::Glsl),
            "wgsl" => Some(Kind::Wgsl),
            _ => None,
        }
    }

    /// The entry point of the wrapped fragment shader.
    pub fn entry(self) -> &'static str {
        match self {
            Kind::Glsl => "main",
            Kind::Wgsl => "show_me_fragment",
        }
    }
}

/// A shader that compiled, ready for any GPU device.
pub struct Compiled {
    pub name: String,
    pub kind: Kind,
    pub module: naga::Module,
    /// Changes with every new compile, so GPU users know to rebuild.
    pub generation: u64,
}

/// The pointer for `iMouse`, in picture pixels from the top left.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Mouse {
    pub x: f32,
    pub y: f32,
    pub click_x: f32,
    pub click_y: f32,
    pub down: bool,
}

/// The folder users put shaders in: `shaders` beside the settings file.
pub fn dir() -> Option<PathBuf> {
    Some(crate::config::Config::path()?.parent()?.join("shaders"))
}

/// The shader files in `dir`, sorted by name.
pub fn list(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| Kind::of(n).is_some())
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    names
}

/// Creates the folder with the examples, the first time only: a user's own
/// changes and deletions stay as they are.
pub fn install_examples(dir: &Path) {
    if dir.exists() {
        return;
    }
    if let Err(e) = std::fs::create_dir_all(dir) {
        log::warn!("cannot create {}: {e}", dir.display());
        return;
    }
    for (name, text) in examples() {
        if let Err(e) = std::fs::write(dir.join(&name), text) {
            log::warn!("cannot write {name}: {e}");
        }
    }
}

/// Compiles a shader file's text. The error names the line in the user's
/// file.
pub fn compile(name: &str, source: &str) -> Result<naga::Module, String> {
    let kind = Kind::of(name).ok_or_else(|| format!("{name}: not a .glsl or .wgsl file"))?;
    let (full, prelude_lines) = wrap(kind, source);
    let line = |loc: Option<naga::SourceLocation>| {
        loc.map(|l| l.line_number as i64 - prelude_lines as i64)
            .filter(|&n| n >= 1)
            .map_or(String::new(), |n| format!(", line {n}"))
    };
    let module = match kind {
        Kind::Glsl => {
            let options = naga::front::glsl::Options::from(naga::ShaderStage::Fragment);
            naga::front::glsl::Frontend::default().parse(&options, &full).map_err(|errors| {
                let first = errors.errors.first();
                let at = line(first.and_then(|e| e.location(&full)));
                let what = first.map_or("cannot compile".to_owned(), |e| e.kind.to_string());
                format!("{name}{at}: {what}")
            })?
        }
        Kind::Wgsl => naga::front::wgsl::parse_str(&full).map_err(|e| {
            let at = line(e.location(&full));
            format!("{name}{at}: {}", e.message())
        })?,
    };
    let mut validator =
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::default());
    validator.validate(&module).map_err(|e| {
        let at = line(e.location(&full));
        let mut what = e.as_inner().to_string();
        let mut cause = std::error::Error::source(e.as_inner());
        while let Some(c) = cause {
            what = format!("{what}: {c}");
            cause = c.source();
        }
        format!("{name}{at}: {what}")
    })?;
    if !module.entry_points.iter().any(|e| e.name == kind.entry()) {
        return Err(format!("{name}: no {} found", match kind {
            Kind::Glsl => "mainImage",
            Kind::Wgsl => "main_image",
        }));
    }
    Ok(module)
}

const GLSL_PRELUDE: &str = "#version 450
layout(set = 0, binding = 0) uniform texture2D show_me_channel0;
layout(set = 0, binding = 1) uniform sampler show_me_sampler;
layout(set = 0, binding = 2) uniform ShowMeInputs {
    vec4 show_me_resolution;
    vec4 iMouse;
    vec4 iDate;
    float iTime;
    float iTimeDelta;
    float iFrameRate;
    int iFrame;
};
layout(location = 0) out vec4 show_me_color;
#define iResolution (show_me_resolution.xyz)
#define iChannel0 sampler2D(show_me_channel0, show_me_sampler)
";

const GLSL_EPILOGUE: &str = "
void main() {
    vec4 color = vec4(0.0, 0.0, 0.0, 1.0);
    mainImage(color, vec2(gl_FragCoord.x, show_me_resolution.y - gl_FragCoord.y));
    show_me_color = vec4(clamp(color.rgb, 0.0, 1.0), 1.0);
}
";

const WGSL_PRELUDE: &str = "struct Inputs {
    resolution: vec4f,
    mouse: vec4f,
    date: vec4f,
    time: f32,
    time_delta: f32,
    frame_rate: f32,
    frame: i32,
}
@group(0) @binding(0) var channel0: texture_2d<f32>;
@group(0) @binding(1) var channel0_sampler: sampler;
@group(0) @binding(2) var<uniform> inputs: Inputs;
";

const WGSL_EPILOGUE: &str = "
@fragment
fn show_me_fragment(@builtin(position) position: vec4f) -> @location(0) vec4f {
    return vec4f(clamp(main_image(position.xy).rgb, vec3f(0.0), vec3f(1.0)), 1.0);
}
";

/// The user's text between our declarations and our entry point. The
/// target stores the values as written (no sRGB step), so the bytes that
/// come out are the values the shader wrote, as on Shadertoy.
fn wrap(kind: Kind, source: &str) -> (String, usize) {
    let (prelude, epilogue) = match kind {
        Kind::Glsl => (GLSL_PRELUDE, GLSL_EPILOGUE),
        Kind::Wgsl => (WGSL_PRELUDE, WGSL_EPILOGUE),
    };
    // Shadertoy adds these itself; GLSL 4.50 would refuse a second #version.
    let source: String = source
        .lines()
        .map(|l| if l.trim_start().starts_with("#version") { "" } else { l })
        .collect::<Vec<_>>()
        .join("\n");
    (format!("{prelude}{source}\n{epilogue}"), prelude.lines().count())
}

/// One time base for every shader, so the window and the stream agree.
pub fn epoch() -> Instant {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    *EPOCH.get_or_init(Instant::now)
}

/// The shader's inputs as the GPU reads them (64 bytes, std140).
pub fn uniforms(kind: Kind, width: u32, height: u32, mouse: Mouse, time: f32, delta: f32, frame: i32) -> [u8; 64] {
    let (w, h) = (width as f32, height as f32);
    // Shadertoy counts from the bottom; zw are negative once released.
    let flip = |y: f32| if kind == Kind::Glsl { h - y } else { y };
    let sign = if mouse.down { 1.0 } else { -1.0 };
    let now = chrono::Local::now();
    let seconds = now.num_seconds_from_midnight() as f32 + now.timestamp_subsec_millis() as f32 / 1000.0;
    let floats: [f32; 15] = [
        w,
        h,
        1.0,
        0.0,
        mouse.x,
        flip(mouse.y),
        sign * mouse.click_x,
        sign * flip(mouse.click_y),
        now.year() as f32,
        now.month0() as f32,
        now.day() as f32,
        seconds,
        time,
        delta,
        if delta > 0.0 { 1.0 / delta } else { 0.0 },
    ];
    let mut out = [0u8; 64];
    for (i, f) in floats.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&f.to_le_bytes());
    }
    out[60..64].copy_from_slice(&frame.to_le_bytes());
    out
}

/// The files a new shaders folder starts with: the built-in palettes and
/// brightness/contrast as shaders to start from, one WGSL example and a
/// short guide.
pub fn examples() -> Vec<(String, String)> {
    let mut files = vec![("README.txt".to_owned(), README.to_owned())];
    files.push(("brightness-contrast.glsl".to_owned(), BRIGHTNESS_CONTRAST.to_owned()));
    for palette in Palette::ALL.into_iter().filter(|&p| p != Palette::Off) {
        let slug = palette.label().to_lowercase().replace(' ', "-");
        files.push((format!("thermal-{slug}.glsl"), thermal_glsl(palette)));
    }
    files.push(("thermal-ironbow.wgsl".to_owned(), thermal_wgsl(Palette::Ironbow)));
    files
}

const README: &str = "Show Me shaders
===============

Picture effects for the window and the stream. Pick one in the menu under
Picture > Shader. A file is reloaded as soon as it is saved; if it does not
compile, a message names the line and the picture is shown without it.
Recordings always keep the camera's own picture.

.glsl files are Shadertoy \"Image\" shaders with one pass:

    void mainImage(out vec4 fragColor, in vec2 fragCoord)

  iChannel0           the camera picture (after brightness, contrast, palette)
  iResolution         picture size in pixels
  iTime, iTimeDelta   seconds, as on Shadertoy
  iFrame, iFrameRate
  iMouse              pointer in pixels while the left button is held
  iDate               year, month (0-11), day, seconds since midnight

  fragCoord counts from the bottom left, as on Shadertoy. Shaders that need
  more channels, buffers, keyboard or sound do not run.

.wgsl files are WGSL with this function:

    fn main_image(frag_coord: vec2f) -> vec4f

  channel0, channel0_sampler   the camera picture and a linear sampler
  inputs.resolution, inputs.time, inputs.time_delta, inputs.frame,
  inputs.frame_rate, inputs.mouse, inputs.date   the same values as above

  frag_coord counts from the top left, as everywhere in wgpu.

The colour you return is the colour shown: no gamma to take care of.
The thermal-*.glsl files do what the built-in palettes do; copy one to
start your own. Shaders copied from Shadertoy keep their authors' licence.
";

const BRIGHTNESS_CONTRAST: &str = "// Brightness and contrast as the Picture dialog does them, as a shader to
// start from. Both go from -100 to 100; 0 leaves the picture as it is.
#define BRIGHTNESS 0.0
#define CONTRAST 0.0

vec3 levels(vec3 v) {
    float c = CONTRAST / 100.0;
    float gain = c >= 0.0 ? 1.0 + 2.0 * c : 1.0 + c;
    return clamp((v - 0.5) * gain + 0.5 + BRIGHTNESS / 100.0, 0.0, 1.0);
}

void mainImage(out vec4 fragColor, in vec2 fragCoord) {
    vec2 uv = fragCoord / iResolution.xy;
    fragColor = vec4(levels(texture(iChannel0, uv).rgb), 1.0);
}
";

fn rgb(c: [u8; 3]) -> String {
    format!("{:.3}, {:.3}, {:.3}", c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0)
}

/// The palette's colour stops as a chain of blends, coldest first.
fn steps(palette: Palette, vec: &str, ret: &str) -> String {
    let stops = palette.stops();
    let mut out = String::new();
    for pair in stops.windows(2) {
        let ((t0, c0), (t1, c1)) = (pair[0], pair[1]);
        out.push_str(&format!(
            "    if (t <= {t1:.2}) {{ {ret} mix({vec}({}), {vec}({}), (t - {t0:.2}) / {:.2}); }}\n",
            rgb(c0),
            rgb(c1),
            t1 - t0
        ));
    }
    out.push_str(&format!("    {ret} {vec}({});\n", rgb(stops[stops.len() - 1].1)));
    out
}

fn thermal_glsl(palette: Palette) -> String {
    format!(
        "// {label}: one of the thermal palettes built into Show Me, as a shader to
// start from. The picture becomes grey levels (cold = dark, hot = bright),
// then colours from the palette. Brightness and contrast: -100 to 100.
#define BRIGHTNESS 0.0
#define CONTRAST 0.0

vec3 palette(float t) {{
{steps}}}

void mainImage(out vec4 fragColor, in vec2 fragCoord) {{
    vec2 uv = fragCoord / iResolution.xy;
    float level = dot(texture(iChannel0, uv).rgb, vec3(0.299, 0.587, 0.114));
    float c = CONTRAST / 100.0;
    float gain = c >= 0.0 ? 1.0 + 2.0 * c : 1.0 + c;
    level = clamp((level - 0.5) * gain + 0.5 + BRIGHTNESS / 100.0, 0.0, 1.0);
    fragColor = vec4(palette(level), 1.0);
}}
",
        label = palette.label(),
        steps = steps(palette, "vec3", "return"),
    )
}

fn thermal_wgsl(palette: Palette) -> String {
    format!(
        "// {label} in WGSL: the same as thermal-{slug}.glsl, to show how a WGSL
// shader looks. Brightness and contrast: -100 to 100.
const BRIGHTNESS: f32 = 0.0;
const CONTRAST: f32 = 0.0;

fn palette(t: f32) -> vec3f {{
{steps}}}

fn main_image(frag_coord: vec2f) -> vec4f {{
    let uv = frag_coord / inputs.resolution.xy;
    let picture = textureSample(channel0, channel0_sampler, uv).rgb;
    var level = dot(picture, vec3f(0.299, 0.587, 0.114));
    let c = CONTRAST / 100.0;
    let gain = select(1.0 + c, 1.0 + 2.0 * c, c >= 0.0);
    level = clamp((level - 0.5) * gain + 0.5 + BRIGHTNESS / 100.0, 0.0, 1.0);
    return vec4f(palette(level), 1.0);
}}
",
        label = palette.label(),
        slug = palette.label().to_lowercase().replace(' ', "-"),
        steps = steps(palette, "vec3f", "return"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_example_compiles() {
        for (name, text) in examples() {
            if Kind::of(&name).is_some() {
                compile(&name, &text).unwrap_or_else(|e| panic!("{e}\n{text}"));
            }
        }
    }

    #[test]
    fn shadertoy_style_code_compiles() {
        // The usual parts of a Shadertoy post-processing shader.
        let text = "#define WARM vec4(1.0, 0.6, 0.0, 1.0)
#define COLD vec4(0.0, 0.1, 0.8, 1.0)
void mainImage( out vec4 fragColor, in vec2 fragCoord )
{
    vec2 uv = fragCoord.xy / iResolution.xy;
    vec4 c = texture(iChannel0, uv);
    float y = 0.299 * c.r + 0.587 * c.g + 0.114 * c.b;
    float edge = (length(iMouse.xy) < 1e-2) ? 0.5 : iMouse.x / iResolution.x;
    fragColor = (y < edge) ? mix(COLD, WARM, y / edge) : WARM;
    fragColor.rgb *= 0.5 + 0.5 * pow(16.0 * uv.x * uv.y * (1.0 - uv.x) * (1.0 - uv.y), 0.2);
    fragColor.rgb += 0.02 * sin(iTime + float(iFrame)) * iDate.w * 0.0;
}
";
        compile("look.glsl", text).unwrap();
    }

    #[test]
    fn mistakes_name_the_line_in_the_users_file() {
        let glsl = "void mainImage(out vec4 fragColor, in vec2 fragCoord) {\n    fragColor = nothing;\n}\n";
        let e = compile("bad.glsl", glsl).unwrap_err();
        assert!(e.starts_with("bad.glsl, line 2:"), "{e}");
        let wgsl = "fn main_image(frag_coord: vec2f) -> vec4f {\n    return vec4f(1.0);\n    let x = ;\n}\n";
        let e = compile("bad.wgsl", wgsl).unwrap_err();
        assert!(e.starts_with("bad.wgsl, line 3:"), "{e}");
        let e = compile("empty.glsl", "float f(float x) { return x; }\n").unwrap_err();
        assert!(e.contains("empty.glsl"), "{e}");
        assert!(compile("notes.txt", "").is_err());
    }

    #[test]
    fn inputs_follow_each_kinds_conventions() {
        let mouse = Mouse { x: 10.0, y: 20.0, click_x: 5.0, click_y: 6.0, down: false };
        let f = |b: &[u8; 64], i: usize| f32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap());
        let glsl = uniforms(Kind::Glsl, 640, 480, mouse, 1.5, 0.04, 7);
        assert_eq!((f(&glsl, 0), f(&glsl, 1)), (640.0, 480.0));
        assert_eq!((f(&glsl, 4), f(&glsl, 5)), (10.0, 460.0));
        assert_eq!((f(&glsl, 6), f(&glsl, 7)), (-5.0, -474.0));
        assert_eq!(f(&glsl, 12), 1.5);
        assert_eq!(i32::from_le_bytes(glsl[60..64].try_into().unwrap()), 7);
        let wgsl = uniforms(Kind::Wgsl, 640, 480, Mouse { down: true, ..mouse }, 1.5, 0.04, 7);
        assert_eq!((f(&wgsl, 5), f(&wgsl, 6)), (20.0, 5.0));
    }

    #[test]
    fn only_shader_files_are_listed() {
        let dir = std::env::temp_dir().join(format!("showme-shaders-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        install_examples(&dir);
        std::fs::write(dir.join("Zebra.WGSL"), "").unwrap();
        let names = list(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(names.contains(&"thermal-ironbow.glsl".to_owned()));
        assert!(!names.iter().any(|n| n.ends_with(".txt")));
        assert_eq!(names.last().unwrap(), "Zebra.WGSL");
        assert_eq!(names.len(), examples().len());
    }
}
