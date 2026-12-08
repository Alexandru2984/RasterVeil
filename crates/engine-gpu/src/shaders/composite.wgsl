// GPU compositor: executes a compositing plan (crate::plan) on batches of
// 256×256 output tiles. Port of engine-render `composite.rs` and
// engine-filters `adjust.rs`; see common.wgsl for the shared math.
//
// Buffers:
//   arena   – read-only words: layer tiles (raw straight RGBA at the layer's
//             depth), mask tiles (u8), lookup tables, CPU-provided content.
//   stack   – premultiplied f32 working tiles, [level][batch tile][pixel].
//   ops     – one record per plan operation (shared by all tiles).
//   recs    – per (operation, tile): arena slots and tile coordinates.
//   origins – per batch tile: document origin and output cache slot.
//   cache   – composite cache: packed premultiplied RGBA8 tiles.

const TILE: u32 = 256u;
const TILE_PX: u32 = 65536u;
const NONE: u32 = 0xFFFFFFFFu;
const LUT_SIZE: u32 = 4096u;

const KIND_CLEAR: u32 = 0u;
const KIND_LOAD: u32 = 1u;
const KIND_BLEND: u32 = 2u;
const KIND_ATOP: u32 = 3u;
const KIND_ADJUST: u32 = 4u;
const KIND_LERP: u32 = 5u;

const SRC_U8: u32 = 0u;
const SRC_U16: u32 = 1u;
const SRC_F32: u32 = 2u;
const SRC_SOLID: u32 = 3u;
const SRC_CONTENT: u32 = 4u;
const SRC_STACK: u32 = 5u;

const MASK_NONE: u32 = 0u;
const MASK_GRID: u32 = 1u;
const MASK_VALUES: u32 = 2u;

const ADJ_LUTS: u32 = 1u;
const ADJ_EXPOSURE: u32 = 2u;
const ADJ_HUE_SAT: u32 = 3u;
const ADJ_VIBRANCE: u32 = 4u;
const ADJ_COLOR_BALANCE: u32 = 5u;
const ADJ_MATRIX: u32 = 6u;
const ADJ_BLACK_WHITE: u32 = 7u;
const ADJ_THRESHOLD: u32 = 8u;
const ADJ_GRADIENT_MAP: u32 = 9u;
const ADJ_PHOTO_FILTER: u32 = 10u;
const ADJ_SELECTIVE: u32 = 11u;
const ADJ_LUT3D: u32 = 12u;

struct Op {
    kind: u32,
    src_kind: u32,
    dst: u32,
    src_level: u32,
    mode: u32,
    mask_kind: u32,
    mask_default: f32,
    density: f32,
    fill: f32,
    opacity: f32,
    seed_lo: u32,
    seed_hi: u32,
    src_off_x: i32,
    src_off_y: i32,
    mask_off_x: i32,
    mask_off_y: i32,
    adj_kind: u32,
    adj_flags: u32,
    adj_slot: u32,
    adj_size: u32,
    _pad: vec4<u32>,
    color: vec4<f32>,
    p: array<vec4<f32>, 10>,
}

struct Rec {
    src: vec4<u32>,
    mask: vec4<u32>,
    src_tc: vec2<i32>,
    mask_tc: vec2<i32>,
    flags: u32,
    content: u32,
    values: u32,
    _pad: u32,
}

struct Dispatch {
    op: u32,
    batch: u32,
    // Constant-table slot (U8_TO_F32) in the arena.
    consts: u32,
    _pad0: u32,
    // Canvas rectangle (x, y, w, h); pixels outside resolve to transparent.
    canvas: vec4<i32>,
}

@group(0) @binding(0) var<storage, read> arena: array<u32>;
@group(0) @binding(1) var<storage, read_write> stack: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read> ops: array<Op>;
@group(0) @binding(3) var<storage, read> recs: array<Rec>;
@group(0) @binding(4) var<storage, read> origins: array<vec4<i32>>;
@group(0) @binding(5) var<uniform> disp: Dispatch;
@group(0) @binding(6) var<storage, read_write> cache: array<u32>;

fn arena_f32(i: u32) -> f32 {
    return bitcast<f32>(arena[i]);
}

fn u8_to_f32(v: u32) -> f32 {
    return arena_f32(disp.consts + v);
}

// Selects one of the (up to 2×2) tiles covering the output tile and returns
// (slot, local index), or NONE.
fn locate(slots: vec4<u32>, tc0: vec2<i32>, lx: i32, ly: i32) -> vec2<u32> {
    let tx = (lx >> 8u) - tc0.x;
    let ty = (ly >> 8u) - tc0.y;
    if tx < 0 || ty < 0 || tx > 1 || ty > 1 {
        return vec2<u32>(NONE, 0u);
    }
    let slot = slots[u32(ty * 2 + tx)];
    let local = u32((ly & 255) * 256 + (lx & 255));
    return vec2<u32>(slot, local);
}

// Premultiplied source pixel (Tile::read_premul).
fn raster_px(op: Op, rec: Rec, x: i32, y: i32) -> vec4<f32> {
    let at = locate(rec.src, rec.src_tc, x - op.src_off_x, y - op.src_off_y);
    if at.x == NONE {
        return vec4<f32>(0.0);
    }
    switch op.src_kind {
        case SRC_U8: {
            let w = arena[at.x + at.y];
            let a = u8_to_f32(w >> 24u);
            return vec4<f32>(
                u8_to_f32(w & 0xFFu) * a,
                u8_to_f32((w >> 8u) & 0xFFu) * a,
                u8_to_f32((w >> 16u) & 0xFFu) * a,
                a,
            );
        }
        case SRC_U16: {
            let k = bitcast<f32>(0x37800080u); // 1.0 / 65535.0 as f32
            let w0 = arena[at.x + at.y * 2u];
            let w1 = arena[at.x + at.y * 2u + 1u];
            let a = f32(w1 >> 16u) * k;
            return vec4<f32>(
                f32(w0 & 0xFFFFu) * k * a,
                f32(w0 >> 16u) * k * a,
                f32(w1 & 0xFFFFu) * k * a,
                a,
            );
        }
        default: {
            let o = at.x + at.y * 4u;
            let a = clamp(arena_f32(o + 3u), 0.0, 1.0);
            return vec4<f32>(arena_f32(o) * a, arena_f32(o + 1u) * a, arena_f32(o + 2u) * a, a);
        }
    }
}

fn source_px(op: Op, rec: Rec, t: u32, x: i32, y: i32, local: u32) -> vec4<f32> {
    switch op.src_kind {
        case SRC_SOLID: { return op.color; }
        case SRC_CONTENT: {
            if rec.content == NONE {
                return vec4<f32>(0.0);
            }
            let o = rec.content + local * 4u;
            return vec4<f32>(arena_f32(o), arena_f32(o + 1u), arena_f32(o + 2u), arena_f32(o + 3u));
        }
        case SRC_STACK: { return stack[(op.src_level * disp.batch + t) * TILE_PX + local]; }
        default: { return raster_px(op, rec, x, y); }
    }
}

// Effective mask value (composite.rs `mask_values`), 1 without a mask.
fn mask_px(op: Op, rec: Rec, x: i32, y: i32, local: u32) -> f32 {
    switch op.mask_kind {
        case MASK_GRID: {
            let at = locate(rec.mask, rec.mask_tc, x - op.mask_off_x, y - op.mask_off_y);
            var v = op.mask_default;
            if at.x != NONE {
                let w = arena[at.x + (at.y >> 2u)];
                v = f32((w >> ((at.y & 3u) * 8u)) & 0xFFu) * (1.0 / 255.0);
            }
            return 1.0 - op.density * (1.0 - v);
        }
        case MASK_VALUES: {
            if rec.values == NONE {
                return 1.0;
            }
            return arena_f32(rec.values + local);
        }
        default: { return 1.0; }
    }
}

// composite_row: source-over with a blend mode (src already scaled by fill·mask).
fn blend_px(op: Op, d: vec4<f32>, s: vec4<f32>, x: i32, y: i32) -> vec4<f32> {
    let opacity = op.opacity;
    if opacity <= 0.0 {
        return d;
    }
    if op.mode == MODE_NORMAL {
        if opacity >= 1.0 {
            let k = 1.0 - s.w;
            if s.w <= 0.0 {
                return d;
            }
            return vec4<f32>(s.x + d.x * k, s.y + d.y * k, s.z + d.z * k, s.w + d.w * k);
        }
        let f = opacity;
        let as_ = s.w * f;
        if f <= 0.0 || as_ <= 0.0 {
            return d;
        }
        let k = 1.0 - as_;
        return vec4<f32>(s.x * f + d.x * k, s.y * f + d.y * k, s.z * f + d.z * k, as_ + d.w * k);
    }
    if op.mode == MODE_DISSOLVE {
        let f = opacity;
        var sv = vec4<f32>(s.x * f, s.y * f, s.z * f, s.w * f);
        if sv.w > 0.0 && hash01(x, y, vec2<u32>(op.seed_lo, op.seed_hi)) < sv.w {
            let a = s.w;
            if a > 0.0 {
                let inv = 1.0 / a;
                sv = vec4<f32>(s.x * inv, s.y * inv, s.z * inv, 1.0);
            }
        } else {
            return d;
        }
        let k = 1.0 - sv.w;
        return vec4<f32>(sv.x + d.x * k, sv.y + d.y * k, sv.z + d.z * k, sv.w + d.w * k);
    }
    // composite_row_with
    let f = opacity;
    let as_ = s.w * f;
    if f <= 0.0 || as_ <= 0.0 {
        return d;
    }
    let sp = vec3<f32>(s.x * f, s.y * f, s.z * f);
    let ab = d.w;
    let k_b = 1.0 - as_;
    if ab <= 0.0 {
        return vec4<f32>(sp.x + d.x * k_b, sp.y + d.y * k_b, sp.z + d.z * k_b, as_ + ab * k_b);
    }
    let inv_ab = 1.0 / ab;
    let inv_as = 1.0 / as_;
    let cb = clamp(vec3<f32>(d.x * inv_ab, d.y * inv_ab, d.z * inv_ab), vec3<f32>(0.0), vec3<f32>(1.0));
    let cs = clamp(vec3<f32>(sp.x * inv_as, sp.y * inv_as, sp.z * inv_as), vec3<f32>(0.0), vec3<f32>(1.0));
    let bl = blend_color(op.mode, cb, cs);
    let k_s = 1.0 - ab;
    let k_bl = as_ * ab;
    return vec4<f32>(
        sp.x * k_s + d.x * k_b + k_bl * bl.x,
        sp.y * k_s + d.y * k_b + k_bl * bl.y,
        sp.z * k_s + d.z * k_b + k_bl * bl.z,
        as_ + ab * k_b,
    );
}

// composite_atop_row (clipping masks).
fn atop_px(mode: u32, d: vec4<f32>, s: vec4<f32>, opacity: f32) -> vec4<f32> {
    let as_ = s.w * opacity;
    let ab = d.w;
    if as_ <= 0.0 || ab <= 0.0 {
        return d;
    }
    let cb = vec3<f32>(d.x / ab, d.y / ab, d.z / ab);
    let cs = vec3<f32>(s.x / s.w, s.y / s.w, s.z / s.w);
    let b = blend_color(mode, cb, cs);
    let k1 = as_ * ab;
    let k2 = ab * (1.0 - as_);
    return vec4<f32>(k1 * b.x + k2 * cb.x, k1 * b.y + k2 * cb.y, k1 * b.z + k2 * cb.z, d.w);
}

// ---------------------------------------------------------------------------
// Adjustments (PreparedAdjustment::apply_rgb).

fn lut_lookup(base: u32, v: f32) -> f32 {
    let f = clamp(v, 0.0, 1.0) * f32(LUT_SIZE - 1u);
    let i = u32(f);
    if i >= LUT_SIZE - 1u {
        return arena_f32(base + LUT_SIZE - 1u);
    }
    let t = f - f32(i);
    let a = arena_f32(base + i);
    let b = arena_f32(base + i + 1u);
    return a + (b - a) * t;
}

fn sel_apply(cmy: vec3<f32>, adj: vec4<f32>, amount: f32, absolute: bool) -> vec3<f32> {
    if amount <= 0.0 {
        return cmy;
    }
    var o = cmy;
    for (var k = 0u; k < 3u; k++) {
        var base = o[k];
        if absolute {
            base = 1.0;
        }
        let delta = (adj[k] + adj.w) * base * amount;
        o[k] = clamp(o[k] + delta, 0.0, 1.0);
    }
    return o;
}

fn selective_color(c: vec3<f32>, op: Op) -> vec3<f32> {
    let absolute = (op.adj_flags & 1u) != 0u;
    let mx = max(max(c.x, c.y), c.z);
    let mn = min(min(c.x, c.y), c.z);
    let mid = c.x + c.y + c.z - mx - mn;
    var cmy = vec3<f32>(1.0 - c.x, 1.0 - c.y, 1.0 - c.z);
    if c.x == mx {
        cmy = sel_apply(cmy, op.p[0], mx - mid, absolute);
    }
    if c.y == mx {
        cmy = sel_apply(cmy, op.p[2], mx - mid, absolute);
    }
    if c.z == mx {
        cmy = sel_apply(cmy, op.p[4], mx - mid, absolute);
    }
    if c.z == mn {
        cmy = sel_apply(cmy, op.p[1], mid - mn, absolute);
    }
    if c.x == mn {
        cmy = sel_apply(cmy, op.p[3], mid - mn, absolute);
    }
    if c.y == mn {
        cmy = sel_apply(cmy, op.p[5], mid - mn, absolute);
    }
    cmy = sel_apply(cmy, op.p[6], clamp((mn - 0.5) * 2.0, 0.0, 1.0), absolute);
    cmy = sel_apply(cmy, op.p[7], 1.0 - (abs(mx - 0.5) + abs(mn - 0.5)), absolute);
    cmy = sel_apply(cmy, op.p[8], clamp((0.5 - mx) * 2.0, 0.0, 1.0), absolute);
    return vec3<f32>(1.0 - cmy.x, 1.0 - cmy.y, 1.0 - cmy.z);
}

fn lut3d_at(base: u32, size: u32, x: u32, y: u32, z: u32, k: u32) -> f32 {
    return arena_f32(base + ((z * size + y) * size + x) * 3u + k);
}

fn lut3d_sample(c: vec3<f32>, base: u32, size: u32) -> vec3<f32> {
    let n = f32(size - 1u);
    let fx = clamp(c.x, 0.0, 1.0) * n;
    let fy = clamp(c.y, 0.0, 1.0) * n;
    let fz = clamp(c.z, 0.0, 1.0) * n;
    let x0 = u32(fx);
    let y0 = u32(fy);
    let z0 = u32(fz);
    let x1 = min(x0 + 1u, size - 1u);
    let y1 = min(y0 + 1u, size - 1u);
    let z1 = min(z0 + 1u, size - 1u);
    let tx = fx - f32(x0);
    let ty = fy - f32(y0);
    let tz = fz - f32(z0);
    var o = vec3<f32>(0.0);
    for (var k = 0u; k < 3u; k++) {
        let c00 = lut3d_at(base, size, x0, y0, z0, k) * (1.0 - tx) + lut3d_at(base, size, x1, y0, z0, k) * tx;
        let c10 = lut3d_at(base, size, x0, y1, z0, k) * (1.0 - tx) + lut3d_at(base, size, x1, y1, z0, k) * tx;
        let c01 = lut3d_at(base, size, x0, y0, z1, k) * (1.0 - tx) + lut3d_at(base, size, x1, y0, z1, k) * tx;
        let c11 = lut3d_at(base, size, x0, y1, z1, k) * (1.0 - tx) + lut3d_at(base, size, x1, y1, z1, k) * tx;
        let c0 = c00 * (1.0 - ty) + c10 * ty;
        let c1 = c01 * (1.0 - ty) + c11 * ty;
        o[k] = clamp(c0 * (1.0 - tz) + c1 * tz, 0.0, 1.0);
    }
    return o;
}

fn apply_adjustment(op: Op, c: vec3<f32>) -> vec3<f32> {
    let p0 = op.p[0];
    switch op.adj_kind {
        case ADJ_LUTS: {
            var o = c;
            if (op.adj_flags & 1u) != 0u {
                o = vec3<f32>(lut_lookup(op.adj_slot, o.x), lut_lookup(op.adj_slot, o.y), lut_lookup(op.adj_slot, o.z));
            }
            if (op.adj_flags & 2u) != 0u {
                o = vec3<f32>(
                    lut_lookup(op.adj_slot + LUT_SIZE, o.x),
                    lut_lookup(op.adj_slot + 2u * LUT_SIZE, o.y),
                    lut_lookup(op.adj_slot + 3u * LUT_SIZE, o.z),
                );
            }
            return o;
        }
        case ADJ_EXPOSURE: {
            var o = vec3<f32>(0.0);
            for (var k = 0u; k < 3u; k++) {
                let lin = srgb_to_linear(c[k]) * p0.x + p0.y;
                o[k] = clamp(linear_to_srgb(pow(max(lin, 0.0), p0.z)), 0.0, 1.0);
            }
            return o;
        }
        case ADJ_HUE_SAT: {
            let hsl = rgb_to_hsl(c);
            var h: f32;
            var s: f32;
            if (op.adj_flags & 1u) != 0u {
                h = rem_euclid(p0.x, 360.0);
                s = clamp(0.25 + p0.y * 0.75, 0.0, 1.0);
            } else {
                var s2: f32;
                if p0.y >= 0.0 {
                    s2 = hsl.y + (1.0 - hsl.y) * p0.y * sqrt(hsl.y);
                } else {
                    s2 = hsl.y * (1.0 + p0.y);
                }
                h = hsl.x + p0.x;
                s = clamp(s2, 0.0, 1.0);
            }
            var l: f32;
            if p0.z >= 0.0 {
                l = hsl.z + (1.0 - hsl.z) * p0.z;
            } else {
                l = hsl.z * (1.0 + p0.z);
            }
            return hsl_to_rgb(h, s, clamp(l, 0.0, 1.0));
        }
        case ADJ_VIBRANCE: {
            let l = lum3(c);
            let cur = max(max(c.x, c.y), c.z) - min(min(c.x, c.y), c.z);
            let amt = 1.0 + p0.y + p0.x * (1.0 - cur);
            return vec3<f32>(
                clamp(l + (c.x - l) * amt, 0.0, 1.0),
                clamp(l + (c.y - l) * amt, 0.0, 1.0),
                clamp(l + (c.z - l) * amt, 0.0, 1.0),
            );
        }
        case ADJ_COLOR_BALANCE: {
            let l = lum3(c);
            let ws = clamp(1.0 - l * 2.5, 0.0, 1.0);
            let wh = clamp((l - 0.6) * 2.5, 0.0, 1.0);
            let wm = 1.0 - ws - wh;
            var o = c;
            for (var k = 0u; k < 3u; k++) {
                let d = op.p[0][k] * ws + op.p[1][k] * wm + op.p[2][k] * wh;
                o[k] = clamp(o[k] + d * 0.5, 0.0, 1.0);
            }
            if (op.adj_flags & 1u) != 0u {
                let d = l - lum3(o);
                o = vec3<f32>(clamp(o.x + d, 0.0, 1.0), clamp(o.y + d, 0.0, 1.0), clamp(o.z + d, 0.0, 1.0));
            }
            return o;
        }
        case ADJ_MATRIX: {
            var o = vec3<f32>(0.0);
            for (var k = 0u; k < 3u; k++) {
                let m = op.p[k];
                o[k] = clamp(m.x * c.x + m.y * c.y + m.z * c.z + m.w, 0.0, 1.0);
            }
            if (op.adj_flags & 1u) != 0u {
                return vec3<f32>(o.x, o.x, o.x);
            }
            return o;
        }
        case ADJ_BLACK_WHITE: {
            let hsl = rgb_to_hsl(c);
            let pos = hsl.x / 60.0;
            let i0 = u32(floor(pos)) % 6u;
            let i1 = (i0 + 1u) % 6u;
            let t = pos - floor(pos);
            let w0 = bw_weight(op, i0);
            let w1 = bw_weight(op, i1);
            let wgt = w0 * (1.0 - t) + w1 * t;
            let base = lum3(c);
            let gray = clamp(base + base * wgt * hsl.y, 0.0, 1.0);
            if (op.adj_flags & 1u) != 0u {
                let th = rgb_to_hsl(op.p[2].xyz);
                return hsl_to_rgb(th.x, th.y, gray);
            }
            return vec3<f32>(gray, gray, gray);
        }
        case ADJ_THRESHOLD: {
            var v = 0.0;
            if lum3(c) >= p0.x {
                v = 1.0;
            }
            return vec3<f32>(v, v, v);
        }
        case ADJ_GRADIENT_MAP: {
            let l = clamp(lum3(c), 0.0, 1.0);
            let i = u32(l * f32(op.adj_size - 1u) + 0.5);
            let o = op.adj_slot + i * 4u;
            let g = vec4<f32>(arena_f32(o), arena_f32(o + 1u), arena_f32(o + 2u), arena_f32(o + 3u));
            return vec3<f32>(c.x + (g.x - c.x) * g.w, c.y + (g.y - c.y) * g.w, c.z + (g.z - c.z) * g.w);
        }
        case ADJ_PHOTO_FILTER: {
            let l = lum3(c);
            var o = vec3<f32>(0.0);
            for (var k = 0u; k < 3u; k++) {
                o[k] = c[k] + (c[k] * p0[k] - c[k]) * p0.w;
            }
            if (op.adj_flags & 1u) != 0u {
                let l2 = max(lum3(o), 1e-6);
                let s = l / l2;
                o = vec3<f32>(clamp(o.x * s, 0.0, 1.0), clamp(o.y * s, 0.0, 1.0), clamp(o.z * s, 0.0, 1.0));
            }
            return o;
        }
        case ADJ_SELECTIVE: { return selective_color(c, op); }
        case ADJ_LUT3D: { return lut3d_sample(c, op.adj_slot, op.adj_size); }
        default: { return c; }
    }
}

fn bw_weight(op: Op, i: u32) -> f32 {
    if i < 4u {
        return op.p[0][i];
    }
    return op.p[1][i - 4u];
}

// adjustment_row: color = lerp(Cb, B(Cb, Cadj), t), alpha kept.
fn adjust_px(op: Op, d: vec4<f32>, m: f32) -> vec4<f32> {
    let t = op.opacity * m;
    if t <= 0.0 || d.w <= 0.0 {
        return d;
    }
    let inv = 1.0 / d.w;
    let cb = vec3<f32>(d.x * inv, d.y * inv, d.z * inv);
    // PreparedAdjustment::apply on the premultiplied copy, then un-premultiplied again.
    let adj = apply_adjustment(op, cb);
    let ap = vec3<f32>(adj.x * d.w, adj.y * d.w, adj.z * d.w);
    let ca = vec3<f32>(ap.x * inv, ap.y * inv, ap.z * inv);
    var b = ca;
    if op.mode != MODE_NORMAL {
        b = blend_color(op.mode, cb, ca);
    }
    return vec4<f32>(
        (cb.x + (b.x - cb.x) * t) * d.w,
        (cb.y + (b.y - cb.y) * t) * d.w,
        (cb.z + (b.z - cb.z) * t) * d.w,
        d.w,
    );
}

@compute @workgroup_size(16, 16, 1)
fn composite(@builtin(global_invocation_id) gid: vec3<u32>) {
    let t = gid.z;
    let op = ops[disp.op];
    let rec = recs[disp.op * disp.batch + t];
    if (rec.flags & 1u) != 0u {
        return;
    }
    let origin = origins[t];
    let x = origin.x + i32(gid.x);
    let y = origin.y + i32(gid.y);
    let local = gid.y * TILE + gid.x;
    let di = (op.dst * disp.batch + t) * TILE_PX + local;
    switch op.kind {
        case KIND_CLEAR: {
            stack[di] = vec4<f32>(0.0);
        }
        case KIND_ADJUST: {
            stack[di] = adjust_px(op, stack[di], mask_px(op, rec, x, y, local));
        }
        case KIND_LERP: {
            let before = stack[(op.src_level * disp.batch + t) * TILE_PX + local];
            let after = stack[di];
            let tt = op.opacity * mask_px(op, rec, x, y, local);
            if tt <= 0.0 {
                stack[di] = before;
            } else {
                stack[di] = before + (after - before) * tt;
            }
        }
        default: {
            var s = source_px(op, rec, t, x, y, local);
            // scale_by_mask(fill × mask)
            let f = op.fill * mask_px(op, rec, x, y, local);
            if f < 1.0 {
                s = s * f;
            }
            if op.kind == KIND_LOAD {
                stack[di] = s;
            } else if op.kind == KIND_BLEND {
                stack[di] = blend_px(op, stack[di], s, x, y);
            } else {
                stack[di] = atop_px(op.mode, stack[di], s, op.opacity);
            }
        }
    }
}

fn to_u8(v: f32) -> u32 {
    return u32(clamp(v, 0.0, 1.0) * 255.0 + 0.5);
}

// Level 0 of the stack → composite cache tile (cache.rs `write_rgba8`).
@compute @workgroup_size(16, 16, 1)
fn resolve(@builtin(global_invocation_id) gid: vec3<u32>) {
    let t = gid.z;
    let origin = origins[t];
    let x = origin.x + i32(gid.x);
    let y = origin.y + i32(gid.y);
    let local = gid.y * TILE + gid.x;
    let c = disp.canvas;
    var word = 0u;
    if x >= c.x && y >= c.y && x < c.x + c.z && y < c.y + c.w {
        let v = stack[t * TILE_PX + local];
        word = to_u8(v.x) | (to_u8(v.y) << 8u) | (to_u8(v.z) << 16u) | (to_u8(v.w) << 24u);
    }
    cache[u32(origin.z) * TILE_PX + local] = word;
}

// Mip level k from four level k−1 tiles (cache.rs `downsample_into`).
// origins[t] = (parent slot, child00, child10, child01); recs are unused and
// the fourth child slot comes from `stack`-free uniform data in origins[t + batch].
@compute @workgroup_size(16, 16, 1)
fn downsample(@builtin(global_invocation_id) gid: vec3<u32>) {
    let t = gid.z;
    let a = origins[t * 2u];
    let b = origins[t * 2u + 1u];
    let parent = u32(a.x);
    let children = vec4<u32>(u32(a.y), u32(a.z), u32(a.w), u32(b.x));
    let px = gid.x;
    let py = gid.y;
    let q = select(0u, 1u, px >= 128u) + select(0u, 2u, py >= 128u);
    let child = children[q];
    var word = 0u;
    if child != NONE {
        let cx = (px & 127u) * 2u;
        let cy = (py & 127u) * 2u;
        let base = child * TILE_PX;
        let w0 = cache[base + cy * TILE + cx];
        let w1 = cache[base + cy * TILE + cx + 1u];
        let w2 = cache[base + (cy + 1u) * TILE + cx];
        let w3 = cache[base + (cy + 1u) * TILE + cx + 1u];
        for (var k = 0u; k < 4u; k++) {
            let sh = k * 8u;
            let s = ((w0 >> sh) & 0xFFu) + ((w1 >> sh) & 0xFFu) + ((w2 >> sh) & 0xFFu) + ((w3 >> sh) & 0xFFu);
            word = word | (((s + 2u) / 4u) << sh);
        }
    }
    cache[parent * TILE_PX + py * TILE + px] = word;
}
