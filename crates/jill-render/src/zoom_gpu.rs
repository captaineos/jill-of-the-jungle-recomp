//! Zoom frames composited on the GPU from their small native layers (the CPU path is `compose_zoom_frame`).

use bytemuck::{Pod, Zeroable};
use wgpu::{
    BindGroup, BindGroupLayout, Buffer, BufferUsages, ColorTargetState, ColorWrites, Device, Extent3d, FragmentState,
    LoadOp, MultisampleState, Operations, Origin3d, PipelineCompilationOptions, PipelineLayoutDescriptor,
    PrimitiveState, Queue, RenderPassColorAttachment, RenderPassDescriptor, RenderPipeline, ShaderModuleDescriptor,
    ShaderSource, ShaderStages, StoreOp, TexelCopyBufferLayout, TexelCopyTextureInfo, Texture, TextureAspect,
    TextureDescriptor, TextureDimension, TextureFormat, TextureSampleType, TextureUsages, TextureView,
    TextureViewDescriptor, TextureViewDimension, VertexState,
};

use crate::{expand_indexed_pixels, Palette, ZoomLayers, FRAMEBUFFER_HEIGHT};

/// Format the compositor renders in: plain bytes, so palette colours land unconverted.
pub(crate) const COMPOSE_FORMAT: TextureFormat = TextureFormat::Rgba8Unorm;

/// Layout of `ZoomUniform` in `zoom_compose.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ZoomUniform {
    /// Output pixels per HUD pixel.
    hud: [u32; 2],
    /// Output pixels per world pixel.
    play: [u32; 2],
    /// Playfield top left in output pixels.
    rect0: [u32; 2],
    /// Playfield bottom right (exclusive) in output pixels.
    rect1: [u32; 2],
    /// Playfield scratch picture size.
    play_size: [u32; 2],
    /// Keeps the uniform a multiple of 16 bytes.
    pad: [u32; 2],
}

/// Layer textures for one layer geometry, with their bind group.
struct LayerSet {
    /// HUD width and playfield scratch size these textures were made for.
    key: (u32, u32, u32),
    /// Under, over0, over1, play and palette textures.
    textures: [Texture; 5],
    /// Bind group over `textures` and the uniform.
    bind_group: BindGroup,
}

/// GPU pipeline that builds a zoom picture from its HUD and playfield layers.
pub(crate) struct ZoomCompositor {
    /// Full-screen compose pipeline.
    pipeline: RenderPipeline,
    /// Layout for the layer textures and uniform.
    layout: BindGroupLayout,
    /// Scale and playfield-rect uniform.
    uniform: Buffer,
    /// Textures sized for the current layers.
    layers: Option<LayerSet>,
    /// Expanded palette, reused each frame.
    palette_rgba: Vec<u8>,
}

impl ZoomCompositor {
    /// Builds the compose pipeline.
    pub(crate) fn new(device: &Device) -> Self {
        let tex = |binding, sample_type| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture { sample_type, view_dimension: TextureViewDimension::D2, multisampled: false },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("zoom-compose-layout"),
            entries: &[
                tex(0, TextureSampleType::Uint),
                tex(1, TextureSampleType::Uint),
                tex(2, TextureSampleType::Uint),
                tex(3, TextureSampleType::Uint),
                tex(4, TextureSampleType::Float { filterable: false }),
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                    count: None,
                },
            ],
        });
        let shader = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("zoom-compose-shader"),
            source: ShaderSource::Wgsl(include_str!("zoom_compose.wgsl").into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("zoom-compose-pipeline-layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("zoom-compose-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: VertexState { module: &shader, entry_point: Some("vs_main"), buffers: &[], compilation_options: PipelineCompilationOptions::default() },
            fragment: Some(FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(ColorTargetState { format: COMPOSE_FORMAT, blend: None, write_mask: ColorWrites::ALL })],
                compilation_options: PipelineCompilationOptions::default(),
            }),
            primitive: PrimitiveState::default(),
            depth_stencil: None,
            multisample: MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("zoom-compose-uniform"),
            size: std::mem::size_of::<ZoomUniform>() as u64,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self { pipeline, layout, uniform, layers: None, palette_rgba: vec![0; 256 * 4] }
    }

    /// Uploads this frame's layers, palette and geometry.
    pub(crate) fn prepare(&mut self, device: &Device, queue: &Queue, l: &ZoomLayers, palette: &Palette) {
        let (bw, pw, ph) = (l.bw as u32, l.pw as u32, l.ph as u32);
        if self.layers.as_ref().is_none_or(|s| s.key != (bw, pw, ph)) {
            self.layers = Some(self.make_layers(device, bw, pw, ph));
        }
        let set = self.layers.as_ref().expect("layers just made");
        let hud_h = FRAMEBUFFER_HEIGHT as u32;
        for (tex, data, w, h) in [(&set.textures[0], &l.under, bw, hud_h), (&set.textures[1], &l.over0, bw, hud_h), (&set.textures[2], &l.over1, bw, hud_h), (&set.textures[3], &l.play, pw, ph)] {
            upload(queue, tex, data, w, h, 1);
        }
        let indices: Vec<u8> = (0..=255).collect();
        expand_indexed_pixels(&indices, &mut self.palette_rgba, palette);
        upload(queue, &set.textures[4], &self.palette_rgba, 256, 1, 4);
        let u = ZoomUniform {
            hud: [l.hx as u32, l.hy as u32],
            play: [l.px as u32, l.py as u32],
            rect0: [l.rx0 as u32, l.ry0 as u32],
            rect1: [l.rx1 as u32, l.ry1 as u32],
            play_size: [pw, ph],
            pad: [0; 2],
        };
        queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&u));
    }

    /// Draws the composed picture into `target` (a [`COMPOSE_FORMAT`] view of the frame texture).
    pub(crate) fn encode(&self, encoder: &mut wgpu::CommandEncoder, target: &TextureView) {
        let Some(set) = &self.layers else { return };
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("zoom-compose-pass"),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: target,
                resolve_target: None,
                depth_slice: None,
                ops: Operations { load: LoadOp::Clear(wgpu::Color::BLACK), store: StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &set.bind_group, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Creates layer textures for a `bw`-wide HUD and a `pw` x `ph` playfield.
    fn make_layers(&self, device: &Device, bw: u32, pw: u32, ph: u32) -> LayerSet {
        let hud_h = FRAMEBUFFER_HEIGHT as u32;
        let make = |w, h, format| {
            device.create_texture(&TextureDescriptor {
                label: Some("zoom-compose-layer"),
                size: Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format,
                usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
                view_formats: &[],
            })
        };
        let textures = [
            make(bw, hud_h, TextureFormat::R8Uint),
            make(bw, hud_h, TextureFormat::R8Uint),
            make(bw, hud_h, TextureFormat::R8Uint),
            make(pw, ph, TextureFormat::R8Uint),
            make(256, 1, TextureFormat::Rgba8Unorm),
        ];
        let views: Vec<TextureView> = textures.iter().map(|t| t.create_view(&TextureViewDescriptor::default())).collect();
        let mut entries: Vec<wgpu::BindGroupEntry> = views
            .iter()
            .enumerate()
            .map(|(i, v)| wgpu::BindGroupEntry { binding: i as u32, resource: wgpu::BindingResource::TextureView(v) })
            .collect();
        entries.push(wgpu::BindGroupEntry { binding: 5, resource: self.uniform.as_entire_binding() });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("zoom-compose-bind-group"), layout: &self.layout, entries: &entries });
        LayerSet { key: (bw, pw, ph), textures, bind_group }
    }
}

/// Writes a `w` x `h` image of `bpp`-byte texels to `tex`.
fn upload(queue: &Queue, tex: &Texture, data: &[u8], w: u32, h: u32, bpp: u32) {
    queue.write_texture(
        TexelCopyTextureInfo { texture: tex, mip_level: 0, origin: Origin3d::ZERO, aspect: TextureAspect::All },
        data,
        TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * bpp), rows_per_image: Some(h) },
        Extent3d { width: w, height: h, depth_or_array_layers: 1 },
    );
}

#[cfg(test)]
mod tests {
    /// `zoom_compose.wgsl` validates and its uniform matches `ZoomUniform`.
    #[test]
    fn zoom_compose_shader_validates() {
        let module = naga::front::wgsl::parse_str(include_str!("zoom_compose.wgsl")).expect("wgsl parses");
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all()).validate(&module).expect("wgsl validates");
        let ty = module.types.iter().find(|(_, t)| t.name.as_deref() == Some("ZoomUniform")).unwrap().1;
        assert_eq!(ty.inner.size(module.to_ctx()) as usize, std::mem::size_of::<super::ZoomUniform>());
    }

    /// On a real GPU, the compositor's picture equals the CPU compositor's, byte for byte (skips without an adapter).
    #[test]
    fn gpu_zoom_matches_cpu() {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor { backends: wgpu::Backends::all(), ..wgpu::InstanceDescriptor::new_without_display_handle() });
        let Ok(adapter) = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())) else {
            eprintln!("gpu_zoom_matches_cpu: no GPU adapter, skipped");
            return;
        };
        eprintln!("gpu_zoom_matches_cpu: adapter {}", adapter.get_info().name);
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).expect("device");
        // Pseudo-random layers: half the over pixels "drawn" (equal in both fills).
        let mut seed = 12345_u32;
        let mut rnd = || {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (seed >> 16) as u8
        };
        let (bw, pw, ph, hx, hy, px, py) = (427, crate::zoom_width(427), crate::ZOOM_FRAMEBUFFER_HEIGHT, 4, 4, 3, 3);
        let n = bw * crate::FRAMEBUFFER_HEIGHT;
        let under: Vec<u8> = (0..n).map(|_| rnd()).collect();
        let over0: Vec<u8> = (0..n).map(|_| rnd()).collect();
        let over1: Vec<u8> = over0.iter().map(|&v| if rnd() & 1 == 0 { v } else { v ^ 0x5a }).collect();
        let play: Vec<u8> = (0..pw * ph).map(|_| rnd()).collect();
        let (ow, oh) = (bw * hx, crate::FRAMEBUFFER_HEIGHT * hy);
        let l = crate::ZoomLayers { under, over0, over1, play, bw, pw, ph, ow, oh, hx, hy, px, py, rx0: 32, ry0: 32, rx1: 32 + 339 * 4, ry1: 32 + 160 * 4 };
        let mut entries = [[0_u8; 3]; 256];
        for (i, e) in entries.iter_mut().enumerate() {
            *e = [i as u8, (i * 7) as u8, (255 - i) as u8];
        }
        let palette = crate::Palette::new(entries);
        let mut want = vec![0_u8; ow * oh * 4];
        crate::expand_indexed_pixels(&crate::compose_layers(&l), &mut want, &palette);

        let mut comp = super::ZoomCompositor::new(&device);
        comp.prepare(&device, &queue, &l, &palette);
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d { width: ow as u32, height: oh as u32, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: super::COMPOSE_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let row = (ow * 4).div_ceil(256) * 256;
        let buf = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: (row * oh) as u64, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        comp.encode(&mut enc, &target.create_view(&wgpu::TextureViewDescriptor::default()));
        enc.copy_texture_to_buffer(
            target.as_image_copy(),
            wgpu::TexelCopyBufferInfo { buffer: &buf, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row as u32), rows_per_image: Some(oh as u32) } },
            wgpu::Extent3d { width: ow as u32, height: oh as u32, depth_or_array_layers: 1 },
        );
        queue.submit([enc.finish()]);
        buf.slice(..).map_async(wgpu::MapMode::Read, |r| r.expect("map"));
        device.poll(wgpu::PollType::wait_indefinitely()).expect("poll");
        let got = buf.slice(..).get_mapped_range();
        let mut bad = 0;
        for y in 0..oh {
            if got[y * row..y * row + ow * 4] != want[y * ow * 4..(y + 1) * ow * 4] {
                bad += 1;
            }
        }
        assert_eq!(bad, 0, "rows differing between GPU and CPU zoom pictures");
    }
}
