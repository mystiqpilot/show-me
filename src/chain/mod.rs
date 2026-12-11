//! The picture's GPU work for one output: the built-in tools (anti-haze
//! first, then motion; focus peaking last) and the user's shader, as passes in one command buffer. The window
//! runs a chain on its own device and shows the output; the stream's feed
//! runs one on a device of its own (`Headless`) and reads the result back.
//!
//! Each tool reads what the one before wrote; the last writes the output.

mod passes;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use crate::analysis::Stats;
use crate::config::Config;
use crate::decode::Picture;
use crate::effect::{Effect, INPUT_FORMAT, OUTPUT_FORMAT};
use crate::shader::{Compiled, Mouse};
use passes::{HazeGpu, MotionGpu, Pass, texture};

const PEAKING: &str = include_str!("peaking.wgsl");

/// Output textures are numbered across every chain, so a chain made after
/// another was dropped never repeats one of its numbers.
static TEXTURES: AtomicU64 = AtomicU64::new(0);

/// What the built-in tools are set to for a frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Tools {
    /// Anti-haze strength, 0 (off) to 1.
    pub haze: f32,
    /// Focus peaking in this colour.
    pub peaking: Option<[f32; 3]>,
    pub motion: crate::motion::Settings,
}

impl Tools {
    pub fn of(config: &Config) -> Tools {
        Tools {
            haze: config.haze.amount(),
            peaking: config.focus.on.then(|| config.focus.colour.rgb()),
            motion: config.motion,
        }
    }

    pub fn any(&self) -> bool {
        self.haze > 0.0 || self.peaking.is_some() || self.motion.mode != crate::motion::Mode::Off
    }
}

/// One picture and what to do with it.
pub struct Frame<'a> {
    pub picture: &'a Picture,
    pub ts: Instant,
    pub tools: Tools,
    pub stats: Option<&'a Stats>,
    pub shader: Option<&'a Arc<Compiled>>,
    pub mouse: Mouse,
}

/// The textures of one picture size.
struct Sized {
    size: (u32, u32),
    input: wgpu::Texture,
    input_view: wgpu::TextureView,
    work: [wgpu::TextureView; 2],
    output: wgpu::Texture,
    output_view: wgpu::TextureView,
}

#[derive(Clone, Copy, PartialEq)]
enum Stage {
    Haze,
    Motion,
    Shader,
    Peaking,
}

pub struct Chain {
    /// The format for in-between values that need more than 8 bits.
    float: wgpu::TextureFormat,
    sampler: wgpu::Sampler,
    sized: Option<Sized>,
    haze: Option<HazeGpu>,
    peaking: Option<Pass>,
    motion: Option<MotionGpu>,
    effect: Option<Effect>,
    /// The shader generation that failed to build; not tried again.
    effect_failed: Option<u64>,
    /// Why the user's shader cannot run here, to be told once.
    pub error: Option<String>,
    /// A number no other output texture had, in any chain: it changes
    /// whenever the output texture is replaced (a new size, a new chain).
    pub version: u64,
}

impl Chain {
    pub fn new(device: &wgpu::Device, adapter: &wgpu::Adapter) -> Chain {
        let half = adapter.get_texture_format_features(wgpu::TextureFormat::Rgba16Float);
        let float = if half.allowed_usages.contains(wgpu::TextureUsages::RENDER_ATTACHMENT) {
            wgpu::TextureFormat::Rgba16Float
        } else {
            log::info!("no 16-bit float targets on this GPU: tools work in 8 bits");
            wgpu::TextureFormat::Rgba8Unorm
        };
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("show-me tools"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        Chain { float, sampler, sized: None, haze: None, peaking: None, motion: None, effect: None, effect_failed: None, error: None, version: 0 }
    }

    /// Whether a frame with these settings needs the chain at all.
    pub fn wanted(tools: &Tools, shader: Option<&Arc<Compiled>>) -> bool {
        tools.any() || shader.is_some()
    }

    /// Runs the frame's passes and returns the output texture, or `None`
    /// when nothing is to be done yet (the picture is then shown as it is).
    pub fn run(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, frame: &Frame) -> Option<&wgpu::Texture> {
        let size = (frame.picture.width as u32, frame.picture.height as u32);
        let mut stages = Vec::new();
        let haze = frame.stats.and_then(|s| s.haze.as_ref()).filter(|h| {
            frame.tools.haze > 0.0 && (h.source.0 as u32, h.source.1 as u32) == size
        });
        if haze.is_some() {
            stages.push(Stage::Haze);
        }
        if frame.tools.motion.mode != crate::motion::Mode::Off {
            stages.push(Stage::Motion);
        }
        if let Some(shader) = frame.shader
            && self.effect_for(device, shader)
        {
            stages.push(Stage::Shader);
        }
        if frame.tools.peaking.is_some() {
            stages.push(Stage::Peaking);
        }
        if stages.is_empty() {
            return None;
        }

        if self.sized.as_ref().is_none_or(|s| s.size != size) {
            self.sized = Some(self.make_sized(device, size));
            self.version = TEXTURES.fetch_add(1, Ordering::Relaxed) + 1;
        }
        let sized = self.sized.as_ref().expect("made above");
        let (width, height) = size;
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &sized.input,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(&frame.picture.pixels),
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4 * width), rows_per_image: Some(height) },
            wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        );
        let input = sized.input_view.clone();
        let work = sized.work.clone();
        let output = sized.output_view.clone();

        let mut encoder =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("show-me tools") });
        let mut source = input.clone();
        for (i, stage) in stages.iter().enumerate() {
            let target = if i + 1 == stages.len() { output.clone() } else { work[i % 2].clone() };
            match stage {
                Stage::Haze => {
                    let stats = haze.expect("checked above");
                    let generation = frame.stats.map_or(0, |s| s.generation);
                    let float = self.float;
                    let gpu = self.haze.get_or_insert_with(|| HazeGpu::new(device, float));
                    gpu.encode(device, queue, &mut encoder, &self.sampler, stats, generation, &source, &target, size);
                }
                Stage::Motion => {
                    let float = self.float;
                    let gpu = self.motion.get_or_insert_with(|| MotionGpu::new(device, float));
                    gpu.encode(device, queue, &mut encoder, &self.sampler, frame.tools.motion, frame.ts, &source, &target, size);
                }
                Stage::Shader => {
                    let effect = self.effect.as_mut().expect("built above");
                    effect.encode(device, queue, &mut encoder, &source, &target, size, frame.ts, frame.mouse);
                }
                Stage::Peaking => {
                    let colour = frame.tools.peaking.expect("checked above");
                    // Until the first measurement, a middling edge.
                    let threshold = frame
                        .stats
                        .and_then(|s| s.focus.as_ref())
                        .filter(|f| (f.source.0 as u32, f.source.1 as u32) == size)
                        .map_or(0.15, |f| f.threshold);
                    let pass = self.peaking.get_or_insert_with(|| Pass::new(device, PEAKING, "peaking", 2, OUTPUT_FORMAT));
                    let values = [[colour[0], colour[1], colour[2], threshold], [0.0, 0.0, width as f32, height as f32]];
                    pass.draw(device, queue, &mut encoder, &self.sampler, &target, &[&source, &input], &values);
                }
            }
            source = target;
        }
        queue.submit([encoder.finish()]);
        Some(&self.sized.as_ref().expect("made above").output)
    }

    /// Builds the user's shader for this device if it is new. False when it
    /// cannot run here.
    fn effect_for(&mut self, device: &wgpu::Device, shader: &Arc<Compiled>) -> bool {
        if self.effect.as_ref().is_some_and(|e| e.generation() == shader.generation) {
            return true;
        }
        self.effect = None;
        if self.effect_failed == Some(shader.generation) {
            return false;
        }
        match Effect::new(device, shader) {
            Ok(effect) => {
                self.effect = Some(effect);
                true
            }
            Err(e) => {
                log::warn!("shader: {e}");
                self.effect_failed = Some(shader.generation);
                self.error = Some(e);
                false
            }
        }
    }

    fn make_sized(&self, device: &wgpu::Device, size: (u32, u32)) -> Sized {
        use wgpu::TextureUsages as U;
        let (input, input_view) = texture(device, "show-me picture", size, INPUT_FORMAT, U::TEXTURE_BINDING | U::COPY_DST);
        let step = U::RENDER_ATTACHMENT | U::TEXTURE_BINDING;
        let work = [
            texture(device, "show-me step a", size, OUTPUT_FORMAT, step).1,
            texture(device, "show-me step b", size, OUTPUT_FORMAT, step).1,
        ];
        let (output, output_view) = texture(device, "show-me tools output", size, OUTPUT_FORMAT, step | U::COPY_SRC);
        Sized { size, input, input_view, work, output, output_view }
    }
}

/// A GPU device without a window, for the stream: runs a chain and reads
/// the result back as a picture.
pub struct Headless {
    device: wgpu::Device,
    queue: wgpu::Queue,
    chain: Chain,
    readback: Option<(wgpu::Buffer, u32, u32, u32)>,
}

impl Headless {
    pub fn new() -> Result<Headless, String> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
            .map_err(|e| format!("no GPU for the stream's effects: {e}"))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("show-me stream effects"),
            ..Default::default()
        }))
        .map_err(|e| format!("no GPU for the stream's effects: {e}"))?;
        log::info!("stream effects on {}", adapter.get_info().name);
        let chain = Chain::new(&device, &adapter);
        Ok(Headless { device, queue, chain, readback: None })
    }

    /// The picture through the chain, or `None` when there is nothing to do
    /// or it cannot run here.
    pub fn process(&mut self, frame: &Frame) -> Option<Picture> {
        if let Some(e) = self.chain.error.take() {
            log::warn!("stream effect: {e}");
        }
        let (width, height) = (frame.picture.width as u32, frame.picture.height as u32);
        let output = self.chain.run(&self.device, &self.queue, frame)?.clone();

        // Rows of a buffer copy are padded to 256 bytes.
        let row = (4 * width).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        if self.readback.as_ref().is_none_or(|r| (r.1, r.2) != (width, height)) {
            let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("show-me readback"),
                size: row as u64 * height as u64,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            self.readback = Some((buffer, width, height, row));
        }
        let (buffer, _, _, row) = self.readback.as_ref()?;
        let mut encoder =
            self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("show-me readback") });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &output,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(*row), rows_per_image: Some(height) },
            },
            wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        );
        self.queue.submit([encoder.finish()]);
        let (tx, rx) = std::sync::mpsc::channel();
        buffer.map_async(wgpu::MapMode::Read, .., move |result| {
            let _ = tx.send(result);
        });
        if let Err(e) = self.device.poll(wgpu::PollType::wait_indefinitely()) {
            log::warn!("stream effects: {e}");
            return None;
        }
        rx.recv().ok()?.ok()?;
        let mut pixels = Vec::with_capacity(width as usize * height as usize);
        {
            let data = buffer.get_mapped_range(..).ok()?;
            for y in 0..height as usize {
                let start = y * *row as usize;
                let line: &[egui::Color32] = bytemuck::cast_slice(&data[start..start + 4 * width as usize]);
                pixels.extend_from_slice(line);
            }
        }
        buffer.unmap();
        Some(Picture { width: frame.picture.width, height: frame.picture.height, pixels })
    }
}

#[cfg(test)]
pub(crate) mod tests;
