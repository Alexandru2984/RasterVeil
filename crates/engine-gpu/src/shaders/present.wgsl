// Viewport presentation: samples the composite cache (packed premultiplied
// RGBA8 tiles with mips) through the view transform, converts documents in
// another working space to sRGB, and composites the result over a
// screen-space checkerboard. Port of engine-render `viewport.rs`
// (`render_view`) and `display.rs`, including their integer arithmetic.

const TILE_PX: u32 = 65536u;
const NONE: u32 = 0xFFFFFFFFu;

struct View {
    // Screen → document affine (x' = a·x + c·y + e, y' = b·x + d·y + f),
    // expressed relative to `origin` (document coordinates) for precision.
    a: f32,
    b: f32,
    c: f32,
    d: f32,
    e: f32,
    f: f32,
    doc_w: f32,
    doc_h: f32,
    scale: f32,
    nearest: u32,
    lw: i32,
    lh: i32,
    t0x: i32,
    t0y: i32,
    nx: u32,
    ny: u32,
    checker: u32,
    light: u32,
    dark: u32,
    workspace: u32,
    // Display conversion (0 = none): fixed-point matrix with 12 fractional
    // bits, row-major.
    display: u32,
    m00: i32,
    m01: i32,
    m02: i32,
    m10: i32,
    m11: i32,
    m12: i32,
    m20: i32,
    m21: i32,
    m22: i32,
    // View transform (0 = none, engine-render `ViewLut`) and its gamut
    // warning color, packed RGB.
    lut: u32,
    warning: u32,
}

@group(0) @binding(0) var<uniform> view: View;
@group(0) @binding(1) var<storage, read> cache: array<u32>;
@group(0) @binding(2) var<storage, read> pages: array<u32>;
// 256 decode entries (16-bit linear light), then 65536 encode entries
// (linear → sRGB 8-bit) packed four per word.
@group(0) @binding(3) var<storage, read> display_lut: array<u32>;
// 33³ grid points (red fastest): RGB and a gamut flag, 16 bits each.
@group(0) @binding(4) var<storage, read> view_lut: array<u32>;

const LUT_LAST: u32 = 32u;

fn lut_at(r: u32, g: u32, b: u32) -> vec4<u32> {
    let i = ((b * 33u + g) * 33u + r) * 2u;
    let w0 = view_lut[i];
    let w1 = view_lut[i + 1u];
    return vec4<u32>(w0 & 0xFFFFu, w0 >> 16u, w1 & 0xFFFFu, w1 >> 16u);
}

fn lerp_lut(x: vec4<u32>, y: vec4<u32>, t: u32) -> vec4<u32> {
    return (x * (255u - t) + y * t + 127u) / 255u;
}

// View transform of a premultiplied pixel (engine-render display.rs
// `ViewLut::apply`): integer trilinear interpolation.
fn apply_lut(p: vec4<u32>) -> vec4<u32> {
    let a = p.w;
    if view.lut == 0u || a == 0u {
        return p;
    }
    var s = p.xyz;
    if a != 255u {
        s = min((p.xyz * 255u + a / 2u) / a, vec3<u32>(255u));
    }
    let pos = s * LUT_LAST;
    let i0 = pos / 255u;
    let f = pos % 255u;
    let i1 = min(i0 + 1u, vec3<u32>(LUT_LAST));
    let c00 = lerp_lut(lut_at(i0.x, i0.y, i0.z), lut_at(i1.x, i0.y, i0.z), f.x);
    let c10 = lerp_lut(lut_at(i0.x, i1.y, i0.z), lut_at(i1.x, i1.y, i0.z), f.x);
    let c01 = lerp_lut(lut_at(i0.x, i0.y, i1.z), lut_at(i1.x, i0.y, i1.z), f.x);
    let c11 = lerp_lut(lut_at(i0.x, i1.y, i1.z), lut_at(i1.x, i1.y, i1.z), f.x);
    let c = lerp_lut(lerp_lut(c00, c10, f.y), lerp_lut(c01, c11, f.y), f.z);
    var e = (c.xyz * 255u + 32767u) / 65535u;
    if c.w >= 32768u {
        e = vec3<u32>(view.warning & 0xFFu, (view.warning >> 8u) & 0xFFu, (view.warning >> 16u) & 0xFFu);
    }
    if a == 255u {
        return vec4<u32>(e, a);
    }
    return vec4<u32>((e * a + 127u) / 255u, a);
}

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    // One triangle covering the viewport.
    let x = f32((i << 1u) & 2u) * 2.0 - 1.0;
    let y = f32(i & 2u) * 2.0 - 1.0;
    return vec4<f32>(x, y, 0.0, 1.0);
}

fn unpack(w: u32) -> vec4<u32> {
    return vec4<u32>(w & 0xFFu, (w >> 8u) & 0xFFu, (w >> 16u) & 0xFFu, w >> 24u);
}

fn fetch(lx: i32, ly: i32) -> vec4<u32> {
    if lx < 0 || ly < 0 || lx >= view.lw || ly >= view.lh {
        return vec4<u32>(0u);
    }
    let tx = (lx >> 8u) - view.t0x;
    let ty = (ly >> 8u) - view.t0y;
    if tx < 0 || ty < 0 || u32(tx) >= view.nx || u32(ty) >= view.ny {
        return vec4<u32>(0u);
    }
    let slot = pages[u32(ty) * view.nx + u32(tx)];
    if slot == NONE {
        return vec4<u32>(0u);
    }
    return unpack(cache[slot * TILE_PX + u32((ly & 255) * 256 + (lx & 255))]);
}

fn encode_srgb(v: i32) -> u32 {
    let i = u32(clamp(v, 0, 65535));
    let w = display_lut[256u + (i >> 2u)];
    return (w >> ((i & 3u) * 8u)) & 0xFFu;
}

// Working space → sRGB for a premultiplied pixel (engine-render display.rs).
fn to_display(p: vec4<u32>) -> vec4<u32> {
    let a = p.w;
    if view.display == 0u || a == 0u {
        return p;
    }
    var s = p.xyz;
    if a != 255u {
        s = min((p.xyz * 255u + a / 2u) / a, vec3<u32>(255u));
    }
    let l = vec3<i32>(i32(display_lut[s.x]), i32(display_lut[s.y]), i32(display_lut[s.z]));
    let r = (view.m00 * l.x + view.m01 * l.y + view.m02 * l.z + 2048) >> 12u;
    let g = (view.m10 * l.x + view.m11 * l.y + view.m12 * l.z + 2048) >> 12u;
    let b = (view.m20 * l.x + view.m21 * l.y + view.m22 * l.z + 2048) >> 12u;
    let e = vec3<u32>(encode_srgb(r), encode_srgb(g), encode_srgb(b));
    if a == 255u {
        return vec4<u32>(e, a);
    }
    return vec4<u32>((e * a + 127u) / 255u, a);
}

fn rgb(w: u32) -> vec3<u32> {
    return vec3<u32>(w & 0xFFu, (w >> 8u) & 0xFFu, (w >> 16u) & 0xFFu);
}

@fragment
fn fs(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let sx = u32(pos.x);
    let sy = u32(pos.y);
    let fx_s = f32(sx) + 0.5;
    let fy_s = f32(sy) + 0.5;
    let px = view.a * fx_s + view.c * fy_s + view.e;
    let py = view.b * fx_s + view.d * fy_s + view.f;
    if px < 0.0 || py < 0.0 || px >= view.doc_w || py >= view.doc_h {
        return vec4<f32>(vec3<f32>(rgb(view.workspace)) / 255.0, 1.0);
    }
    var p: vec4<u32>;
    if view.nearest != 0u {
        p = fetch(i32(floor(px)), i32(floor(py)));
    } else {
        let fx = px / view.scale - 0.5;
        let fy = py / view.scale - 0.5;
        let x0 = floor(fx);
        let y0 = floor(fy);
        let tx = fx - x0;
        let ty = fy - y0;
        let xi = i32(x0);
        let yi = i32(y0);
        let xa = clamp(xi, 0, view.lw - 1);
        let xb = clamp(xi + 1, 0, view.lw - 1);
        let ya = clamp(yi, 0, view.lh - 1);
        let yb = clamp(yi + 1, 0, view.lh - 1);
        let a = vec4<f32>(fetch(xa, ya));
        let b = vec4<f32>(fetch(xb, ya));
        let c = vec4<f32>(fetch(xa, yb));
        let d = vec4<f32>(fetch(xb, yb));
        let top = a + (b - a) * tx;
        let bot = c + (d - c) * tx;
        p = vec4<u32>(top + (bot - top) * ty + 0.5);
    }
    p = to_display(apply_lut(p));
    let cs = max(view.checker, 1u);
    var checker = rgb(view.dark);
    if ((sx / cs) + (sy / cs)) % 2u == 0u {
        checker = rgb(view.light);
    }
    let ia = 255u - p.w;
    let o = min(p.xyz + (checker * ia + 127u) / 255u, vec3<u32>(255u));
    return vec4<f32>(vec3<f32>(o) / 255.0, 1.0);
}
