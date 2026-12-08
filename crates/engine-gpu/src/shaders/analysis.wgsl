// Composite histogram over GPU composite-cache tiles (port of
// engine-render `composite_histogram` / `Histogram::add_premul8`).
//
// Exactness: the CPU un-premultiplies with an f32 division and computes
// Rec. 709 luma with f32 multiply-adds. Division and fused multiply-add
// are not exactly specified in WGSL, so the per-(alpha, value) results are
// precomputed on the CPU and looked up here; the shader only adds, which is
// correctly rounded. The bins therefore match the CPU exactly.

const NONE: u32 = 0xFFFFFFFFu;
// Table layout (words from `p.tables`), each indexed by alpha * 256 + value:
//   [0, 65536)        bin of the straight value: min(v·255/a, 255) as int
//   [65536, 131072)   0.2126 · straight value (f32 bits)
//   [131072, 196608)  0.7152 · straight value
//   [196608, 262144)  0.0722 · straight value
const T_BIN: u32 = 0u;
const T_R: u32 = 65536u;
const T_G: u32 = 131072u;
const T_B: u32 = 196608u;

// Bin layout: red, green, blue, luminance, alpha (256 each), count.
const BINS: u32 = 1281u;

struct Params {
    tables: u32,
    tiles: u32,
    _pad0: u32,
    _pad1: u32,
}

// Per tile: cache slot, valid width, valid height, coverage word offset
// (NONE: every pixel counts).
@group(0) @binding(0) var<storage, read> arena: array<u32>;
@group(0) @binding(1) var<storage, read> cache: array<u32>;
@group(0) @binding(2) var<storage, read> pages: array<vec4<u32>>;
@group(0) @binding(3) var<storage, read> coverage: array<u32>;
@group(0) @binding(4) var<storage, read_write> bins: array<atomic<u32>>;
@group(0) @binding(5) var<uniform> p: Params;

var<workgroup> local: array<atomic<u32>, BINS>;

fn tbl(i: u32) -> u32 {
    return arena[p.tables + i];
}

fn tblf(i: u32) -> f32 {
    return bitcast<f32>(arena[p.tables + i]);
}

// One workgroup per tile; each thread walks one column.
@compute @workgroup_size(256)
fn histogram(@builtin(workgroup_id) wg: vec3<u32>, @builtin(local_invocation_index) t: u32) {
    for (var i = t; i < BINS; i += 256u) {
        atomicStore(&local[i], 0u);
    }
    workgroupBarrier();
    let page = pages[wg.x];
    if t < page.y {
        for (var y = 0u; y < page.z; y++) {
            let px = y * 256u + t;
            if page.w != NONE && ((coverage[page.w + px / 32u] >> (px % 32u)) & 1u) == 0u {
                continue;
            }
            let w = cache[page.x * 65536u + px];
            let al = w >> 24u;
            if al == 0u {
                continue;
            }
            let base = al * 256u;
            let r = (w & 0xFFu) + base;
            let g = ((w >> 8u) & 0xFFu) + base;
            let b = ((w >> 16u) & 0xFFu) + base;
            atomicAdd(&local[tbl(T_BIN + r)], 1u);
            atomicAdd(&local[256u + tbl(T_BIN + g)], 1u);
            atomicAdd(&local[512u + tbl(T_BIN + b)], 1u);
            let l = min((tblf(T_R + r) + tblf(T_G + g)) + tblf(T_B + b), 255.0);
            atomicAdd(&local[768u + u32(l)], 1u);
            atomicAdd(&local[1024u + al], 1u);
            atomicAdd(&local[1280u], 1u);
        }
    }
    workgroupBarrier();
    for (var i = t; i < BINS; i += 256u) {
        let v = atomicLoad(&local[i]);
        if v != 0u {
            atomicAdd(&bins[i], v);
        }
    }
}
