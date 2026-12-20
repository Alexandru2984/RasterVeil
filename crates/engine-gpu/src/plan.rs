//! Compositing plan: the CPU compositor's tree walk
//! (`engine_render::composite::{composite_stack, render_layer,
//! render_clipping_group}`) flattened into a linear list of operations on a
//! stack of tile-sized working buffers.
//!
//! Level `0` is the document backdrop. Isolated groups, clipping groups and
//! pass-through groups use higher levels for their intermediate results,
//! exactly where the CPU compositor allocates a temporary buffer. The plan is
//! independent of the tile being rendered: per-tile data (which layer tiles,
//! whether a layer touches the tile) is resolved by the executor.

use engine_core::blend::BlendMode;
use engine_core::geom::IRect;
use engine_core::ids::LayerId;
use engine_document::Document;
use engine_document::layer::{FillContent, Layer, LayerKind, LayerMask, RasterContent};
use engine_filters::adjust::Adjustment;

/// Feather below which the CPU reads masks without blurring (composite.rs `read_mask`).
const FEATHER_EPS: f32 = 0.05;

#[derive(Debug)]
pub enum Source<'a> {
    /// Raster pixels (also the cached rasterization of text, shape and smart
    /// object layers).
    Raster(&'a RasterContent),
    /// Solid color, premultiplied.
    Solid([f32; 4]),
    /// Content rendered per tile on the CPU and uploaded (gradient fills).
    Content(&'a Layer),
    /// A stack level holding an intermediate composite.
    Stack(u32),
}

#[derive(Debug)]
pub enum MaskSpec<'a> {
    /// Unfeathered mask, read from its tiles on the GPU.
    Grid(&'a LayerMask),
    /// Feathered masks and vector masks: values computed by the CPU
    /// (`mask_values`) and uploaded.
    Values(&'a Layer),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// `dst = src × fill × mask`
    Load,
    /// Source-over with a blend mode (`composite_row`).
    Blend,
    /// Source-atop with a blend mode (`composite_atop_row`, clipping masks).
    Atop,
}

#[derive(Debug)]
pub struct Draw<'a> {
    pub action: Action,
    pub dst: u32,
    pub src: Source<'a>,
    pub mask: Option<MaskSpec<'a>>,
    pub fill: f32,
    pub opacity: f32,
    pub mode: BlendMode,
    pub seed: u64,
    /// Tiles not intersecting this rectangle are unaffected by the draw.
    pub bounds: Option<IRect>,
}

#[derive(Debug)]
pub enum PlanOp<'a> {
    Clear {
        dst: u32,
    },
    Draw(Draw<'a>),
    /// Adjustment layer applied to `dst` (`adjustment_row`).
    Adjust {
        dst: u32,
        layer: &'a Layer,
        adjustment: &'a Adjustment,
        mode: BlendMode,
        opacity: f32,
        mask: Option<MaskSpec<'a>>,
    },
    /// Pass-through group end: `dst = lerp(before, dst, opacity × mask)`.
    Lerp {
        dst: u32,
        before: u32,
        opacity: f32,
        mask: Option<MaskSpec<'a>>,
    },
}

/// A compiled document composite.
#[derive(Debug, Default)]
pub struct Plan<'a> {
    pub ops: Vec<PlanOp<'a>>,
    /// Number of stack levels used.
    pub levels: u32,
    /// Regions the GPU does not render (layer styles): tiles intersecting
    /// them are composited by the CPU reference instead.
    pub cpu_regions: Vec<IRect>,
}

impl<'a> Plan<'a> {
    pub fn build(doc: &'a Document) -> Plan<'a> {
        let mut b = Builder {
            doc,
            canvas: doc.canvas_rect(),
            plan: Plan {
                ops: Vec::new(),
                levels: 1,
                cpu_regions: Vec::new(),
            },
        };
        // The backdrop starts transparent, like the CPU's fresh buffer.
        b.push(PlanOp::Clear { dst: 0 });
        b.stack(doc.root(), 0, 1);
        // Grayscale, Indexed, Duotone and CMYK composites are projected onto
        // the mode by the CPU reference.
        if !matches!(
            doc.mode(),
            engine_document::ImageMode::Rgb | engine_document::ImageMode::Lab
        ) {
            b.plan.cpu_regions = vec![b.canvas];
        }
        b.plan
    }

    /// True when nothing is drawn (every tile is transparent).
    pub fn is_empty(&self) -> bool {
        self.ops.len() <= 1
    }

    /// Whether the GPU renders `tile` (false when a CPU-only feature touches it).
    pub fn gpu_renders(&self, tile: IRect) -> bool {
        !self.cpu_regions.iter().any(|r| r.intersects(&tile))
    }
}

struct Builder<'a> {
    doc: &'a Document,
    canvas: IRect,
    plan: Plan<'a>,
}

fn mask_spec(layer: &Layer) -> Option<MaskSpec<'_>> {
    // Vector masks and artboard rectangles are rasterized by the CPU
    // (`mask_values` combines them with the layer mask).
    if layer.vector_mask.as_ref().is_some_and(|v| v.enabled) || layer.is_artboard() {
        return Some(MaskSpec::Values(layer));
    }
    let m = layer.mask.as_ref().filter(|m| m.enabled)?;
    Some(if m.feather.max(0.0) > FEATHER_EPS {
        MaskSpec::Values(layer)
    } else {
        MaskSpec::Grid(m)
    })
}

impl<'a> Builder<'a> {
    fn use_level(&mut self, level: u32) {
        self.plan.levels = self.plan.levels.max(level + 1);
    }

    fn push(&mut self, op: PlanOp<'a>) {
        self.plan.ops.push(op);
    }

    /// `composite_stack(ids)` onto level `dst`; `free` is the first level
    /// available for temporaries.
    fn stack(&mut self, ids: &'a [LayerId], dst: u32, free: u32) {
        let doc = self.doc;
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
            if base.visible {
                let can_clip = base.pixel_content().is_some()
                    || base.is_group()
                    || matches!(base.kind, LayerKind::Fill(_));
                let active: Vec<&'a Layer> = ids[i + 1..j]
                    .iter()
                    .filter_map(|id| doc.layer(*id))
                    .filter(|l| l.visible)
                    .collect();
                if active.is_empty() || !can_clip {
                    self.layer(base, dst, free);
                    if !can_clip {
                        for c in active {
                            self.layer(c, dst, free);
                        }
                    }
                } else {
                    self.clipping_group(base, &active, dst, free);
                }
            }
            i = j;
        }
    }

    /// Content of a layer as a draw source (`layer_content`); groups are
    /// composited in isolation into `free`.
    fn content(&mut self, layer: &'a Layer, free: u32) -> Option<Source<'a>> {
        Some(match &layer.kind {
            LayerKind::Raster(_)
            | LayerKind::Text(_)
            | LayerKind::Shape(_)
            | LayerKind::SmartObject(_) => Source::Raster(layer.pixel_content()?),
            LayerKind::Fill(FillContent::Solid { color }) => Source::Solid(color.premultiplied()),
            LayerKind::Fill(FillContent::Gradient(_)) => Source::Content(layer),
            LayerKind::Group { children, .. } => {
                self.use_level(free);
                self.push(PlanOp::Clear { dst: free });
                if let Some(bg) = layer.artboard.and_then(|a| a.background) {
                    self.push(PlanOp::Draw(Draw {
                        action: Action::Load,
                        dst: free,
                        src: Source::Solid(bg.premultiplied()),
                        mask: None,
                        fill: 1.0,
                        opacity: 1.0,
                        mode: BlendMode::Normal,
                        seed: 0,
                        bounds: None,
                    }));
                }
                self.stack(children, free, free + 1);
                Source::Stack(free)
            }
            LayerKind::Adjustment(_) => return None,
        })
    }

    fn bounds(&self, layer: &Layer) -> Option<IRect> {
        let b = layer.affected_bounds(self.canvas);
        (b != self.canvas).then_some(b)
    }

    /// `render_layer` onto `dst`.
    fn layer(&mut self, layer: &'a Layer, dst: u32, free: u32) {
        if layer.opacity <= 0.0 {
            return;
        }
        match &layer.kind {
            LayerKind::Adjustment(adj) => self.push(PlanOp::Adjust {
                dst,
                layer,
                adjustment: adj,
                mode: layer.blend_mode,
                opacity: layer.opacity,
                mask: mask_spec(layer),
            }),
            LayerKind::Group {
                children,
                pass_through: true,
                ..
            } if layer.artboard.is_none() => {
                let mask = mask_spec(layer);
                let needs_mix = layer.opacity < 1.0 || mask.is_some();
                if needs_mix {
                    self.use_level(free);
                    self.push(PlanOp::Draw(Draw {
                        action: Action::Load,
                        dst: free,
                        src: Source::Stack(dst),
                        mask: None,
                        fill: 1.0,
                        opacity: 1.0,
                        mode: BlendMode::Normal,
                        seed: 0,
                        bounds: None,
                    }));
                    self.stack(children, dst, free + 1);
                    self.push(PlanOp::Lerp {
                        dst,
                        before: free,
                        opacity: layer.opacity,
                        mask,
                    });
                } else {
                    self.stack(children, dst, free);
                }
            }
            _ => {
                if layer.has_active_effects() {
                    // Layer styles are rendered by the CPU reference only.
                    let r = layer.affected_bounds(self.canvas).intersect(&self.canvas);
                    if !r.is_empty() {
                        self.plan.cpu_regions.push(r);
                    }
                    return;
                }
                let bounds = self.bounds(layer);
                if let Some(src) = self.content(layer, free) {
                    self.push(PlanOp::Draw(Draw {
                        action: Action::Blend,
                        dst,
                        src,
                        mask: mask_spec(layer),
                        fill: layer.fill_opacity,
                        opacity: layer.opacity,
                        mode: layer.blend_mode,
                        seed: layer.seed,
                        bounds,
                    }));
                }
            }
        }
    }

    /// `render_clipping_group`: base content in isolation at `free`, clipped
    /// layers composited onto it source-atop, then blended onto `dst`.
    fn clipping_group(&mut self, base: &'a Layer, clipped: &[&'a Layer], dst: u32, free: u32) {
        let bounds = self.bounds(base);
        self.use_level(free);
        let Some(src) = self.content(base, free + 1) else {
            return;
        };
        self.push(PlanOp::Draw(Draw {
            action: Action::Load,
            dst: free,
            src,
            mask: mask_spec(base),
            fill: base.fill_opacity,
            opacity: 1.0,
            mode: BlendMode::Normal,
            seed: 0,
            bounds: None,
        }));
        for c in clipped {
            if c.opacity <= 0.0 {
                continue;
            }
            match &c.kind {
                LayerKind::Adjustment(adj) => self.push(PlanOp::Adjust {
                    dst: free,
                    layer: c,
                    adjustment: adj,
                    mode: c.blend_mode,
                    opacity: c.opacity,
                    mask: mask_spec(c),
                }),
                _ => {
                    let cb = self.bounds(c);
                    if let Some(src) = self.content(c, free + 1) {
                        self.push(PlanOp::Draw(Draw {
                            action: Action::Atop,
                            dst: free,
                            src,
                            mask: mask_spec(c),
                            fill: c.fill_opacity,
                            opacity: c.opacity,
                            mode: c.blend_mode,
                            seed: 0,
                            bounds: cb,
                        }));
                    }
                }
            }
        }
        self.push(PlanOp::Draw(Draw {
            action: Action::Blend,
            dst,
            src: Source::Stack(free),
            mask: None,
            fill: 1.0,
            opacity: base.opacity,
            mode: base.blend_mode,
            seed: base.seed,
            bounds,
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_core::pixel::BitDepth;
    use engine_document::effects::LayerEffect;

    fn doc() -> Document {
        Document::new("t", 600, 400, BitDepth::U8).expect("doc")
    }

    fn group(d: &mut Document, pass_through: bool) -> LayerId {
        let id = d.alloc_id();
        let g = Layer::new(
            id,
            "G",
            LayerKind::Group {
                children: Vec::new(),
                pass_through,
                expanded: true,
            },
        );
        let n = d.root().len();
        d.insert_layer(g, None, n).expect("group")
    }

    #[test]
    fn empty_document_has_no_ops() {
        let d = doc();
        let p = Plan::build(&d);
        assert!(p.is_empty());
        assert!(matches!(p.ops[0], PlanOp::Clear { dst: 0 }));
        assert_eq!(p.levels, 1);
    }

    #[test]
    fn isolated_group_composites_into_a_temporary_level() {
        let mut d = doc();
        d.begin("t");
        let g = group(&mut d, false);
        let id = d.alloc_id();
        let l = Layer::new(id, "L", LayerKind::Raster(RasterContent::new(BitDepth::U8)));
        d.insert_layer(l, Some(g), 0).expect("child");
        d.commit();
        let p = Plan::build(&d);
        assert_eq!(p.levels, 2);
        assert!(matches!(p.ops[1], PlanOp::Clear { dst: 1 }));
        assert!(matches!(
            &p.ops[2],
            PlanOp::Draw(Draw {
                dst: 1,
                action: Action::Blend,
                ..
            })
        ));
        assert!(matches!(
            &p.ops[3],
            PlanOp::Draw(Draw {
                src: Source::Stack(1),
                dst: 0,
                ..
            })
        ));
    }

    #[test]
    fn pass_through_group_with_opacity_saves_and_lerps_the_backdrop() {
        let mut d = doc();
        d.begin("t");
        let g = group(&mut d, true);
        let id = d.alloc_id();
        let l = Layer::new(id, "L", LayerKind::Raster(RasterContent::new(BitDepth::U8)));
        d.insert_layer(l, Some(g), 0).expect("child");
        d.layer_mut(g).expect("g").opacity = 0.5;
        d.commit();
        let p = Plan::build(&d);
        assert!(matches!(
            &p.ops[1],
            PlanOp::Draw(Draw {
                action: Action::Load,
                dst: 1,
                src: Source::Stack(0),
                ..
            })
        ));
        assert!(matches!(&p.ops[2], PlanOp::Draw(Draw { dst: 0, .. })));
        assert!(matches!(
            p.ops.last(),
            Some(PlanOp::Lerp {
                dst: 0,
                before: 1,
                ..
            })
        ));
    }

    #[test]
    fn layer_styles_are_left_to_the_cpu() {
        let mut d = doc();
        d.begin("t");
        let id = d.new_raster_layer("L", None).expect("layer");
        d.layer_mut(id)
            .expect("l")
            .effects
            .push(LayerEffect::DropShadow {
                enabled: true,
                color: [0.0, 0.0, 0.0],
                opacity: 0.75,
                blend_mode: BlendMode::Multiply,
                angle: 120.0,
                distance: 5.0,
                spread: 0.0,
                size: 5.0,
            });
        d.commit();
        let p = Plan::build(&d);
        assert!(p.is_empty());
        assert_eq!(p.cpu_regions.len(), 1);
    }
}
