//! Draws views on the graphics card. Each view renders into its own HDR target, gets a bloom
//! chain when effects are on, and is composited into the window's pass by [`ViewRenderer::paint`].
//!
//! Per frame, a view costs one instance upload (a few hundred KB at most), one scene pass,
//! about ten small bloom passes and one full-screen triangle. Grids upload only when they change.

use std::collections::HashMap;

use wgpu::util::DeviceExt as _;

use crate::frame::{HeatDraw, Shape, ViewFrame, WaterfallDraw};
use crate::palette::to_linear;

const HDR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const FIELD: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;
const DISPLAY: wgpu::TextureFormat = wgpu::TextureFormat::Rg32Float;
/// Bloom levels at most; fewer for small views.
const LEVELS: usize = 5;
/// Views not drawn for this many prepares are freed.
const FORGET_AFTER: u64 = 3000;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct ViewU {
    size: [f32; 2],
    _pad: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
struct FieldU {
    rect: [f32; 4],
    view: [f32; 2],
    mode: u32,
    log_scale: u32,
    range_a: [f32; 2],
    range_b: [f32; 2],
    has_b: u32,
    rows: u32,
    head: u32,
    cols: u32,
    glow: f32,
    _p: [f32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct BlendU {
    k: f32,
    has_b: u32,
    _p: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
struct PassU {
    texel: [f32; 2],
    strength: f32,
    vignette: f32,
    srgb_out: u32,
    _p: [u32; 3],
}

struct Tex {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    size: [u32; 2],
}

fn tex(device: &wgpu::Device, label: &str, size: [u32; 2], format: wgpu::TextureFormat, usage: wgpu::TextureUsages) -> Tex {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width: size[0].max(1), height: size[1].max(1), depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    Tex { texture, view, size: [size[0].max(1), size[1].max(1)] }
}

fn uniform<T: bytemuck::Pod>(device: &wgpu::Device, label: &str, v: &T) -> wgpu::Buffer {
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(label),
        contents: bytemuck::bytes_of(v),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    })
}

fn unfilterable(binding: u32, vis: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: vis,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: false },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn filterable(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn uniform_entry(binding: u32, vis: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: vis,
        ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
        count: None,
    }
}

fn sampler_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    }
}

struct HeatGpu {
    size_a: [u32; 2],
    size_b: [u32; 2],
    field_a: Tex,
    field_b: Tex,
    display: [Tex; 2],
    cur: usize,
    primed: bool,
    blend_u: wgpu::Buffer,
    /// blend[i] reads display[i] and writes display[1 - i].
    blend: [wgpu::BindGroup; 2],
    field_u: wgpu::Buffer,
    /// draw[i] shows display[i].
    draw: [wgpu::BindGroup; 2],
}

struct WaterfallGpu {
    cols: u32,
    rows: u32,
    history: Tex,
    field_u: wgpu::Buffer,
    draw: wgpu::BindGroup,
}

struct ViewGpu {
    size: [u32; 2],
    scene: Tex,
    levels: Vec<Tex>,
    view_u: wgpu::Buffer,
    shapes_bg: wgpu::BindGroup,
    shapes: wgpu::Buffer,
    shapes_cap: usize,
    shape_count: u32,
    down: Vec<wgpu::BindGroup>,
    up: Vec<wgpu::BindGroup>,
    comp_u: wgpu::Buffer,
    comp: wgpu::BindGroup,
    heat: Option<HeatGpu>,
    waterfall: Option<WaterfallGpu>,
    last_used: u64,
}

pub struct ViewRenderer {
    srgb_target: bool,
    shapes: wgpu::RenderPipeline,
    heat: wgpu::RenderPipeline,
    waterfall: wgpu::RenderPipeline,
    blend: wgpu::RenderPipeline,
    down: wgpu::RenderPipeline,
    up: wgpu::RenderPipeline,
    composite: wgpu::RenderPipeline,
    field_layout: wgpu::BindGroupLayout,
    blend_layout: wgpu::BindGroupLayout,
    pass_layout: wgpu::BindGroupLayout,
    shapes_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    views: HashMap<u64, ViewGpu>,
    clock: u64,
}

fn module(device: &wgpu::Device, label: &str, src: &str) -> wgpu::ShaderModule {
    let code = format!("{}\n{}", include_str!("shaders/common.wgsl"), src);
    device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some(label), source: wgpu::ShaderSource::Wgsl(code.into()) })
}

#[allow(clippy::too_many_arguments)]
fn pipeline(
    device: &wgpu::Device,
    label: &str,
    layout: &wgpu::BindGroupLayout,
    m: &wgpu::ShaderModule,
    fs: &str,
    format: wgpu::TextureFormat,
    blend: Option<wgpu::BlendState>,
    buffers: &[Option<wgpu::VertexBufferLayout>],
) -> wgpu::RenderPipeline {
    let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some(label), bind_group_layouts: &[Some(layout)], immediate_size: 0 });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&pl),
        vertex: wgpu::VertexState { module: m, entry_point: Some("vs"), compilation_options: Default::default(), buffers },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: m,
            entry_point: Some(fs),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState { format, blend, write_mask: wgpu::ColorWrites::ALL })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

const ADD: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add },
    alpha: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add },
};

impl ViewRenderer {
    /// `target` is the format of the pass views are composited into (the window's).
    pub fn new(device: &wgpu::Device, target: wgpu::TextureFormat) -> ViewRenderer {
        let vf = wgpu::ShaderStages::VERTEX_FRAGMENT;
        let shapes_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("shapes"), entries: &[uniform_entry(0, vf)] });
        let field_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("field"),
            entries: &[uniform_entry(0, vf), unfilterable(1, wgpu::ShaderStages::FRAGMENT), unfilterable(2, wgpu::ShaderStages::FRAGMENT)],
        });
        let blend_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("blend"),
            entries: &[
                unfilterable(0, wgpu::ShaderStages::FRAGMENT),
                unfilterable(1, wgpu::ShaderStages::FRAGMENT),
                unfilterable(2, wgpu::ShaderStages::FRAGMENT),
                uniform_entry(3, wgpu::ShaderStages::FRAGMENT),
            ],
        });
        let pass_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pass"),
            entries: &[filterable(0), sampler_entry(1), uniform_entry(2, wgpu::ShaderStages::FRAGMENT), filterable(3)],
        });
        let shapes_m = module(device, "shapes", include_str!("shaders/shapes.wgsl"));
        let field_m = module(device, "field", include_str!("shaders/field.wgsl"));
        let blend_m = module(device, "blend", include_str!("shaders/blend.wgsl"));
        let bloom_m = module(device, "bloom", include_str!("shaders/bloom.wgsl"));
        let inst = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Shape>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Float32x4, 3 => Float32, 4 => Uint32],
        };
        let alpha = Some(wgpu::BlendState::ALPHA_BLENDING);
        let shapes = pipeline(device, "shapes", &shapes_layout, &shapes_m, "fs", HDR, alpha, &[Some(inst)]);
        let heat = pipeline(device, "heat", &field_layout, &field_m, "fs_heat", HDR, alpha, &[]);
        let waterfall = pipeline(device, "waterfall", &field_layout, &field_m, "fs_waterfall", HDR, alpha, &[]);
        let blend = pipeline(device, "blend", &blend_layout, &blend_m, "fs", DISPLAY, None, &[]);
        let down = pipeline(device, "bloom down", &pass_layout, &bloom_m, "fs_down", HDR, None, &[]);
        let up = pipeline(device, "bloom up", &pass_layout, &bloom_m, "fs_up", HDR, Some(ADD), &[]);
        let composite = pipeline(device, "composite", &pass_layout, &bloom_m, "fs_composite", target, None, &[]);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("views"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        ViewRenderer {
            srgb_target: target.is_srgb(),
            shapes,
            heat,
            waterfall,
            blend,
            down,
            up,
            composite,
            field_layout,
            blend_layout,
            pass_layout,
            shapes_layout,
            sampler,
            views: HashMap::new(),
            clock: 0,
        }
    }

    pub fn view_count(&self) -> usize {
        self.views.len()
    }

    fn pass_group(&self, device: &wgpu::Device, src: &wgpu::TextureView, u: &wgpu::Buffer, bloom: &wgpu::TextureView) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pass"),
            layout: &self.pass_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(src) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                wgpu::BindGroupEntry { binding: 2, resource: u.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(bloom) },
            ],
        })
    }

    fn make_view(&self, device: &wgpu::Device, size: [u32; 2]) -> ViewGpu {
        let rt = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        let scene = tex(device, "view scene", size, HDR, rt);
        let mut levels = Vec::new();
        let mut s = size;
        while levels.len() < LEVELS && s[0] >= 16 && s[1] >= 16 {
            s = [s[0].div_ceil(2), s[1].div_ceil(2)];
            levels.push(tex(device, "bloom level", s, HDR, rt));
        }
        let view_u = uniform(device, "view", &ViewU { size: [size[0] as f32, size[1] as f32], _pad: [0.0; 2] });
        let shapes_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("shapes"),
            layout: &self.shapes_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: view_u.as_entire_binding() }],
        });
        // down[i] reads the level above (scene for i = 0) into levels[i].
        let mut down = Vec::new();
        let mut up = Vec::new();
        for i in 0..levels.len() {
            let src = if i == 0 { &scene } else { &levels[i - 1] };
            let u = uniform(device, "down", &PassU { texel: [1.0 / src.size[0] as f32, 1.0 / src.size[1] as f32], ..Default::default() });
            down.push(self.pass_group(device, &src.view, &u, &src.view));
        }
        // up[i] reads levels[i + 1] and adds it into levels[i].
        for i in 0..levels.len().saturating_sub(1) {
            let src = &levels[i + 1];
            let u = uniform(device, "up", &PassU { texel: [1.0 / src.size[0] as f32, 1.0 / src.size[1] as f32], ..Default::default() });
            up.push(self.pass_group(device, &src.view, &u, &src.view));
        }
        let comp_u = uniform(device, "composite", &PassU::default());
        let bloom_view = levels.first().map_or(&scene.view, |l| &l.view);
        let comp = self.pass_group(device, &scene.view, &comp_u, bloom_view);
        let shapes_cap = 1024;
        let shapes = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("shapes"),
            size: (shapes_cap * std::mem::size_of::<Shape>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        ViewGpu { size, scene, levels, view_u, shapes_bg, shapes, shapes_cap, shape_count: 0, down, up, comp_u, comp, heat: None, waterfall: None, last_used: 0 }
    }

    fn make_heat(&self, device: &wgpu::Device, size_a: [u32; 2], size_b: [u32; 2]) -> HeatGpu {
        let up = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST;
        let rt = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT;
        let field_a = tex(device, "field a", size_a, FIELD, up);
        let field_b = tex(device, "field b", size_b, FIELD, up);
        let display = [tex(device, "display 0", size_a, DISPLAY, rt), tex(device, "display 1", size_a, DISPLAY, rt)];
        let blend_u = uniform(device, "blend", &BlendU { k: 1.0, has_b: 0, _p: [0.0; 2] });
        let field_u = uniform(device, "heat", &FieldU::default());
        let blend_group = |i: usize| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("blend"),
                layout: &self.blend_layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&display[i].view) },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&field_a.view) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&field_b.view) },
                    wgpu::BindGroupEntry { binding: 3, resource: blend_u.as_entire_binding() },
                ],
            })
        };
        let draw_group = |i: usize| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("heat draw"),
                layout: &self.field_layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: field_u.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&display[i].view) },
                    // Unused by the heat shader but required by the layout.
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&field_a.view) },
                ],
            })
        };
        let blend = [blend_group(0), blend_group(1)];
        let draw = [draw_group(0), draw_group(1)];
        HeatGpu { size_a, size_b, field_a, field_b, display, cur: 0, primed: false, blend_u, blend, field_u, draw }
    }

    fn make_waterfall(&self, device: &wgpu::Device, cols: u32, rows: u32) -> WaterfallGpu {
        let history = tex(device, "waterfall", [cols, rows], FIELD, wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST);
        let field_u = uniform(device, "waterfall", &FieldU::default());
        let draw = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("waterfall"),
            layout: &self.field_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: field_u.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&history.view) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&history.view) },
            ],
        });
        WaterfallGpu { cols, rows, history, field_u, draw }
    }

    /// Upload this frame's data and render the view offscreen. Call before the window's pass.
    pub fn prepare(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, frame: &ViewFrame) {
        self.clock += 1;
        let clock = self.clock;
        self.views.retain(|_, v| clock.saturating_sub(v.last_used) < FORGET_AFTER);
        let size = [frame.size[0].max(1), frame.size[1].max(1)];
        if self.views.get(&frame.id).is_none_or(|v| v.size != size) {
            let v = self.make_view(device, size);
            self.views.insert(frame.id, v);
        }
        // Heat and waterfall resources depend on data sizes, so build them before borrowing the view.
        if let Some(h) = &frame.heat {
            self.ensure_heat(device, frame.id, h);
        }
        if let Some(w) = &frame.waterfall {
            let fresh = self.views[&frame.id].waterfall.as_ref().is_none_or(|g| g.cols != w.cols || g.rows != w.rows);
            if fresh {
                let g = self.make_waterfall(device, w.cols, w.rows);
                self.views.get_mut(&frame.id).expect("view").waterfall = Some(g);
            }
        }
        let srgb_target = self.srgb_target;
        let v = self.views.get_mut(&frame.id).expect("view");
        v.last_used = clock;

        // Shapes.
        let n = frame.shapes.len();
        if n > v.shapes_cap {
            v.shapes_cap = n.next_power_of_two();
            v.shapes = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("shapes"),
                size: (v.shapes_cap * std::mem::size_of::<Shape>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        if n > 0 {
            queue.write_buffer(&v.shapes, 0, bytemuck::cast_slice(&frame.shapes));
        }
        v.shape_count = n as u32;

        let vsize = [size[0] as f32, size[1] as f32];
        if let (Some(h), Some(g)) = (&frame.heat, v.heat.as_mut()) {
            upload_heat(queue, g, h);
            let k = if g.primed { h.ease.clamp(0.0, 1.0) } else { 1.0 };
            queue.write_buffer(&g.blend_u, 0, bytemuck::bytes_of(&BlendU { k, has_b: h.has_b as u32, _p: [0.0; 2] }));
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("heat ease"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &g.display[1 - g.cur].view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
                    })],
                    ..Default::default()
                });
                pass.set_pipeline(&self.blend);
                pass.set_bind_group(0, &g.blend[g.cur], &[]);
                pass.draw(0..3, 0..1);
            }
            g.cur = 1 - g.cur;
            g.primed = true;
            let u = FieldU {
                rect: h.rect,
                view: vsize,
                mode: 0,
                log_scale: h.log as u32,
                range_a: h.range_a,
                range_b: h.range_b,
                has_b: h.has_b as u32,
                glow: if frame.effects { 0.3 } else { 0.0 },
                ..Default::default()
            };
            queue.write_buffer(&g.field_u, 0, bytemuck::bytes_of(&u));
        }
        if let (Some(w), Some(g)) = (&frame.waterfall, v.waterfall.as_ref()) {
            upload_waterfall(queue, g, w);
            let u = FieldU { rect: w.rect, view: vsize, mode: 1, rows: g.rows, head: w.head % g.rows.max(1), cols: g.cols, ..Default::default() };
            queue.write_buffer(&g.field_u, 0, bytemuck::bytes_of(&u));
        }

        // Scene.
        let bg = to_linear(frame.bg);
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("view scene"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &v.scene.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color { r: bg[0] as f64, g: bg[1] as f64, b: bg[2] as f64, a: 1.0 }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            if let (Some(_), Some(g)) = (&frame.heat, v.heat.as_ref()) {
                pass.set_pipeline(&self.heat);
                pass.set_bind_group(0, &g.draw[g.cur], &[]);
                pass.draw(0..6, 0..1);
            }
            if let (Some(_), Some(g)) = (&frame.waterfall, v.waterfall.as_ref()) {
                pass.set_pipeline(&self.waterfall);
                pass.set_bind_group(0, &g.draw, &[]);
                pass.draw(0..6, 0..1);
            }
            if v.shape_count > 0 {
                pass.set_pipeline(&self.shapes);
                pass.set_bind_group(0, &v.shapes_bg, &[]);
                pass.set_vertex_buffer(0, v.shapes.slice(..));
                pass.draw(0..6, 0..v.shape_count);
            }
        }
        queue.write_buffer(&v.view_u, 0, bytemuck::bytes_of(&ViewU { size: vsize, _pad: [0.0; 2] }));

        // Bloom.
        let bloom_on = frame.effects && frame.bloom > 0.0 && !v.levels.is_empty();
        if bloom_on {
            for i in 0..v.levels.len() {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("bloom down"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &v.levels[i].view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
                    })],
                    ..Default::default()
                });
                pass.set_pipeline(&self.down);
                pass.set_bind_group(0, &v.down[i], &[]);
                pass.draw(0..3, 0..1);
            }
            for i in (0..v.up.len()).rev() {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("bloom up"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &v.levels[i].view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
                    })],
                    ..Default::default()
                });
                pass.set_pipeline(&self.up);
                pass.set_bind_group(0, &v.up[i], &[]);
                pass.draw(0..3, 0..1);
            }
        }
        let comp = PassU {
            texel: [0.0; 2],
            strength: if bloom_on { frame.bloom } else { 0.0 },
            vignette: if frame.effects { frame.vignette } else { 0.0 },
            srgb_out: srgb_target as u32,
            _p: [0; 3],
        };
        queue.write_buffer(&v.comp_u, 0, bytemuck::bytes_of(&comp));
    }

    fn ensure_heat(&mut self, device: &wgpu::Device, id: u64, h: &HeatDraw) {
        let v = &self.views[&id];
        let size_a = h.upload_a.as_ref().map(|g| g.size()).or(v.heat.as_ref().map(|g| g.size_a));
        let size_b = h.upload_b.as_ref().map(|g| g.size()).or(v.heat.as_ref().map(|g| g.size_b)).unwrap_or([1, 1]);
        let Some(size_a) = size_a else { return };
        let rebuild = v.heat.as_ref().is_none_or(|g| g.size_a != size_a || g.size_b != size_b);
        if rebuild {
            let g = self.make_heat(device, size_a, size_b);
            self.views.get_mut(&id).expect("view").heat = Some(g);
        }
    }

    /// Draw a prepared view into the window's pass. The viewport is already set to its rect.
    pub fn paint(&self, pass: &mut wgpu::RenderPass<'_>, id: u64) {
        let Some(v) = self.views.get(&id) else { return };
        pass.set_pipeline(&self.composite);
        pass.set_bind_group(0, &v.comp, &[]);
        pass.draw(0..3, 0..1);
    }
}

fn write_rows(queue: &wgpu::Queue, t: &Tex, y: u32, rows: u32, data: &[f32]) {
    queue.write_texture(
        wgpu::TexelCopyTextureInfo { texture: &t.texture, mip_level: 0, origin: wgpu::Origin3d { x: 0, y, z: 0 }, aspect: wgpu::TextureAspect::All },
        bytemuck::cast_slice(data),
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(t.size[0] * 4), rows_per_image: Some(rows) },
        wgpu::Extent3d { width: t.size[0], height: rows, depth_or_array_layers: 1 },
    );
}

fn upload_heat(queue: &wgpu::Queue, g: &HeatGpu, h: &HeatDraw) {
    if let Some(a) = &h.upload_a
        && a.size() == g.size_a
        && a.values().len() >= (g.size_a[0] * g.size_a[1]) as usize
    {
        write_rows(queue, &g.field_a, 0, g.size_a[1], a.values());
    }
    if let Some(b) = &h.upload_b
        && b.size() == g.size_b
        && b.values().len() >= (g.size_b[0] * g.size_b[1]) as usize
    {
        write_rows(queue, &g.field_b, 0, g.size_b[1], b.values());
    }
}

fn upload_waterfall(queue: &wgpu::Queue, g: &WaterfallGpu, w: &WaterfallDraw) {
    if w.reset {
        let empty = vec![-1.0f32; (g.cols * g.rows) as usize];
        write_rows(queue, &g.history, 0, g.rows, &empty);
    }
    for (row, values) in &w.rows_dirty {
        if *row < g.rows && values.len() == g.cols as usize {
            write_rows(queue, &g.history, *row, 1, values);
        }
    }
}
