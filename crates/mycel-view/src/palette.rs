//! Mycel's colours: Royal Velvet violets, amber for whatever is active, green as the second hue.
//! Values are sRGB 0..1 unless a function says linear.

pub type Rgb = [f32; 3];

pub const fn hex(h: u32) -> Rgb {
    [((h >> 16) & 0xff) as f32 / 255.0, ((h >> 8) & 0xff) as f32 / 255.0, (h & 0xff) as f32 / 255.0]
}

pub const PAGE: Rgb = hex(0x0A001F);
pub const PANEL: Rgb = hex(0x10002B);
pub const LINE: Rgb = hex(0x3C096C);
pub const DEEP: Rgb = hex(0x240046);
pub const VIOLET: Rgb = hex(0x9D4EDD);
pub const LILAC: Rgb = hex(0xC77DFF);
pub const TEXT: Rgb = hex(0xC9B8E8);
pub const DIM: Rgb = hex(0x7C66A8);
pub const AMBER: Rgb = hex(0xE8A33D);
pub const GREEN: Rgb = hex(0x5BBF8A);
pub const MINT: Rgb = hex(0x9BE3BC);

/// Bar colours from low to high value.
pub const RAMP_VIOLET: [Rgb; 5] = [hex(0x3C096C), hex(0x5A189A), hex(0x9D4EDD), hex(0xC77DFF), hex(0xE0AAFF)];
/// The same for things that are finished or belong to the second set.
pub const RAMP_GREEN: [Rgb; 5] = [hex(0x14442F), hex(0x2E8B63), hex(0x5BBF8A), hex(0x9BE3BC), hex(0xD6F7E6)];
/// Series colours for line views, alternating the two hues so neighbours never match.
pub const SERIES: [Rgb; 8] =
    [hex(0xC77DFF), hex(0x5BBF8A), hex(0xE0AAFF), hex(0x9BE3BC), hex(0x9D4EDD), hex(0x2E8B63), hex(0xB79AE6), hex(0xD6F7E6)];

pub fn ramp(stops: &[Rgb], t: f32) -> Rgb {
    let t = if t.is_finite() { t.clamp(0.0, 1.0) } else { 0.0 };
    let x = t * (stops.len() - 1) as f32;
    let i = (x as usize).min(stops.len() - 2);
    let f = x - i as f32;
    let (a, b) = (stops[i], stops[i + 1]);
    [a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f, a[2] + (b[2] - a[2]) * f]
}

pub fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let t = t.clamp(0.0, 1.0);
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

fn channel_to_linear(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

pub fn to_linear(c: Rgb) -> Rgb {
    [channel_to_linear(c[0]), channel_to_linear(c[1]), channel_to_linear(c[2])]
}

/// Linear RGBA for the GPU, with `gain` above 1 to make something bloom.
pub fn lin(c: Rgb, alpha: f32, gain: f32) -> [f32; 4] {
    let l = to_linear(c);
    [l[0] * gain, l[1] * gain, l[2] * gain, alpha]
}

pub fn to_u8(c: Rgb) -> [u8; 3] {
    [(c[0] * 255.0).round() as u8, (c[1] * 255.0).round() as u8, (c[2] * 255.0).round() as u8]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ramp_ends_and_middle() {
        assert_eq!(ramp(&RAMP_VIOLET, 0.0), RAMP_VIOLET[0]);
        assert_eq!(ramp(&RAMP_VIOLET, 1.0), RAMP_VIOLET[4]);
        assert_eq!(ramp(&RAMP_VIOLET, 0.5), RAMP_VIOLET[2]);
        assert_eq!(ramp(&RAMP_VIOLET, f32::NAN), RAMP_VIOLET[0]);
        assert_eq!(to_u8(PANEL), [0x10, 0x00, 0x2B]);
    }
}
