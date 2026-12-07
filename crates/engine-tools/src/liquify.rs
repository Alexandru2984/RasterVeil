//! Liquify, mesh warp and displacement.
//!
//! Liquify stores a backward displacement field `d`: the output pixel at
//! `p` samples the original at `p + d(p)`. Brush tools edit the field; the
//! original pixels are never modified until [`LiquifySession::commit`], so
//! Reconstruct can always return to the source exactly. The field is
//! stored on a grid with spacing `step` (1, 2 or 4 px depending on the
//! region size) and interpolated bilinearly.

use crate::region::editable_raster;
use engine_core::buffer::ImageBuf;
use engine_core::error::{EngineError, EngineResult};
use engine_core::geom::{IRect, Point};
use engine_core::ids::LayerId;
use engine_document::Document;
use engine_filters::resample::{Filter, sample};
use serde::{Deserialize, Serialize};

const MAX_REGION_PIXELS: u64 = 64_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LiquifyTool {
    ForwardWarp,
    TwirlClockwise,
    TwirlCounterClockwise,
    Pucker,
    Bloat,
    PushLeft,
    Reconstruct,
    Smooth,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct LiquifyBrush {
    pub size: f32,
    /// 0..1, falloff softness.
    pub density: f32,
    /// 0..1, strength per dab.
    pub rate: f32,
    pub pressure: f32,
}

impl LiquifyBrush {
    fn validate(&self) -> EngineResult<()> {
        let ok = self.size.is_finite()
            && (1.0..=5000.0).contains(&self.size)
            && (0.0..=1.0).contains(&self.density)
            && (0.0..=1.0).contains(&self.rate)
            && (0.0..=1.0).contains(&self.pressure);
        if ok {
            Ok(())
        } else {
            Err(EngineError::InvalidParameter(
                "liquify brush out of range".into(),
            ))
        }
    }

    fn weight(&self, d: f32) -> f32 {
        let r = self.size / 2.0;
        if d >= r {
            return 0.0;
        }
        let t = d / r;
        // Density blends between a flat and a smooth (cosine) profile.
        let smooth = 0.5 * (1.0 + (std::f32::consts::PI * t).cos());
        let flat = if t < 0.9 { 1.0 } else { (1.0 - t) * 10.0 };
        (smooth * self.density + flat * (1.0 - self.density)) * self.pressure
    }
}

pub struct LiquifySession {
    layer: LayerId,
    region: IRect,
    source: ImageBuf,
    step: i32,
    gw: usize,
    gh: usize,
    field: Vec<[f32; 2]>,
    last: Option<Point>,
}

impl LiquifySession {
    pub fn begin(doc: &Document, layer: LayerId) -> EngineResult<LiquifySession> {
        let rc = editable_raster(doc, layer)?;
        let canvas = doc.canvas_rect();
        let region = rc
            .pixels
            .content_bounds()
            .translate(rc.offset.0, rc.offset.1)
            .union(&canvas)
            .intersect(&canvas);
        if region.area() > MAX_REGION_PIXELS {
            return Err(EngineError::InvalidParameter(
                "image too large for liquify (64 MP max)".into(),
            ));
        }
        let mut source = ImageBuf::new(region)?;
        rc.pixels.read_into(&mut source, rc.offset);
        let step = if region.area() <= 4_000_000 {
            1
        } else if region.area() <= 16_000_000 {
            2
        } else {
            4
        };
        let gw = (region.w / step) as usize + 2;
        let gh = (region.h / step) as usize + 2;
        Ok(LiquifySession {
            layer,
            region,
            source,
            step,
            gw,
            gh,
            field: vec![[0.0; 2]; gw * gh],
            last: None,
        })
    }

    pub fn region(&self) -> IRect {
        self.region
    }

    fn grid_pos(&self, gx: usize, gy: usize) -> Point {
        Point::new(
            self.region.x as f64 + (gx as i32 * self.step) as f64 + 0.5,
            self.region.y as f64 + (gy as i32 * self.step) as f64 + 0.5,
        )
    }

    fn displacement(&self, x: f64, y: f64) -> [f32; 2] {
        let fx = ((x - 0.5 - self.region.x as f64) / self.step as f64).max(0.0);
        let fy = ((y - 0.5 - self.region.y as f64) / self.step as f64).max(0.0);
        let x0 = (fx.floor() as usize).min(self.gw - 2);
        let y0 = (fy.floor() as usize).min(self.gh - 2);
        let tx = (fx - x0 as f64).clamp(0.0, 1.0) as f32;
        let ty = (fy - y0 as f64).clamp(0.0, 1.0) as f32;
        let g = |x: usize, y: usize| self.field[y * self.gw + x];
        let (a, b, c, d) = (g(x0, y0), g(x0 + 1, y0), g(x0, y0 + 1), g(x0 + 1, y0 + 1));
        let mut o = [0f32; 2];
        for k in 0..2 {
            let top = a[k] + (b[k] - a[k]) * tx;
            let bot = c[k] + (d[k] - c[k]) * tx;
            o[k] = top + (bot - top) * ty;
        }
        o
    }

    /// Applies one brush dab at `(x, y)`; returns the affected rect.
    pub fn dab(
        &mut self,
        tool: LiquifyTool,
        x: f64,
        y: f64,
        brush: LiquifyBrush,
    ) -> EngineResult<IRect> {
        brush.validate()?;
        if !(x.is_finite() && y.is_finite()) {
            return Err(EngineError::InvalidParameter("invalid position".into()));
        }
        let prev = self.last.unwrap_or(Point::new(x, y));
        self.last = Some(Point::new(x, y));
        let (mx, my) = ((x - prev.x) as f32, (y - prev.y) as f32);
        let r = brush.size as f64 / 2.0;
        let rect = IRect::from_ltrb(
            (x - r).floor() as i32,
            (y - r).floor() as i32,
            (x + r).ceil() as i32 + 1,
            (y + r).ceil() as i32 + 1,
        );
        let g0x = ((rect.x - self.region.x) / self.step).clamp(0, self.gw as i32 - 1) as usize;
        let g0y = ((rect.y - self.region.y) / self.step).clamp(0, self.gh as i32 - 1) as usize;
        let g1x =
            ((rect.right() - self.region.x) / self.step + 1).clamp(0, self.gw as i32 - 1) as usize;
        let g1y =
            ((rect.bottom() - self.region.y) / self.step + 1).clamp(0, self.gh as i32 - 1) as usize;
        let rate = brush.rate;
        let snapshot = if tool == LiquifyTool::Smooth {
            Some(self.field.clone())
        } else {
            None
        };
        for gy in g0y..=g1y {
            for gx in g0x..=g1x {
                let p = self.grid_pos(gx, gy);
                let (px, py) = ((p.x - x) as f32, (p.y - y) as f32);
                let w = brush.weight((px * px + py * py).sqrt());
                if w <= 0.0 {
                    continue;
                }
                let i = gy * self.gw + gx;
                let d = self.field[i];
                let k = w * rate;
                let nd = match tool {
                    LiquifyTool::ForwardWarp => [d[0] - mx * w, d[1] - my * w],
                    LiquifyTool::PushLeft => [d[0] - my * w, d[1] + mx * w],
                    LiquifyTool::Pucker => [d[0] + px * k * 0.1, d[1] + py * k * 0.1],
                    LiquifyTool::Bloat => [d[0] - px * k * 0.1, d[1] - py * k * 0.1],
                    LiquifyTool::TwirlClockwise | LiquifyTool::TwirlCounterClockwise => {
                        let a = k
                            * 0.15
                            * if tool == LiquifyTool::TwirlClockwise {
                                -1.0
                            } else {
                                1.0
                            };
                        let (s, c) = a.sin_cos();
                        [d[0] + (px * c - py * s - px), d[1] + (px * s + py * c - py)]
                    }
                    LiquifyTool::Reconstruct => [d[0] * (1.0 - k), d[1] * (1.0 - k)],
                    LiquifyTool::Smooth => {
                        let f = snapshot.as_deref().unwrap_or(&self.field);
                        let mut acc = [0f32; 2];
                        let mut n = 0.0;
                        for oy in -2i32..=2 {
                            for ox in -2i32..=2 {
                                let (nx, ny) = (gx as i32 + ox, gy as i32 + oy);
                                if nx < 0 || ny < 0 || nx >= self.gw as i32 || ny >= self.gh as i32
                                {
                                    continue;
                                }
                                let v = f[ny as usize * self.gw + nx as usize];
                                acc[0] += v[0];
                                acc[1] += v[1];
                                n += 1.0;
                            }
                        }
                        [
                            d[0] + (acc[0] / n - d[0]) * k,
                            d[1] + (acc[1] / n - d[1]) * k,
                        ]
                    }
                };
                // Bound displacements to keep sampling local and finite.
                let lim = 4.0 * self.region.w.max(self.region.h) as f32;
                self.field[i] = [nd[0].clamp(-lim, lim), nd[1].clamp(-lim, lim)];
            }
        }
        Ok(rect.inflate(self.step + 1).intersect(&self.region))
    }

    /// Ends the current brush stroke (next dab has no motion vector).
    pub fn end_stroke(&mut self) {
        self.last = None;
    }

    /// Resets the field to identity.
    pub fn reset(&mut self) {
        self.field.iter_mut().for_each(|v| *v = [0.0, 0.0]);
    }

    /// Renders the warped pixels for `rect` (preview or commit).
    pub fn render(&self, rect: IRect, filter: Filter) -> EngineResult<ImageBuf> {
        let rect = rect.intersect(&self.region);
        let mut out = ImageBuf::new(rect)?;
        for y in rect.y..rect.bottom() {
            for x in rect.x..rect.right() {
                let (cx, cy) = (x as f64 + 0.5, y as f64 + 0.5);
                let d = self.displacement(cx, cy);
                let v = sample(
                    &self.source,
                    (cx + d[0] as f64) as f32,
                    (cy + d[1] as f64) as f32,
                    filter,
                );
                out.set(x, y, v);
            }
        }
        Ok(out)
    }

    pub fn layer(&self) -> LayerId {
        self.layer
    }

    /// Writes the warped pixels of `rect` into the layer. Must run inside
    /// an open transaction (used for live preview while the session lasts).
    pub fn write(&self, doc: &mut Document, rect: IRect, filter: Filter) -> EngineResult<()> {
        let rect = rect.intersect(&self.region);
        if rect.is_empty() {
            return Ok(());
        }
        let buf = self.render(rect, filter)?;
        let l = doc.layer_mut(self.layer)?;
        let r = l
            .raster_mut()
            .ok_or(EngineError::UnsupportedLayerKind("layer has no pixels"))?;
        let off = r.offset;
        r.pixels.write_from(&buf, rect, off);
        doc.mark_dirty(rect);
        Ok(())
    }

    /// Writes the result to the layer as one undo step.
    pub fn commit(self, doc: &mut Document) -> EngineResult<()> {
        let region = self.region;
        let mut chunks = Vec::new();
        let mut y = region.y;
        while y < region.bottom() {
            let h = 512.min(region.bottom() - y);
            chunks.push(self.render(IRect::new(region.x, y, region.w, h), Filter::Bicubic)?);
            y += 512;
        }
        let id = self.layer;
        doc.transact("Liquify", |d| {
            let l = d.layer_mut(id)?;
            let r = l
                .raster_mut()
                .ok_or(EngineError::UnsupportedLayerKind("layer has no pixels"))?;
            let off = r.offset;
            for c in &chunks {
                r.pixels.write_from(c, c.rect, off);
            }
            d.mark_dirty(region);
            Ok(())
        })
    }
}

/// Mesh warp: a `(cols+1)×(rows+1)` grid of control points (row-major)
/// whose rest positions evenly cover `src`. Each output pixel inside a
/// deformed cell is mapped back with inverse bilinear interpolation.
pub fn mesh_warp(
    doc: &mut Document,
    id: LayerId,
    src: IRect,
    cols: usize,
    rows: usize,
    points: &[Point],
    filter: Filter,
) -> EngineResult<()> {
    if cols == 0 || rows == 0 || cols > 64 || rows > 64 || points.len() != (cols + 1) * (rows + 1) {
        return Err(EngineError::InvalidParameter("invalid mesh".into()));
    }
    if points.iter().any(|p| !p.x.is_finite() || !p.y.is_finite()) || src.is_empty() {
        return Err(EngineError::InvalidParameter("invalid mesh".into()));
    }
    let rc = editable_raster(doc, id)?.clone();
    let mut source = ImageBuf::new(src)?;
    rc.pixels.read_into(&mut source, rc.offset);
    let canvas = doc.canvas_rect();
    let dst_bounds = IRect::bounding(points)
        .inflate(1)
        .intersect(&canvas.inflate(canvas.w.max(canvas.h)));
    if dst_bounds.area() > MAX_REGION_PIXELS {
        return Err(EngineError::InvalidParameter(
            "mesh result too large".into(),
        ));
    }
    let mut acc = ImageBuf::new(dst_bounds)?;
    let mut covered = vec![false; dst_bounds.area() as usize];
    let pt = |c: usize, r: usize| points[r * (cols + 1) + c];
    for r in 0..rows {
        for c in 0..cols {
            let (a, b, cc, d) = (pt(c, r), pt(c + 1, r), pt(c + 1, r + 1), pt(c, r + 1));
            let cell = IRect::bounding(&[a, b, cc, d])
                .inflate(1)
                .intersect(&dst_bounds);
            for y in cell.y..cell.bottom() {
                for x in cell.x..cell.right() {
                    let p = Point::new(x as f64 + 0.5, y as f64 + 0.5);
                    let Some((u, v)) = inverse_bilinear(p, a, b, cc, d) else {
                        continue;
                    };
                    let i = ((y - dst_bounds.y) * dst_bounds.w + (x - dst_bounds.x)) as usize;
                    if covered[i] {
                        continue;
                    }
                    let sx = src.x as f64 + (c as f64 + u) / cols as f64 * src.w as f64;
                    let sy = src.y as f64 + (r as f64 + v) / rows as f64 * src.h as f64;
                    acc.set(x, y, sample(&source, sx as f32, sy as f32, filter));
                    covered[i] = true;
                }
            }
        }
    }
    let affected = src.union(&dst_bounds);
    doc.transact("Warp", |d| {
        let l = d.layer_mut(id)?;
        let r = l
            .raster_mut()
            .ok_or(EngineError::UnsupportedLayerKind("layer has no pixels"))?;
        let off = r.offset;
        // Clear the source area, then place the warped result.
        let mut clear = ImageBuf::new(src)?;
        rc.pixels.read_into(&mut clear, rc.offset);
        clear.fill([0.0; 4]);
        r.pixels.write_from(&clear, src, off);
        let mut base = ImageBuf::new(dst_bounds)?;
        r.pixels.read_into(&mut base, off);
        for (bp, ap) in base.data.chunks_exact_mut(4).zip(acc.data.chunks_exact(4)) {
            let res = engine_core::blend::composite_px(
                engine_core::blend::BlendMode::Normal,
                [bp[0], bp[1], bp[2], bp[3]],
                [ap[0], ap[1], ap[2], ap[3]],
            );
            bp.copy_from_slice(&res);
        }
        r.pixels.write_from(&base, dst_bounds, off);
        d.mark_dirty(affected.intersect(&canvas));
        Ok(())
    })
}

/// Inverse of bilinear interpolation over quad (a, b, c, d) in order
/// top-left, top-right, bottom-right, bottom-left. Returns `(u, v)` in
/// `[0, 1]²` when `p` lies inside.
pub fn inverse_bilinear(p: Point, a: Point, b: Point, c: Point, d: Point) -> Option<(f64, f64)> {
    let e = (b.x - a.x, b.y - a.y);
    let f = (d.x - a.x, d.y - a.y);
    let g = (a.x - b.x + c.x - d.x, a.y - b.y + c.y - d.y);
    let h = (p.x - a.x, p.y - a.y);
    let cross = |u: (f64, f64), v: (f64, f64)| u.0 * v.1 - u.1 * v.0;
    let k2 = cross(g, f);
    let k1 = cross(e, f) + cross(h, g);
    let k0 = cross(h, e);
    let v = if k2.abs() < 1e-9 {
        if k1.abs() < 1e-12 {
            return None;
        }
        -k0 / k1
    } else {
        let disc = k1 * k1 - 4.0 * k0 * k2;
        if disc < 0.0 {
            return None;
        }
        let s = disc.sqrt();
        let v1 = (-k1 - s) / (2.0 * k2);
        let v2 = (-k1 + s) / (2.0 * k2);
        if (-1e-9..=1.0 + 1e-9).contains(&v1) {
            v1
        } else {
            v2
        }
    };
    if !(-1e-9..=1.0 + 1e-9).contains(&v) {
        return None;
    }
    let den_x = e.0 + g.0 * v;
    let den_y = e.1 + g.1 * v;
    let u = if den_x.abs() > den_y.abs() {
        (h.0 - f.0 * v) / den_x
    } else {
        (h.1 - f.1 * v) / den_y
    };
    if !(-1e-9..=1.0 + 1e-9).contains(&u) {
        return None;
    }
    Some((u.clamp(0.0, 1.0), v.clamp(0.0, 1.0)))
}

/// Displace filter: offsets pixels by a map layer (red → x, green → y,
/// 50% gray = no offset), scaled by `scale` pixels at full intensity.
pub fn displace(
    doc: &mut Document,
    id: LayerId,
    map: LayerId,
    scale_x: f32,
    scale_y: f32,
    filter: Filter,
) -> EngineResult<()> {
    if !(scale_x.is_finite() && scale_y.is_finite())
        || scale_x.abs() > 10_000.0
        || scale_y.abs() > 10_000.0
    {
        return Err(EngineError::InvalidParameter(
            "invalid displacement scale".into(),
        ));
    }
    let canvas = doc.canvas_rect();
    let rc = editable_raster(doc, id)?.clone();
    let map_rc = doc
        .layer(map)
        .and_then(|l| l.pixel_content())
        .ok_or(EngineError::UnsupportedLayerKind("map layer has no pixels"))?
        .clone();
    let region = rc
        .pixels
        .content_bounds()
        .translate(rc.offset.0, rc.offset.1)
        .intersect(&canvas);
    if region.is_empty() {
        return Err(EngineError::Noop("layer is empty"));
    }
    let halo = scale_x.abs().max(scale_y.abs()).ceil() as i32 + 2;
    let mut src = ImageBuf::new(region.inflate(halo).intersect(&canvas))?;
    rc.pixels.read_into(&mut src, rc.offset);
    let mut m = ImageBuf::new(region)?;
    map_rc.pixels.read_into(&mut m, map_rc.offset);
    let mut out = ImageBuf::new(region)?;
    for y in region.y..region.bottom() {
        for x in region.x..region.right() {
            let mp = m.get(x, y);
            let (dx, dy) = if mp[3] > 0.0 {
                (mp[0] / mp[3] - 0.5, mp[1] / mp[3] - 0.5)
            } else {
                (0.0, 0.0)
            };
            let v = sample(
                &src,
                x as f32 + 0.5 + dx * 2.0 * scale_x,
                y as f32 + 0.5 + dy * 2.0 * scale_y,
                filter,
            );
            out.set(x, y, v);
        }
    }
    doc.transact("Displace", |d| {
        let l = d.layer_mut(id)?;
        let r = l
            .raster_mut()
            .ok_or(EngineError::UnsupportedLayerKind("layer has no pixels"))?;
        let off = r.offset;
        r.pixels.write_from(&out, region, off);
        d.mark_dirty(region);
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_core::pixel::BitDepth;

    fn doc() -> (Document, LayerId) {
        let mut d = Document::new("t", 64, 64, BitDepth::U8).expect("doc");
        let id = d
            .transact("l", |dd| {
                let id = dd.new_raster_layer("L", None)?;
                let mut b = ImageBuf::new(IRect::new(0, 0, 64, 64))?;
                for y in 0..64 {
                    for x in 0..64 {
                        b.set(x, y, [x as f32 / 63.0, y as f32 / 63.0, 0.0, 1.0]);
                    }
                }
                dd.layer_mut(id)?
                    .raster_mut()
                    .expect("r")
                    .pixels
                    .write_from(&b, b.rect, (0, 0));
                Ok(id)
            })
            .expect("layer");
        (d, id)
    }

    #[test]
    fn identity_and_reconstruct() {
        let (d, id) = doc();
        let mut s = LiquifySession::begin(&d, id).expect("begin");
        let brush = LiquifyBrush {
            size: 30.0,
            density: 0.5,
            rate: 1.0,
            pressure: 1.0,
        };
        let id_render = s.render(s.region(), Filter::Bilinear).expect("render");
        assert!((id_render.get(10, 10)[0] - 10.0 / 63.0).abs() < 1.0 / 255.0);
        s.dab(LiquifyTool::ForwardWarp, 32.0, 32.0, brush)
            .expect("dab");
        s.dab(LiquifyTool::ForwardWarp, 38.0, 32.0, brush)
            .expect("dab");
        let warped = s.render(s.region(), Filter::Bilinear).expect("render");
        // Content moved right: pixel at 36 now shows content from further left.
        assert!(warped.get(36, 32)[0] < id_render.get(36, 32)[0] - 0.02);
        s.end_stroke();
        for _ in 0..60 {
            s.dab(
                LiquifyTool::Reconstruct,
                35.0,
                32.0,
                LiquifyBrush {
                    size: 80.0,
                    ..brush
                },
            )
            .expect("dab");
        }
        let back = s.render(s.region(), Filter::Bilinear).expect("render");
        assert!((back.get(36, 32)[0] - id_render.get(36, 32)[0]).abs() < 0.01);
    }

    #[test]
    fn inverse_bilinear_roundtrip() {
        let (a, b, c, d) = (
            Point::new(0.0, 0.0),
            Point::new(10.0, 1.0),
            Point::new(12.0, 9.0),
            Point::new(-1.0, 10.0),
        );
        for (u, v) in [(0.25, 0.5), (0.9, 0.1), (0.5, 0.5)] {
            let top = a.lerp(&b, u);
            let bot = d.lerp(&c, u);
            let p = top.lerp(&bot, v);
            let (uu, vv) = inverse_bilinear(p, a, b, c, d).expect("inside");
            assert!((uu - u).abs() < 1e-6 && (vv - v).abs() < 1e-6);
        }
        assert!(inverse_bilinear(Point::new(50.0, 50.0), a, b, c, d).is_none());
    }

    #[test]
    fn identity_mesh_is_noop() {
        let (mut d, id) = doc();
        let src = IRect::new(0, 0, 64, 64);
        let pts: Vec<Point> = (0..=2)
            .flat_map(|r| (0..=2).map(move |c| Point::new(c as f64 * 32.0, r as f64 * 32.0)))
            .collect();
        let before = d
            .layer(id)
            .and_then(|l| l.raster())
            .map(|r| r.pixels.pixel(20, 40))
            .expect("px");
        mesh_warp(&mut d, id, src, 2, 2, &pts, Filter::Bilinear).expect("warp");
        let after = d
            .layer(id)
            .and_then(|l| l.raster())
            .map(|r| r.pixels.pixel(20, 40))
            .expect("px");
        assert!((before.r - after.r).abs() < 0.01 && (after.a - 1.0).abs() < 0.01);
    }
}
