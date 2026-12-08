// Viewport presentation: samples the composite cache (packed premultiplied
// RGBA8 tiles with mips) through the view transform and composites it over
// a screen-space checkerboard. Port of engine-render `viewport.rs`
// (`render_view`), including its integer rounding.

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
}

@group(0) @binding(0) var<uniform> view: View;
@group(0) @binding(1) var<storage, read> cache: array<u32>;
@group(0) @binding(2) var<storage, read> pages: array<u32>;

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
    let cs = max(view.checker, 1u);
    var checker = rgb(view.dark);
    if ((sx / cs) + (sy / cs)) % 2u == 0u {
        checker = rgb(view.light);
    }
    let ia = 255u - p.w;
    let o = min(p.xyz + (checker * ia + 127u) / 255u, vec3<u32>(255u));
    return vec4<f32>(vec3<f32>(o) / 255.0, 1.0);
}
