struct View {
    size: vec2<f32>,
    _pad: vec2<f32>,
}
@group(0) @binding(0) var<uniform> view: View;

struct Inst {
    @location(0) a: vec2<f32>,
    @location(1) b: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) width: f32,
    @location(4) kind: u32,
}

struct Out {
    @builtin(position) pos: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) local: vec2<f32>,
    @location(2) half_size: vec2<f32>,
    @location(3) @interpolate(flat) kind: u32,
}

@vertex
fn vs(@builtin(vertex_index) vi: u32, inst: Inst) -> Out {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0),
    );
    let c = corners[vi];
    var p: vec2<f32>;
    var local: vec2<f32>;
    var hs: vec2<f32>;
    if inst.kind == 0u {
        p = mix(inst.a, inst.b, c);
        hs = abs(inst.b - inst.a) * 0.5;
        local = (c * 2.0 - 1.0) * hs;
    } else if inst.kind == 1u {
        // Disc: one pixel of padding for the soft edge.
        let r = inst.width + 1.0;
        local = (c * 2.0 - 1.0) * r;
        p = inst.a + local;
        hs = vec2<f32>(inst.width, inst.width);
    } else {
        // Segment with round ends.
        let d = inst.b - inst.a;
        let len = max(length(d), 1e-4);
        let dir = d / len;
        let n = vec2<f32>(-dir.y, dir.x);
        let hw = inst.width * 0.5 + 1.0;
        let along = mix(-hw, len + hw, c.x);
        let across = (c.y * 2.0 - 1.0) * hw;
        p = inst.a + dir * along + n * across;
        local = vec2<f32>(along - len * 0.5, across);
        hs = vec2<f32>(len * 0.5, inst.width * 0.5);
    }
    var o: Out;
    o.pos = vec4<f32>(p.x / view.size.x * 2.0 - 1.0, 1.0 - p.y / view.size.y * 2.0, 0.0, 1.0);
    o.color = inst.color;
    o.local = local;
    o.half_size = hs;
    o.kind = inst.kind;
    return o;
}

@fragment
fn fs(i: Out) -> @location(0) vec4<f32> {
    var a = 1.0;
    if i.kind == 1u {
        let d = length(i.local) - i.half_size.x;
        a = clamp(0.5 - d, 0.0, 1.0);
    } else if i.kind == 2u {
        let q = vec2<f32>(max(abs(i.local.x) - i.half_size.x, 0.0), i.local.y);
        let d = length(q) - i.half_size.y;
        a = clamp(0.5 - d, 0.0, 1.0);
    }
    return vec4<f32>(i.color.rgb, i.color.a * a);
}
