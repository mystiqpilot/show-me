//! The built-in passes: full-picture draws with up to four textures, a
//! sampler and eight vec4 uniforms (`common.wgsl`), and the tools' GPU state.

use std::borrow::Cow;
use std::time::Instant;

use crate::effect::{draw, make_pipeline};
use crate::{haze, motion};

const COMMON: &str = include_str!("common.wgsl");
const HAZE: &str = include_str!("haze.wgsl");

pub fn texture(
    device: &wgpu::Device,
    label: &str,
    (width, height): (u32, u32),
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width: width.max(1), height: height.max(1), depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    (texture, view)
}

/// One full-picture draw of a fragment entry point. Every pass has its own
/// uniform buffer: values written to a queue land before the whole command
/// buffer runs, so two draws cannot share one.
pub struct Pass {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    uniforms: wgpu::Buffer,
    textures: u32,
}

impl Pass {
    pub fn new(device: &wgpu::Device, source: &str, entry: &str, textures: u32, format: wgpu::TextureFormat) -> Pass {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(entry),
            source: wgpu::ShaderSource::Wgsl(Cow::Owned(format!("{COMMON}\n{source}"))),
        });
        let mut entries = vec![
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(128),
                },
                count: None,
            },
        ];
        for i in 0..textures {
            entries.push(wgpu::BindGroupLayoutEntry {
                binding: 2 + i,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            });
        }
        let layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some(entry), entries: &entries });
        let pipeline = make_pipeline(device, &layout, &module, &module, entry, format);
        let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(entry),
            size: 128,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Pass { pipeline, layout, uniforms, textures }
    }

    /// Draws into `target`, reading `inputs` as `t0`, `t1`... and `values`
    /// as `u.v[0]`, `u.v[1]`...
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        sampler: &wgpu::Sampler,
        target: &wgpu::TextureView,
        inputs: &[&wgpu::TextureView],
        values: &[[f32; 4]],
    ) {
        debug_assert_eq!(inputs.len() as u32, self.textures);
        let mut data = [[0.0f32; 4]; 8];
        data[..values.len()].copy_from_slice(values);
        queue.write_buffer(&self.uniforms, 0, bytemuck::cast_slice(&data));
        let mut entries = vec![
            wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::Sampler(sampler) },
            wgpu::BindGroupEntry { binding: 1, resource: self.uniforms.as_entire_binding() },
        ];
        for (i, view) in inputs.iter().enumerate() {
            entries.push(wgpu::BindGroupEntry { binding: 2 + i as u32, resource: wgpu::BindingResource::TextureView(view) });
        }
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &self.layout, entries: &entries });
        draw(encoder, target, &self.pipeline, &bind);
    }
}

fn halves(values: impl IntoIterator<Item = f32>) -> Vec<u8> {
    values.into_iter().flat_map(|v| half::f16::from_f32(v).to_bits().to_le_bytes()).collect()
}

fn upload(queue: &wgpu::Queue, texture: &wgpu::Texture, data: &[u8], (width, height): (u32, u32), bytes: u32) {
    queue.write_texture(
        wgpu::TexelCopyTextureInfo { texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
        data,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(bytes * width), rows_per_image: Some(height) },
        wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
    );
}

/// Anti-haze on the GPU: the statistics as textures, a quarter-size blurred
/// brightness, and the final pass.
pub struct HazeGpu {
    down: Pass,
    across: Pass,
    downwards: Pass,
    apply: Pass,
    float: wgpu::TextureFormat,
    /// Coefficients and curves, with the statistics generation they hold.
    coeff: Option<((u32, u32), wgpu::Texture, wgpu::TextureView)>,
    curves: (wgpu::Texture, wgpu::TextureView),
    uploaded: Option<u64>,
    quarter: Option<((u32, u32), [wgpu::TextureView; 3])>,
}

impl HazeGpu {
    pub fn new(device: &wgpu::Device, float: wgpu::TextureFormat) -> HazeGpu {
        let rows = (haze::TILES * haze::TILES) as u32;
        let curves = texture(
            device,
            "show-me haze curves",
            (haze::BINS as u32, rows),
            wgpu::TextureFormat::R16Float,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        );
        HazeGpu {
            down: Pass::new(device, HAZE, "down", 2, float),
            across: Pass::new(device, HAZE, "blur", 1, float),
            downwards: Pass::new(device, HAZE, "blur", 1, float),
            apply: Pass::new(device, HAZE, "apply", 4, crate::effect::OUTPUT_FORMAT),
            float,
            coeff: None,
            curves,
            uploaded: None,
            quarter: None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn encode(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        sampler: &wgpu::Sampler,
        stats: &haze::Stats,
        generation: u64,
        source: &wgpu::TextureView,
        target: &wgpu::TextureView,
        size: (u32, u32),
    ) {
        let small = (stats.width as u32, stats.height as u32);
        if self.coeff.as_ref().is_none_or(|c| c.0 != small) {
            let (t, v) = texture(
                device,
                "show-me haze coefficients",
                small,
                wgpu::TextureFormat::Rgba16Float,
                wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            );
            self.coeff = Some((small, t, v));
            self.uploaded = None;
        }
        if self.uploaded != Some(generation) {
            let coeff = self.coeff.as_ref().expect("made above");
            let data = halves(stats.coeff.iter().flat_map(|[a, b]| [*a, *b, 0.0, 1.0]));
            upload(queue, &coeff.1, &data, small, 8);
            let rows = (haze::TILES * haze::TILES) as u32;
            upload(queue, &self.curves.0, &halves(stats.curves.iter().copied()), (haze::BINS as u32, rows), 2);
            self.uploaded = Some(generation);
        }
        let quarter = (size.0.div_ceil(4), size.1.div_ceil(4));
        if self.quarter.as_ref().is_none_or(|q| q.0 != quarter) {
            let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
            let make = |label| texture(device, label, quarter, self.float, usage).1;
            self.quarter = Some((quarter, [make("show-me haze quarter a"), make("show-me haze quarter b"), make("show-me haze base")]));
        }
        let [qa, qb, base] = &self.quarter.as_ref().expect("made above").1;
        let coeff = &self.coeff.as_ref().expect("made above").2;
        let air = [stats.air[0], stats.air[1], stats.air[2], haze::MIN_TRANSMISSION];
        let texel = [1.0 / size.0 as f32, 1.0 / size.1 as f32];
        let q = [quarter.0 as f32, quarter.1 as f32];
        let tools = [stats.amount, stats.noise, haze::TILES as f32, 0.0];

        self.down.draw(device, queue, encoder, sampler, qa, &[source, coeff], &[air, [texel[0], texel[1], q[0], q[1]], tools]);
        let sigma = 2.0;
        let blur = |dx: f32, dy: f32| [dx, dy, sigma, 0.0];
        let at = [0.0, 0.0, q[0], q[1]];
        self.across.draw(device, queue, encoder, sampler, qb, &[qa], &[air, at, tools, blur(1.0 / q[0], 0.0)]);
        self.downwards.draw(device, queue, encoder, sampler, base, &[qb], &[air, at, tools, blur(0.0, 1.0 / q[1])]);
        let full = [texel[0], texel[1], size.0 as f32, size.1 as f32];
        self.apply.draw(device, queue, encoder, sampler, target, &[source, coeff, base, &self.curves.1], &[air, full, tools]);
    }
}

const MOTION: &str = include_str!("motion.wgsl");

/// Motion's state between frames: two textures of a smaller size, one
/// read and the other written each frame.
pub struct MotionGpu {
    update: Pass,
    show: Pass,
    float: wgpu::TextureFormat,
    state: Option<MotionState>,
}

struct MotionState {
    /// Picture size and mode the state belongs to.
    key: ((u32, u32), motion::Mode),
    views: [wgpu::TextureView; 2],
    small: (u32, u32),
    newest: usize,
    last: Instant,
}

impl MotionGpu {
    pub fn new(device: &wgpu::Device, float: wgpu::TextureFormat) -> MotionGpu {
        MotionGpu {
            update: Pass::new(device, MOTION, "update", 2, float),
            show: Pass::new(device, MOTION, "show", 2, crate::effect::OUTPUT_FORMAT),
            float,
            state: None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn encode(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        sampler: &wgpu::Sampler,
        settings: motion::Settings,
        ts: Instant,
        source: &wgpu::TextureView,
        target: &wgpu::TextureView,
        size: (u32, u32),
    ) {
        let magnify = settings.mode == motion::Mode::Magnify;
        let block = if magnify { 4 } else { 2 };
        let key = (size, settings.mode);
        let mut fresh = self.state.as_ref().is_none_or(|s| s.key != key);
        if fresh {
            let small = (size.0.div_ceil(block), size.1.div_ceil(block));
            let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
            let views = [
                texture(device, "show-me motion a", small, self.float, usage).1,
                texture(device, "show-me motion b", small, self.float, usage).1,
            ];
            self.state = Some(MotionState { key, views, small, newest: 0, last: ts });
        }
        let state = self.state.as_mut().expect("made above");
        let dt = ts.saturating_duration_since(state.last).as_secs_f32();
        // After a pause the old state means nothing.
        fresh |= dt > 1.0;
        let dt = dt.min(0.25);
        state.last = ts;

        let amount = settings.amount();
        let mode = if magnify { 2.0 } else { 1.0 };
        let rates = if magnify {
            let tau = |hz: f32| 1.0 / (std::f32::consts::TAU * hz);
            [motion::rate(dt, tau(motion::BAND.1)), motion::rate(dt, tau(motion::BAND.0)), 0.0, 0.0]
        } else {
            [motion::rate(dt, motion::BACKGROUND), motion::rate(dt, motion::WAVER), 1.0 - motion::rate(dt, motion::MARK), motion::rate(dt, motion::SETTLE)]
        };
        let (width, height) = size;
        let texel = [1.0 / width as f32, 1.0 / height as f32];
        let (read, write) = (state.newest, 1 - state.newest);
        let update = [
            [mode, if fresh { 1.0 } else { 0.0 }, amount, block as f32],
            [texel[0], texel[1], state.small.0 as f32, state.small.1 as f32],
            rates,
        ];
        self.update.draw(device, queue, encoder, sampler, &state.views[write], &[source, &state.views[read]], &update);
        let colour = settings.colour.rgb();
        let show = [
            [mode, 0.0, amount, block as f32],
            [texel[0], texel[1], width as f32, height as f32],
            [0.0; 4],
            [colour[0], colour[1], colour[2], motion::gain(amount)],
        ];
        self.show.draw(device, queue, encoder, sampler, target, &[source, &state.views[write]], &show);
        state.newest = write;
    }
}
