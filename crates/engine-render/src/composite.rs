//! Reference CPU compositor.
//!
//! Compositing semantics (documented in `docs/architecture/rendering-pipeline.md`):
//!
//! * Siblings composite bottom to top onto the backdrop with their blend mode,
//!   `opacity × fill_opacity` and mask.
//! * **Isolated groups** composite their children onto a transparent buffer,
//!   which is then blended onto the backdrop with the group's blend mode,
//!   opacity and mask.
//! * **Pass-through groups** composite children directly onto the backdrop;
//!   the group's opacity and mask then interpolate between the backdrop
//!   before and after the children.
//! * **Clipping groups**: a base layer followed by `clipped` layers. The base
//!   content is rendered in isolation; clipped layers composite onto it with
//!   source-atop semantics (their result never extends beyond the base
//!   alpha); the result is blended onto the backdrop with the base layer's
//!   blend mode and opacity.
//! * **Adjustment layers** replace the backdrop color with the adjusted color,
//!   interpolated by opacity × mask; alpha is preserved.

use crate::effects;
use engine_core::blend::{BlendMode, blend_color, composite_row, lerp_row};
use engine_core::buffer::{ImageBuf, MaskBuf};
use engine_core::error::EngineResult;
use engine_core::geom::IRect;
use engine_core::ids::LayerId;
use engine_core::par::*;
use engine_core::tile::{TILE_SIZE, tiles_in_rect};
use engine_document::Document;
use engine_document::layer::{FillContent, Layer, LayerKind, LayerMask};
use engine_document::paths::VectorMask;
use engine_filters::adjust::PreparedAdjustment;
use engine_filters::blur::gaussian_blur;
use engine_filters::generate::render_solid;

/// Which layers participate in a composite.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerFilter<'a> {
    /// Normal visibility rules.
    Visible,
    /// Only the given layers (and their descendants), regardless of siblings.
    Only(&'a [LayerId]),
}

#[derive(Clone, Copy, Debug)]
pub struct CompositeOptions<'a> {
    pub filter: LayerFilter<'a>,
    /// Render layer effects.
    pub effects: bool,
}

impl Default for CompositeOptions<'_> {
    fn default() -> Self {
        CompositeOptions {
            filter: LayerFilter::Visible,
            effects: true,
        }
    }
}

/// Composites the whole visible document over transparency for `rect`.
pub fn composite_region(
    doc: &Document,
    rect: IRect,
    opts: &CompositeOptions,
) -> EngineResult<ImageBuf> {
    let mut buf = ImageBuf::new(rect)?;
    // Grayscale and Indexed images show only their mode's values, whatever
    // adjustment layers and blend modes produce.
    let proj = engine_document::mode::Projector::new(doc.mode(), doc.color_space);
    if rect.area() <= 2 * TILE_AREA {
        composite_stack(doc, doc.root(), &mut buf, opts)?;
        proj.project(&mut buf, true);
        return Ok(buf);
    }
    // Large regions are composited tile by tile: the per-layer working
    // buffers stay small (cache friendly, and peak memory no longer scales
    // with the region times the layer depth). Region composites are exact
    // with respect to the whole (see `region_composite_matches_full_composite`),
    // so tiles are independent and run in parallel. `buf` is cut into bands
    // of tile rows, and each band's rows at tile column boundaries: every
    // tile owns its row segments and copies its block while it is still hot.
    let bw = rect.w as usize * 4;
    let mut bands: Vec<(IRect, &mut [f32])> = Vec::new();
    let mut rest: &mut [f32] = &mut buf.data;
    let mut y = rect.y;
    while y < rect.bottom() {
        let next = ((y.div_euclid(TILE_SIZE) + 1) * TILE_SIZE).min(rect.bottom());
        let (band, tail) = std::mem::take(&mut rest).split_at_mut((next - y) as usize * bw);
        bands.push((IRect::new(rect.x, y, rect.w, next - y), band));
        rest = tail;
        y = next;
    }
    let mut tiles: Vec<(IRect, Vec<&mut [f32]>)> = Vec::new();
    for (band_rect, band) in bands {
        let first = tiles.len();
        for c in tiles_in_rect(band_rect) {
            let part = c.rect().intersect(&band_rect);
            tiles.push((part, Vec::with_capacity(part.h as usize)));
        }
        // The parts span the band left to right without gaps.
        for row in band.chunks_exact_mut(bw) {
            let mut rest = row;
            for (part, rows) in &mut tiles[first..] {
                let (seg, tail) = std::mem::take(&mut rest).split_at_mut(part.w as usize * 4);
                rows.push(seg);
                rest = tail;
            }
        }
    }
    tiles
        .into_par_iter()
        .try_for_each(|(part, rows)| -> EngineResult<()> {
            let mut block = ImageBuf::new(part)?;
            composite_stack(doc, doc.root(), &mut block, opts)?;
            proj.project(&mut block, true);
            for (dst, src) in rows
                .into_iter()
                .zip(block.data.chunks_exact(part.w as usize * 4))
            {
                dst.copy_from_slice(src);
            }
            Ok(())
        })?;
    Ok(buf)
}

const TILE_AREA: u64 = (TILE_SIZE as u64) * (TILE_SIZE as u64);

fn included(doc: &Document, id: LayerId, opts: &CompositeOptions) -> bool {
    match opts.filter {
        LayerFilter::Visible => true,
        LayerFilter::Only(ids) => ids
            .iter()
            .any(|sel| doc.is_within(id, *sel) || doc.is_within(*sel, id)),
    }
}

/// Composites a sibling list (bottom to top) onto `backdrop`.
pub fn composite_stack(
    doc: &Document,
    ids: &[LayerId],
    backdrop: &mut ImageBuf,
    opts: &CompositeOptions,
) -> EngineResult<()> {
    let mut i = 0;
    while i < ids.len() {
        let Some(base) = doc.layer(ids[i]) else {
            i += 1;
            continue;
        };
        let mut j = i + 1;
        while j < ids.len() && doc.layer(ids[j]).is_some_and(|l| l.clipped) {
            j += 1;
        }
        let clipped: Vec<&Layer> = ids[i + 1..j]
            .iter()
            .filter_map(|id| doc.layer(*id))
            .collect();
        let base_ok = base.visible && included(doc, base.id, opts);
        if base_ok {
            let can_clip = base.pixel_content().is_some()
                || base.is_group()
                || matches!(base.kind, LayerKind::Fill(_));
            let active_clipped: Vec<&Layer> = clipped
                .iter()
                .copied()
                .filter(|l| l.visible && included(doc, l.id, opts))
                .collect();
            if active_clipped.is_empty() || !can_clip {
                render_layer(doc, base, backdrop, opts)?;
                if !can_clip {
                    // Clipping onto a non-pixel base (e.g. adjustment) behaves as unclipped.
                    for c in active_clipped {
                        render_layer(doc, c, backdrop, opts)?;
                    }
                }
            } else {
                render_clipping_group(doc, base, &active_clipped, backdrop, opts)?;
            }
        }
        // Clipped layers whose base is hidden are hidden too.
        i = j;
    }
    Ok(())
}

/// Effective mask values for `rect`: the layer mask, the vector mask and
/// an artboard's rectangle multiplied (None = no enabled mask).
pub fn mask_values(layer: &Layer, rect: IRect) -> EngineResult<Option<Vec<f32>>> {
    let mut out = raster_mask_values(layer, rect)?;
    let artboard = layer
        .artboard
        .filter(|_| layer.is_artboard())
        .map(|a| a.coverage(rect));
    for m in [vector_mask_values(layer, rect)?, artboard]
        .into_iter()
        .flatten()
    {
        out = Some(match out {
            Some(mut r) => {
                for (a, b) in r.iter_mut().zip(m) {
                    *a *= b;
                }
                r
            }
            None => m,
        });
    }
    Ok(out)
}

/// The layer mask alone (None = no mask / disabled).
pub fn raster_mask_values(layer: &Layer, rect: IRect) -> EngineResult<Option<Vec<f32>>> {
    let Some(mask) = layer.mask.as_ref().filter(|m| m.enabled) else {
        return Ok(None);
    };
    Ok(Some(read_mask(mask, rect)?))
}

/// The vector mask alone (None = no vector mask / disabled), with its
/// density and feather.
pub fn vector_mask_values(layer: &Layer, rect: IRect) -> EngineResult<Option<Vec<f32>>> {
    let Some(vm) = layer.vector_mask.as_ref().filter(|m| m.enabled) else {
        return Ok(None);
    };
    Ok(Some(vector_mask_coverage(vm, rect)?))
}

/// Coverage of a vector mask over `rect`, whether or not it is enabled.
pub fn vector_mask_coverage(vm: &VectorMask, rect: IRect) -> EngineResult<Vec<f32>> {
    let feather = vm.feather.max(0.0);
    let shape = |r: IRect| {
        let mut c = engine_vector::vector_coverage(&vm.path, r, true);
        if vm.invert {
            c.iter_mut().for_each(|v| *v = 1.0 - *v);
        }
        c
    };
    let data = if feather > 0.05 {
        let big = rect.inflate(engine_filters::blur::gaussian_halo(feather));
        let mut img = ImageBuf::new(big)?;
        for (p, v) in img.data.chunks_exact_mut(4).zip(shape(big)) {
            p.copy_from_slice(&[v, v, v, 1.0]);
        }
        let blurred = gaussian_blur(&img, feather, rect)?;
        blurred.data.chunks_exact(4).map(|p| p[0]).collect()
    } else {
        shape(rect)
    };
    let d = vm.density.clamp(0.0, 1.0);
    Ok(data.into_iter().map(|v| 1.0 - d * (1.0 - v)).collect())
}

fn read_mask(mask: &LayerMask, rect: IRect) -> EngineResult<Vec<f32>> {
    let feather = mask.feather.max(0.0);
    let data = if feather > 0.05 {
        let halo = engine_filters::blur::gaussian_halo(feather);
        let big = rect.inflate(halo);
        let mut mb = MaskBuf::new(big, 0.0)?;
        mask.grid.read_into(&mut mb, mask.offset);
        // Blur the mask as a grey image (re-using the RGBA blur keeps one implementation).
        let mut img = ImageBuf::new(big)?;
        for (p, v) in img.data.chunks_exact_mut(4).zip(mb.data.iter()) {
            p.copy_from_slice(&[*v, *v, *v, 1.0]);
        }
        let blurred = gaussian_blur(&img, feather, rect)?;
        blurred.data.chunks_exact(4).map(|p| p[0]).collect()
    } else {
        let mut mb = MaskBuf::new(rect, 0.0)?;
        mask.grid.read_into(&mut mb, mask.offset);
        mb.data
    };
    let d = mask.density.clamp(0.0, 1.0);
    Ok(data.into_iter().map(|v| 1.0 - d * (1.0 - v)).collect())
}

/// Renders a layer's own content (pixels or generated fill) for `rect`, with
/// fill opacity and mask applied, as premultiplied RGBA over transparency.
/// Groups render their children in isolation. Returns `None` for layers
/// without own content (adjustments).
pub fn layer_content(
    doc: &Document,
    layer: &Layer,
    rect: IRect,
    opts: &CompositeOptions,
) -> EngineResult<Option<ImageBuf>> {
    let mut buf = ImageBuf::new(rect)?;
    match &layer.kind {
        LayerKind::Raster(_)
        | LayerKind::Text(_)
        | LayerKind::Shape(_)
        | LayerKind::SmartObject(_) => {
            if let Some(r) = layer.pixel_content()
                && r.bounds().intersects(&rect)
            {
                r.pixels.read_into(&mut buf, r.offset);
            }
        }
        LayerKind::Fill(FillContent::Solid { color }) => render_solid(&mut buf, *color),
        LayerKind::Fill(FillContent::Gradient(g)) => g.render(&mut buf),
        LayerKind::Group { children, .. } => {
            // An artboard's background is under its content (the artboard
            // mask clips both).
            if let Some(bg) = layer.artboard.and_then(|a| a.background) {
                render_solid(&mut buf, bg);
            }
            composite_stack(doc, children, &mut buf, opts)?
        }
        LayerKind::Adjustment(_) => return Ok(None),
    }
    Ok(Some(buf))
}

fn scale_by_mask(buf: &mut ImageBuf, factor: f32, mask: Option<&[f32]>) {
    if factor >= 1.0 && mask.is_none() {
        return;
    }
    for (i, p) in buf.data.chunks_exact_mut(4).enumerate() {
        let f = factor * mask.map_or(1.0, |m| m[i]);
        if f < 1.0 {
            for v in p.iter_mut() {
                *v *= f;
            }
        }
    }
}

pub fn render_layer(
    doc: &Document,
    layer: &Layer,
    backdrop: &mut ImageBuf,
    opts: &CompositeOptions,
) -> EngineResult<()> {
    let rect = backdrop.rect;
    if layer.opacity <= 0.0 {
        return Ok(());
    }
    // Skip layers whose content cannot touch this region.
    if !layer
        .affected_bounds(doc.canvas_rect().union(&rect))
        .intersects(&rect)
    {
        return Ok(());
    }
    let mask = mask_values(layer, rect)?;
    match &layer.kind {
        LayerKind::Adjustment(adj) => {
            let prepared = PreparedAdjustment::new(adj);
            let mut adjusted = backdrop.clone();
            prepared.apply(&mut adjusted);
            adjustment_row(
                layer.blend_mode,
                &mut backdrop.data,
                &adjusted.data,
                layer.opacity,
                mask.as_deref(),
            );
        }
        // Artboards are always isolated.
        LayerKind::Group {
            children,
            pass_through: true,
            ..
        } if layer.artboard.is_none() => {
            let needs_mix = layer.opacity < 1.0 || mask.is_some();
            let before = if needs_mix {
                Some(backdrop.clone())
            } else {
                None
            };
            composite_stack(doc, children, backdrop, opts)?;
            if let Some(before) = before {
                // backdrop = lerp(before, after, opacity·mask)
                let after = backdrop.clone();
                backdrop.data.copy_from_slice(&before.data);
                lerp_row(
                    &mut backdrop.data,
                    &after.data,
                    layer.opacity,
                    mask.as_deref(),
                );
            }
        }
        _ => {
            let effects_on = opts.effects && layer.has_active_effects();
            if effects_on {
                effects::render_with_effects(doc, layer, backdrop, mask.as_deref(), opts)?;
            } else if let Some(mut content) = layer_content(doc, layer, rect, opts)? {
                scale_by_mask(&mut content, layer.fill_opacity, mask.as_deref());
                let (y0, x0) = (rect.y, rect.x);
                let w = rect.w as usize * 4;
                for (row, y) in (y0..rect.bottom()).enumerate() {
                    let o = row * w;
                    composite_row(
                        layer.blend_mode,
                        &mut backdrop.data[o..o + w],
                        &content.data[o..o + w],
                        layer.opacity,
                        None,
                        x0,
                        y,
                        layer.seed,
                    );
                }
            }
        }
    }
    Ok(())
}

fn render_clipping_group(
    doc: &Document,
    base: &Layer,
    clipped: &[&Layer],
    backdrop: &mut ImageBuf,
    opts: &CompositeOptions,
) -> EngineResult<()> {
    let rect = backdrop.rect;
    let Some(mut base_buf) = layer_content(doc, base, rect, opts)? else {
        return Ok(());
    };
    let base_mask = mask_values(base, rect)?;
    scale_by_mask(&mut base_buf, base.fill_opacity, base_mask.as_deref());
    for c in clipped {
        if c.opacity <= 0.0 {
            continue;
        }
        let m = mask_values(c, rect)?;
        match &c.kind {
            LayerKind::Adjustment(adj) => {
                let prepared = PreparedAdjustment::new(adj);
                let mut adjusted = base_buf.clone();
                prepared.apply(&mut adjusted);
                adjustment_row(
                    c.blend_mode,
                    &mut base_buf.data,
                    &adjusted.data,
                    c.opacity,
                    m.as_deref(),
                );
            }
            _ => {
                if let Some(mut content) = layer_content(doc, c, rect, opts)? {
                    scale_by_mask(&mut content, c.fill_opacity, m.as_deref());
                    composite_atop_row(c.blend_mode, &mut base_buf.data, &content.data, c.opacity);
                }
            }
        }
    }
    let w = rect.w as usize * 4;
    for (row, y) in (rect.y..rect.bottom()).enumerate() {
        let o = row * w;
        composite_row(
            base.blend_mode,
            &mut backdrop.data[o..o + w],
            &base_buf.data[o..o + w],
            base.opacity,
            None,
            rect.x,
            y,
            base.seed,
        );
    }
    Ok(())
}

/// Adjustment-layer application: color = lerp(Cb, B(Cb, Cadj), t), alpha kept.
pub fn adjustment_row(
    mode: BlendMode,
    dst: &mut [f32],
    adjusted: &[f32],
    opacity: f32,
    mask: Option<&[f32]>,
) {
    for (i, (d, a)) in dst
        .chunks_exact_mut(4)
        .zip(adjusted.chunks_exact(4))
        .enumerate()
    {
        let t = opacity * mask.map_or(1.0, |m| m[i]);
        if t <= 0.0 || d[3] <= 0.0 {
            continue;
        }
        let inv = 1.0 / d[3];
        let cb = [d[0] * inv, d[1] * inv, d[2] * inv];
        let ca = [a[0] * inv, a[1] * inv, a[2] * inv];
        let b = if mode == BlendMode::Normal {
            ca
        } else {
            blend_color(mode, cb, ca)
        };
        for k in 0..3 {
            d[k] = (cb[k] + (b[k] - cb[k]) * t) * d[3];
        }
    }
}

/// Source-atop compositing with a blend mode, used for clipping masks: the
/// result keeps the backdrop (base) alpha and its straight color is
/// `lerp(Cb, B(Cb, Cs), αs)`. For Normal this equals Porter–Duff source-atop;
/// for other modes the blend is evaluated against the base color only.
pub fn composite_atop_row(mode: BlendMode, dst: &mut [f32], src: &[f32], opacity: f32) {
    for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
        let as_ = s[3] * opacity;
        let ab = d[3];
        if as_ <= 0.0 || ab <= 0.0 {
            continue;
        }
        let cb = [d[0] / ab, d[1] / ab, d[2] / ab];
        let cs = [s[0] / s[3], s[1] / s[3], s[2] / s[3]];
        let b = blend_color(mode, cb, cs);
        for k in 0..3 {
            d[k] = as_ * ab * b[k] + ab * (1.0 - as_) * cb[k];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_core::pixel::{BitDepth, Rgba};
    use engine_document::layer::{LayerMask, RasterContent};
    use engine_filters::adjust::Adjustment;

    fn solid_layer(doc: &mut Document, name: &str, rect: IRect, c: [f32; 4]) -> LayerId {
        let id = doc.alloc_id();
        let mut rc = RasterContent::new(doc.depth());
        let mut b = ImageBuf::new(rect).expect("alloc");
        b.fill([c[0] * c[3], c[1] * c[3], c[2] * c[3], c[3]]);
        rc.pixels.write_from(&b, rect, (0, 0));
        let l = Layer::new(id, name, LayerKind::Raster(rc));
        doc.insert_above(l, None).expect("insert")
    }

    fn px(doc: &Document, x: i32, y: i32) -> [f32; 4] {
        let r = composite_region(doc, IRect::new(x, y, 1, 1), &CompositeOptions::default())
            .expect("composite");
        r.get(x, y)
    }

    fn close(a: [f32; 4], b: [f32; 4]) -> bool {
        a.iter()
            .zip(b.iter())
            .all(|(x, y)| (x - y).abs() < 2.0 / 255.0)
    }

    #[test]
    fn multiply_two_layers() {
        let mut doc = Document::new("t", 16, 16, BitDepth::U8).expect("doc");
        doc.begin("setup");
        solid_layer(
            &mut doc,
            "bg",
            IRect::new(0, 0, 16, 16),
            [1.0, 0.5, 0.25, 1.0],
        );
        let top = solid_layer(
            &mut doc,
            "top",
            IRect::new(0, 0, 8, 16),
            [0.5, 0.5, 0.5, 1.0],
        );
        doc.layer_mut(top).expect("l").blend_mode = BlendMode::Multiply;
        doc.commit();
        assert!(close(px(&doc, 2, 2), [0.5, 0.25, 0.125, 1.0]));
        assert!(close(px(&doc, 12, 2), [1.0, 0.5, 0.25, 1.0]));
    }

    #[test]
    fn layer_mask_and_opacity() {
        let mut doc = Document::new("t", 16, 16, BitDepth::U8).expect("doc");
        doc.begin("setup");
        let id = solid_layer(
            &mut doc,
            "a",
            IRect::new(0, 0, 16, 16),
            [1.0, 0.0, 0.0, 1.0],
        );
        {
            let l = doc.layer_mut(id).expect("l");
            let mut m = LayerMask::reveal_all();
            m.grid.fill_rect(IRect::new(0, 0, 8, 16), 0);
            l.mask = Some(m);
            l.opacity = 0.5;
        }
        doc.commit();
        assert!(close(px(&doc, 2, 2), [0.0; 4]));
        assert!(close(px(&doc, 12, 2), [0.5, 0.0, 0.0, 0.5]));
    }

    #[test]
    fn clipping_mask_limits_to_base_alpha() {
        let mut doc = Document::new("t", 16, 16, BitDepth::U8).expect("doc");
        doc.begin("setup");
        solid_layer(
            &mut doc,
            "base",
            IRect::new(4, 4, 4, 4),
            [0.0, 0.0, 1.0, 1.0],
        );
        let c = solid_layer(
            &mut doc,
            "clip",
            IRect::new(0, 0, 16, 16),
            [1.0, 0.0, 0.0, 1.0],
        );
        doc.layer_mut(c).expect("l").clipped = true;
        doc.commit();
        assert!(close(px(&doc, 5, 5), [1.0, 0.0, 0.0, 1.0]));
        assert!(
            close(px(&doc, 0, 0), [0.0; 4]),
            "clipped layer must not show outside base"
        );
        // Hiding the base hides the clipped layer too.
        doc.begin("hide");
        let base = doc.root()[0];
        doc.layer_mut(base).expect("l").visible = false;
        doc.commit();
        assert!(close(px(&doc, 5, 5), [0.0; 4]));
    }

    #[test]
    fn isolated_vs_pass_through_group() {
        // A multiply layer inside a group: in pass-through it multiplies the
        // backdrop below the group; in an isolated (Normal) group it has
        // nothing to multiply with inside the group.
        let mut doc = Document::new("t", 4, 4, BitDepth::U8).expect("doc");
        doc.begin("setup");
        solid_layer(&mut doc, "bg", IRect::new(0, 0, 4, 4), [0.5, 0.5, 0.5, 1.0]);
        let m = solid_layer(
            &mut doc,
            "mul",
            IRect::new(0, 0, 4, 4),
            [0.5, 0.5, 0.5, 1.0],
        );
        doc.layer_mut(m).expect("l").blend_mode = BlendMode::Multiply;
        let g = doc.group_layers(&[m], "G").expect("group");
        doc.commit();
        assert!(close(px(&doc, 1, 1), [0.25, 0.25, 0.25, 1.0]));
        doc.begin("isolate");
        if let LayerKind::Group { pass_through, .. } = &mut doc.layer_mut(g).expect("g").kind {
            *pass_through = false;
        }
        doc.commit();
        assert!(close(px(&doc, 1, 1), [0.5, 0.5, 0.5, 1.0]));
    }

    #[test]
    fn adjustment_layer_affects_below_only_and_keeps_alpha() {
        let mut doc = Document::new("t", 4, 4, BitDepth::U8).expect("doc");
        doc.begin("setup");
        solid_layer(&mut doc, "a", IRect::new(0, 0, 4, 4), [0.2, 0.4, 0.6, 0.5]);
        let id = doc.alloc_id();
        doc.insert_above(
            Layer::new(id, "inv", LayerKind::Adjustment(Adjustment::Invert)),
            None,
        )
        .expect("adj");
        solid_layer(
            &mut doc,
            "top",
            IRect::new(0, 0, 1, 1),
            [0.0, 1.0, 0.0, 1.0],
        );
        doc.commit();
        assert!(close(
            px(&doc, 2, 2),
            [0.8 * 0.5, 0.6 * 0.5, 0.4 * 0.5, 0.5]
        ));
        assert!(close(px(&doc, 0, 0), [0.0, 1.0, 0.0, 1.0]));
    }

    #[test]
    fn fill_layer_with_mask() {
        let mut doc = Document::new("t", 4, 4, BitDepth::U8).expect("doc");
        doc.begin("setup");
        let id = doc.alloc_id();
        let mut l = Layer::new(
            id,
            "fill",
            LayerKind::Fill(FillContent::Solid {
                color: Rgba::new(0.0, 0.0, 1.0, 1.0),
            }),
        );
        let mut m = LayerMask::hide_all();
        m.grid.fill_rect(IRect::new(0, 0, 2, 4), 255);
        l.mask = Some(m);
        doc.insert_above(l, None).expect("insert");
        doc.commit();
        assert!(close(px(&doc, 0, 0), [0.0, 0.0, 1.0, 1.0]));
        assert!(close(px(&doc, 3, 0), [0.0; 4]));
    }

    #[test]
    fn tiled_composite_matches_single_block() {
        // Larger than the tiling threshold, with layers straddling tile edges.
        let mut doc = Document::new("t", 700, 530, BitDepth::U8).expect("doc");
        doc.begin("setup");
        solid_layer(
            &mut doc,
            "a",
            IRect::new(-20, 30, 600, 480),
            [0.9, 0.1, 0.3, 0.7],
        );
        let b = solid_layer(
            &mut doc,
            "b",
            IRect::new(240, 200, 450, 320),
            [0.1, 0.8, 0.3, 0.6],
        );
        doc.layer_mut(b).expect("l").blend_mode = BlendMode::SoftLight;
        doc.commit();
        let rect = IRect::new(3, 5, 690, 520);
        let tiled = composite_region(&doc, rect, &CompositeOptions::default()).expect("tiled");
        let mut block = ImageBuf::new(rect).expect("buf");
        composite_stack(&doc, doc.root(), &mut block, &CompositeOptions::default()).expect("block");
        assert_eq!(tiled.data, block.data);
    }

    #[test]
    fn parallel_composite_is_identical_to_one_thread() {
        let mut doc = Document::new("t", 1100, 790, BitDepth::U8).expect("doc");
        doc.begin("setup");
        solid_layer(
            &mut doc,
            "a",
            IRect::new(-20, 30, 900, 700),
            [0.9, 0.1, 0.3, 0.7],
        );
        let b = solid_layer(
            &mut doc,
            "b",
            IRect::new(240, 200, 850, 520),
            [0.1, 0.8, 0.3, 0.6],
        );
        doc.layer_mut(b).expect("l").blend_mode = BlendMode::Multiply;
        doc.commit();
        let rect = IRect::new(-7, 3, 1050, 780);
        let run = |n| {
            engine_core::par::with_threads(n, || {
                composite_region(&doc, rect, &CompositeOptions::default()).expect("composite")
            })
            .expect("pool")
        };
        let one = run(1);
        for n in [2, 7] {
            assert_eq!(run(n).data, one.data, "{n} threads");
        }
    }

    #[test]
    fn region_composite_matches_full_composite() {
        let mut doc = Document::new("t", 600, 300, BitDepth::U8).expect("doc");
        doc.begin("setup");
        solid_layer(
            &mut doc,
            "a",
            IRect::new(10, 10, 500, 200),
            [0.9, 0.1, 0.3, 0.7],
        );
        let b = solid_layer(
            &mut doc,
            "b",
            IRect::new(200, 50, 390, 240),
            [0.1, 0.8, 0.3, 0.6],
        );
        doc.layer_mut(b).expect("l").blend_mode = BlendMode::Screen;
        doc.commit();
        let full =
            composite_region(&doc, doc.canvas_rect(), &CompositeOptions::default()).expect("full");
        let part_rect = IRect::new(250, 100, 50, 50);
        let part = composite_region(&doc, part_rect, &CompositeOptions::default()).expect("part");
        for y in part_rect.y..part_rect.bottom() {
            for x in part_rect.x..part_rect.right() {
                assert_eq!(part.get(x, y), full.get(x, y));
            }
        }
    }
}
