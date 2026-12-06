struct P {
    xmin: f32, xmax: f32, ymin: f32, ymax: f32,
    w: u32, h: u32, n: u32, pad: u32,
}

@group(0) @binding(0) var<storage, read> xs: array<f32>;
@group(0) @binding(1) var<storage, read> ys: array<f32>;
@group(0) @binding(2) var<uniform> p: P;
@group(0) @binding(3) var<storage, read_write> bins: array<atomic<u32>>;

@compute @workgroup_size(256)
fn main(@builtin(global_invocation_id) gid: vec3<u32>, @builtin(num_workgroups) nwg: vec3<u32>) {
    let i = gid.x + gid.y * nwg.x * 256u;
    if (i >= p.n) { return; }
    let fx = (xs[i] - p.xmin) / (p.xmax - p.xmin);
    let fy = (ys[i] - p.ymin) / (p.ymax - p.ymin);
    if (!(fx >= 0.0 && fx < 1.0 && fy >= 0.0 && fy < 1.0)) { return; }
    let bx = min(u32(fx * f32(p.w)), p.w - 1u);
    let by = min(u32(fy * f32(p.h)), p.h - 1u);
    atomicAdd(&bins[by * p.w + bx], 1u);
}
