//! Whole-document geometry: crop, canvas size, image size, rotation,
//! flipping and straightening.

use crate::transform::{TransformPolicy, transform_layer, warp_mask};
use engine_core::buffer::ImageBuf;
use engine_core::error::{EngineError, EngineResult};
use engine_core::geom::{Affine, Homography, IRect, Point};
use engine_core::pixel::Rgba;
use engine_document::layer::LayerKind;
use engine_document::{Document, Selection, validate_dimensions};
use engine_filters::resample::Filter;
use serde::{Deserialize, Serialize};

/// Applies `h` to every root layer, the selection and guides. Unsupported
/// vector transforms rasterize the affected layer (documented behavior for
/// whole-image rotation).
fn transform_document(doc: &mut Document, h: &Homography, filter: Filter) -> EngineResult<()> {
    for id in doc.root().to_vec() {
        // Position locks do not block whole-image operations.
        let locks = doc.layer(id).map(|l| l.locks).unwrap_or_default();
        if locks.position {
            doc.layer_mut(id)?.locks.position = false;
        }
        let r = transform_layer(
            doc,
            id,
            h,
            filter,
            TransformPolicy::RasterizeUnsupported,
            true,
        );
        if locks.position {
            doc.layer_mut(id)?.locks.position = true;
        }
        r?;
    }
    if let Some(sel) = doc.selection().mask.clone() {
        let canvas = doc.canvas_rect();
        let sel = engine_selection::bounded(&sel, canvas);
        let limit = canvas.inflate(canvas.w.max(canvas.h) * 2);
        let warped = warp_mask(&sel, (0, 0), h, limit, Filter::Bilinear)?;
        doc.set_selection(Selection { mask: Some(warped) })?;
    }
    // Alpha channels follow the image.
    let canvas = doc.canvas_rect();
    let limit = canvas.inflate(canvas.w.max(canvas.h) * 2);
    let ids: Vec<u32> = doc.channels().iter().map(|c| c.id).collect();
    for id in ids {
        let Some(mask) = doc
            .channel(id)
            .map(|c| engine_selection::bounded(&c.mask, canvas))
        else {
            continue;
        };
        let warped = warp_mask(&mask, (0, 0), h, limit, Filter::Bilinear)?;
        doc.channel_mut(id)?.mask = warped;
    }
    // Paths of the Paths panel follow the image.
    doc.map_path_points(|x, y| {
        h.apply(Point::new(x as f64, y as f64))
            .map_or((x, y), |q| (q.x as f32, q.y as f32))
    })?;
    if let Some(a) = crate::transform::as_affine(h) {
        for g in doc.guides.iter_mut() {
            let p = if g.horizontal {
                Point::new(0.0, g.position)
            } else {
                Point::new(g.position, 0.0)
            };
            let q = a.apply(p);
            g.position = if g.horizontal { q.y } else { q.x };
        }
    }
    doc.mark_all_dirty();
    Ok(())
}

/// Removes pixels of raster layers that fall outside the canvas.
fn trim_to_canvas(doc: &mut Document) -> EngineResult<()> {
    let canvas = doc.canvas_rect();
    for id in doc.all_ids_bottom_up() {
        let Some(rc) = doc.layer(id).and_then(|l| l.raster()) else {
            continue;
        };
        let bounds = rc
            .pixels
            .content_bounds()
            .translate(rc.offset.0, rc.offset.1);
        if canvas.contains_rect(&bounds) {
            continue;
        }
        let inside = bounds.intersect(&canvas);
        let mut fresh = engine_document::layer::RasterContent::new(rc.pixels.depth());
        if !inside.is_empty() {
            let mut b = ImageBuf::new(inside)?;
            rc.pixels.read_into(&mut b, rc.offset);
            fresh.pixels.write_from(&b, inside, (0, 0));
        }
        if let Some(r) = doc.layer_mut(id)?.raster_mut() {
            *r = fresh;
        }
    }
    Ok(())
}

/// Crop to `rect` (document coordinates). With `delete_cropped = false`
/// pixels outside the new canvas are kept and can be revealed later.
pub fn crop(doc: &mut Document, rect: IRect, delete_cropped: bool) -> EngineResult<()> {
    crop_labeled(doc, rect, delete_cropped, "Crop")
}

fn crop_labeled(
    doc: &mut Document,
    rect: IRect,
    delete_cropped: bool,
    label: &str,
) -> EngineResult<()> {
    if rect.is_empty() {
        return Err(EngineError::InvalidParameter("crop area is empty".into()));
    }
    validate_dimensions(rect.w as u32, rect.h as u32)?;
    let h = Homography::from_affine(&Affine::translate(-rect.x as f64, -rect.y as f64));
    doc.transact(label, |d| {
        transform_document(d, &h, Filter::Nearest)?;
        d.set_canvas_size(rect.w as u32, rect.h as u32)?;
        if delete_cropped {
            trim_to_canvas(d)?;
        }
        Ok(())
    })
}

/// What Image ▸ Trim removes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TrimBasis {
    /// Transparent pixels.
    Transparent,
    /// Pixels the color of the top left pixel.
    TopLeft,
    /// Pixels the color of the bottom right pixel.
    BottomRight,
}

/// Which edges Trim moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrimSides {
    pub top: bool,
    pub bottom: bool,
    pub left: bool,
    pub right: bool,
}

/// Image ▸ Trim: crops away the border of the merged image that is
/// transparent, or the color of a corner pixel. Returns the new canvas
/// rectangle in the old coordinates.
pub fn trim(doc: &mut Document, basis: TrimBasis, sides: TrimSides) -> EngineResult<IRect> {
    let canvas = doc.canvas_rect();
    let opts = engine_render::CompositeOptions::default();
    let corner = |x: i32, y: i32| -> EngineResult<[f32; 4]> {
        let b = engine_render::composite_region(doc, IRect::new(x, y, 1, 1), &opts)?;
        Ok([b.data[0], b.data[1], b.data[2], b.data[3]])
    };
    let reference = match basis {
        TrimBasis::Transparent => None,
        TrimBasis::TopLeft => Some(corner(0, 0)?),
        TrimBasis::BottomRight => Some(corner(canvas.w - 1, canvas.h - 1)?),
    };
    // Kept: pixels that differ from the reference by half an 8-bit level.
    let tol = 0.5 / 255.0;
    let keep = |p: &[f32]| match &reference {
        None => p[3] >= tol,
        Some(r) => p.iter().zip(r).any(|(a, b)| (a - b).abs() >= tol),
    };
    let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    let step = 1024;
    let mut y = 0;
    while y < canvas.h {
        let mut x = 0;
        while x < canvas.w {
            let r = IRect::new(x, y, step.min(canvas.w - x), step.min(canvas.h - y));
            let b = engine_render::composite_region(doc, r, &opts)?;
            for (i, p) in b.data.chunks_exact(4).enumerate() {
                if keep(p) {
                    let (px, py) = (r.x + (i as i32 % r.w), r.y + (i as i32 / r.w));
                    x0 = x0.min(px);
                    y0 = y0.min(py);
                    x1 = x1.max(px);
                    y1 = y1.max(py);
                }
            }
            x += step;
        }
        y += step;
    }
    if x1 < x0 {
        return Err(EngineError::Noop("the whole image would be trimmed away"));
    }
    let left = if sides.left { x0 } else { 0 };
    let top = if sides.top { y0 } else { 0 };
    let right = if sides.right { x1 + 1 } else { canvas.w };
    let bottom = if sides.bottom { y1 + 1 } else { canvas.h };
    let rect = IRect::new(left, top, right - left, bottom - top);
    if rect == canvas {
        return Err(EngineError::Noop("there is nothing to trim"));
    }
    crop_labeled(doc, rect, true, "Trim")?;
    Ok(rect)
}

/// Crop to a rotated rectangle: rotates the document by `-angle` around
/// the rectangle center, then crops (used by straighten and the rotated
/// crop box).
pub fn crop_rotated(
    doc: &mut Document,
    center: Point,
    w: u32,
    h: u32,
    angle_deg: f64,
    filter: Filter,
    delete_cropped: bool,
) -> EngineResult<()> {
    validate_dimensions(w, h)?;
    if !(angle_deg.is_finite() && center.x.is_finite() && center.y.is_finite()) {
        return Err(EngineError::InvalidParameter("invalid crop".into()));
    }
    let a = Affine::translate(-center.x, -center.y)
        .then(&Affine::rotate(-angle_deg.to_radians()))
        .then(&Affine::translate(w as f64 / 2.0, h as f64 / 2.0));
    let hm = Homography::from_affine(&a);
    doc.transact("Crop", |d| {
        transform_document(d, &hm, filter)?;
        d.set_canvas_size(w, h)?;
        if delete_cropped {
            trim_to_canvas(d)?;
        }
        Ok(())
    })
}

/// Straighten: rotates by `-angle` and crops to the largest centered
/// rectangle with the original aspect ratio that contains no empty corners.
pub fn straighten(doc: &mut Document, angle_deg: f64, filter: Filter) -> EngineResult<()> {
    let (w, h) = (doc.width() as f64, doc.height() as f64);
    let t = angle_deg.to_radians();
    let (s, c) = (t.sin().abs(), t.cos().abs());
    let k = (w / (w * c + h * s)).min(h / (w * s + h * c));
    let nw = ((w * k).floor() as u32).max(1);
    let nh = ((h * k).floor() as u32).max(1);
    crop_rotated(
        doc,
        Point::new(w / 2.0, h / 2.0),
        nw,
        nh,
        angle_deg,
        filter,
        true,
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum Anchor {
    TopLeft,
    Top,
    TopRight,
    Left,
    #[default]
    Center,
    Right,
    BottomLeft,
    Bottom,
    BottomRight,
}

impl Anchor {
    fn factors(self) -> (i32, i32) {
        match self {
            Anchor::TopLeft => (0, 0),
            Anchor::Top => (1, 0),
            Anchor::TopRight => (2, 0),
            Anchor::Left => (0, 1),
            Anchor::Center => (1, 1),
            Anchor::Right => (2, 1),
            Anchor::BottomLeft => (0, 2),
            Anchor::Bottom => (1, 2),
            Anchor::BottomRight => (2, 2),
        }
    }
}

/// Image ▸ Canvas Size. New areas of the background layer are filled with
/// `extension` (other layers get transparency).
pub fn resize_canvas(
    doc: &mut Document,
    width: u32,
    height: u32,
    anchor: Anchor,
    extension: Rgba,
) -> EngineResult<()> {
    validate_dimensions(width, height)?;
    let (fx, fy) = anchor.factors();
    let dx = (width as i64 - doc.width() as i64) * fx as i64 / 2;
    let dy = (height as i64 - doc.height() as i64) * fy as i64 / 2;
    let old = IRect::new(
        dx as i32,
        dy as i32,
        doc.width() as i32,
        doc.height() as i32,
    );
    let h = Homography::from_affine(&Affine::translate(dx as f64, dy as f64));
    doc.transact("Canvas Size", |d| {
        transform_document(d, &h, Filter::Nearest)?;
        d.set_canvas_size(width, height)?;
        let canvas = d.canvas_rect();
        let bg: Vec<_> = d
            .root()
            .iter()
            .copied()
            .filter(|id| {
                d.layer(*id)
                    .is_some_and(|l| l.background && l.raster().is_some())
            })
            .collect();
        for id in bg {
            let l = d.layer_mut(id)?;
            let Some(r) = l.raster_mut() else { continue };
            let off = r.offset;
            // Fill the four bands outside the old canvas.
            let bands = [
                IRect::from_ltrb(canvas.x, canvas.y, canvas.right(), old.y),
                IRect::from_ltrb(canvas.x, old.bottom(), canvas.right(), canvas.bottom()),
                IRect::from_ltrb(
                    canvas.x,
                    old.y.max(canvas.y),
                    old.x,
                    old.bottom().min(canvas.bottom()),
                ),
                IRect::from_ltrb(
                    old.right(),
                    old.y.max(canvas.y),
                    canvas.right(),
                    old.bottom().min(canvas.bottom()),
                ),
            ];
            for band in bands {
                let band = band.intersect(&canvas);
                if band.is_empty() {
                    continue;
                }
                let mut b = ImageBuf::new(band)?;
                b.fill(extension.premultiplied());
                r.pixels.write_from(&b, band, off);
            }
        }
        if bg_trim_needed(d) {
            trim_to_canvas(d)?;
        }
        Ok(())
    })
}

fn bg_trim_needed(_doc: &Document) -> bool {
    // Canvas size keeps off-canvas pixels (like the reference workflow);
    // explicit crop with deletion is the way to discard them.
    false
}

/// Image ▸ Image Size: resamples every layer.
pub fn resize_image(
    doc: &mut Document,
    width: u32,
    height: u32,
    filter: Filter,
) -> EngineResult<()> {
    validate_dimensions(width, height)?;
    let sx = width as f64 / doc.width() as f64;
    let sy = height as f64 / doc.height() as f64;
    let h = Homography::from_affine(&Affine::scale(sx, sy));
    doc.transact("Image Size", |d| {
        transform_document(d, &h, filter)?;
        d.set_canvas_size(width, height)?;
        trim_to_canvas(d)?;
        // Effects are defined in pixels; scale their sizes with the image.
        let k = (sx * sy).sqrt() as f32;
        if (k - 1.0).abs() > 1e-6 {
            for id in d.all_ids_bottom_up() {
                let l = d.layer_mut(id)?;
                for e in l.effects.iter_mut() {
                    e.scale(k);
                }
            }
        }
        Ok(())
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Rotation {
    Cw90,
    Ccw90,
    R180,
    Arbitrary { degrees: f64 },
}

/// Image ▸ Image Rotation. Arbitrary angles enlarge the canvas to fit.
pub fn rotate_canvas(doc: &mut Document, rotation: Rotation, filter: Filter) -> EngineResult<()> {
    let (w, h) = (doc.width() as f64, doc.height() as f64);
    let (deg, f) = match rotation {
        Rotation::Cw90 => (90.0, Filter::Nearest),
        Rotation::Ccw90 => (-90.0, Filter::Nearest),
        Rotation::R180 => (180.0, Filter::Nearest),
        Rotation::Arbitrary { degrees } => {
            if !degrees.is_finite() {
                return Err(EngineError::InvalidParameter("invalid angle".into()));
            }
            (degrees, filter)
        }
    };
    let t = deg.to_radians();
    let (s, c) = (t.sin().abs(), t.cos().abs());
    let (nw, nh) = match rotation {
        Rotation::Cw90 | Rotation::Ccw90 => (h, w),
        Rotation::R180 => (w, h),
        Rotation::Arbitrary { .. } => ((w * c + h * s).round(), (w * s + h * c).round()),
    };
    validate_dimensions(nw as u32, nh as u32)?;
    let a = Affine::translate(-w / 2.0, -h / 2.0)
        .then(&Affine::rotate(t))
        .then(&Affine::translate(nw / 2.0, nh / 2.0));
    // Snap the exact cases to integers so nearest sampling is lossless.
    let a = match rotation {
        Rotation::Arbitrary { .. } => a,
        _ => Affine {
            a: a.a.round(),
            b: a.b.round(),
            c: a.c.round(),
            d: a.d.round(),
            e: a.e.round(),
            f: a.f.round(),
        },
    };
    let hm = Homography::from_affine(&a);
    doc.transact("Rotate Canvas", |d| {
        transform_document(d, &hm, f)?;
        d.set_canvas_size(nw as u32, nh as u32)?;
        Ok(())
    })
}

pub fn flip_canvas(doc: &mut Document, horizontal: bool) -> EngineResult<()> {
    let (w, h) = (doc.width() as f64, doc.height() as f64);
    let a = if horizontal {
        Affine {
            a: -1.0,
            b: 0.0,
            c: 0.0,
            d: 1.0,
            e: w,
            f: 0.0,
        }
    } else {
        Affine {
            a: 1.0,
            b: 0.0,
            c: 0.0,
            d: -1.0,
            e: 0.0,
            f: h,
        }
    };
    let hm = Homography::from_affine(&a);
    doc.transact(
        if horizontal {
            "Flip Canvas Horizontal"
        } else {
            "Flip Canvas Vertical"
        },
        |d| transform_document(d, &hm, Filter::Nearest),
    )
}

/// Flips layers around the center of their combined content.
pub fn flip_layers(
    doc: &mut Document,
    ids: &[engine_core::ids::LayerId],
    horizontal: bool,
) -> EngineResult<()> {
    let canvas = doc.canvas_rect();
    let mut bounds = IRect::EMPTY;
    for id in ids {
        if let Some(l) = doc.layer(*id) {
            let b = match l.pixel_content() {
                Some(rc) => rc
                    .pixels
                    .content_bounds()
                    .translate(rc.offset.0, rc.offset.1),
                None => canvas,
            };
            bounds = bounds.union(&b);
        }
    }
    if bounds.is_empty() {
        bounds = canvas;
    }
    let cx = bounds.x as f64 + bounds.w as f64 / 2.0;
    let cy = bounds.y as f64 + bounds.h as f64 / 2.0;
    let a = if horizontal {
        Affine {
            a: -1.0,
            b: 0.0,
            c: 0.0,
            d: 1.0,
            e: 2.0 * cx,
            f: 0.0,
        }
    } else {
        Affine {
            a: 1.0,
            b: 0.0,
            c: 0.0,
            d: -1.0,
            e: 0.0,
            f: 2.0 * cy,
        }
    };
    let hm = Homography::from_affine(&a);
    let floating = doc.selection().is_active()
        && ids.len() == 1
        && doc.layer(ids[0]).is_some_and(|l| l.raster().is_some());
    doc.transact(
        if horizontal {
            "Flip Horizontal"
        } else {
            "Flip Vertical"
        },
        |d| {
            if floating {
                return crate::transform::transform_selected_pixels(
                    d,
                    ids[0],
                    &hm,
                    Filter::Nearest,
                );
            }
            for id in ids {
                transform_layer(d, *id, &hm, Filter::Nearest, TransformPolicy::Fail, true)?;
            }
            Ok(())
        },
    )
}

/// Trim / Reveal All helper: bounds of all layer content.
pub fn content_bounds(doc: &Document) -> IRect {
    let mut b = IRect::EMPTY;
    for l in doc.layers() {
        match &l.kind {
            LayerKind::Raster(rc) => {
                b = b.union(
                    &rc.pixels
                        .content_bounds()
                        .translate(rc.offset.0, rc.offset.1),
                )
            }
            _ => {
                if let Some(rc) = l.pixel_content() {
                    b = b.union(&rc.bounds());
                }
            }
        }
    }
    b
}

/// Image ▸ Reveal All: grows the canvas to include off-canvas pixels.
pub fn reveal_all(doc: &mut Document) -> EngineResult<()> {
    let b = content_bounds(doc).union(&doc.canvas_rect());
    if b == doc.canvas_rect() {
        return Err(EngineError::Noop("nothing outside the canvas"));
    }
    validate_dimensions(b.w as u32, b.h as u32)?;
    let h = Homography::from_affine(&Affine::translate(-b.x as f64, -b.y as f64));
    doc.transact("Reveal All", |d| {
        transform_document(d, &h, Filter::Nearest)?;
        d.set_canvas_size(b.w as u32, b.h as u32)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_core::ids::LayerId;
    use engine_core::pixel::BitDepth;

    fn doc() -> (Document, LayerId) {
        let mut doc = Document::new("t", 40, 20, BitDepth::U8).expect("doc");
        let id = doc
            .transact("l", |d| {
                let id = d.new_raster_layer("L", None)?;
                let mut b = ImageBuf::new(IRect::new(0, 0, 10, 5))?;
                b.fill([1.0, 0.0, 0.0, 1.0]);
                d.layer_mut(id)?
                    .raster_mut()
                    .expect("r")
                    .pixels
                    .write_from(&b, b.rect, (0, 0));
                Ok(id)
            })
            .expect("layer");
        (doc, id)
    }

    fn a(doc: &Document, id: LayerId, x: i32, y: i32) -> u8 {
        doc.layer(id)
            .and_then(|l| l.raster())
            .map(|r| r.pixels.pixel(x - r.offset.0, y - r.offset.1).to_u8()[3])
            .unwrap_or(0)
    }

    #[test]
    fn rotate_90_swaps_dimensions_exactly() {
        let (mut d, id) = doc();
        rotate_canvas(&mut d, Rotation::Cw90, Filter::Bicubic).expect("rotate");
        assert_eq!((d.width(), d.height()), (20, 40));
        // Top-left 10×5 block → top-right 5×10 block.
        assert_eq!(a(&d, id, 15, 0), 255);
        assert_eq!(a(&d, id, 19, 9), 255);
        assert_eq!(a(&d, id, 14, 0), 0);
        assert_eq!(a(&d, id, 15, 10), 0);
        d.undo();
        assert_eq!((d.width(), d.height()), (40, 20));
        assert_eq!(a(&d, id, 0, 0), 255);
    }

    #[test]
    fn non_destructive_crop_keeps_pixels() {
        let (mut d, id) = doc();
        crop(&mut d, IRect::new(5, 0, 20, 20), false).expect("crop");
        assert_eq!(d.width(), 20);
        assert_eq!(a(&d, id, 0, 0), 255);
        assert_eq!(a(&d, id, -5, 0), 255, "cropped pixels kept");
        reveal_all(&mut d).expect("reveal");
        assert_eq!(d.width(), 25);
        let (mut d2, id2) = doc();
        crop(&mut d2, IRect::new(5, 0, 20, 20), true).expect("crop");
        assert_eq!(a(&d2, id2, -5, 0), 0, "cropped pixels deleted");
    }

    #[test]
    fn canvas_size_anchor_and_extension() {
        let (mut d, id) = doc();
        d.transact("bg", |dd| {
            dd.layer_mut(id)?.background = true;
            Ok(())
        })
        .expect("bg");
        resize_canvas(&mut d, 60, 40, Anchor::BottomRight, Rgba::WHITE).expect("canvas");
        assert_eq!(a(&d, id, 20, 20), 255);
        assert_eq!(a(&d, id, 0, 0), 255, "extension filled");
        let p = d
            .layer(id)
            .and_then(|l| l.raster())
            .map(|r| r.pixels.pixel(0 - r.offset.0, 0 - r.offset.1).to_u8())
            .expect("px");
        assert_eq!(p, [255, 255, 255, 255]);
    }

    #[test]
    fn image_resize_halves() {
        let (mut d, id) = doc();
        resize_image(&mut d, 20, 10, Filter::Lanczos3).expect("resize");
        assert_eq!((d.width(), d.height()), (20, 10));
        assert!(a(&d, id, 2, 1) > 250);
        assert!(a(&d, id, 8, 1) < 5);
    }

    #[test]
    fn alpha_channels_follow_canvas_transforms() {
        let (mut d, _) = doc();
        let mut m = engine_core::mask::MaskGrid::new(0);
        m.fill_rect(IRect::new(0, 0, 4, 2), 255);
        let ch = d
            .transact("save", |d| d.add_channel("Alpha 1", m))
            .expect("channel");
        rotate_canvas(&mut d, Rotation::Cw90, Filter::Nearest).expect("rotate");
        assert_eq!((d.width(), d.height()), (20, 40));
        let c = d.channel(ch).expect("channel");
        // The top-left corner moved to the top-right.
        assert_eq!(c.mask.get(19, 0), 255);
        assert_eq!(c.mask.get(0, 0), 0);
        crop(&mut d, IRect::new(10, 0, 10, 10), true).expect("crop");
        assert_eq!(d.channel(ch).expect("channel").mask.get(9, 0), 255);
        d.undo();
        d.undo();
        assert_eq!(d.channel(ch).expect("channel").mask.get(0, 0), 255);
    }

    #[test]
    fn straighten_crops_inside() {
        let (mut d, _) = doc();
        straighten(&mut d, 10.0, Filter::Bilinear).expect("straighten");
        assert!(d.width() < 40 && d.height() < 20);
        let ratio = d.width() as f64 / d.height() as f64;
        assert!((ratio - 2.0).abs() < 0.15, "{ratio}");
    }

    #[test]
    fn trim_removes_transparent_and_corner_colored_borders() {
        let mut d = Document::new("t", 20, 10, engine_core::pixel::BitDepth::U8).expect("ok");
        let id = d
            .transact("setup", |d| {
                let id = d.new_raster_layer("L", None)?;
                let mut b = ImageBuf::new(IRect::new(0, 0, 20, 10))?;
                // White frame two pixels wide around a 3 × 2 red block at (6, 4).
                for y in 1..9 {
                    for x in 2..14 {
                        b.set(x, y, [1.0, 1.0, 1.0, 1.0]);
                    }
                }
                for y in 4..6 {
                    for x in 6..9 {
                        b.set(x, y, [1.0, 0.0, 0.0, 1.0]);
                    }
                }
                d.layer_mut(id)?
                    .raster_mut()
                    .expect("raster")
                    .pixels
                    .write_from(&b, b.rect, (0, 0));
                Ok(id)
            })
            .expect("ok");
        let all = TrimSides {
            top: true,
            bottom: true,
            left: true,
            right: true,
        };
        let r = trim(&mut d, TrimBasis::Transparent, all).expect("ok");
        assert_eq!(r, IRect::new(2, 1, 12, 8));
        assert_eq!((d.width(), d.height()), (12, 8));
        assert_eq!(d.history().labels().last().copied(), Some("Trim"));
        // Now the top left pixel is white: trimming it leaves the red block.
        let r = trim(&mut d, TrimBasis::TopLeft, all).expect("ok");
        assert_eq!(r, IRect::new(4, 3, 3, 2));
        assert_eq!((d.width(), d.height()), (3, 2));
        let c = engine_render::composite_region(
            &d,
            IRect::new(0, 0, 1, 1),
            &engine_render::CompositeOptions::default(),
        )
        .expect("ok");
        assert_eq!(&c.data[..4], &[1.0, 0.0, 0.0, 1.0]);
        assert!(d.layer(id).is_some());
        assert!(trim(&mut d, TrimBasis::BottomRight, all).is_err());
        // Only some edges move.
        let mut d = Document::new("t", 10, 10, engine_core::pixel::BitDepth::U8).expect("ok");
        d.transact("setup", |d| {
            let id = d.new_raster_layer("L", None)?;
            let mut b = ImageBuf::new(IRect::new(3, 3, 4, 4))?;
            b.fill([0.0, 0.0, 0.0, 1.0]);
            d.layer_mut(id)?
                .raster_mut()
                .expect("raster")
                .pixels
                .write_from(&b, b.rect, (0, 0));
            Ok(())
        })
        .expect("ok");
        let r = trim(
            &mut d,
            TrimBasis::Transparent,
            TrimSides {
                top: true,
                bottom: false,
                left: true,
                right: false,
            },
        )
        .expect("ok");
        assert_eq!(r, IRect::new(3, 3, 7, 7));
    }
}
