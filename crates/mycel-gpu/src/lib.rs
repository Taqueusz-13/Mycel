#![allow(clippy::manual_range_contains)]
//! Compute on the graphics card through wgpu (Vulkan). Every buffer is counted against the
//! graphics memory cap, and work is split into chunks that fit.

use std::sync::Arc;
use std::sync::mpsc;

use mycel_core::{Budget, GpuDevice, Pool, Ticket};
use std::sync::Mutex;
use wgpu::util::DeviceExt as _;

/// Points sent to the card per dispatch.
const CHUNK: u64 = 4 * 1024 * 1024;
/// Under Polite mode: smaller chunks, each finished before the next, so frames get the card.
const POLITE_CHUNK: u64 = 1024 * 1024;

pub struct GpuContext {
    device: wgpu::Device,
    queue: wgpu::Queue,
    name: String,
    pipeline: wgpu::ComputePipeline,
    layout: wgpu::BindGroupLayout,
    budget: Arc<Budget>,
    bufs: Mutex<Option<DensityBufs>>,
    polite: std::sync::atomic::AtomicBool,
}

struct DensityBufs {
    points: u64,
    bins: u64,
    xs: wgpu::Buffer,
    ys: wgpu::Buffer,
    params: wgpu::Buffer,
    counts: wgpu::Buffer,
    readback: wgpu::Buffer,
    _tickets: Vec<Ticket>,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    range: [f32; 4],
    w: u32,
    h: u32,
    n: u32,
    pad: u32,
}

impl GpuContext {
    /// Open the fastest Vulkan card. `None` (with the reason) when there isn't a real one.
    pub fn new(budget: Arc<Budget>) -> Result<Arc<GpuContext>, String> {
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = wgpu::Backends::VULKAN;
        let instance = wgpu::Instance::new(desc);
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
            ..Default::default()
        }))
        .map_err(|e| format!("no graphics card found: {e}"))?;
        let info = adapter.get_info();
        if info.device_type == wgpu::DeviceType::Cpu {
            return Err(format!("only a software renderer ({}) is available", info.name));
        }
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("mycel compute"),
            required_limits: adapter.limits(),
            ..Default::default()
        }))
        .map_err(|e| format!("couldn't open {}: {e}", info.name))?;
        Ok(Self::build(device, queue, info.name, budget))
    }

    /// Use a device that already exists, such as the window's, so drawing and compute share
    /// one card context and its memory. Refuses software renderers like `new` does.
    pub fn from_device(device: wgpu::Device, queue: wgpu::Queue, info: &wgpu::AdapterInfo, budget: Arc<Budget>) -> Result<Arc<GpuContext>, String> {
        if info.device_type == wgpu::DeviceType::Cpu {
            return Err(format!("only a software renderer ({}) is available", info.name));
        }
        Ok(Self::build(device, queue, info.name.clone(), budget))
    }

    fn build(device: wgpu::Device, queue: wgpu::Queue, name: String, budget: Arc<Budget>) -> Arc<GpuContext> {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("density"),
            source: wgpu::ShaderSource::Wgsl(include_str!("density.wgsl").into()),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("density"),
            layout: None,
            module: &module,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let layout = pipeline.get_bind_group_layout(0);
        Arc::new(GpuContext { device, queue, name, pipeline, layout, budget, bufs: Mutex::new(None), polite: Default::default() })
    }

    pub fn adapter_name(&self) -> String {
        self.name.clone()
    }

    fn ensure(&self, slot: &mut Option<DensityBufs>, points: u64, bins: u64) -> Option<()> {
        if let Some(b) = slot
            && b.points >= points
            && b.bins >= bins
        {
            return Some(());
        }
        *slot = None;
        let points = points.max(1024);
        let bins = bins.max(1);
        let total = points * 8 + bins * 8 + 32;
        let ticket = self.budget.try_reserve_in(Pool::Vram, total)?;
        let storage = |label, size| {
            self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            })
        };
        let xs = storage("xs", points * 4);
        let ys = storage("ys", points * 4);
        let counts = storage("counts", bins * 4);
        let params = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("params"),
            contents: bytemuck::bytes_of(&Params { range: [0.0; 4], w: 1, h: 1, n: 0, pad: 0 }),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: bins * 4,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        *slot = Some(DensityBufs { points, bins, xs, ys, params, counts, readback, _tickets: vec![ticket] });
        Some(())
    }

    /// Count points into a `w`×`h` grid. `None` if the buffers don't fit under the graphics cap.
    pub fn density_counts(&self, xs: &[f32], ys: &[f32], range: [f32; 4], w: u32, h: u32) -> Option<Vec<u32>> {
        let n = xs.len().min(ys.len());
        let bins = w as u64 * h as u64;
        let polite = self.polite.load(std::sync::atomic::Ordering::Relaxed);
        let chunk = if polite { POLITE_CHUNK } else { CHUNK };
        let mut guard = self.bufs.lock().ok()?;
        self.ensure(&mut guard, (n as u64).min(CHUNK), bins)?;
        let b = guard.as_ref()?;
        let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("density"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: b.xs.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: b.ys.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: b.params.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: b.counts.as_entire_binding() },
            ],
        });
        let mut enc = self.device.create_command_encoder(&Default::default());
        enc.clear_buffer(&b.counts, 0, Some(bins * 4));
        self.queue.submit([enc.finish()]);
        for start in (0..n).step_by(chunk as usize) {
            let end = (start + chunk as usize).min(n);
            let len = (end - start) as u32;
            self.queue.write_buffer(&b.xs, 0, bytemuck::cast_slice(&xs[start..end]));
            self.queue.write_buffer(&b.ys, 0, bytemuck::cast_slice(&ys[start..end]));
            self.queue.write_buffer(&b.params, 0, bytemuck::bytes_of(&Params { range, w, h, n: len, pad: 0 }));
            let mut enc = self.device.create_command_encoder(&Default::default());
            {
                let mut pass = enc.begin_compute_pass(&Default::default());
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(0, &bind, &[]);
                let groups = len.div_ceil(256);
                let x = groups.min(65_535);
                pass.dispatch_workgroups(x, groups.div_ceil(x), 1);
            }
            let idx = self.queue.submit([enc.finish()]);
            if polite {
                let _ = self.device.poll(wgpu::PollType::Wait { submission_index: Some(idx), timeout: None });
            }
        }
        let mut enc = self.device.create_command_encoder(&Default::default());
        enc.copy_buffer_to_buffer(&b.counts, 0, &b.readback, 0, bins * 4);
        self.queue.submit([enc.finish()]);
        let (tx, rx) = mpsc::channel();
        b.readback.map_async(wgpu::MapMode::Read, 0..bins * 4, move |r| {
            let _ = tx.send(r);
        });
        self.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None }).ok()?;
        rx.recv().ok()?.ok()?;
        let out = {
            let view = b.readback.get_mapped_range(0..bins * 4).ok()?;
            bytemuck::cast_slice::<u8, u32>(&view).to_vec()
        };
        b.readback.unmap();
        Some(out)
    }
}

impl GpuDevice for GpuContext {
    fn name(&self) -> String {
        self.name.clone()
    }
    fn density(&self, xs: &[f32], ys: &[f32], range: [f32; 4], w: u32, h: u32) -> Option<Vec<u32>> {
        self.density_counts(xs, ys, range, w, h)
    }
    fn set_polite(&self, polite: bool) {
        self.polite.store(polite, std::sync::atomic::Ordering::Relaxed);
    }
}

/// The same binning on the CPU, written to match the shader exactly.
pub fn density_cpu(xs: &[f32], ys: &[f32], range: [f32; 4], w: u32, h: u32, out: &mut [u32]) {
    let [x0, x1, y0, y1] = range;
    for (&x, &y) in xs.iter().zip(ys) {
        let fx = (x - x0) / (x1 - x0);
        let fy = (y - y0) / (y1 - y0);
        if !(fx >= 0.0 && fx < 1.0 && fy >= 0.0 && fy < 1.0) {
            continue;
        }
        let bx = ((fx * w as f32) as u32).min(w - 1);
        let by = ((fy * h as f32) as u32).min(h - 1);
        out[(by * w + bx) as usize] += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mycel_core::Rng;

    #[test]
    fn density_matches_cpu() {
        let budget = Budget::new(1 << 30, 1 << 30);
        let gpu = match GpuContext::new(budget.clone()) {
            Ok(g) => g,
            Err(e) => {
                eprintln!("skipping: {e}");
                return;
            }
        };
        let mut r = Rng::new();
        let n = 5_000_000;
        let xs: Vec<f32> = (0..n).map(|_| r.f32() * 2.2 - 1.1).collect();
        let ys: Vec<f32> = (0..n).map(|_| r.f32() * 2.2 - 1.1).collect();
        let range = [-1.0, 1.0, -1.0, 1.0];
        let g = gpu.density_counts(&xs, &ys, range, 256, 128).unwrap();
        let mut c = vec![0u32; 256 * 128];
        density_cpu(&xs, &ys, range, 256, 128, &mut c);
        let (sg, sc): (u64, u64) = (g.iter().map(|&x| x as u64).sum(), c.iter().map(|&x| x as u64).sum());
        assert_eq!(sg, sc);
        let diff: u64 = g.iter().zip(&c).map(|(a, b)| a.abs_diff(*b) as u64).sum();
        assert!(diff * 1000 < sc, "too many points binned differently: {diff}");
        assert!(budget.vram_used() > 0);
    }

    #[test]
    fn cpu_density_counts_only_points_in_range() {
        let mut out = vec![0u32; 4];
        density_cpu(&[0.1, 0.9, 1.5, -0.2], &[0.1, 0.9, 0.5, 0.5], [0.0, 1.0, 0.0, 1.0], 2, 2, &mut out);
        assert_eq!(out, vec![1, 0, 0, 1]);
    }
}
