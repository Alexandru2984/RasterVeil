//! Fixtures shared by the GPU tests.
#![allow(dead_code)]

use engine_core::blend::BlendMode;
use engine_core::buffer::ImageBuf;
use engine_core::geom::IRect;
use engine_core::ids::LayerId;
use engine_core::mask::MaskGrid;
use engine_core::pixel::BitDepth;
use engine_core::rng::SplitMix64;
use engine_core::tile::TileCoord;
use engine_document::Document;
use engine_document::layer::{Layer, LayerKind, LayerMask, RasterContent};
use engine_gpu::{GpuBudget, GpuContext, GpuRenderer, GpuRequest};
use engine_render::composite::{CompositeOptions, composite_region};

/// A renderer on the default adapter, or `None` when the host has no
/// WebGPU/Vulkan implementation. With `RV_REQUIRE_GPU=1` (CI) a missing
/// adapter fails the test instead of skipping it.
pub fn renderer() -> Option<GpuRenderer> {
    match pollster::block_on(GpuContext::new(GpuRequest::default())) {
        Ok(ctx) => {
            let budget = GpuBudget::from_total(256 << 20, ctx.max_binding());
            Some(GpuRenderer::new(ctx, budget).expect("renderer"))
        }
        Err(e) => {
            assert!(
                std::env::var("RV_REQUIRE_GPU").is_err(),
                "RV_REQUIRE_GPU is set but no adapter is available: {e}"
            );
            eprintln!("skipping GPU test: {e}");
            None
        }
    }
}

pub const W: u32 = 600;
pub const H: u32 = 520;

pub fn document(depth: BitDepth) -> Document {
    Document::new("gpu", W, H, depth).expect("doc")
}

/// Deterministic straight-alpha content with transparent, partial and
/// opaque pixels and exact 0/1 channel values.
pub fn random_buf(rect: IRect, seed: u64) -> ImageBuf {
    let mut rng = SplitMix64::new(seed);
    let mut b = ImageBuf::new(rect).expect("alloc");
    for p in b.data.chunks_exact_mut(4) {
        let pick = |rng: &mut SplitMix64| match (rng.next_f32() * 10.0) as u32 {
            0 => 0.0,
            1 => 1.0,
            _ => rng.next_f32(),
        };
        let a = match (rng.next_f32() * 6.0) as u32 {
            0 => 0.0,
            1 | 2 => 1.0,
            _ => rng.next_f32(),
        };
        let r = pick(&mut rng);
        let g = pick(&mut rng);
        let bl = pick(&mut rng);
        p.copy_from_slice(&[r * a, g * a, bl * a, a]);
    }
    b
}

/// Adds a raster layer filled with random content over `rect`, with the
/// layer offset applied (content stored at `rect - offset`).
pub fn raster(
    doc: &mut Document,
    name: &str,
    rect: IRect,
    offset: (i32, i32),
    seed: u64,
) -> LayerId {
    let id = doc.alloc_id();
    let mut content = RasterContent::new(doc.depth());
    content.offset = offset;
    let local = rect.translate(-offset.0, -offset.1);
    let buf = random_buf(local, seed);
    content.pixels.write_from(&buf, local, (0, 0));
    let l = Layer::new(id, name, LayerKind::Raster(content));
    let n = doc.root().len();
    doc.insert_layer(l, None, n).expect("insert")
}

pub fn insert(doc: &mut Document, layer: Layer, parent: Option<LayerId>) -> LayerId {
    let n = match parent {
        Some(p) => doc.layer(p).map_or(0, |l| l.children().len()),
        None => doc.root().len(),
    };
    doc.insert_layer(layer, parent, n).expect("insert")
}

pub fn group(doc: &mut Document, pass_through: bool, parent: Option<LayerId>) -> LayerId {
    let id = doc.alloc_id();
    let g = Layer::new(
        id,
        "group",
        LayerKind::Group {
            children: Vec::new(),
            pass_through,
            expanded: true,
        },
    );
    insert(doc, g, parent)
}

pub fn raster_in(
    doc: &mut Document,
    parent: Option<LayerId>,
    rect: IRect,
    offset: (i32, i32),
    seed: u64,
) -> LayerId {
    let id = doc.alloc_id();
    let mut content = RasterContent::new(doc.depth());
    content.offset = offset;
    let local = rect.translate(-offset.0, -offset.1);
    let buf = random_buf(local, seed);
    content.pixels.write_from(&buf, local, (0, 0));
    insert(
        doc,
        Layer::new(id, "raster", LayerKind::Raster(content)),
        parent,
    )
}

/// A random mask with the given default, offset, density and feather.
pub fn mask(
    rect: IRect,
    default: u8,
    offset: (i32, i32),
    density: f32,
    feather: f32,
    seed: u64,
) -> LayerMask {
    let mut grid = MaskGrid::new(default);
    let mut rng = SplitMix64::new(seed);
    let mut mb = engine_core::buffer::MaskBuf::new(rect, 0.0).expect("mask");
    for v in mb.data.iter_mut() {
        *v = match (rng.next_f32() * 5.0) as u32 {
            0 => 0.0,
            1 => 1.0,
            _ => rng.next_f32(),
        };
    }
    grid.write_from(&mb, rect, (0, 0));
    LayerMask {
        grid,
        offset,
        enabled: true,
        linked: true,
        density,
        feather,
    }
}

pub fn set(doc: &mut Document, id: LayerId, f: impl FnOnce(&mut Layer)) {
    f(doc.layer_mut(id).expect("layer"));
}

pub fn tiles(doc: &Document) -> Vec<TileCoord> {
    engine_core::tile::tiles_in_rect(doc.canvas_rect()).collect()
}

/// Compares the GPU f32 composite of every tile with the CPU reference.
/// Returns (max abs difference, number of values above `tol`, values compared).
pub fn compare_tiles(r: &mut GpuRenderer, doc: &Document, tol: f32) -> (f32, usize, usize) {
    // Every document gets its own id, as in the engine host (resources
    // derived from layer revisions are keyed by document id).
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
    let doc_id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut max = 0f32;
    let mut over = 0usize;
    let mut n = 0usize;
    for c in tiles(doc) {
        let part = c.rect().intersect(&doc.canvas_rect());
        let cpu = composite_region(doc, part, &CompositeOptions::default()).expect("cpu");
        let gpu = r.composite_tile_f32(doc_id, doc, c).expect("gpu");
        let tr = c.rect();
        for y in 0..part.h as usize {
            for x in 0..part.w as usize {
                let gi = (((part.y - tr.y) as usize + y) * 256 + (part.x - tr.x) as usize + x) * 4;
                let ci = (y * part.w as usize + x) * 4;
                for k in 0..4 {
                    let d = (gpu[gi + k] - cpu.data[ci + k]).abs();
                    if !d.is_finite() {
                        over += 1;
                        continue;
                    }
                    max = max.max(d);
                    if d > tol {
                        over += 1;
                    }
                    n += 1;
                }
            }
        }
    }
    (max, over, n)
}

pub fn all_modes() -> &'static [BlendMode] {
    &BlendMode::ALL
}
