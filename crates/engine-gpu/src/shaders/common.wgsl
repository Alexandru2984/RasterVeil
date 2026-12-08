// Shared WGSL helpers: blend functions, color models and the coordinate hash.
//
// Every function here is a line-by-line port of the CPU reference
// (engine-core `blend.rs`, `rng.rs`, `pixel.rs`; engine-color `models.rs`,
// `transfer.rs`). Operation order is kept identical so that results differ
// only by the accuracy WGSL permits for division, `sqrt` and `pow`
// (documented in docs/architecture/gpu-rendering.md).

const MODE_NORMAL: u32 = 0u;
const MODE_DISSOLVE: u32 = 1u;
const MODE_DARKEN: u32 = 2u;
const MODE_MULTIPLY: u32 = 3u;
const MODE_COLOR_BURN: u32 = 4u;
const MODE_LINEAR_BURN: u32 = 5u;
const MODE_DARKER_COLOR: u32 = 6u;
const MODE_LIGHTEN: u32 = 7u;
const MODE_SCREEN: u32 = 8u;
const MODE_COLOR_DODGE: u32 = 9u;
const MODE_LINEAR_DODGE: u32 = 10u;
const MODE_LIGHTER_COLOR: u32 = 11u;
const MODE_OVERLAY: u32 = 12u;
const MODE_SOFT_LIGHT: u32 = 13u;
const MODE_HARD_LIGHT: u32 = 14u;
const MODE_VIVID_LIGHT: u32 = 15u;
const MODE_LINEAR_LIGHT: u32 = 16u;
const MODE_PIN_LIGHT: u32 = 17u;
const MODE_HARD_MIX: u32 = 18u;
const MODE_DIFFERENCE: u32 = 19u;
const MODE_EXCLUSION: u32 = 20u;
const MODE_SUBTRACT: u32 = 21u;
const MODE_DIVIDE: u32 = 22u;
const MODE_HUE: u32 = 23u;
const MODE_SATURATION: u32 = 24u;
const MODE_COLOR: u32 = 25u;
const MODE_LUMINOSITY: u32 = 26u;

fn screen_f(b: f32, s: f32) -> f32 {
    return b + s - b * s;
}

fn color_dodge(b: f32, s: f32) -> f32 {
    if b <= 0.0 {
        return 0.0;
    } else if s >= 1.0 {
        return 1.0;
    }
    return min(b / (1.0 - s), 1.0);
}

fn color_burn(b: f32, s: f32) -> f32 {
    if b >= 1.0 {
        return 1.0;
    } else if s <= 0.0 {
        return 0.0;
    }
    return 1.0 - min((1.0 - b) / s, 1.0);
}

fn hard_light(b: f32, s: f32) -> f32 {
    if s <= 0.5 {
        return b * (2.0 * s);
    }
    return screen_f(b, 2.0 * s - 1.0);
}

fn soft_light(b: f32, s: f32) -> f32 {
    if s <= 0.5 {
        return b - (1.0 - 2.0 * s) * b * (1.0 - b);
    }
    var d: f32;
    if b <= 0.25 {
        d = ((16.0 * b - 12.0) * b + 4.0) * b;
    } else {
        d = sqrt(b);
    }
    return b + (2.0 * s - 1.0) * (d - b);
}

fn vivid_light(b: f32, s: f32) -> f32 {
    if s <= 0.5 {
        return color_burn(b, 2.0 * s);
    }
    return color_dodge(b, 2.0 * (s - 0.5));
}

fn blend_channel(mode: u32, b: f32, s: f32) -> f32 {
    var r: f32 = s;
    switch mode {
        case MODE_DARKEN: { r = min(b, s); }
        case MODE_MULTIPLY: { r = b * s; }
        case MODE_COLOR_BURN: { r = color_burn(b, s); }
        case MODE_LINEAR_BURN: { r = b + s - 1.0; }
        case MODE_LIGHTEN: { r = max(b, s); }
        case MODE_SCREEN: { r = screen_f(b, s); }
        case MODE_COLOR_DODGE: { r = color_dodge(b, s); }
        case MODE_LINEAR_DODGE: { r = b + s; }
        case MODE_OVERLAY: { r = hard_light(s, b); }
        case MODE_SOFT_LIGHT: { r = soft_light(b, s); }
        case MODE_HARD_LIGHT: { r = hard_light(b, s); }
        case MODE_VIVID_LIGHT: { r = vivid_light(b, s); }
        case MODE_LINEAR_LIGHT: { r = b + 2.0 * s - 1.0; }
        case MODE_PIN_LIGHT: {
            if s <= 0.5 {
                r = min(b, 2.0 * s);
            } else {
                r = max(b, 2.0 * s - 1.0);
            }
        }
        case MODE_HARD_MIX: {
            if b + s >= 1.0 {
                r = 1.0;
            } else {
                r = 0.0;
            }
        }
        case MODE_DIFFERENCE: { r = abs(b - s); }
        case MODE_EXCLUSION: { r = b + s - 2.0 * b * s; }
        case MODE_SUBTRACT: { r = b - s; }
        case MODE_DIVIDE: {
            if s <= 0.0 {
                if b <= 0.0 {
                    r = 0.0;
                } else {
                    r = 1.0;
                }
            } else {
                r = b / s;
            }
        }
        default: { r = s; }
    }
    return clamp(r, 0.0, 1.0);
}

fn lum3(c: vec3<f32>) -> f32 {
    return 0.3 * c.x + 0.59 * c.y + 0.11 * c.z;
}

fn clip_color(c: vec3<f32>) -> vec3<f32> {
    let l = lum3(c);
    let n = min(min(c.x, c.y), c.z);
    let x = max(max(c.x, c.y), c.z);
    var o = c;
    if n < 0.0 {
        let d = l - n;
        if d > 1e-9 {
            o = vec3<f32>(l + (o.x - l) * l / d, l + (o.y - l) * l / d, l + (o.z - l) * l / d);
        }
    }
    if x > 1.0 {
        let d = x - l;
        if d > 1e-9 {
            let k = 1.0 - l;
            o = vec3<f32>(l + (o.x - l) * k / d, l + (o.y - l) * k / d, l + (o.z - l) * k / d);
        }
    }
    return clamp(o, vec3<f32>(0.0), vec3<f32>(1.0));
}

fn set_lum(c: vec3<f32>, l: f32) -> vec3<f32> {
    let d = l - lum3(c);
    return clip_color(vec3<f32>(c.x + d, c.y + d, c.z + d));
}

fn sat3(c: vec3<f32>) -> f32 {
    return max(max(c.x, c.y), c.z) - min(min(c.x, c.y), c.z);
}

fn set_sat(c: vec3<f32>, s: f32) -> vec3<f32> {
    let mx = max(max(c.x, c.y), c.z);
    let mn = min(min(c.x, c.y), c.z);
    let range = mx - mn;
    var o = vec3<f32>(0.0);
    if range > 1e-9 {
        o = vec3<f32>((c.x - mn) * s / range, (c.y - mn) * s / range, (c.z - mn) * s / range);
    }
    return o;
}

fn blend_color(mode: u32, cb: vec3<f32>, cs: vec3<f32>) -> vec3<f32> {
    switch mode {
        case MODE_HUE: { return set_lum(set_sat(cs, sat3(cb)), lum3(cb)); }
        case MODE_SATURATION: { return set_lum(set_sat(cb, sat3(cs)), lum3(cb)); }
        case MODE_COLOR: { return set_lum(cs, lum3(cb)); }
        case MODE_LUMINOSITY: { return set_lum(cb, lum3(cs)); }
        case MODE_DARKER_COLOR: {
            if lum3(cs) < lum3(cb) {
                return cs;
            }
            return cb;
        }
        case MODE_LIGHTER_COLOR: {
            if lum3(cs) > lum3(cb) {
                return cs;
            }
            return cb;
        }
        default: {
            return vec3<f32>(
                blend_channel(mode, cb.x, cs.x),
                blend_channel(mode, cb.y, cs.y),
                blend_channel(mode, cb.z, cs.z),
            );
        }
    }
}

// ---------------------------------------------------------------------------
// 64-bit arithmetic for the coordinate hash (WGSL has no u64): vec2(lo, hi).

fn mul_wide(a: u32, b: u32) -> vec2<u32> {
    let a0 = a & 0xFFFFu;
    let a1 = a >> 16u;
    let b0 = b & 0xFFFFu;
    let b1 = b >> 16u;
    let p00 = a0 * b0;
    let p01 = a0 * b1;
    let p10 = a1 * b0;
    let p11 = a1 * b1;
    let mid = (p00 >> 16u) + (p01 & 0xFFFFu) + (p10 & 0xFFFFu);
    let lo = (p00 & 0xFFFFu) | (mid << 16u);
    let hi = p11 + (p01 >> 16u) + (p10 >> 16u) + (mid >> 16u);
    return vec2<u32>(lo, hi);
}

fn mul64(a: vec2<u32>, b: vec2<u32>) -> vec2<u32> {
    let w = mul_wide(a.x, b.x);
    return vec2<u32>(w.x, w.y + a.x * b.y + a.y * b.x);
}

fn xor64(a: vec2<u32>, b: vec2<u32>) -> vec2<u32> {
    return vec2<u32>(a.x ^ b.x, a.y ^ b.y);
}

// Logical right shift by 0 < n < 32.
fn shr64(a: vec2<u32>, n: u32) -> vec2<u32> {
    return vec2<u32>((a.x >> n) | (a.y << (32u - n)), a.y >> n);
}

fn rotl64_31(a: vec2<u32>) -> vec2<u32> {
    // (a << 31) | (a >> 33)
    let shl = vec2<u32>(a.x << 31u, (a.y << 31u) | (a.x >> 1u));
    let shr = vec2<u32>(a.y >> 1u, 0u);
    return vec2<u32>(shl.x | shr.x, shl.y | shr.y);
}

// Port of `engine_core::rng::hash01`.
fn hash01(x: i32, y: i32, seed: vec2<u32>) -> f32 {
    var h = xor64(seed, vec2<u32>(0x27220A95u, 0x517CC1B7u));
    h = xor64(h, mul64(vec2<u32>(bitcast<u32>(x), 0u), vec2<u32>(0x7F4A7C15u, 0x9E3779B9u)));
    h = mul64(rotl64_31(h), vec2<u32>(0x1CE4E5B9u, 0xBF58476Du));
    h = xor64(h, mul64(vec2<u32>(bitcast<u32>(y), 0u), vec2<u32>(0x27D4EB4Fu, 0xC2B2AE3Du)));
    h = mul64(xor64(h, shr64(h, 29u)), vec2<u32>(0x133111EBu, 0x94D049BBu));
    h = xor64(h, vec2<u32>(h.y, 0u));
    // (h >> 40) / 2^24: exact (24-bit integer times a power of two).
    return f32(h.y >> 8u) * 5.9604644775390625e-8;
}

// ---------------------------------------------------------------------------
// Color models (engine-color).

fn rem_euclid(x: f32, m: f32) -> f32 {
    let r = x - m * trunc(x / m);
    if r < 0.0 {
        return r + m;
    }
    return r;
}

fn hue_of(r: f32, g: f32, b: f32, mx: f32, d: f32) -> f32 {
    var h: f32;
    if mx == r {
        h = rem_euclid((g - b) / d, 6.0);
    } else if mx == g {
        h = (b - r) / d + 2.0;
    } else {
        h = (r - g) / d + 4.0;
    }
    return rem_euclid(h * 60.0, 360.0);
}

// Returns (h, s, l).
fn rgb_to_hsl(c: vec3<f32>) -> vec3<f32> {
    let mx = max(max(c.x, c.y), c.z);
    let mn = min(min(c.x, c.y), c.z);
    let l = (mx + mn) * 0.5;
    let d = mx - mn;
    if d < 1e-7 {
        return vec3<f32>(0.0, 0.0, l);
    }
    var s: f32;
    if l > 0.5 {
        s = d / (2.0 - mx - mn);
    } else {
        s = d / (mx + mn);
    }
    return vec3<f32>(hue_of(c.x, c.y, c.z, mx, d), s, l);
}

fn hue_to_rgb(p: f32, q: f32, t_in: f32) -> f32 {
    var t = t_in;
    if t < 0.0 {
        t += 1.0;
    }
    if t > 1.0 {
        t -= 1.0;
    }
    if t < 1.0 / 6.0 {
        return p + (q - p) * 6.0 * t;
    } else if t < 0.5 {
        return q;
    } else if t < 2.0 / 3.0 {
        return p + (q - p) * (2.0 / 3.0 - t) * 6.0;
    }
    return p;
}

fn hsl_to_rgb(h_in: f32, s: f32, l: f32) -> vec3<f32> {
    if s <= 0.0 {
        return vec3<f32>(l, l, l);
    }
    var q: f32;
    if l < 0.5 {
        q = l * (1.0 + s);
    } else {
        q = l + s - l * s;
    }
    let p = 2.0 * l - q;
    let h = rem_euclid(h_in, 360.0) / 360.0;
    return vec3<f32>(hue_to_rgb(p, q, h + 1.0 / 3.0), hue_to_rgb(p, q, h), hue_to_rgb(p, q, h - 1.0 / 3.0));
}

fn srgb_to_linear(v: f32) -> f32 {
    if v <= 0.04045 {
        return v / 12.92;
    }
    return pow((v + 0.055) / 1.055, 2.4);
}

fn linear_to_srgb(v: f32) -> f32 {
    if v <= 0.0031308 {
        return v * 12.92;
    }
    return 1.055 * pow(max(v, 0.0), 1.0 / 2.4) - 0.055;
}
