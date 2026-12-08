//! Runs a custom shader (`shader.rs`) on the GPU: the picture goes in as a
//! texture, the effect comes out as a texture of the same size.
//!
//! The window runs it on its own device and shows the result like any
//! picture. The stream's feed runs it on a device of its own (`Headless`),
//! which needs no window, so a minimised window does not stop the stream,
//! and reads the result back for the encoder.

use std::borrow::Cow;
use std::sync::Arc;
use std::time::Instant;

use crate::decode::Picture;
use crate::shader::{self, Compiled, Kind, Mouse};

/// A triangle that covers the whole target.
const VERTEX: &str = "
@vertex
fn vertex(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let p = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4f(p * 2.0 - 1.0, 0.0, 1.0);
}
";

/// Turns the picture upside down, for Shadertoy's bottom-up textures.
const FLIP: &str = "
@group(0) @binding(0) var picture: texture_2d<f32>;
@fragment
fn flip(@builtin(position) p: vec4f) -> @location(0) vec4f {
    let size = vec2i(textureDimensions(picture));
    return textureLoad(picture, vec2i(i32(p.x), size.y - 1 - i32(p.y)), 0);
}
";

/// What the shader reads: the picture's bytes as they are.
const INPUT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// What it writes: the values as they are, as egui 0.37 wants native
/// textures (it treats texture bytes as gamma-encoded and decodes nothing),
/// and as the encoder wants them back.
const OUTPUT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

struct Targets {
    width: u32,
    height: u32,
    input: wgpu::Texture,
    output: wgpu::Texture,
    output_view: wgpu::TextureView,
    flipped_view: Option<wgpu::TextureView>,
    bind: wgpu::BindGroup,
    flip_bind: Option<wgpu::BindGroup>,
}

struct Flip {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
}

pub struct Effect {
    kind: Kind,
    generation: u64,
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    flip: Option<Flip>,
    sampler: wgpu::Sampler,
    uniforms: wgpu::Buffer,
    targets: Option<Targets>,
    /// Counts up whenever the output texture is replaced (a new size).
    pub version: u64,
    frame: i32,
    last: Option<Instant>,
}

impl Effect {
    /// Builds the shader's pipeline. Errors come back as text instead of
    /// reaching the device's error handler.
    pub fn new(device: &wgpu::Device, compiled: &Compiled) -> Result<Effect, String> {
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let effect = Self::build(device, compiled);
        match pollster::block_on(scope.pop()) {
            Some(e) => Err(format!("{}: {e}", compiled.name)),
            None => Ok(effect),
        }
    }

    fn build(device: &wgpu::Device, compiled: &Compiled) -> Effect {
        let vertex = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("show-me vertex"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(VERTEX)),
        });
        let fragment = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("show-me effect"),
            source: wgpu::ShaderSource::Naga(Cow::Owned(compiled.module.clone())),
        });
        let texture_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("show-me effect"),
            entries: &[
                texture_entry(0),
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(64),
                    },
                    count: None,
                },
            ],
        });
        let pipeline = make_pipeline(device, &layout, &vertex, &fragment, compiled.kind.entry(), OUTPUT_FORMAT);
        let flip = (compiled.kind == Kind::Glsl).then(|| {
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("show-me flip"),
                source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(FLIP)),
            });
            let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("show-me flip"),
                entries: &[texture_entry(0)],
            });
            let pipeline = make_pipeline(device, &layout, &vertex, &module, "flip", INPUT_FORMAT);
            Flip { pipeline, layout }
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("show-me effect"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("show-me inputs"),
            size: 64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Effect {
            kind: compiled.kind,
            generation: compiled.generation,
            pipeline,
            layout,
            flip,
            sampler,
            uniforms,
            targets: None,
            version: 0,
            frame: 0,
            last: None,
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Runs the shader over `picture` (captured at `ts`) and returns the
    /// result. The work is submitted; the GPU does it in order with whatever
    /// is submitted after.
    pub fn run(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        picture: &Picture,
        ts: Instant,
        mouse: Mouse,
    ) -> &wgpu::Texture {
        let (width, height) = (picture.width as u32, picture.height as u32);
        if self.targets.as_ref().is_none_or(|t| t.width != width || t.height != height) {
            self.targets = Some(self.make_targets(device, width, height));
            self.version += 1;
        }
        let time = ts.saturating_duration_since(shader::epoch()).as_secs_f32();
        let delta = self.last.map_or(0.0, |last| ts.saturating_duration_since(last).as_secs_f32());
        self.last = Some(ts);
        let inputs = shader::uniforms(self.kind, width, height, mouse, time, delta, self.frame);
        self.frame = self.frame.wrapping_add(1);

        let targets = self.targets.as_ref().expect("made above");
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &targets.input,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(&picture.pixels),
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4 * width), rows_per_image: Some(height) },
            wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        );
        queue.write_buffer(&self.uniforms, 0, &inputs);
        let mut encoder =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("show-me effect") });
        if let (Some(flip), Some(view), Some(bind)) = (&self.flip, &targets.flipped_view, &targets.flip_bind) {
            draw(&mut encoder, view, &flip.pipeline, bind);
        }
        draw(&mut encoder, &targets.output_view, &self.pipeline, &targets.bind);
        queue.submit([encoder.finish()]);
        &targets.output
    }

    fn make_targets(&self, device: &wgpu::Device, width: u32, height: u32) -> Targets {
        let texture = |label, format, usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            })
        };
        let input = texture(
            "show-me picture",
            INPUT_FORMAT,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        );
        let output = texture(
            "show-me effect output",
            OUTPUT_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
        );
        let input_view = input.create_view(&Default::default());
        let output_view = output.create_view(&Default::default());
        let (flipped_view, flip_bind) = match &self.flip {
            Some(flip) => {
                let flipped = texture(
                    "show-me picture flipped",
                    INPUT_FORMAT,
                    wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                );
                let view = flipped.create_view(&Default::default());
                let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("show-me flip"),
                    layout: &flip.layout,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&input_view),
                    }],
                });
                (Some(view), Some(bind))
            }
            None => (None, None),
        };
        let channel0 = flipped_view.as_ref().unwrap_or(&input_view);
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("show-me effect"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(channel0) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                wgpu::BindGroupEntry { binding: 2, resource: self.uniforms.as_entire_binding() },
            ],
        });
        Targets { width, height, input, output, output_view, flipped_view, bind, flip_bind }
    }
}

fn make_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    vertex: &wgpu::ShaderModule,
    fragment: &wgpu::ShaderModule,
    entry: &str,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("show-me effect"),
        bind_group_layouts: &[Some(layout)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("show-me effect"),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: vertex,
            entry_point: Some("vertex"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: fragment,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn draw(
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    pipeline: &wgpu::RenderPipeline,
    bind: &wgpu::BindGroup,
) {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("show-me effect"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
        })],
        ..Default::default()
    });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, bind, &[]);
    pass.draw(0..3, 0..1);
}

/// A GPU device without a window, for the stream: runs the effect and reads
/// the result back as a picture.
pub struct Headless {
    device: wgpu::Device,
    queue: wgpu::Queue,
    effect: Option<Effect>,
    /// The generation that failed to build; not tried again.
    failed: Option<u64>,
    readback: Option<(wgpu::Buffer, u32, u32, u32)>,
}

impl Headless {
    pub fn new() -> Result<Headless, String> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
            .map_err(|e| format!("no GPU for the stream's effect: {e}"))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("show-me stream effect"),
            ..Default::default()
        }))
        .map_err(|e| format!("no GPU for the stream's effect: {e}"))?;
        log::info!("stream effect on {}", adapter.get_info().name);
        Ok(Headless { device, queue, effect: None, failed: None, readback: None })
    }

    /// The picture with the effect, or `None` when the shader cannot run
    /// here (it was reported the first time).
    pub fn process(&mut self, compiled: &Arc<Compiled>, picture: &Picture, ts: Instant, mouse: Mouse) -> Option<Picture> {
        if self.effect.as_ref().is_none_or(|e| e.generation() != compiled.generation) {
            if self.failed == Some(compiled.generation) {
                return None;
            }
            self.effect = None;
            match Effect::new(&self.device, compiled) {
                Ok(effect) => self.effect = Some(effect),
                Err(e) => {
                    log::warn!("stream effect: {e}");
                    self.failed = Some(compiled.generation);
                    return None;
                }
            }
        }
        let effect = self.effect.as_mut()?;
        let (width, height) = (picture.width as u32, picture.height as u32);
        let output = effect.run(&self.device, &self.queue, picture, ts, mouse);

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
                texture: output,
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
            log::warn!("stream effect: {e}");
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
        Some(Picture { width: picture.width, height: picture.height, pixels })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(name: &str, source: &str, picture: &Picture) -> Option<Picture> {
        let module = shader::compile(name, source).expect("compiles");
        let compiled = Arc::new(Compiled { name: name.into(), kind: Kind::of(name).unwrap(), module, generation: 1 });
        let Ok(mut gpu) = Headless::new() else {
            eprintln!("no GPU here: skipped");
            return None;
        };
        Some(gpu.process(&compiled, picture, Instant::now(), Mouse::default()).expect("runs"))
    }

    /// The bytes that come out are the values the shader wrote, and the
    /// picture's top row is the top row for WGSL and the bottom-up row 0 of
    /// GLSL's flipped input; nothing is gamma-converted on the way.
    #[test]
    fn the_effect_writes_the_values_as_given() {
        let (w, h) = (64usize, 4usize);
        let mut pixels = vec![egui::Color32::from_rgb(10, 20, 30); w * h];
        pixels[..w].fill(egui::Color32::from_rgb(200, 100, 50)); // top row
        let picture = Picture { width: w, height: h, pixels };

        let glsl = "void mainImage(out vec4 c, in vec2 p) {\n\
                    vec3 t = texture(iChannel0, p / iResolution.xy).rgb;\n\
                    c = p.y < 1.0 ? vec4(0.2, 0.4, 1.0, 1.0) : vec4(t, 1.0);\n}";
        let Some(out) = run("probe.glsl", glsl, &picture) else { return };
        // fragCoord.y < 1 is the bottom row on Shadertoy.
        assert_eq!(out.pixels[(h - 1) * w + 5], egui::Color32::from_rgb(51, 102, 255));
        // The top row is still the picture's top row.
        assert_eq!(out.pixels[5], egui::Color32::from_rgb(200, 100, 50));
        assert_eq!(out.pixels[w + 5], egui::Color32::from_rgb(10, 20, 30));

        let wgsl = "fn main_image(p: vec2f) -> vec4f {\n\
                    let t = textureSampleLevel(channel0, channel0_sampler, p / inputs.resolution.xy, 0.0).rgb;\n\
                    if (p.y < 1.0) { return vec4f(t, 1.0); }\n\
                    return vec4f(0.2, 0.4, 1.0, 1.0);\n}";
        let Some(out) = run("probe.wgsl", wgsl, &picture) else { return };
        assert_eq!(out.pixels[5], egui::Color32::from_rgb(200, 100, 50));
        assert_eq!(out.pixels[(h - 1) * w + 5], egui::Color32::from_rgb(51, 102, 255));
    }
}
