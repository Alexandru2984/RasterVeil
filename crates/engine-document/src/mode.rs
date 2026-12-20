//! Image modes (Image ▸ Mode).
//!
//! Pixels stay RGBA in the document's working space in every mode. A mode
//! restricts the values they may take: neutral grays in Grayscale and
//! Duotone, palette colors in Indexed Color. Edits are projected onto the
//! mode when their transaction commits, and the composite is projected
//! too, so adjustment layers and blend modes cannot show colors the mode
//! does not have. Duotone inks are applied only when the image is shown or
//! exported: the document holds the gray values, as Photoshop's does.

use engine_color::ColorSpace;
use engine_core::buffer::ImageBuf;
use engine_core::error::{EngineError, EngineResult};
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum ImageMode {
    #[default]
    Rgb,
    Grayscale,
    Indexed(IndexedColors),
    Duotone(Duotone),
    Lab,
    Cmyk(#[serde(default)] CmykSettings),
}

/// Separation settings of a CMYK Color document (used when no custom ICC
/// CMYK profile is loaded).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct CmykSettings {
    /// Total ink limit (1.0–4.0, default 3.0 = 300%).
    #[serde(default = "default_tac")]
    pub tac: f32,
    /// Gray Component Replacement strength (0.0–1.0, default 0.5).
    #[serde(default = "default_gcr")]
    pub gcr: f32,
}

fn default_tac() -> f32 {
    3.0
}

fn default_gcr() -> f32 {
    0.5
}

impl Default for CmykSettings {
    fn default() -> Self {
        Self {
            tac: default_tac(),
            gcr: default_gcr(),
        }
    }
}

/// The color table of an Indexed Color image.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct IndexedColors {
    /// 1–256 colors, 8-bit RGB in the document's space.
    pub palette: Vec<[u8; 3]>,
    /// Transparent pixels are kept (fully transparent); otherwise the image
    /// is opaque and shows transparent areas over white.
    #[serde(default)]
    pub transparency: bool,
}

/// One ink of a Monotone, Duotone, Tritone or Quadtone image.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ink {
    pub name: String,
    /// The ink's color at full coverage, RGB in the document's space (0–1).
    pub color: [f32; 3],
    /// Duotone curve: `[input, output]` coverage pairs in 0–1, sorted by
    /// input, from 0 to 1. Input coverage is `1 − gray`.
    pub curve: Vec<[f32; 2]>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Duotone {
    /// 1–4 inks, printed in this order.
    pub inks: Vec<Ink>,
}

impl ImageMode {
    pub fn label(&self) -> &'static str {
        match self {
            ImageMode::Rgb => "RGB",
            ImageMode::Grayscale => "Gray",
            ImageMode::Indexed(_) => "Index",
            ImageMode::Duotone(d) => match d.inks.len() {
                1 => "Monotone",
                2 => "Duotone",
                3 => "Tritone",
                _ => "Quadtone",
            },
            ImageMode::Lab => "Lab",
            ImageMode::Cmyk(_) => "CMYK",
        }
    }

    /// Whether the image holds only gray values.
    pub fn is_gray(&self) -> bool {
        matches!(self, ImageMode::Grayscale | ImageMode::Duotone(_))
    }

    pub fn validate(&self) -> EngineResult<()> {
        let bad = |m: &str| Err(EngineError::InvalidParameter(m.into()));
        match self {
            ImageMode::Rgb | ImageMode::Grayscale | ImageMode::Lab => Ok(()),
            ImageMode::Cmyk(s) => {
                if !s.tac.is_finite() || !(1.0..=4.0).contains(&s.tac) {
                    return bad("CMYK total ink limit must be between 100% and 400%");
                }
                if !s.gcr.is_finite() || !(0.0..=1.0).contains(&s.gcr) {
                    return bad("CMYK gray component replacement must be between 0% and 100%");
                }
                Ok(())
            }
            ImageMode::Indexed(i) => {
                // Transparency takes one index of the 256.
                if i.palette.is_empty() || i.palette.len() + usize::from(i.transparency) > 256 {
                    return bad("a color table has 1–256 colors, 255 with transparency");
                }
                Ok(())
            }
            ImageMode::Duotone(d) => {
                if d.inks.is_empty() || d.inks.len() > 4 {
                    return bad("duotones have 1–4 inks");
                }
                for ink in &d.inks {
                    if ink.name.chars().count() > 64 {
                        return bad("ink names are at most 64 characters");
                    }
                    if !ink
                        .color
                        .iter()
                        .all(|c| c.is_finite() && (0.0..=1.0).contains(c))
                    {
                        return bad("ink colors are in 0–1");
                    }
                    let c = &ink.curve;
                    if c.len() < 2
                        || c.len() > 16
                        || c.iter()
                            .flatten()
                            .any(|v| !v.is_finite() || !(0.0..=1.0).contains(v))
                        || c.windows(2).any(|w| w[1][0] <= w[0][0])
                        || c[0][0] != 0.0
                        || c[c.len() - 1][0] != 1.0
                    {
                        return bad(
                            "a duotone curve has 2–16 points in 0–1, from input 0 to 1, in increasing input order",
                        );
                    }
                }
                Ok(())
            }
        }
    }
}

/// Weights of the luminance `Y` of linear RGB in `space`.
pub fn luminance_weights(space: ColorSpace) -> [f32; 3] {
    let m = space.primaries().to_xyz[1];
    [m[0] as f32, m[1] as f32, m[2] as f32]
}

/// The neutral gray with the luminance of `rgb` (encoded values in `space`).
pub fn gray_of(space: ColorSpace, rgb: [f32; 3]) -> f32 {
    let w = luminance_weights(space);
    let y = w[0] * space.decode(rgb[0]) + w[1] * space.decode(rgb[1]) + w[2] * space.decode(rgb[2]);
    space.encode(y)
}

impl Ink {
    /// Output coverage for input coverage `k` (piecewise linear).
    pub fn coverage(&self, k: f32) -> f32 {
        let c = &self.curve;
        let k = k.clamp(0.0, 1.0);
        let i = c.partition_point(|p| p[0] < k).clamp(1, c.len() - 1);
        let (a, b) = (c[i - 1], c[i]);
        let t = (k - a[0]) / (b[0] - a[0]).max(f32::MIN_POSITIVE);
        (a[1] + (b[1] - a[1]) * t).clamp(0.0, 1.0)
    }
}

impl Duotone {
    /// The color the inks print for `gray` (encoded values). Each ink
    /// passes `1 − coverage × (1 − ink)` of the paper's white and
    /// overlapping inks multiply, in encoded values: a black ink with a
    /// linear curve then reproduces the gray image, as in Photoshop.
    pub fn render(&self, gray: f32) -> [f32; 3] {
        let k = 1.0 - gray.clamp(0.0, 1.0);
        let mut out = [1.0f32; 3];
        for ink in &self.inks {
            let c = ink.coverage(k);
            for (o, v) in out.iter_mut().zip(ink.color) {
                *o *= 1.0 - c * (1.0 - v.clamp(0.0, 1.0));
            }
        }
        out
    }
}

/// Row-stochastic process ink absorption matrix (each row sums to 1.0,
/// preserving white, black and all neutral grays exactly while compressing
/// out-of-gamut RGB primaries into realistic process CMYK primaries).
const CMYK_TO_DENSITY: [[f32; 3]; 3] = [[0.88, 0.10, 0.02], [0.12, 0.82, 0.06], [0.04, 0.16, 0.80]];

/// Exact inverse of [`CMYK_TO_DENSITY`].
const DENSITY_TO_CMY: [[f32; 3]; 3] = [
    [1.155_937_1, -0.137_339_06, -0.018_598_0],
    [-0.167_381_97, 1.257_510_7, -0.090_128_76],
    [-0.024_320_46, -0.244_635_2, 1.268_955_7],
];

/// Converts CMYK ink amounts (`[c, m, y, k]` in 0–1) to encoded RGB in 0–1.
pub fn cmyk_to_rgb(cmyk: [f32; 4]) -> [f32; 3] {
    let c = cmyk[0].clamp(0.0, 1.0);
    let m = cmyk[1].clamp(0.0, 1.0);
    let y = cmyk[2].clamp(0.0, 1.0);
    let k = cmyk[3].clamp(0.0, 1.0);
    let s = 1.0 - k;
    [0, 1, 2].map(|i| {
        let row = CMYK_TO_DENSITY[i];
        let d = (row[0] * c + row[1] * m + row[2] * y).clamp(0.0, 1.0);
        ((1.0 - d) * s).clamp(0.0, 1.0)
    })
}

/// Converts encoded RGB in 0–1 to ink-limited CMYK (`[c, m, y, k]` in 0–1)
/// with Gray Component Replacement and Total Area Coverage limiting.
///
/// For any color produced by [`cmyk_to_rgb`], `cmyk_to_rgb(rgb_to_cmyk(rgb, s))`
/// reproduces `rgb` (when total ink fits within `s.tac`), making CMYK mode
/// projection idempotent.
pub fn rgb_to_cmyk(rgb: [f32; 3], settings: CmykSettings) -> [f32; 4] {
    let d = [
        1.0 - rgb[0].clamp(0.0, 1.0),
        1.0 - rgb[1].clamp(0.0, 1.0),
        1.0 - rgb[2].clamp(0.0, 1.0),
    ];
    let cmy0 = [0, 1, 2].map(|i| {
        let row = DENSITY_TO_CMY[i];
        (row[0] * d[0] + row[1] * d[1] + row[2] * d[2]).clamp(0.0, 1.0)
    });
    let u = cmy0[0].min(cmy0[1]).min(cmy0[2]);
    let tac = settings.tac.clamp(1.0, 4.0);
    let gcr = settings.gcr.clamp(0.0, 1.0);

    let separate = |g: f32| -> [f32; 4] {
        if g >= 1.0 - 1e-6 {
            [0.0, 0.0, 0.0, 1.0]
        } else {
            let denom = 1.0 - g;
            [
                ((cmy0[0] - g) / denom).clamp(0.0, 1.0),
                ((cmy0[1] - g) / denom).clamp(0.0, 1.0),
                ((cmy0[2] - g) / denom).clamp(0.0, 1.0),
                g.clamp(0.0, 1.0),
            ]
        }
    };

    let mut g = u * gcr;
    let mut out = separate(g);
    let sum = out[0] + out[1] + out[2] + out[3];
    if sum > tac + 1e-6 {
        // First replace more neutral CMY with K (exact color preservation).
        if u > g {
            let at_u = separate(u);
            if at_u[0] + at_u[1] + at_u[2] + at_u[3] <= tac {
                let mut lo = g;
                let mut hi = u;
                for _ in 0..16 {
                    let mid = 0.5 * (lo + hi);
                    let cur = separate(mid);
                    if cur[0] + cur[1] + cur[2] + cur[3] > tac {
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                g = hi;
                out = separate(g);
            } else {
                out = at_u;
            }
        }
        // If total ink still exceeds the limit, scale CMY proportionally.
        let cmy_sum = out[0] + out[1] + out[2];
        let max_cmy = (tac - out[3]).max(0.0);
        if cmy_sum > max_cmy && cmy_sum > 1e-6 {
            let scale = max_cmy / cmy_sum;
            out[0] *= scale;
            out[1] *= scale;
            out[2] *= scale;
        }
    }
    out
}

/// Projects pixels onto a mode's values.
pub struct Projector {
    kind: Kind,
}

enum Kind {
    Identity,
    Gray {
        space: ColorSpace,
        weights: [f32; 3],
    },
    Indexed {
        palette: Vec<[u8; 3]>,
        transparency: bool,
    },
    Cmyk(CmykSettings),
}

impl Projector {
    pub fn new(mode: &ImageMode, space: ColorSpace) -> Projector {
        let kind = match mode {
            ImageMode::Rgb | ImageMode::Lab => Kind::Identity,
            ImageMode::Grayscale | ImageMode::Duotone(_) => Kind::Gray {
                space,
                weights: luminance_weights(space),
            },
            ImageMode::Indexed(i) => Kind::Indexed {
                palette: i.palette.clone(),
                transparency: i.transparency,
            },
            ImageMode::Cmyk(s) => Kind::Cmyk(*s),
        };
        Projector { kind }
    }

    pub fn is_identity(&self) -> bool {
        matches!(self.kind, Kind::Identity)
    }

    /// Projects one straight color.
    pub fn color(&self, rgb: [f32; 3]) -> [f32; 3] {
        match &self.kind {
            Kind::Identity => rgb,
            Kind::Gray { space, weights } => {
                let g = gray(*space, weights, rgb);
                [g, g, g]
            }
            Kind::Indexed { palette, .. } => {
                let q = rgb.map(engine_core::pixel::f32_to_u8);
                palette[nearest(palette, q) as usize].map(|v| v as f32 / 255.0)
            }
            Kind::Cmyk(s) => cmyk_to_rgb(rgb_to_cmyk(rgb, *s)),
        }
    }

    /// Projects premultiplied pixels. `composite`: the buffer is the final
    /// image, which opaque Indexed Color images show over white. Returns
    /// whether anything changed.
    pub fn project(&self, buf: &mut ImageBuf, composite: bool) -> bool {
        let mut changed = false;
        match &self.kind {
            Kind::Identity => {}
            Kind::Gray { space, weights } => {
                for p in buf.data.chunks_exact_mut(4) {
                    if p[0] == p[1] && p[1] == p[2] {
                        continue;
                    }
                    let a = p[3];
                    let v = if a > 0.0 {
                        gray(*space, weights, [p[0] / a, p[1] / a, p[2] / a]) * a
                    } else {
                        0.0
                    };
                    p[..3].fill(v);
                    changed = true;
                }
            }
            Kind::Indexed {
                palette,
                transparency,
            } => {
                let mut memo: FxHashMap<[u8; 3], u8> = FxHashMap::default();
                for p in buf.data.chunks_exact_mut(4) {
                    let mut a = p[3];
                    let mut c = if a > 0.0 {
                        [p[0] / a, p[1] / a, p[2] / a]
                    } else {
                        [0.0; 3]
                    };
                    if *transparency {
                        a = if a >= 0.5 { 1.0 } else { 0.0 };
                    } else if composite && a < 1.0 {
                        c = c.map(|v| v * a + (1.0 - a));
                        a = 1.0;
                    }
                    let out = if a > 0.0 {
                        let q = c.map(engine_core::pixel::f32_to_u8);
                        let i = *memo.entry(q).or_insert_with(|| nearest(palette, q));
                        let e = palette[i as usize];
                        [
                            e[0] as f32 / 255.0 * a,
                            e[1] as f32 / 255.0 * a,
                            e[2] as f32 / 255.0 * a,
                            a,
                        ]
                    } else {
                        [0.0; 4]
                    };
                    if out[..] != p[..] {
                        p.copy_from_slice(&out);
                        changed = true;
                    }
                }
            }
            Kind::Cmyk(s) => {
                for p in buf.data.chunks_exact_mut(4) {
                    let a = p[3];
                    if a <= 0.0 {
                        continue;
                    }
                    let c = [p[0] / a, p[1] / a, p[2] / a];
                    let mapped = cmyk_to_rgb(rgb_to_cmyk(c, *s));
                    let out = [mapped[0] * a, mapped[1] * a, mapped[2] * a];
                    if (out[0] - p[0]).abs() > 1e-5
                        || (out[1] - p[1]).abs() > 1e-5
                        || (out[2] - p[2]).abs() > 1e-5
                    {
                        p[..3].copy_from_slice(&out);
                        changed = true;
                    }
                }
            }
        }
        changed
    }
}

fn gray(space: ColorSpace, w: &[f32; 3], rgb: [f32; 3]) -> f32 {
    space.encode(
        w[0] * space.decode(rgb[0]) + w[1] * space.decode(rgb[1]) + w[2] * space.decode(rgb[2]),
    )
}

/// Index of the palette color nearest to `c` (squared RGB distance; the
/// first of equals).
pub fn nearest(palette: &[[u8; 3]], c: [u8; 3]) -> u8 {
    let mut best = (u32::MAX, 0usize);
    for (i, e) in palette.iter().enumerate() {
        let d: u32 = (0..3)
            .map(|k| {
                let v = c[k] as i32 - e[k] as i32;
                (v * v) as u32
            })
            .sum();
        if d < best.0 {
            best = (d, i);
            if d == 0 {
                break;
            }
        }
    }
    best.1 as u8
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_core::geom::IRect;

    fn buf(px: &[[f32; 4]]) -> ImageBuf {
        let mut b = ImageBuf::new(IRect::new(0, 0, px.len() as i32, 1)).expect("buf");
        for (i, p) in px.iter().enumerate() {
            b.data[i * 4..i * 4 + 4].copy_from_slice(p);
        }
        b
    }

    #[test]
    fn grayscale_keeps_luminance_and_grays() {
        let p = Projector::new(&ImageMode::Grayscale, ColorSpace::Srgb);
        let mut b = buf(&[
            [1.0, 0.0, 0.0, 1.0],
            [0.25, 0.25, 0.25, 0.5],
            [0.0, 0.0, 0.0, 0.0],
        ]);
        assert!(p.project(&mut b, false));
        // sRGB red has Y = 0.2127: encoded ≈ 0.4985.
        assert!((b.data[0] - 0.4985).abs() < 1e-3, "{}", b.data[0]);
        assert_eq!(b.data[0], b.data[1]);
        assert_eq!(b.data[1], b.data[2]);
        assert_eq!(&b.data[4..8], &[0.25, 0.25, 0.25, 0.5]);
        assert!(
            !p.project(&mut b, false),
            "gray pixels are left as they are"
        );
        assert!((gray_of(ColorSpace::Srgb, [1.0, 1.0, 1.0]) - 1.0).abs() < 1e-5);
    }

    #[test]
    fn indexed_snaps_to_the_palette() {
        let mode = ImageMode::Indexed(IndexedColors {
            palette: vec![[0, 0, 0], [255, 0, 0], [255, 255, 255]],
            transparency: true,
        });
        let p = Projector::new(&mode, ColorSpace::Srgb);
        let mut b = buf(&[
            [0.9, 0.1, 0.1, 1.0],
            [0.2, 0.2, 0.2, 0.3],
            [0.4, 0.4, 0.4, 0.6],
        ]);
        p.project(&mut b, true);
        assert_eq!(&b.data[0..4], &[1.0, 0.0, 0.0, 1.0]);
        // Under half alpha: transparent; above: opaque.
        assert_eq!(&b.data[4..8], &[0.0; 4]);
        // 0.4 / 0.6 = 0.667 straight: nearer white than black.
        assert_eq!(&b.data[8..12], &[1.0, 1.0, 1.0, 1.0]);
        // Opaque tables show transparency over white in the composite.
        let opaque = ImageMode::Indexed(IndexedColors {
            palette: vec![[0, 0, 0], [255, 255, 255]],
            transparency: false,
        });
        let p = Projector::new(&opaque, ColorSpace::Srgb);
        let mut b = buf(&[[0.0, 0.0, 0.0, 0.2]]);
        p.project(&mut b, true);
        assert_eq!(&b.data[..], &[1.0, 1.0, 1.0, 1.0]);
        assert_eq!(nearest(&[[10, 10, 10], [10, 10, 10]], [10, 10, 10]), 0);
    }

    #[test]
    fn duotone_inks_multiply_by_curve() {
        let ink = |color: [f32; 3]| Ink {
            name: "ink".into(),
            color,
            curve: vec![[0.0, 0.0], [1.0, 1.0]],
        };
        let d = Duotone {
            inks: vec![ink([0.0, 0.0, 0.0])],
        };
        // A black monotone with a linear curve is the gray itself.
        let c = d.render(0.25);
        assert!(c.iter().all(|v| (v - 0.25).abs() < 1e-6));
        let d = Duotone {
            inks: vec![ink([1.0, 0.0, 0.0]), ink([0.0, 0.0, 1.0])],
        };
        // Red over blue at full coverage leaves nothing.
        assert_eq!(d.render(0.0), [0.0, 0.0, 0.0]);
        // A red ink at half coverage halves green and blue.
        let red = Duotone {
            inks: vec![ink([1.0, 0.0, 0.0])],
        };
        assert_eq!(red.render(0.5), [1.0, 0.5, 0.5]);
        assert!(d.render(1.0).iter().all(|v| (v - 1.0).abs() < 1e-6));
        let half = Ink {
            curve: vec![[0.0, 0.0], [0.5, 0.25], [1.0, 1.0]],
            ..ink([0.0; 3])
        };
        assert!((half.coverage(0.5) - 0.25).abs() < 1e-6);
        assert!((half.coverage(0.75) - 0.625).abs() < 1e-6);
        assert!(
            ImageMode::Duotone(Duotone {
                inks: vec![Ink {
                    curve: vec![[0.0, 0.0], [0.5, 1.0]],
                    ..ink([0.0; 3])
                }]
            })
            .validate()
            .is_err()
        );
    }

    #[test]
    fn commits_project_edits_and_undo_restores_the_mode() {
        use engine_core::pixel::BitDepth;
        let mut d = crate::Document::new("m", 4, 4, BitDepth::U8).expect("doc");
        let id = d
            .transact("layer", |d| d.new_raster_layer("L", None))
            .expect("layer");
        d.transact("mode", |d| d.set_mode(ImageMode::Grayscale))
            .expect("mode");
        d.transact("paint", |d| {
            let mut b = ImageBuf::new(IRect::new(0, 0, 2, 2))?;
            b.fill([1.0, 0.0, 0.0, 1.0]);
            d.layer_mut(id)?
                .raster_mut()
                .expect("raster")
                .pixels
                .write_from(&b, b.rect, (0, 0));
            d.mark_dirty(b.rect);
            Ok(())
        })
        .expect("paint");
        let px = |d: &crate::Document| {
            d.layer(id)
                .and_then(|l| l.raster())
                .map(|r| r.pixels.pixel(1, 1))
                .expect("pixel")
        };
        let p = px(&d);
        assert!(
            p.r == p.g && p.g == p.b && (p.r - 0.4985).abs() < 3e-3,
            "{p:?}"
        );
        // Undoing the paint and the mode change brings RGB back.
        d.undo();
        d.undo();
        assert_eq!(d.mode(), &ImageMode::Rgb);
        d.redo();
        assert_eq!(d.mode(), &ImageMode::Grayscale);
    }

    #[test]
    fn cmyk_projection_is_idempotent_and_preserves_neutrals() {
        // Matrix inverse sanity check.
        for i in 0..3 {
            for j in 0..3 {
                let dot: f32 = (0..3)
                    .map(|k| CMYK_TO_DENSITY[i][k] * DENSITY_TO_CMY[k][j])
                    .sum();
                let want = if i == j { 1.0 } else { 0.0 };
                assert!((dot - want).abs() < 1e-5, "({i},{j}) = {dot}");
            }
        }
        let s = CmykSettings::default();
        assert_eq!(rgb_to_cmyk([1.0, 1.0, 1.0], s), [0.0, 0.0, 0.0, 0.0]);
        let blk = cmyk_to_rgb(rgb_to_cmyk([0.0, 0.0, 0.0], s));
        assert!(blk.iter().all(|&v| v < 1e-5), "{blk:?}");
        for g in [0.0, 0.25, 0.5, 0.75, 1.0] {
            let back = cmyk_to_rgb(rgb_to_cmyk([g, g, g], s));
            assert!(
                back.iter().all(|&v| (v - g).abs() < 1e-4),
                "{g} -> {back:?}"
            );
        }
        // Out-of-gamut neon green compresses into process CMYK gamut and
        // stays fixed on a second projection.
        let p = Projector::new(&ImageMode::Cmyk(s), ColorSpace::Srgb);
        let once = p.color([0.0, 1.0, 0.0]);
        assert!(once[1] < 0.9, "neon green should compress: {once:?}");
        let twice = p.color(once);
        for k in 0..3 {
            assert!((once[k] - twice[k]).abs() < 1e-4, "{once:?} vs {twice:?}");
        }
        // TAC limiting.
        let low_tac = CmykSettings { tac: 2.0, gcr: 0.2 };
        let ink = rgb_to_cmyk([0.05, 0.05, 0.05], low_tac);
        assert!(ink.iter().sum::<f32>() <= low_tac.tac + 1e-4, "{ink:?}");
        assert!(
            ImageMode::Cmyk(CmykSettings { tac: 5.0, gcr: 0.5 })
                .validate()
                .is_err()
        );
        assert!(ImageMode::Lab.validate().is_ok());
    }
}
