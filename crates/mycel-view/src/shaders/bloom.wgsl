// Bloom by a chain of half-size copies, added back up, then mixed over the scene.
struct Pass {
    texel: vec2<f32>,
    strength: f32,
    vignette: f32,
    srgb_out: u32,
    _p0: u32,
    _p1: u32,
    _p2: u32,
}
@group(0) @binding(0) var src: texture_2d<f32>;
@group(0) @binding(1) var samp: sampler;
@group(0) @binding(2) var<uniform> p: Pass;
@group(0) @binding(3) var bloom: texture_2d<f32>;

@vertex
fn vs(@builtin(vertex_index) vi: u32) -> FullOut {
    return full_triangle(vi);
}

@fragment
fn fs_down(i: FullOut) -> @location(0) vec4<f32> {
    let t = p.texel;
    var c = textureSample(src, samp, i.uv) * 0.5;
    c += textureSample(src, samp, i.uv + vec2<f32>(-t.x, -t.y)) * 0.125;
    c += textureSample(src, samp, i.uv + vec2<f32>(t.x, -t.y)) * 0.125;
    c += textureSample(src, samp, i.uv + vec2<f32>(-t.x, t.y)) * 0.125;
    c += textureSample(src, samp, i.uv + vec2<f32>(t.x, t.y)) * 0.125;
    return vec4<f32>(c.rgb, 1.0);
}

@fragment
fn fs_up(i: FullOut) -> @location(0) vec4<f32> {
    // Tent filter over the smaller level.
    let t = p.texel;
    var c = textureSample(src, samp, i.uv) * 4.0;
    c += textureSample(src, samp, i.uv + vec2<f32>(-t.x, 0.0)) * 2.0;
    c += textureSample(src, samp, i.uv + vec2<f32>(t.x, 0.0)) * 2.0;
    c += textureSample(src, samp, i.uv + vec2<f32>(0.0, -t.y)) * 2.0;
    c += textureSample(src, samp, i.uv + vec2<f32>(0.0, t.y)) * 2.0;
    c += textureSample(src, samp, i.uv + vec2<f32>(-t.x, -t.y));
    c += textureSample(src, samp, i.uv + vec2<f32>(t.x, -t.y));
    c += textureSample(src, samp, i.uv + vec2<f32>(-t.x, t.y));
    c += textureSample(src, samp, i.uv + vec2<f32>(t.x, t.y));
    return vec4<f32>(c.rgb / 16.0, 1.0);
}

@fragment
fn fs_composite(i: FullOut) -> @location(0) vec4<f32> {
    var c = textureSample(src, samp, i.uv).rgb;
    if p.strength > 0.0 {
        c += textureSample(bloom, samp, i.uv).rgb * p.strength;
    }
    // Soft knee: colours stay as designed up to 0.8, brighter ones roll off instead of clipping.
    let knee = vec3<f32>(0.8);
    let over = max(c - knee, vec3<f32>(0.0));
    c = select(c, knee + 0.2 * (1.0 - exp(-over / 0.2)), c > knee);
    if p.vignette > 0.0 {
        let d = length((i.uv - 0.5) * vec2<f32>(1.0, 0.8)) * 1.6;
        c *= 1.0 - p.vignette * smoothstep(0.45, 1.0, d);
    }
    if p.srgb_out == 1u {
        return vec4<f32>(c, 1.0);
    }
    return vec4<f32>(linear_to_srgb(c), 1.0);
}
