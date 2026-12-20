//! Image ▸ Mode conversions: RGB Color, Grayscale, Indexed Color (with
//! palette building and dithering) and Duotone, and Image ▸ Mode ▸ Color
//! Table. See `engine_document::mode` for how modes constrain pixels.

use engine_color::PixelConverter;
use engine_color::icc::IccError;
use engine_core::buffer::ImageBuf;
use engine_core::error::{EngineError, EngineResult};
use engine_core::pixel::BitDepth;
use engine_document::Document;
use engine_document::layer::{Layer, LayerKind, RasterContent};
use engine_document::mode::{
    CmykSettings, Duotone, ImageMode, IndexedColors, Projector, gray_of, nearest,
};
use engine_render::CompositeOptions;
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};

/// How Indexed Color builds its color table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PaletteKind {
    /// The image's own colors (at most 256).
    Exact,
    /// The 216 web-safe colors (each channel 0, 51, … 255).
    Web,
    /// Evenly spaced levels per channel.
    Uniform,
    /// Median cut of the image's colors.
    Adaptive,
    /// The colors given in `custom`.
    Custom,
}

/// Colors always put in the table.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Forced {
    #[default]
    None,
    BlackAndWhite,
    /// Black, white, red, green, blue, cyan, magenta, yellow.
    Primaries,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Dither {
    #[default]
    None,
    /// Floyd–Steinberg error diffusion.
    Diffusion,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct IndexedOptions {
    pub palette: PaletteKind,
    /// Table size for Uniform and Adaptive, 2–256.
    #[serde(default = "default_colors")]
    pub colors: u16,
    #[serde(default)]
    pub custom: Vec<[u8; 3]>,
    #[serde(default)]
    pub forced: Forced,
    #[serde(default)]
    pub transparency: bool,
    /// Color that partly transparent pixels are blended with (and, without
    /// Transparency, transparent areas filled with). `None`: white without
    /// Transparency; with it, edges keep their color.
    #[serde(default)]
    pub matte: Option<[u8; 3]>,
    #[serde(default)]
    pub dither: Dither,
    /// Diffusion amount, 0–1.
    #[serde(default = "one")]
    pub amount: f32,
}

fn default_colors() -> u16 {
    256
}
fn one() -> f32 {
    1.0
}

/// A target of Image ▸ Mode.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum ModeTarget {
    Rgb,
    Grayscale,
    Indexed(IndexedOptions),
    Duotone(Duotone),
    Lab,
    Cmyk(#[serde(default)] CmykSettings),
}

struct Mapper<F: Fn([f32; 3]) -> [f32; 3] + Sync>(F);

impl<F: Fn([f32; 3]) -> [f32; 3] + Sync> PixelConverter for Mapper<F> {
    fn convert_straight(&self, rgba: &mut [f32]) -> Result<(), IccError> {
        for p in rgba.chunks_exact_mut(4) {
            let o = (self.0)([p[0], p[1], p[2]]);
            p[..3].copy_from_slice(&o);
        }
        Ok(())
    }
}

fn mode_name(m: &ImageMode) -> &'static str {
    match m {
        ImageMode::Rgb => "RGB Color",
        ImageMode::Grayscale => "Grayscale",
        ImageMode::Indexed(_) => "Indexed Color",
        ImageMode::Duotone(_) => "Duotone",
        ImageMode::Lab => "Lab Color",
        ImageMode::Cmyk(_) => "CMYK Color",
    }
}

/// Converts the document to another mode as one undoable step.
pub fn convert_mode(doc: &mut Document, target: &ModeTarget) -> EngineResult<()> {
    let from = doc.mode().clone();
    let refuse = |what: &str| -> EngineResult<()> {
        Err(EngineError::InvalidParameter(format!(
            "{} images cannot be converted to {what}{}",
            mode_name(&from),
            match (&from, what) {
                (
                    ImageMode::Rgb | ImageMode::Indexed(_) | ImageMode::Lab | ImageMode::Cmyk(_),
                    "Duotone",
                ) => "; convert to Grayscale first",
                (ImageMode::Duotone(_), "Indexed Color") => {
                    "; convert to RGB Color or Grayscale first"
                }
                _ => "",
            }
        )))
    };
    let space = doc.color_space;
    match (target, &from) {
        (ModeTarget::Rgb, ImageMode::Rgb)
        | (ModeTarget::Grayscale, ImageMode::Grayscale)
        | (ModeTarget::Lab, ImageMode::Lab) => {
            Err(EngineError::Noop("the image is already in this mode"))
        }
        (ModeTarget::Cmyk(a), ImageMode::Cmyk(b)) if a == b => {
            Err(EngineError::Noop("the image is already in this mode"))
        }
        (ModeTarget::Rgb, ImageMode::Duotone(d)) => {
            let d = d.clone();
            doc.transact("RGB Color", |doc| {
                doc.map_colors(&Mapper(|c| d.render(gray_of(space, c))))?;
                doc.set_mode(ImageMode::Rgb)
            })
        }
        (ModeTarget::Rgb, _) => doc.transact("RGB Color", |d| d.set_mode(ImageMode::Rgb)),
        (ModeTarget::Lab, ImageMode::Duotone(d)) => {
            let d = d.clone();
            doc.transact("Lab Color", |doc| {
                doc.map_colors(&Mapper(|c| d.render(gray_of(space, c))))?;
                doc.set_mode(ImageMode::Lab)
            })
        }
        (ModeTarget::Lab, _) => doc.transact("Lab Color", |d| d.set_mode(ImageMode::Lab)),
        (ModeTarget::Cmyk(s), ImageMode::Duotone(d)) => {
            let mode = ImageMode::Cmyk(*s);
            mode.validate()?;
            let d = d.clone();
            let proj = Projector::new(&mode, space);
            doc.transact("CMYK Color", |doc| {
                doc.map_colors(&Mapper(|c| proj.color(d.render(gray_of(space, c)))))?;
                doc.set_mode(mode)
            })
        }
        (ModeTarget::Cmyk(s), _) => {
            let mode = ImageMode::Cmyk(*s);
            mode.validate()?;
            let proj = Projector::new(&mode, space);
            doc.transact("CMYK Color", |d| {
                if !from.is_gray() {
                    d.map_colors(&Mapper(|c| proj.color(c)))?;
                }
                d.set_mode(mode)
            })
        }
        (ModeTarget::Grayscale, _) => doc.transact("Grayscale", |d| {
            if !from.is_gray() {
                let p = Projector::new(&ImageMode::Grayscale, space);
                d.map_colors(&Mapper(|c| p.color(c)))?;
            }
            d.set_mode(ImageMode::Grayscale)
        }),
        (ModeTarget::Duotone(inks), ImageMode::Grayscale | ImageMode::Duotone(_)) => {
            let mode = ImageMode::Duotone(inks.clone());
            mode.validate()?;
            doc.transact("Duotone", |d| d.set_mode(mode))
        }
        (ModeTarget::Duotone(_), _) => refuse("Duotone"),
        (ModeTarget::Indexed(_), ImageMode::Duotone(_)) => refuse("Indexed Color"),
        (ModeTarget::Indexed(o), _) => to_indexed(doc, o),
    }
}

/// The colors of the opaque (or matted) pixels of `img`, as 8-bit RGB,
/// with how often each occurs. Alpha follows the Indexed Color rules.
fn prepare(img: &mut ImageBuf, o: &IndexedOptions) {
    let matte = o.matte.map(|m| m.map(|v| v as f32 / 255.0));
    for p in img.data.chunks_exact_mut(4) {
        let a = p[3];
        let mut c = if a > 0.0 {
            [p[0] / a, p[1] / a, p[2] / a]
        } else {
            [0.0; 3]
        };
        let na = if o.transparency {
            if a < 0.5 {
                0.0
            } else {
                if let Some(m) = matte {
                    for i in 0..3 {
                        c[i] = c[i] * a + m[i] * (1.0 - a);
                    }
                }
                1.0
            }
        } else {
            let m = matte.unwrap_or([1.0; 3]);
            for i in 0..3 {
                c[i] = c[i] * a + m[i] * (1.0 - a);
            }
            1.0
        };
        // Straight color, quantized to 8 bits like the result.
        let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() / 255.0;
        p.copy_from_slice(&[q(c[0]), q(c[1]), q(c[2]), na]);
    }
}

fn to_u8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// Builds the color table for straight, prepared pixels.
pub fn build_palette(img: &ImageBuf, o: &IndexedOptions) -> EngineResult<Vec<[u8; 3]>> {
    let forced: Vec<[u8; 3]> = match o.forced {
        Forced::None => Vec::new(),
        Forced::BlackAndWhite => vec![[0, 0, 0], [255, 255, 255]],
        Forced::Primaries => vec![
            [0, 0, 0],
            [255, 255, 255],
            [255, 0, 0],
            [0, 255, 0],
            [0, 0, 255],
            [0, 255, 255],
            [255, 0, 255],
            [255, 255, 0],
        ],
    };
    // Transparency takes one index of the 256.
    let max = 256 - usize::from(o.transparency);
    let colors = (o.colors as usize).clamp(2, max);
    let mut table: Vec<[u8; 3]> = forced.clone();
    let push = |c: [u8; 3], table: &mut Vec<[u8; 3]>| {
        if !table.contains(&c) {
            table.push(c);
        }
    };
    match o.palette {
        PaletteKind::Exact => {
            let mut seen: FxHashMap<[u8; 3], ()> = FxHashMap::default();
            for p in img.data.chunks_exact(4).filter(|p| p[3] > 0.0) {
                seen.insert([to_u8(p[0]), to_u8(p[1]), to_u8(p[2])], ());
                if seen.len() + forced.len() > max {
                    return Err(EngineError::InvalidParameter(format!(
                        "the image has more than {max} colors; choose another palette"
                    )));
                }
            }
            let mut v: Vec<[u8; 3]> = seen.into_keys().collect();
            v.sort();
            for c in v {
                push(c, &mut table);
            }
        }
        PaletteKind::Web => {
            for r in 0..6u8 {
                for g in 0..6u8 {
                    for b in 0..6u8 {
                        push([r * 51, g * 51, b * 51], &mut table);
                    }
                }
            }
        }
        PaletteKind::Uniform => {
            // The most levels per channel whose cube fits.
            let n = colors.saturating_sub(forced.len()).max(8);
            let mut l = 2usize;
            while (l + 1).pow(3) <= n {
                l += 1;
            }
            let lv = |i: usize| ((i * 255) as f32 / (l - 1) as f32).round() as u8;
            for r in 0..l {
                for g in 0..l {
                    for b in 0..l {
                        push([lv(r), lv(g), lv(b)], &mut table);
                    }
                }
            }
        }
        PaletteKind::Adaptive => {
            for c in median_cut(img, colors.saturating_sub(forced.len()).max(1)) {
                push(c, &mut table);
            }
        }
        PaletteKind::Custom => {
            if o.custom.is_empty() || o.custom.len() > max {
                return Err(EngineError::InvalidParameter(format!(
                    "a custom color table has 1–{max} colors"
                )));
            }
            table = o.custom.clone();
        }
    }
    table.truncate(max);
    Ok(table)
}

/// Median cut over a 6-bit-per-channel histogram. Boxes are split at the
/// weighted median of their longest side; each color is the mean of the
/// pixels in its box.
fn median_cut(img: &ImageBuf, n: usize) -> Vec<[u8; 3]> {
    struct Bin {
        key: [u8; 3],
        count: u64,
        sum: [u64; 3],
    }
    let mut hist: FxHashMap<[u8; 3], Bin> = FxHashMap::default();
    for p in img.data.chunks_exact(4).filter(|p| p[3] > 0.0) {
        let c = [to_u8(p[0]), to_u8(p[1]), to_u8(p[2])];
        let key = c.map(|v| v >> 2);
        let b = hist.entry(key).or_insert(Bin {
            key,
            count: 0,
            sum: [0; 3],
        });
        b.count += 1;
        for i in 0..3 {
            b.sum[i] += c[i] as u64;
        }
    }
    let mut bins: Vec<Bin> = hist.into_values().collect();
    bins.sort_by_key(|b| b.key);
    if bins.is_empty() {
        return vec![[0, 0, 0]];
    }
    // Boxes are ranges of `bins`, re-sorted along their split axis.
    let mut boxes: Vec<std::ops::Range<usize>> = Vec::with_capacity(n);
    boxes.push(0..bins.len());
    let extent = |bins: &[Bin], axis: usize| {
        let (lo, hi) = bins.iter().fold((u8::MAX, 0u8), |(lo, hi), b| {
            (lo.min(b.key[axis]), hi.max(b.key[axis]))
        });
        hi.saturating_sub(lo)
    };
    while boxes.len() < n {
        // The splittable box with the most pixels times its longest side.
        let pick = boxes
            .iter()
            .enumerate()
            .filter(|(_, r)| r.len() > 1)
            .map(|(i, r)| {
                let s = &bins[r.clone()];
                let side = (0..3).map(|a| extent(s, a)).max().unwrap_or(0) as u64;
                let count: u64 = s.iter().map(|b| b.count).sum();
                (i, side * count)
            })
            .filter(|(_, score)| *score > 0)
            .max_by_key(|(_, score)| *score);
        let Some((i, _)) = pick else { break };
        let r = boxes.swap_remove(i);
        let s = &mut bins[r.clone()];
        let axis = (0..3).max_by_key(|a| extent(s, *a)).unwrap_or(0);
        s.sort_by_key(|b| (b.key[axis], b.key));
        let total: u64 = s.iter().map(|b| b.count).sum();
        let mut acc = 0;
        let mut cut = 1;
        for (k, b) in s.iter().enumerate() {
            acc += b.count;
            if acc * 2 >= total {
                cut = (k + 1).clamp(1, s.len() - 1);
                break;
            }
        }
        boxes.push(r.start..r.start + cut);
        boxes.push(r.start + cut..r.end);
    }
    let mut out: Vec<[u8; 3]> = boxes
        .iter()
        .map(|r| {
            let s = &bins[r.clone()];
            let count: u64 = s.iter().map(|b| b.count).sum::<u64>().max(1);
            let mut c = [0u8; 3];
            for (i, v) in c.iter_mut().enumerate() {
                let sum: u64 = s.iter().map(|b| b.sum[i]).sum();
                *v = ((sum + count / 2) / count) as u8;
            }
            c
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

/// Maps prepared straight pixels to the table, with optional diffusion.
fn map_to_palette(img: &mut ImageBuf, palette: &[[u8; 3]], dither: Dither, amount: f32) {
    let w = img.rect.w as usize;
    let mut memo: FxHashMap<[u8; 3], u8> = FxHashMap::default();
    let diffuse = dither == Dither::Diffusion && amount > 0.0;
    // Error carried to the current and next row, 8-bit units.
    let mut cur = vec![[0f32; 3]; w + 2];
    let mut next = vec![[0f32; 3]; w + 2];
    for row in img.data.chunks_exact_mut(w * 4) {
        for (x, p) in row.chunks_exact_mut(4).enumerate() {
            if p[3] <= 0.0 {
                p.copy_from_slice(&[0.0; 4]);
                continue;
            }
            let want: [f32; 3] =
                std::array::from_fn(|i| p[i] * 255.0 + if diffuse { cur[x + 1][i] } else { 0.0 });
            let q = want.map(|v| v.round().clamp(0.0, 255.0) as u8);
            let idx = *memo.entry(q).or_insert_with(|| nearest(palette, q));
            let e = palette[idx as usize];
            if diffuse {
                for i in 0..3 {
                    let err = (want[i] - e[i] as f32) * amount;
                    cur[x + 2][i] += err * 7.0 / 16.0;
                    next[x][i] += err * 3.0 / 16.0;
                    next[x + 1][i] += err * 5.0 / 16.0;
                    next[x + 2][i] += err / 16.0;
                }
            }
            p.copy_from_slice(&[
                e[0] as f32 / 255.0,
                e[1] as f32 / 255.0,
                e[2] as f32 / 255.0,
                1.0,
            ]);
        }
        std::mem::swap(&mut cur, &mut next);
        next.iter_mut().for_each(|v| *v = [0.0; 3]);
    }
}

fn to_indexed(doc: &mut Document, o: &IndexedOptions) -> EngineResult<()> {
    if !(0.0..=1.0).contains(&o.amount) {
        return Err(EngineError::InvalidParameter(
            "dither amount must be 0–100 %".into(),
        ));
    }
    let canvas = doc.canvas_rect();
    // The whole image is read at once: palettes and diffusion need it.
    let mut img = engine_render::composite_region(doc, canvas, &CompositeOptions::default())?;
    img.unpremultiply();
    prepare(&mut img, o);
    let palette = build_palette(&img, o)?;
    map_to_palette(&mut img, &palette, o.dither, o.amount);
    img.premultiply();
    let mode = ImageMode::Indexed(IndexedColors {
        palette,
        transparency: o.transparency,
    });
    doc.transact("Indexed Color", |d| {
        if d.depth() != BitDepth::U8 {
            d.set_depth(BitDepth::U8)?;
        }
        let mut rc = RasterContent::new(BitDepth::U8);
        rc.pixels.write_from(&img, canvas, (0, 0));
        for id in d.root().to_vec() {
            d.delete_layer(id)?;
        }
        let id = d.alloc_id();
        let mut l = Layer::new(
            id,
            if o.transparency {
                "Index"
            } else {
                "Background"
            },
            LayerKind::Raster(rc),
        );
        if !o.transparency {
            l.background = true;
            l.locks.position = true;
        }
        d.insert_above(l, None)?;
        d.active_layer = Some(id);
        d.mark_all_dirty();
        d.set_mode(mode)
    })
}

/// Image ▸ Mode ▸ Color Table: replaces the table. Pixels of entry `i`
/// take the new entry `i`; colors past the end of a shorter table take the
/// nearest new color.
pub fn set_color_table(doc: &mut Document, palette: Vec<[u8; 3]>) -> EngineResult<()> {
    let ImageMode::Indexed(old) = doc.mode().clone() else {
        return Err(EngineError::InvalidParameter(
            "only Indexed Color images have a color table".into(),
        ));
    };
    let mode = ImageMode::Indexed(IndexedColors {
        palette: palette.clone(),
        transparency: old.transparency,
    });
    mode.validate()?;
    let map = |c: [f32; 3]| -> [f32; 3] {
        let q = c.map(to_u8);
        let i = old.palette.iter().position(|e| *e == q);
        let e = match i {
            Some(i) if i < palette.len() => palette[i],
            _ => palette[nearest(&palette, q) as usize],
        };
        e.map(|v| v as f32 / 255.0)
    };
    doc.transact("Color Table", |d| {
        d.map_colors(&Mapper(map))?;
        d.set_mode(mode)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_core::geom::IRect;

    fn doc(f: impl Fn(i32, i32) -> [f32; 4]) -> Document {
        let mut d = Document::new("m", 16, 8, BitDepth::U8).expect("doc");
        d.transact("setup", |d| {
            let id = d.new_raster_layer("L", None)?;
            let mut b = ImageBuf::new(IRect::new(0, 0, 16, 8))?;
            for y in 0..8 {
                for x in 0..16 {
                    let c = f(x, y);
                    b.set(x, y, [c[0] * c[3], c[1] * c[3], c[2] * c[3], c[3]]);
                }
            }
            d.layer_mut(id)?
                .raster_mut()
                .expect("raster")
                .pixels
                .write_from(&b, b.rect, (0, 0));
            Ok(())
        })
        .expect("setup");
        d
    }

    fn composite(d: &Document) -> Vec<[u8; 4]> {
        let mut b =
            engine_render::composite_region(d, d.canvas_rect(), &CompositeOptions::default())
                .expect("composite");
        b.unpremultiply();
        b.data
            .chunks_exact(4)
            .map(|p| [to_u8(p[0]), to_u8(p[1]), to_u8(p[2]), to_u8(p[3])])
            .collect()
    }

    fn indexed(palette: PaletteKind, colors: u16) -> IndexedOptions {
        IndexedOptions {
            palette,
            colors,
            custom: Vec::new(),
            forced: Forced::None,
            transparency: false,
            matte: None,
            dither: Dither::None,
            amount: 1.0,
        }
    }

    #[test]
    fn grayscale_and_back() {
        let mut d = doc(|x, _| {
            if x < 8 {
                [1.0, 0.0, 0.0, 1.0]
            } else {
                [0.0, 0.0, 1.0, 1.0]
            }
        });
        convert_mode(&mut d, &ModeTarget::Grayscale).expect("gray");
        assert_eq!(d.mode(), &ImageMode::Grayscale);
        let px = composite(&d);
        // sRGB red Y 0.2127 → 127; blue Y 0.0722 → 76.
        assert_eq!(px[0], [127, 127, 127, 255]);
        assert_eq!(px[15], [76, 76, 76, 255]);
        assert!(convert_mode(&mut d, &ModeTarget::Grayscale).is_err());
        convert_mode(&mut d, &ModeTarget::Rgb).expect("rgb");
        assert_eq!(composite(&d)[0], [127, 127, 127, 255]);
        d.undo();
        d.undo();
        assert_eq!(composite(&d)[0], [255, 0, 0, 255]);
    }

    #[test]
    fn duotone_needs_grayscale_and_renders_to_rgb() {
        let mut d = doc(|_, _| [0.5, 0.5, 0.5, 1.0]);
        let inks = Duotone {
            inks: vec![engine_document::mode::Ink {
                name: "Red".into(),
                color: [1.0, 0.0, 0.0],
                curve: vec![[0.0, 0.0], [1.0, 1.0]],
            }],
        };
        assert!(convert_mode(&mut d, &ModeTarget::Duotone(inks.clone())).is_err());
        convert_mode(&mut d, &ModeTarget::Grayscale).expect("gray");
        convert_mode(&mut d, &ModeTarget::Duotone(inks)).expect("duotone");
        // The document keeps the gray values.
        assert_eq!(composite(&d)[0], [128, 128, 128, 255]);
        convert_mode(&mut d, &ModeTarget::Rgb).expect("rgb");
        // A red ink at half coverage: red stays, green and blue are halved.
        let p = composite(&d)[0];
        assert_eq!(p[0], 255);
        assert!(p[1] == p[2] && (p[1] as i32 - 128).abs() <= 1, "{p:?}");
    }

    #[test]
    fn indexed_palettes() {
        // Four colors: exact keeps them.
        let four = |x: i32, y: i32| match (x < 8, y < 4) {
            (true, true) => [1.0, 0.0, 0.0, 1.0],
            (true, false) => [0.0, 1.0, 0.0, 1.0],
            (false, true) => [0.0, 0.0, 1.0, 1.0],
            (false, false) => [0.2, 0.4, 0.6, 1.0],
        };
        let mut d = doc(four);
        convert_mode(
            &mut d,
            &ModeTarget::Indexed(indexed(PaletteKind::Exact, 256)),
        )
        .expect("exact");
        let ImageMode::Indexed(t) = d.mode().clone() else {
            panic!("mode")
        };
        assert_eq!(t.palette.len(), 4);
        assert_eq!(composite(&d)[127], [51, 102, 153, 255]);
        assert_eq!(d.root().len(), 1);
        // Adaptive with two colors merges them into two means.
        let mut d = doc(four);
        convert_mode(
            &mut d,
            &ModeTarget::Indexed(indexed(PaletteKind::Adaptive, 2)),
        )
        .expect("adaptive");
        let ImageMode::Indexed(t) = d.mode().clone() else {
            panic!("mode")
        };
        assert_eq!(t.palette.len(), 2);
        // Web and uniform tables.
        let img = ImageBuf::new(IRect::new(0, 0, 1, 1)).expect("buf");
        assert_eq!(
            build_palette(&img, &indexed(PaletteKind::Web, 256))
                .expect("web")
                .len(),
            216
        );
        assert_eq!(
            build_palette(&img, &indexed(PaletteKind::Uniform, 64))
                .expect("uniform")
                .len(),
            64
        );
        let mut o = indexed(PaletteKind::Uniform, 8);
        o.forced = Forced::Primaries;
        let t = build_palette(&img, &o).expect("forced");
        assert!(t.contains(&[255, 0, 255]) && t.len() == 8);
        // Too many colors for Exact.
        let mut d = doc(|x, y| [x as f32 / 15.0, y as f32 / 7.0, 0.5, 1.0]);
        let mut o = indexed(PaletteKind::Exact, 256);
        o.forced = Forced::None;
        assert!(
            convert_mode(&mut d, &ModeTarget::Indexed(o.clone())).is_ok(),
            "128 colors fit"
        );
        let mut d = Document::new("big", 32, 16, BitDepth::U16).expect("doc");
        d.transact("setup", |d| {
            let id = d.new_raster_layer("L", None)?;
            let mut b = ImageBuf::new(IRect::new(0, 0, 32, 16))?;
            for y in 0..16 {
                for x in 0..32 {
                    b.set(x, y, [x as f32 / 31.0, y as f32 / 15.0, 0.0, 1.0]);
                }
            }
            d.layer_mut(id)?
                .raster_mut()
                .expect("raster")
                .pixels
                .write_from(&b, b.rect, (0, 0));
            Ok(())
        })
        .expect("setup");
        assert!(
            convert_mode(&mut d, &ModeTarget::Indexed(o)).is_err(),
            "512 colors"
        );
        // Indexed Color is 8-bit.
        convert_mode(
            &mut d,
            &ModeTarget::Indexed(indexed(PaletteKind::Adaptive, 16)),
        )
        .expect("adaptive");
        assert_eq!(d.depth(), BitDepth::U8);
    }

    #[test]
    fn diffusion_dithers_and_survives_commit() {
        // Mid gray, black-and-white table: diffusion alternates.
        let mut d = doc(|_, _| [0.5, 0.5, 0.5, 1.0]);
        let mut o = indexed(PaletteKind::Custom, 2);
        o.custom = vec![[0, 0, 0], [255, 255, 255]];
        o.dither = Dither::Diffusion;
        convert_mode(&mut d, &ModeTarget::Indexed(o)).expect("indexed");
        let px = composite(&d);
        let white = px.iter().filter(|p| p[0] == 255).count();
        assert!(px.iter().all(|p| p[0] == 0 || p[0] == 255));
        assert!((white as i32 - 64).abs() <= 4, "{white} of 128 white");
    }

    #[test]
    fn transparency_and_color_table() {
        let mut d = doc(|x, _| {
            if x < 8 {
                [1.0, 0.0, 0.0, 1.0]
            } else {
                [0.0, 0.0, 0.0, 0.2]
            }
        });
        let mut o = indexed(PaletteKind::Exact, 256);
        o.transparency = true;
        convert_mode(&mut d, &ModeTarget::Indexed(o)).expect("indexed");
        let px = composite(&d);
        assert_eq!(px[0], [255, 0, 0, 255]);
        assert_eq!(px[15][3], 0);
        let ImageMode::Indexed(t) = d.mode() else {
            panic!("indexed");
        };
        assert_eq!(t.palette, vec![[255, 0, 0]]);
        set_color_table(&mut d, vec![[0, 128, 0]]).expect("table");
        assert_eq!(composite(&d)[0], [0, 128, 0, 255]);
        // Painting red afterwards is projected onto the table.
        d.transact("paint", |d| {
            let id = d.root()[0];
            let mut b = ImageBuf::new(IRect::new(0, 0, 2, 2))?;
            b.fill([1.0, 1.0, 1.0, 1.0]);
            d.layer_mut(id)?
                .raster_mut()
                .expect("raster")
                .pixels
                .write_from(&b, b.rect, (0, 0));
            d.mark_dirty(b.rect);
            Ok(())
        })
        .expect("paint");
        assert_eq!(composite(&d)[0], [0, 128, 0, 255]);
        let id = d.root()[0];
        let p = d
            .layer(id)
            .and_then(|l| l.raster())
            .map(|r| r.pixels.pixel(0, 0))
            .expect("pixel");
        assert_eq!(to_u8(p.g), 128, "the layer itself holds the table color");
        assert!(set_color_table(&mut d, Vec::new()).is_err());
    }

    #[test]
    fn lab_and_cmyk_mode_conversions() {
        let mut d = doc(|_, _| [0.0, 1.0, 0.0, 1.0]);
        convert_mode(&mut d, &ModeTarget::Lab).expect("lab");
        assert_eq!(d.mode(), &ImageMode::Lab);
        assert_eq!(composite(&d)[0], [0, 255, 0, 255]);
        assert!(convert_mode(&mut d, &ModeTarget::Lab).is_err());

        convert_mode(&mut d, &ModeTarget::Cmyk(CmykSettings::default())).expect("cmyk");
        assert_eq!(d.mode(), &ImageMode::Cmyk(CmykSettings::default()));
        let printed = composite(&d)[0];
        assert!(
            printed[1] < 230 && printed[1] > 180,
            "neon green compresses to process CMYK gamut: {printed:?}"
        );
        assert!(convert_mode(&mut d, &ModeTarget::Cmyk(CmykSettings::default())).is_err());
        // Undo returns to Lab with the original bright green.
        d.undo();
        assert_eq!(d.mode(), &ImageMode::Lab);
        assert_eq!(composite(&d)[0], [0, 255, 0, 255]);
    }
}
