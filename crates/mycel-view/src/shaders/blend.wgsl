// Moves the shown density field toward the newest data, so it flows instead of jumping.
struct Blend {
    k: f32,
    has_b: u32,
    _p0: f32,
    _p1: f32,
}
@group(0) @binding(0) var prev: texture_2d<f32>;
@group(0) @binding(1) var field_a: texture_2d<f32>;
@group(0) @binding(2) var field_b: texture_2d<f32>;
@group(0) @binding(3) var<uniform> p: Blend;

@vertex
fn vs(@builtin(vertex_index) vi: u32) -> FullOut {
    return full_triangle(vi);
}

@fragment
fn fs(i: FullOut) -> @location(0) vec4<f32> {
    let c = vec2<i32>(i.pos.xy);
    let a = textureLoad(field_a, c, 0).r;
    var b = 0.0;
    if p.has_b == 1u {
        let da = vec2<f32>(textureDimensions(field_a));
        let db = vec2<f32>(textureDimensions(field_b));
        let cb = vec2<i32>(min((vec2<f32>(c) + 0.5) / da * db, db - 1.0));
        b = textureLoad(field_b, cb, 0).r;
    }
    let old = textureLoad(prev, c, 0).rg;
    return vec4<f32>(mix(old, vec2<f32>(a, b), p.k), 0.0, 1.0);
}
