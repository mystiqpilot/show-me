//! Runs a custom shader (`shader.rs`) on the GPU: the picture goes in as a
//! texture, the effect comes out as a texture of the same size.
//!
//! It is one stage of the picture chain (`chain.rs`), which runs on the
//! window's device and on the stream's own.

use std::borrow::Cow;
use std::time::Instant;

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
pub(crate) const INPUT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// What it writes: the values as they are, as egui 0.37 wants native
/// textures (it treats texture bytes as gamma-encoded and decodes nothing),
/// and as the encoder wants them back.
pub(crate) const OUTPUT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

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
    /// The upside-down copy of the input for GLSL, by size.
    flipped: Option<(u32, u32, wgpu::TextureView)>,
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
            flipped: None,
            frame: 0,
            last: None,
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Adds the shader's passes to `encoder`: it reads `input` (the picture
    /// so far, `width` x `height`, captured at `ts`) and writes `target`.
    #[allow(clippy::too_many_arguments)]
    pub fn encode(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        input: &wgpu::TextureView,
        target: &wgpu::TextureView,
        (width, height): (u32, u32),
        ts: Instant,
        mouse: Mouse,
    ) {
        let time = ts.saturating_duration_since(shader::epoch()).as_secs_f32();
        let delta = self.last.map_or(0.0, |last| ts.saturating_duration_since(last).as_secs_f32());
        self.last = Some(ts);
        let inputs = shader::uniforms(self.kind, width, height, mouse, time, delta, self.frame);
        self.frame = self.frame.wrapping_add(1);
        queue.write_buffer(&self.uniforms, 0, &inputs);

        let mut channel0 = input.clone();
        if let Some(flip) = &self.flip {
            if self.flipped.as_ref().is_none_or(|f| (f.0, f.1) != (width, height)) {
                let texture = device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("show-me picture flipped"),
                    size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: INPUT_FORMAT,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                });
                self.flipped = Some((width, height, texture.create_view(&Default::default())));
            }
            let view = self.flipped.as_ref().expect("made above").2.clone();
            let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("show-me flip"),
                layout: &flip.layout,
                entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(input) }],
            });
            draw(encoder, &view, &flip.pipeline, &bind);
            channel0 = view;
        }
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("show-me effect"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&channel0) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                wgpu::BindGroupEntry { binding: 2, resource: self.uniforms.as_entire_binding() },
            ],
        });
        draw(encoder, target, &self.pipeline, &bind);
    }
}

pub(crate) fn make_pipeline(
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

pub(crate) fn draw(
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
