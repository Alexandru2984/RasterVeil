// GPU filters: ports of engine-filters `blur.rs` and `stylize.rs` for one
// processing chunk (see engine-tools `RegionJob`).
//
// Data flow for one chunk:
//   gather   layer tiles (arena) → src            (input rect = chunk + halo)
//   blur     src → a → b                          (separable or box passes)
//   finish   src, b → res                         (output rect = chunk)
// `res` is read back and written into the layer by the CPU (selection,
// locks and depth conversion stay on the CPU).
//
// Buffers hold premultiplied RGBA f32, row-major over their rectangle.

const NONE: u32 = 0xFFFFFFFFu;

const DEPTH_U8: u32 = 0u;
const DEPTH_U16: u32 = 1u;

const EDGE_SOBEL: u32 = 0u;
const EDGE_PREWITT: u32 = 1u;

struct Params {
    // Rectangles (x, y, w, h) in document pixels.
    in_rect: vec4<i32>,
    out_rect: vec4<i32>,
    // Rectangle of buffer `a` (conv_h output) and of buffer `b` (blurred).
    mid_rect: vec4<i32>,
    blur_rect: vec4<i32>,
    // Layer offset (document = layer + offset), first tile of the table.
    layer_off: vec2<i32>,
    t0: vec2<i32>,
    nt: vec2<u32>,
    depth: u32,
    // Arena word offset of the U8_TO_F32 table.
    consts: u32,
    // Word offsets into `table`: tile slots, kernel weights.
    tiles: u32,
    weights: u32,
    taps: u32,
    radius: i32,
    op: u32,
    // 1: there is no blur; the "blurred" image is `src` itself.
    blur_src: u32,
    amount: f32,
    threshold: f32,
    norm: f32,
    _pad: u32,
}

@group(0) @binding(0) var<storage, read> arena: array<u32>;
@group(0) @binding(1) var<storage, read_write> src: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read_write> a: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read_write> b: array<vec4<f32>>;
@group(0) @binding(4) var<storage, read_write> res: array<vec4<f32>>;
@group(0) @binding(5) var<storage, read> table: array<u32>;
@group(0) @binding(6) var<uniform> p: Params;

fn arena_f32(i: u32) -> f32 {
    return bitcast<f32>(arena[i]);
}

fn index(r: vec4<i32>, x: i32, y: i32) -> u32 {
    return u32((y - r.y) * r.z + (x - r.x));
}

// Pixel (x, y) of a buffer covering `r`, with coordinates clamped to it
// (ImageBuf::get_clamped).
fn clamped(r: vec4<i32>, x: i32, y: i32) -> u32 {
    return index(r, clamp(x, r.x, r.x + r.z - 1), clamp(y, r.y, r.y + r.w - 1));
}

fn inside(r: vec4<i32>, id: vec3<u32>) -> bool {
    return i32(id.x) < r.z && i32(id.y) < r.w;
}

// ------------------------------------------------------------------ gather

// Premultiplied layer pixel at layer coordinates (Tile::read_premul).
fn layer_px(lx: i32, ly: i32) -> vec4<f32> {
    let tx = (lx >> 8u) - p.t0.x;
    let ty = (ly >> 8u) - p.t0.y;
    if tx < 0 || ty < 0 || u32(tx) >= p.nt.x || u32(ty) >= p.nt.y {
        return vec4<f32>(0.0);
    }
    let slot = table[p.tiles + u32(ty) * p.nt.x + u32(tx)];
    if slot == NONE {
        return vec4<f32>(0.0);
    }
    let local = u32((ly & 255) * 256 + (lx & 255));
    switch p.depth {
        case DEPTH_U8: {
            let w = arena[slot + local];
            let al = arena_f32(p.consts + (w >> 24u));
            return vec4<f32>(
                arena_f32(p.consts + (w & 0xFFu)) * al,
                arena_f32(p.consts + ((w >> 8u) & 0xFFu)) * al,
                arena_f32(p.consts + ((w >> 16u) & 0xFFu)) * al,
                al,
            );
        }
        case DEPTH_U16: {
            let k = bitcast<f32>(0x37800080u); // 1.0 / 65535.0 as f32
            let w0 = arena[slot + local * 2u];
            let w1 = arena[slot + local * 2u + 1u];
            let al = f32(w1 >> 16u) * k;
            return vec4<f32>(
                f32(w0 & 0xFFFFu) * k * al,
                f32(w0 >> 16u) * k * al,
                f32(w1 & 0xFFFFu) * k * al,
                al,
            );
        }
        default: {
            let o = slot + local * 4u;
            let al = clamp(arena_f32(o + 3u), 0.0, 1.0);
            return vec4<f32>(arena_f32(o) * al, arena_f32(o + 1u) * al, arena_f32(o + 2u) * al, al);
        }
    }
}

@compute @workgroup_size(16, 16)
fn gather(@builtin(global_invocation_id) id: vec3<u32>) {
    let r = p.in_rect;
    if !inside(r, id) {
        return;
    }
    let x = r.x + i32(id.x);
    let y = r.y + i32(id.y);
    src[index(r, x, y)] = layer_px(x - p.layer_off.x, y - p.layer_off.y);
}

// -------------------------------------------------------------------- blur

fn weight(k: u32) -> f32 {
    return bitcast<f32>(table[p.weights + k]);
}

// Horizontal pass of `convolve_separable`: rows of the mid rectangle.
@compute @workgroup_size(16, 16)
fn conv_h(@builtin(global_invocation_id) id: vec3<u32>) {
    let m = p.mid_rect;
    if !inside(m, id) {
        return;
    }
    let x = m.x + i32(id.x);
    let y = m.y + i32(id.y);
    let r = p.in_rect;
    let sy = clamp(y, r.y, r.y + r.w - 1);
    var acc = vec4<f32>(0.0);
    for (var k = 0u; k < p.taps; k++) {
        let sx = clamp(x + i32(k) - p.radius, r.x, r.x + r.z - 1);
        acc += src[index(r, sx, sy)] * weight(k);
    }
    a[index(m, x, y)] = acc;
}

// Vertical pass of `convolve_separable` into `b` (the output rectangle).
@compute @workgroup_size(16, 16)
fn conv_v(@builtin(global_invocation_id) id: vec3<u32>) {
    let o = p.blur_rect;
    if !inside(o, id) {
        return;
    }
    let x = o.x + i32(id.x);
    let y = o.y + i32(id.y);
    var acc = vec4<f32>(0.0);
    for (var k = 0u; k < p.taps; k++) {
        acc += a[index(p.mid_rect, x, y + i32(k) - p.radius)] * weight(k);
    }
    b[index(o, x, y)] = acc;
}

// Box passes over the whole input rectangle (`box_pass`): one invocation
// per row or column keeps the CPU's running sum, in the same order, so the
// results are bit-identical (additions and the final product are correctly
// rounded in WGSL; there is no multiply-add to contract).
const FROM_SRC: u32 = 0u;
const FROM_A: u32 = 1u;
const FROM_B: u32 = 2u;

fn box_read(source: u32, i: u32) -> vec4<f32> {
    switch source {
        case FROM_SRC: {
            return src[i];
        }
        case FROM_A: {
            return a[i];
        }
        default: {
            return b[i];
        }
    }
}

fn box_index(line: i32, pos: i32, len: i32, horizontal: bool) -> u32 {
    let q = clamp(pos, 0, len - 1);
    if horizontal {
        return u32(line * p.in_rect.z + q);
    }
    return u32(q * p.in_rect.z + line);
}

// Horizontal passes write `a`, vertical passes write `b`.
fn box_line(line: i32, horizontal: bool, source: u32) {
    var len = p.in_rect.w;
    var lines = p.in_rect.z;
    if horizontal {
        len = p.in_rect.z;
        lines = p.in_rect.w;
    }
    if line >= lines {
        return;
    }
    let r = p.radius;
    var acc = vec4<f32>(0.0);
    for (var q = -r; q <= r; q++) {
        acc += box_read(source, box_index(line, q, len, horizontal));
    }
    for (var pos = 0; pos < len; pos++) {
        let o = box_index(line, pos, len, horizontal);
        if horizontal {
            a[o] = acc * p.norm;
        } else {
            b[o] = acc * p.norm;
        }
        let add = box_read(source, box_index(line, pos + r + 1, len, horizontal));
        let sub = box_read(source, box_index(line, pos - r, len, horizontal));
        acc += add - sub;
    }
}

@compute @workgroup_size(64)
fn box_h_src(@builtin(global_invocation_id) id: vec3<u32>) {
    box_line(i32(id.x), true, FROM_SRC);
}

@compute @workgroup_size(64)
fn box_h_b(@builtin(global_invocation_id) id: vec3<u32>) {
    box_line(i32(id.x), true, FROM_B);
}

@compute @workgroup_size(64)
fn box_v(@builtin(global_invocation_id) id: vec3<u32>) {
    box_line(i32(id.x), false, FROM_A);
}

// ------------------------------------------------------------------ finish

fn src_at(x: i32, y: i32) -> vec4<f32> {
    return src[clamped(p.in_rect, x, y)];
}

fn blurred(x: i32, y: i32) -> vec4<f32> {
    if p.blur_src == 1u {
        return src_at(x, y);
    }
    return b[index(p.blur_rect, x, y)];
}

fn straight(c: vec4<f32>) -> vec3<f32> {
    if c.w > 0.0 {
        return vec3<f32>(c.x / c.w, c.y / c.w, c.z / c.w);
    }
    return vec3<f32>(0.0);
}

fn premul(c: vec3<f32>, al: f32) -> vec4<f32> {
    return vec4<f32>(clamp(c.x, 0.0, 1.0) * al, clamp(c.y, 0.0, 1.0) * al, clamp(c.z, 0.0, 1.0) * al, al);
}

fn luminosity(c: vec3<f32>) -> f32 {
    return 0.3 * c.x + 0.59 * c.y + 0.11 * c.z;
}

fn out_pos(id: vec3<u32>) -> vec2<i32> {
    return vec2<i32>(p.out_rect.x + i32(id.x), p.out_rect.y + i32(id.y));
}

@compute @workgroup_size(16, 16)
fn out_blur(@builtin(global_invocation_id) id: vec3<u32>) {
    if !inside(p.out_rect, id) {
        return;
    }
    let q = out_pos(id);
    res[index(p.out_rect, q.x, q.y)] = blurred(q.x, q.y);
}

// `unsharp_mask`: orig + amount·(orig − blur) where |orig − blur| ≥ threshold.
@compute @workgroup_size(16, 16)
fn out_unsharp(@builtin(global_invocation_id) id: vec3<u32>) {
    if !inside(p.out_rect, id) {
        return;
    }
    let q = out_pos(id);
    let o = src_at(q.x, q.y);
    let so = straight(o);
    let sb = straight(blurred(q.x, q.y));
    var c = so;
    for (var k = 0; k < 3; k++) {
        let d = so[k] - sb[k];
        if abs(d) >= p.threshold {
            c[k] = so[k] + p.amount * d;
        }
    }
    res[index(p.out_rect, q.x, q.y)] = premul(c, o.w);
}

// `high_pass`: 0.5 + orig − blur.
@compute @workgroup_size(16, 16)
fn out_high_pass(@builtin(global_invocation_id) id: vec3<u32>) {
    if !inside(p.out_rect, id) {
        return;
    }
    let q = out_pos(id);
    let o = src_at(q.x, q.y);
    let so = straight(o);
    let sb = straight(blurred(q.x, q.y));
    res[index(p.out_rect, q.x, q.y)] = premul(vec3<f32>(0.5 + so.x - sb.x, 0.5 + so.y - sb.y, 0.5 + so.z - sb.z), o.w);
}

// `sharpen` (`convolve3` with the sharpen kernel, bias 0).
@compute @workgroup_size(16, 16)
fn out_sharpen(@builtin(global_invocation_id) id: vec3<u32>) {
    if !inside(p.out_rect, id) {
        return;
    }
    let q = out_pos(id);
    let s = p.amount;
    let k = array<f32, 9>(0.0, -s, 0.0, -s, 1.0 + 4.0 * s, -s, 0.0, -s, 0.0);
    var acc = vec3<f32>(0.0);
    for (var j = 0; j < 3; j++) {
        for (var i = 0; i < 3; i++) {
            let c = straight(src_at(q.x + i - 1, q.y + j - 1));
            acc += c * k[j * 3 + i];
        }
    }
    res[index(p.out_rect, q.x, q.y)] = premul(acc, src_at(q.x, q.y).w);
}

fn lum(x: i32, y: i32) -> f32 {
    return luminosity(straight(src_at(x, y)));
}

// `edge_detect`: gradient magnitude of luminosity, as gray.
@compute @workgroup_size(16, 16)
fn out_edges(@builtin(global_invocation_id) id: vec3<u32>) {
    if !inside(p.out_rect, id) {
        return;
    }
    let q = out_pos(id);
    let x = q.x;
    let y = q.y;
    var v: f32;
    if p.op == EDGE_SOBEL || p.op == EDGE_PREWITT {
        var w = 1.0;
        var norm = 3.0;
        if p.op == EDGE_SOBEL {
            w = 2.0;
            norm = 4.0;
        }
        let gx = (lum(x + 1, y - 1) + w * lum(x + 1, y) + lum(x + 1, y + 1))
            - (lum(x - 1, y - 1) + w * lum(x - 1, y) + lum(x - 1, y + 1));
        let gy = (lum(x - 1, y + 1) + w * lum(x, y + 1) + lum(x + 1, y + 1))
            - (lum(x - 1, y - 1) + w * lum(x, y - 1) + lum(x + 1, y - 1));
        v = sqrt(gx * gx + gy * gy) / norm;
    } else {
        v = abs(4.0 * lum(x, y) - lum(x - 1, y) - lum(x + 1, y) - lum(x, y - 1) - lum(x, y + 1));
    }
    res[index(p.out_rect, x, y)] = premul(vec3<f32>(v), src_at(x, y).w);
}
