// Grids drawn inside a rectangle: the density heatmap and the sorter's waterfall.

struct Field {
    rect: vec4<f32>,
    view: vec2<f32>,
    mode: u32,
    log_scale: u32,
    range_a: vec2<f32>,
    range_b: vec2<f32>,
    has_b: u32,
    rows: u32,
    head: u32,
    cols: u32,
    glow: f32,
    _p0: f32,
    _p1: f32,
    _p2: f32,
}
@group(0) @binding(0) var<uniform> f: Field;
@group(0) @binding(1) var display: texture_2d<f32>;
@group(0) @binding(2) var history: texture_2d<f32>;

struct Out {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs(@builtin(vertex_index) vi: u32) -> Out {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0),
    );
    let c = corners[vi];
    let p = mix(f.rect.xy, f.rect.zw, c);
    var o: Out;
    o.pos = vec4<f32>(p.x / f.view.x * 2.0 - 1.0, 1.0 - p.y / f.view.y * 2.0, 0.0, 1.0);
    o.uv = c;
    return o;
}

fn ramp6(t: f32, s: array<vec3<f32>, 6>) -> vec3<f32> {
    let x = clamp(t, 0.0, 1.0) * 5.0;
    let i = min(u32(x), 4u);
    var st = s;
    return mix(st[i], st[i + 1u], x - f32(i));
}

fn norm(v: f32, r: vec2<f32>) -> f32 {
    let span = max(r.y - r.x, 1e-12);
    if f.log_scale == 1u {
        return log(1.0 + max(v - r.x, 0.0)) / log(1.0 + span);
    }
    return (v - r.x) / span;
}

// Bilinear by hand: the field is stored as 32-bit floats, which can't use a filtering sampler.
fn bilinear(uv: vec2<f32>) -> vec2<f32> {
    let dims = vec2<f32>(textureDimensions(display));
    let p = uv * dims - 0.5;
    let p0 = floor(p);
    let t = p - p0;
    let mx = vec2<i32>(dims) - vec2<i32>(1, 1);
    let a = vec2<i32>(clamp(p0, vec2<f32>(0.0), vec2<f32>(mx)));
    let b = vec2<i32>(clamp(p0 + 1.0, vec2<f32>(0.0), vec2<f32>(mx)));
    let s00 = textureLoad(display, vec2<i32>(a.x, a.y), 0).rg;
    let s10 = textureLoad(display, vec2<i32>(b.x, a.y), 0).rg;
    let s01 = textureLoad(display, vec2<i32>(a.x, b.y), 0).rg;
    let s11 = textureLoad(display, vec2<i32>(b.x, b.y), 0).rg;
    return mix(mix(s00, s10, t.x), mix(s01, s11, t.x), t.y);
}

@fragment
fn fs_heat(i: Out) -> @location(0) vec4<f32> {
    // Grid rows run bottom-up, like the charts.
    let s = bilinear(vec2<f32>(i.uv.x, 1.0 - i.uv.y));
    let violet = array<vec3<f32>, 6>(
        vec3<f32>(0.063, 0.0, 0.169), vec3<f32>(0.141, 0.0, 0.275), vec3<f32>(0.235, 0.035, 0.424),
        vec3<f32>(0.482, 0.173, 0.749), vec3<f32>(0.714, 0.420, 0.941), vec3<f32>(0.890, 0.769, 1.0),
    );
    let green = array<vec3<f32>, 6>(
        vec3<f32>(0.0, 0.0, 0.0), vec3<f32>(0.016, 0.098, 0.067), vec3<f32>(0.039, 0.165, 0.118),
        vec3<f32>(0.106, 0.420, 0.286), vec3<f32>(0.310, 0.682, 0.486), vec3<f32>(0.608, 0.890, 0.737),
    );
    let ta = clamp(norm(s.x, f.range_a), 0.0, 1.0);
    var c = srgb_to_linear(ramp6(ta, violet));
    // The hottest cells go amber.
    let amber = srgb_to_linear(vec3<f32>(0.910, 0.639, 0.239));
    c = mix(c, amber, clamp((ta - 0.93) * 14.0, 0.0, 1.0));
    if f.has_b == 1u {
        let tb = clamp(norm(s.y, f.range_b), 0.0, 1.0);
        c = c + srgb_to_linear(ramp6(tb, green));
    }
    let lift = 1.0 + f.glow * smoothstep(0.65, 1.0, ta);
    return vec4<f32>(c * lift, 1.0);
}

@fragment
fn fs_waterfall(i: Out) -> @location(0) vec4<f32> {
    let x = min(i32(i.uv.x * f32(f.cols)), i32(f.cols) - 1);
    let age = min(u32(i.uv.y * f32(f.rows)), f.rows - 1u);
    // Oldest at the top, newest at the bottom.
    let row = (f.head + 1u + age) % f.rows;
    let v = textureLoad(history, vec2<i32>(x, i32(row)), 0).r;
    if v < 0.0 {
        discard;
    }
    let violet = array<vec3<f32>, 6>(
        vec3<f32>(0.235, 0.035, 0.424), vec3<f32>(0.353, 0.094, 0.604), vec3<f32>(0.616, 0.306, 0.867),
        vec3<f32>(0.780, 0.490, 1.0), vec3<f32>(0.878, 0.667, 1.0), vec3<f32>(0.941, 0.847, 1.0),
    );
    let c = srgb_to_linear(ramp6(v, violet));
    // Older rows fade a little toward the panel.
    let fade = mix(0.45, 1.0, i.uv.y);
    return vec4<f32>(c * fade, 1.0);
}
