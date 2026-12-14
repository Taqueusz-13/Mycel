//! Render each view offscreen on whatever adapter exists (a software one in CI) and check the
//! picture isn't blank. PNGs land in `target/view-renders` for a look by eye.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use mycel_core::{LiveArray, Tap};

use crate::model::{HeatModel, SortStyle, SorterModel, StreamModel};
use crate::palette as pal;
use crate::{ViewFrame, ViewRenderer};

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

fn device() -> Option<(wgpu::Device, wgpu::Queue)> {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::VULKAN;
    let instance = wgpu::Instance::new(desc);
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        compatible_surface: None,
        ..Default::default()
    }))
    .ok()?;
    pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).ok()
}

/// Prepare and paint `frames` in order (later frames animate), return the last one's pixels.
fn render(dev: &wgpu::Device, q: &wgpu::Queue, r: &mut ViewRenderer, frames: Vec<ViewFrame>) -> (Vec<u8>, [u32; 2]) {
    let size = frames[0].size;
    let id = frames[0].id;
    let out = dev.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = out.create_view(&Default::default());
    for f in &frames {
        let mut enc = dev.create_command_encoder(&Default::default());
        r.prepare(dev, q, &mut enc, f);
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::RED), store: wgpu::StoreOp::Store },
                })],
                ..Default::default()
            });
            r.paint(&mut pass, id);
        }
        q.submit([enc.finish()]);
    }
    let row = (size[0] * 4).div_ceil(256) * 256;
    let buf = dev.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: (row * size[1]) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut enc = dev.create_command_encoder(&Default::default());
    enc.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo { texture: &out, mip_level: 0, origin: Default::default(), aspect: Default::default() },
        wgpu::TexelCopyBufferInfo { buffer: &buf, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: None } },
        wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
    );
    q.submit([enc.finish()]);
    buf.slice(..).map_async(wgpu::MapMode::Read, |_| {});
    dev.poll(wgpu::PollType::Wait { submission_index: None, timeout: None }).unwrap();
    let data = buf.slice(..).get_mapped_range().unwrap().to_vec();
    let mut px = Vec::with_capacity((size[0] * size[1] * 4) as usize);
    for y in 0..size[1] {
        let s = (y * row) as usize;
        px.extend_from_slice(&data[s..s + (size[0] * 4) as usize]);
    }
    (px, size)
}

fn save(name: &str, px: &[u8], size: [u32; 2]) {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/view-renders");
    std::fs::create_dir_all(&dir).unwrap();
    let f = std::fs::File::create(dir.join(format!("{name}.png"))).unwrap();
    let mut e = png::Encoder::new(std::io::BufWriter::new(f), size[0], size[1]);
    e.set_color(png::ColorType::Rgba);
    e.set_depth(png::BitDepth::Eight);
    e.write_header().unwrap().write_image_data(px).unwrap();
}

/// Not blank: no red left (every pixel was drawn), and real variety in brightness.
fn check(name: &str, px: &[u8]) {
    let n = px.len() / 4;
    let red = px.chunks(4).filter(|p| p[0] > 250 && p[1] < 5 && p[2] < 5).count();
    assert!(red < n / 100, "{name}: {red} of {n} pixels never drawn");
    let lum: Vec<f32> = px.chunks(4).map(|p| p[0] as f32 * 0.3 + p[1] as f32 * 0.59 + p[2] as f32 * 0.11).collect();
    let mean = lum.iter().sum::<f32>() / n as f32;
    let var = lum.iter().map(|l| (l - mean).powi(2)).sum::<f32>() / n as f32;
    assert!(var > 30.0, "{name}: looks flat (variance {var})");
}

struct Shuffled {
    v: Vec<AtomicU64>,
}
impl LiveArray for Shuffled {
    fn len(&self) -> usize {
        self.v.len()
    }
    fn value(&self, i: usize) -> f32 {
        self.v[i].load(Relaxed) as f32 / self.v.len() as f32
    }
    fn touched(&self) -> Option<[usize; 2]> {
        Some([100, 200])
    }
}

#[test]
fn views_render_offscreen() {
    let Some((dev, q)) = device() else {
        eprintln!("skipping: no Vulkan adapter");
        return;
    };
    let mut r = ViewRenderer::new(&dev, FORMAT);

    // Sorter: half sorted, so there's a slope and a jumble; then a few changes to make heat.
    let n = 4096u64;
    let live = Shuffled { v: (0..n).map(|i| AtomicU64::new(if i < n / 2 { i } else { (i * 2654435761) % n })).collect() };
    let mut m = SorterModel::default();
    let mut frames = Vec::new();
    for k in 0..6 {
        for j in 0..40 {
            live.v[(2048 + k * 300 + j * 7) as usize].store(j * 50, Relaxed);
        }
        m.update(&live, 640, 1.0 / 30.0);
        let mut f = ViewFrame::new(1, [640, 320], pal::PANEL, true);
        m.scene(&mut f, SortStyle::Bars);
        frames.push(f);
    }
    let (px, size) = render(&dev, &q, &mut r, frames);
    save("sorter", &px, size);
    check("sorter", &px);

    // Flat version of the same view.
    m.update(&live, 640, 1.0 / 30.0);
    let mut f = ViewFrame::new(1, [640, 320], pal::PANEL, false);
    m.scene(&mut f, SortStyle::Dots);
    let (px, size) = render(&dev, &q, &mut r, vec![f]);
    save("sorter-flat-dots", &px, size);
    check("sorter-flat-dots", &px);

    // Heatmap with two fields.
    let blob = |cx: f32, cy: f32, s: f32, w: usize, h: usize| -> Vec<f32> {
        (0..w * h)
            .map(|i| {
                let (x, y) = ((i % w) as f32 / w as f32, (i / w) as f32 / h as f32);
                1000.0 * (-((x - cx).powi(2) + (y - cy).powi(2)) / (2.0 * s * s)).exp()
            })
            .collect()
    };
    let a = Arc::new(Tap::Grid { w: 160, h: 100, values: blob(0.35, 0.55, 0.12, 160, 100), min: 0.0, max: 1000.0 });
    let b = Arc::new(Tap::Grid { w: 80, h: 50, values: blob(0.7, 0.3, 0.06, 80, 50), min: 0.0, max: 1000.0 });
    let mut hm = HeatModel::default();
    let mut frames = Vec::new();
    for _ in 0..3 {
        let mut f = ViewFrame::new(2, [480, 300], pal::PANEL, true);
        hm.scene(&mut f, a.clone(), Some(b.clone()), true, 1.0 / 60.0);
        frames.push(f);
    }
    let (px, size) = render(&dev, &q, &mut r, frames);
    save("heatmap", &px, size);
    check("heatmap", &px);

    // Stream with three series.
    let lines: Vec<(String, Vec<[f64; 2]>)> = (0..3)
        .map(|s| (format!("{s}"), (0..3000).map(|i| [i as f64 * 0.01, ((i as f64) * 0.004 * (s + 1) as f64).sin() * (1.0 + s as f64)]).collect()))
        .collect();
    let mut sm = StreamModel::default();
    let mut f = ViewFrame::new(3, [600, 220], pal::PANEL, true);
    sm.scene(&mut f, &lines, 1, 1.0 / 60.0);
    let (px, size) = render(&dev, &q, &mut r, vec![f]);
    save("stream", &px, size);
    check("stream", &px);

    // Resizing a view rebuilds its targets without trouble.
    let mut f = ViewFrame::new(3, [300, 140], pal::PANEL, true);
    sm.scene(&mut f, &lines, 3, 1.0 / 60.0);
    let (px, size) = render(&dev, &q, &mut r, vec![f]);
    save("stream-bars-small", &px, size);
    check("stream-bars-small", &px);
    assert_eq!(r.view_count(), 3);
}

#[test]
fn waterfall_fills_over_time() {
    let Some((dev, q)) = device() else { return };
    let mut r = ViewRenderer::new(&dev, FORMAT);
    let n = 2048u64;
    let live = Shuffled { v: (0..n).map(|i| AtomicU64::new((i * 2654435761) % n)).collect() };
    let mut m = SorterModel::default();
    let mut frames = Vec::new();
    for k in 0..140u64 {
        for j in 0..n / 140 {
            let i = (k * (n / 140) + j) as usize;
            live.v[i].store(i as u64, Relaxed);
        }
        m.update(&live, 400, 1.0 / 30.0);
        let mut f = ViewFrame::new(9, [400, 300], pal::PANEL, false);
        m.scene(&mut f, SortStyle::Bars);
        frames.push(f);
    }
    let (px, size) = render(&dev, &q, &mut r, frames);
    save("waterfall", &px, size);
    // The top quarter of the waterfall strip should have data in it, not just panel colour.
    let wf_top = 300 - 66;
    let row = (wf_top + 6) as usize;
    let line = &px[row * 400 * 4..(row + 1) * 400 * 4];
    let bright = line.chunks(4).filter(|p| p[0] as u32 + p[1] as u32 + p[2] as u32 > 120).count();
    assert!(bright > 50, "old rows are empty ({bright} bright pixels)");
}
