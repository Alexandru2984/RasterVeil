//! CPU viewport renderer: samples the composite cache into a screen buffer.
//!
//! This is the only presentation path (see ADR-0006; a GPU path would draw
//! the same cache tiles as textures). Output is opaque RGBA8: the document
//! composite over a screen-space checkerboard, surrounded by the workspace
//! color.

use crate::cache::{CompositeCache, MAX_LEVELS};
use engine_core::error::{EngineError, EngineResult};
use engine_core::geom::{Affine, IRect, Point};
use engine_core::par;
use engine_core::tile::{TILE_SHIFT, TILE_SIZE, TileCoord};
use engine_document::Document;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ViewState {
    /// Document point displayed at the viewport center.
    pub center_x: f64,
    pub center_y: f64,
    /// Device pixels per document pixel.
    pub zoom: f64,
    /// Canvas rotation in radians (clockwise).
    pub rotation: f64,
    /// Viewport size in device pixels.
    pub width: u32,
    pub height: u32,
    #[serde(default = "default_checker")]
    pub checker_size: u32,
    #[serde(default = "default_light")]
    pub checker_light: [u8; 3],
    #[serde(default = "default_dark")]
    pub checker_dark: [u8; 3],
    #[serde(default = "default_workspace")]
    pub workspace: [u8; 3],
}

fn default_checker() -> u32 {
    8
}
fn default_light() -> [u8; 3] {
    [255, 255, 255]
}
fn default_dark() -> [u8; 3] {
    [204, 204, 204]
}
fn default_workspace() -> [u8; 3] {
    [40, 40, 40]
}

impl ViewState {
    pub fn fit(doc_w: u32, doc_h: u32, width: u32, height: u32) -> Self {
        let zoom = (width as f64 / doc_w as f64).min(height as f64 / doc_h as f64) * 0.92;
        ViewState {
            center_x: doc_w as f64 / 2.0,
            center_y: doc_h as f64 / 2.0,
            zoom: zoom.max(1e-4),
            rotation: 0.0,
            width,
            height,
            checker_size: default_checker(),
            checker_light: default_light(),
            checker_dark: default_dark(),
            workspace: default_workspace(),
        }
    }

    pub fn validate(&self) -> EngineResult<()> {
        let ok = self.zoom.is_finite()
            && self.zoom > 1e-5
            && self.zoom < 1e4
            && self.center_x.is_finite()
            && self.center_y.is_finite()
            && self.rotation.is_finite()
            && self.width > 0
            && self.height > 0
            && self.width <= 16384
            && self.height <= 16384;
        if ok {
            Ok(())
        } else {
            Err(EngineError::InvalidParameter("invalid view state".into()))
        }
    }

    /// Document → screen transform.
    pub fn doc_to_screen(&self) -> Affine {
        Affine::translate(self.width as f64 / 2.0, self.height as f64 / 2.0)
            .mul(&Affine::rotate(self.rotation))
            .mul(&Affine::scale(self.zoom, self.zoom))
            .mul(&Affine::translate(-self.center_x, -self.center_y))
    }

    pub fn screen_to_doc(&self) -> Affine {
        self.doc_to_screen().invert().unwrap_or(Affine::IDENTITY)
    }

    /// Mip level whose resolution is at least the screen resolution.
    pub fn mip_level(&self) -> usize {
        if self.zoom >= 1.0 {
            0
        } else {
            ((1.0 / self.zoom).log2().floor() as usize).min(MAX_LEVELS - 1)
        }
    }

    /// Visible document rectangle (bounding box of the viewport corners).
    pub fn visible_doc_rect(&self) -> IRect {
        let inv = self.screen_to_doc();
        let (w, h) = (self.width as f64, self.height as f64);
        let pts = [
            inv.apply(Point::new(0.0, 0.0)),
            inv.apply(Point::new(w, 0.0)),
            inv.apply(Point::new(0.0, h)),
            inv.apply(Point::new(w, h)),
        ];
        IRect::bounding(&pts).inflate(1)
    }
}

/// Renders the view into `out` (RGBA8, `width*height*4`).
pub fn render_view(
    doc: &Document,
    cache: &mut CompositeCache,
    view: &ViewState,
    out: &mut [u8],
) -> EngineResult<()> {
    render_view_with(doc, cache, view, None, out)
}

/// [`render_view`] with a view transform (Duotone inks, soft proof)
/// applied before the display conversion.
pub fn render_view_with(
    doc: &Document,
    cache: &mut CompositeCache,
    view: &ViewState,
    lut: Option<&crate::display::ViewLut>,
    out: &mut [u8],
) -> EngineResult<()> {
    view.validate()?;
    let (w, h) = (view.width as usize, view.height as usize);
    if out.len() != w * h * 4 {
        return Err(EngineError::InvalidParameter(
            "output buffer size mismatch".into(),
        ));
    }
    cache.begin_frame();
    let canvas = doc.canvas_rect();
    let level = view.mip_level();
    let scale = (1u32 << level) as f64;
    let visible = view.visible_doc_rect().intersect(&canvas);
    // Ensure all needed tiles at this level exist.
    let s = TILE_SIZE << level;
    if !visible.is_empty() {
        let t0 = TileCoord::new(visible.x.div_euclid(s), visible.y.div_euclid(s));
        let t1 = TileCoord::new(
            (visible.right() - 1).div_euclid(s),
            (visible.bottom() - 1).div_euclid(s),
        );
        let coords: Vec<TileCoord> = (t0.ty..=t1.ty)
            .flat_map(|ty| (t0.tx..=t1.tx).map(move |tx| TileCoord::new(tx, ty)))
            .collect();
        cache.ensure_all(doc, level, &coords)?;
    }
    let inv = view.screen_to_doc();
    let lw = ((doc.width() as f64) / scale).ceil() as i32;
    let lh = ((doc.height() as f64) / scale).ceil() as i32;
    let nearest = view.zoom >= 1.0;
    let ws = view.workspace;
    let cs = view.checker_size.max(1) as usize;
    let (cl, cd) = (view.checker_light, view.checker_dark);
    // The canvas presents sRGB: other working spaces are converted.
    let display = crate::display::DisplayTransform::for_space(doc.color_space);
    let doc_w = doc.width() as f64;
    let doc_h = doc.height() as f64;

    // Rows are independent: each samples the (now complete) tile cache.
    let cache_ref: &CompositeCache = cache;
    par::rows_mut(out, w * 4, w * h, |sy, row| {
        // Fetch level pixel (premultiplied RGBA8) with a one-entry tile cache.
        let mut last: Option<(TileCoord, &[u8])> = None;
        let mut fetch = |lx: i32, ly: i32| -> [u8; 4] {
            if lx < 0 || ly < 0 || lx >= lw || ly >= lh {
                return [0; 4];
            }
            let c = TileCoord::new(lx >> TILE_SHIFT, ly >> TILE_SHIFT);
            let data: &[u8] = match last {
                Some((lc, d)) if lc == c => d,
                _ => match cache_ref.get(level, c) {
                    Some(t) => {
                        last = Some((c, &t.data));
                        &t.data
                    }
                    None => return [0; 4],
                },
            };
            let i = (((ly & (TILE_SIZE - 1)) * TILE_SIZE + (lx & (TILE_SIZE - 1))) * 4) as usize;
            [data[i], data[i + 1], data[i + 2], data[i + 3]]
        };
        for sx in 0..w {
            let p = inv.apply(Point::new(sx as f64 + 0.5, sy as f64 + 0.5));
            let o = sx * 4;
            if p.x < 0.0 || p.y < 0.0 || p.x >= doc_w || p.y >= doc_h {
                row[o] = ws[0];
                row[o + 1] = ws[1];
                row[o + 2] = ws[2];
                row[o + 3] = 255;
                continue;
            }
            let px = if nearest {
                fetch(p.x.floor() as i32, p.y.floor() as i32)
            } else {
                let fx = p.x / scale - 0.5;
                let fy = p.y / scale - 0.5;
                let x0 = fx.floor();
                let y0 = fy.floor();
                let tx = (fx - x0) as f32;
                let ty = (fy - y0) as f32;
                let (xi, yi) = (x0 as i32, y0 as i32);
                let cx = |x: i32| x.clamp(0, lw - 1);
                let cy = |y: i32| y.clamp(0, lh - 1);
                let a = fetch(cx(xi), cy(yi));
                let b = fetch(cx(xi + 1), cy(yi));
                let c = fetch(cx(xi), cy(yi + 1));
                let d = fetch(cx(xi + 1), cy(yi + 1));
                let mut r = [0u8; 4];
                for k in 0..4 {
                    let top = a[k] as f32 + (b[k] as f32 - a[k] as f32) * tx;
                    let bot = c[k] as f32 + (d[k] as f32 - c[k] as f32) * tx;
                    r[k] = (top + (bot - top) * ty + 0.5) as u8;
                }
                r
            };
            let px = match lut {
                Some(l) => l.apply(px),
                None => px,
            };
            let px = match display {
                Some(d) => d.apply(px),
                None => px,
            };
            let checker = if ((sx / cs) + (sy / cs)).is_multiple_of(2) {
                cl
            } else {
                cd
            };
            let ia = 255 - px[3] as u32;
            row[o] = (px[0] as u32 + (checker[0] as u32 * ia + 127) / 255).min(255) as u8;
            row[o + 1] = (px[1] as u32 + (checker[1] as u32 * ia + 127) / 255).min(255) as u8;
            row[o + 2] = (px[2] as u32 + (checker[2] as u32 * ia + 127) / 255).min(255) as u8;
            row[o + 3] = 255;
        }
    });
    cache.evict();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_core::buffer::ImageBuf;
    use engine_core::pixel::BitDepth;

    #[test]
    fn actual_pixels_view_shows_document_pixels() {
        let mut doc = Document::new("t", 100, 80, BitDepth::U8).expect("doc");
        doc.begin("l");
        let id = doc.new_raster_layer("L", None).expect("layer");
        let r = IRect::new(10, 10, 5, 5);
        let mut b = ImageBuf::new(r).expect("alloc");
        b.fill([1.0, 0.0, 0.0, 1.0]);
        doc.layer_mut(id)
            .expect("l")
            .raster_mut()
            .expect("r")
            .pixels
            .write_from(&b, r, (0, 0));
        doc.commit();
        let mut view = ViewState::fit(100, 80, 100, 80);
        view.zoom = 1.0;
        let mut cache = CompositeCache::default();
        let mut out = vec![0u8; 100 * 80 * 4];
        render_view(&doc, &mut cache, &view, &mut out).expect("render");
        let at = |x: usize, y: usize| &out[(y * 100 + x) * 4..(y * 100 + x) * 4 + 4];
        assert_eq!(at(12, 12), &[255, 0, 0, 255]);
        // Transparent area shows the checkerboard (light square at origin).
        assert_eq!(at(0, 0), &[255, 255, 255, 255]);
        assert_eq!(at(8, 0), &[204, 204, 204, 255]);
    }

    #[test]
    fn zoomed_out_uses_mips_and_workspace() {
        let doc = Document::new("t", 4000, 3000, BitDepth::U8).expect("doc");
        let view = ViewState::fit(4000, 3000, 400, 300);
        assert!(view.mip_level() >= 3);
        let mut cache = CompositeCache::default();
        let mut out = vec![0u8; 400 * 300 * 4];
        render_view(&doc, &mut cache, &view, &mut out).expect("render");
        // Corner is outside the (92% fitted) document → workspace color.
        assert_eq!(&out[0..4], &[40, 40, 40, 255]);
    }

    #[test]
    fn rendering_is_identical_with_any_thread_count() {
        let mut doc = Document::new("t", 900, 700, BitDepth::U8).expect("doc");
        doc.begin("l");
        let id = doc.new_raster_layer("L", None).expect("layer");
        let r = IRect::new(0, 0, 900, 700);
        let mut b = ImageBuf::new(r).expect("alloc");
        for y in 0..700 {
            for x in 0..900 {
                let a = ((x + 2 * y) % 7) as f32 / 6.0;
                b.set(x, y, [0.8 * a, 0.3 * a, ((x % 13) as f32 / 12.0) * a, a]);
            }
        }
        doc.layer_mut(id)
            .expect("l")
            .raster_mut()
            .expect("r")
            .pixels
            .write_from(&b, r, (0, 0));
        doc.commit();
        let mut views = vec![ViewState::fit(900, 700, 640, 480)];
        let mut v = ViewState::fit(900, 700, 500, 400);
        v.zoom = 2.5;
        v.rotation = 0.3;
        views.push(v);
        for view in views {
            let run = |n: usize| {
                engine_core::par::with_threads(n, || {
                    let mut cache = CompositeCache::default();
                    let mut out = vec![0u8; (view.width * view.height * 4) as usize];
                    render_view(&doc, &mut cache, &view, &mut out).expect("render");
                    out
                })
                .expect("pool")
            };
            assert!(run(1) == run(4));
        }
    }

    #[test]
    fn rotation_roundtrip() {
        let mut v = ViewState::fit(100, 100, 200, 200);
        v.rotation = 0.6;
        let p = Point::new(37.0, 61.0);
        let q = v.screen_to_doc().apply(v.doc_to_screen().apply(p));
        assert!((p.x - q.x).abs() < 1e-9 && (p.y - q.y).abs() < 1e-9);
    }
}
