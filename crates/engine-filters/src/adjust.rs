//! Per-pixel color adjustments.
//!
//! Every adjustment is a pure function of a pixel's straight-alpha color, so
//! the same definition serves destructive application (Image → Adjustments)
//! and adjustment layers. Adjustments never change alpha.
//!
//! An [`Adjustment`] is compiled once into a [`PreparedAdjustment`] (lookup
//! tables, matrices) and then applied to any number of rows.

use crate::curves::{Curve, LUT_SIZE, lut_lookup};
use crate::generate::Gradient;
use engine_color::models::{hsl_to_rgb, kelvin_to_rgb, rgb_to_hsl};
use engine_color::transfer::{linear_to_srgb, srgb_to_linear};
use engine_core::buffer::ImageBuf;
use engine_core::pixel::luminosity;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct LevelsChannel {
    pub in_black: f32,
    pub in_white: f32,
    pub gamma: f32,
    pub out_black: f32,
    pub out_white: f32,
}

impl Default for LevelsChannel {
    fn default() -> Self {
        LevelsChannel {
            in_black: 0.0,
            in_white: 1.0,
            gamma: 1.0,
            out_black: 0.0,
            out_white: 1.0,
        }
    }
}

impl LevelsChannel {
    pub fn map(&self, v: f32) -> f32 {
        let span = (self.in_white - self.in_black).max(1e-4);
        let t = ((v - self.in_black) / span).clamp(0.0, 1.0);
        let g = self.gamma.clamp(0.01, 9.99);
        let t = t.powf(1.0 / g);
        self.out_black + (self.out_white - self.out_black) * t
    }

    fn is_identity(&self) -> bool {
        *self == LevelsChannel::default()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct ToneShift {
    /// Cyan(-1)…Red(+1), Magenta…Green, Yellow…Blue.
    pub cyan_red: f32,
    pub magenta_green: f32,
    pub yellow_blue: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct BwWeights {
    pub reds: f32,
    pub yellows: f32,
    pub greens: f32,
    pub cyans: f32,
    pub blues: f32,
    pub magentas: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Adjustment {
    /// `brightness`, `contrast` in `[-1, 1]`.
    BrightnessContrast {
        brightness: f32,
        contrast: f32,
    },
    /// Photographic exposure in stops, applied in linear light.
    Exposure {
        exposure: f32,
        offset: f32,
        gamma: f32,
    },
    Gamma {
        gamma: f32,
    },
    Levels {
        master: LevelsChannel,
        red: LevelsChannel,
        green: LevelsChannel,
        blue: LevelsChannel,
    },
    Curves {
        master: Curve,
        red: Curve,
        green: Curve,
        blue: Curve,
    },
    /// `hue` in degrees `[-180, 180]`, `saturation`/`lightness` in `[-1, 1]`.
    HueSaturation {
        hue: f32,
        saturation: f32,
        lightness: f32,
        #[serde(default)]
        colorize: bool,
    },
    /// `vibrance`/`saturation` in `[-1, 1]`.
    Vibrance {
        vibrance: f32,
        saturation: f32,
    },
    ColorBalance {
        shadows: ToneShift,
        midtones: ToneShift,
        highlights: ToneShift,
        preserve_luminosity: bool,
    },
    /// `temperature`/`tint` in `[-1, 1]` relative to neutral.
    WhiteBalance {
        temperature: f32,
        tint: f32,
    },
    /// Output channel = row · (r, g, b, 1). Rows for R, G, B.
    ChannelMixer {
        matrix: [[f32; 4]; 3],
        #[serde(default)]
        monochrome: bool,
    },
    BlackWhite {
        weights: BwWeights,
        #[serde(default)]
        tint: Option<[f32; 3]>,
    },
    Invert,
    Threshold {
        level: f32,
    },
    Posterize {
        levels: u32,
    },
    GradientMap {
        gradient: Gradient,
        #[serde(default)]
        reverse: bool,
    },
    PhotoFilter {
        color: [f32; 3],
        density: f32,
        preserve_luminosity: bool,
    },
    /// Selective color: per range `[cyan, magenta, yellow, black]` adjustments in `[-1,1]`.
    SelectiveColor {
        reds: [f32; 4],
        yellows: [f32; 4],
        greens: [f32; 4],
        cyans: [f32; 4],
        blues: [f32; 4],
        magentas: [f32; 4],
        whites: [f32; 4],
        neutrals: [f32; 4],
        blacks: [f32; 4],
        #[serde(default)]
        absolute: bool,
    },
    /// 3D lookup table (e.g. from a `.cube` file), `size³` RGB entries, red fastest.
    Lut3d {
        size: u32,
        data: Vec<f32>,
    },
}

impl Adjustment {
    pub fn kind_name(&self) -> &'static str {
        match self {
            Adjustment::BrightnessContrast { .. } => "Brightness/Contrast",
            Adjustment::Exposure { .. } => "Exposure",
            Adjustment::Gamma { .. } => "Gamma",
            Adjustment::Levels { .. } => "Levels",
            Adjustment::Curves { .. } => "Curves",
            Adjustment::HueSaturation { .. } => "Hue/Saturation",
            Adjustment::Vibrance { .. } => "Vibrance",
            Adjustment::ColorBalance { .. } => "Color Balance",
            Adjustment::WhiteBalance { .. } => "White Balance",
            Adjustment::ChannelMixer { .. } => "Channel Mixer",
            Adjustment::BlackWhite { .. } => "Black & White",
            Adjustment::Invert => "Invert",
            Adjustment::Threshold { .. } => "Threshold",
            Adjustment::Posterize { .. } => "Posterize",
            Adjustment::GradientMap { .. } => "Gradient Map",
            Adjustment::PhotoFilter { .. } => "Photo Filter",
            Adjustment::SelectiveColor { .. } => "Selective Color",
            Adjustment::Lut3d { .. } => "Color Lookup",
        }
    }

    /// Validates parameters coming from untrusted sources (UI, project files).
    pub fn validate(&self) -> Result<(), String> {
        let finite = |v: f32, name: &str| {
            if v.is_finite() {
                Ok(())
            } else {
                Err(format!("{name} is not finite"))
            }
        };
        match self {
            Adjustment::Posterize { levels } if *levels < 2 || *levels > 255 => {
                Err("posterize levels must be in 2..=255".into())
            }
            Adjustment::Lut3d { size, data } => {
                let s = *size as usize;
                if !(2..=65).contains(&s) {
                    return Err("LUT size must be in 2..=65".into());
                }
                if data.len() != s * s * s * 3 {
                    return Err("LUT data length does not match size".into());
                }
                if data.iter().any(|v| !v.is_finite()) {
                    return Err("LUT contains non-finite values".into());
                }
                Ok(())
            }
            Adjustment::BrightnessContrast {
                brightness,
                contrast,
            } => {
                finite(*brightness, "brightness")?;
                finite(*contrast, "contrast")
            }
            Adjustment::Exposure {
                exposure,
                offset,
                gamma,
            } => {
                finite(*exposure, "exposure")?;
                finite(*offset, "offset")?;
                if !(gamma.is_finite() && *gamma > 0.0) {
                    return Err("gamma must be positive".into());
                }
                Ok(())
            }
            Adjustment::Gamma { gamma } if !(gamma.is_finite() && *gamma > 0.0) => {
                Err("gamma must be positive".into())
            }
            Adjustment::Curves {
                master,
                red,
                green,
                blue,
            } => {
                for c in [master, red, green, blue] {
                    if c.points.len() > 64 {
                        return Err("too many curve points".into());
                    }
                }
                Ok(())
            }
            Adjustment::GradientMap { gradient, .. }
                if gradient.color_stops.len() > 256 || gradient.opacity_stops.len() > 256 =>
            {
                Err("too many gradient stops".into())
            }
            _ => Ok(()),
        }
    }

    pub fn prepare(&self) -> PreparedAdjustment {
        PreparedAdjustment::new(self)
    }
}

/// Compiled form of an adjustment.
pub struct PreparedAdjustment {
    op: Op,
}

enum Op {
    /// Independent per-channel LUTs (R, G, B) after an optional master LUT.
    Luts {
        master: Option<Vec<f32>>,
        rgb: Option<[Vec<f32>; 3]>,
    },
    Exposure {
        mul: f32,
        offset: f32,
        inv_gamma: f32,
    },
    HueSat {
        hue: f32,
        sat: f32,
        light: f32,
        colorize: bool,
    },
    Vibrance {
        vib: f32,
        sat: f32,
    },
    ColorBalance {
        shifts: [[f32; 3]; 3],
        preserve: bool,
    },
    Matrix {
        m: [[f32; 4]; 3],
        mono: bool,
    },
    BlackWhite {
        w: BwWeights,
        tint: Option<[f32; 3]>,
    },
    Threshold(f32),
    GradientMap(Vec<[f32; 4]>),
    PhotoFilter {
        color: [f32; 3],
        density: f32,
        preserve: bool,
    },
    Selective {
        ranges: [[f32; 4]; 9],
        absolute: bool,
    },
    Lut3d {
        size: usize,
        data: Vec<f32>,
    },
    Identity,
}

/// Read-only view of a [`PreparedAdjustment`] for other executors (the GPU
/// compositor runs the same lookup tables and parameters in WGSL, and is
/// tested against [`PreparedAdjustment::apply_rgb`]).
#[derive(Clone, Copy, Debug)]
pub enum PreparedView<'a> {
    Identity,
    /// Per-channel tables of [`LUT_SIZE`] entries, read with [`lut_lookup`].
    Luts {
        master: Option<&'a [f32]>,
        rgb: Option<[&'a [f32]; 3]>,
    },
    Exposure {
        mul: f32,
        offset: f32,
        inv_gamma: f32,
    },
    HueSat {
        hue: f32,
        sat: f32,
        light: f32,
        colorize: bool,
    },
    Vibrance {
        vib: f32,
        sat: f32,
    },
    ColorBalance {
        shifts: [[f32; 3]; 3],
        preserve: bool,
    },
    Matrix {
        m: [[f32; 4]; 3],
        mono: bool,
    },
    /// Weights in hue-sector order: reds, yellows, greens, cyans, blues, magentas.
    BlackWhite {
        weights: [f32; 6],
        tint: Option<[f32; 3]>,
    },
    Threshold(f32),
    /// Straight RGBA table indexed by luminosity.
    GradientMap(&'a [[f32; 4]]),
    PhotoFilter {
        color: [f32; 3],
        density: f32,
        preserve: bool,
    },
    Selective {
        ranges: &'a [[f32; 4]; 9],
        absolute: bool,
    },
    Lut3d {
        size: usize,
        data: &'a [f32],
    },
}

fn build_lut(f: impl Fn(f32) -> f32) -> Vec<f32> {
    (0..LUT_SIZE)
        .map(|i| f(i as f32 / (LUT_SIZE - 1) as f32).clamp(0.0, 1.0))
        .collect()
}

impl PreparedAdjustment {
    pub fn new(adj: &Adjustment) -> Self {
        let op = match adj {
            Adjustment::BrightnessContrast {
                brightness,
                contrast,
            } => {
                let b = brightness.clamp(-1.0, 1.0);
                let c = contrast.clamp(-1.0, 1.0);
                // Contrast pivots around mid-grey; positive values steepen the slope,
                // brightness shifts midtones with a gamma-like curve to avoid clipping.
                let slope = if c >= 0.0 {
                    1.0 / (1.0 - c * 0.99)
                } else {
                    1.0 + c
                };
                let g = if b >= 0.0 {
                    1.0 / (1.0 + b * 1.5)
                } else {
                    1.0 - b * 1.5
                };
                Op::Luts {
                    master: Some(build_lut(|v| {
                        let v = v.powf(g);
                        (v - 0.5) * slope + 0.5
                    })),
                    rgb: None,
                }
            }
            Adjustment::Exposure {
                exposure,
                offset,
                gamma,
            } => Op::Exposure {
                mul: 2f32.powf(exposure.clamp(-20.0, 20.0)),
                offset: offset.clamp(-1.0, 1.0),
                inv_gamma: 1.0 / gamma.clamp(0.01, 10.0),
            },
            Adjustment::Gamma { gamma } => {
                let g = gamma.clamp(0.01, 10.0);
                Op::Luts {
                    master: Some(build_lut(|v| v.powf(1.0 / g))),
                    rgb: None,
                }
            }
            Adjustment::Levels {
                master,
                red,
                green,
                blue,
            } => {
                let master_lut = (!master.is_identity()).then(|| build_lut(|v| master.map(v)));
                let rgb = if red.is_identity() && green.is_identity() && blue.is_identity() {
                    None
                } else {
                    Some([
                        build_lut(|v| red.map(v)),
                        build_lut(|v| green.map(v)),
                        build_lut(|v| blue.map(v)),
                    ])
                };
                Op::Luts {
                    master: master_lut,
                    rgb,
                }
            }
            Adjustment::Curves {
                master,
                red,
                green,
                blue,
            } => {
                let master_lut = (!master.is_identity()).then(|| master.lut());
                let rgb = if red.is_identity() && green.is_identity() && blue.is_identity() {
                    None
                } else {
                    Some([red.lut(), green.lut(), blue.lut()])
                };
                Op::Luts {
                    master: master_lut,
                    rgb,
                }
            }
            Adjustment::HueSaturation {
                hue,
                saturation,
                lightness,
                colorize,
            } => Op::HueSat {
                hue: *hue,
                sat: saturation.clamp(-1.0, 1.0),
                light: lightness.clamp(-1.0, 1.0),
                colorize: *colorize,
            },
            Adjustment::Vibrance {
                vibrance,
                saturation,
            } => Op::Vibrance {
                vib: vibrance.clamp(-1.0, 1.0),
                sat: saturation.clamp(-1.0, 1.0),
            },
            Adjustment::ColorBalance {
                shadows,
                midtones,
                highlights,
                preserve_luminosity,
            } => {
                let s = |t: &ToneShift| [t.cyan_red, t.magenta_green, t.yellow_blue];
                Op::ColorBalance {
                    shifts: [s(shadows), s(midtones), s(highlights)],
                    preserve: *preserve_luminosity,
                }
            }
            Adjustment::WhiteBalance { temperature, tint } => {
                // Map temperature to a white point between 2000K and 12000K
                // around a 6500K neutral, then divide by the illuminant color.
                let t = temperature.clamp(-1.0, 1.0);
                let k = if t >= 0.0 {
                    6500.0 - t * 4500.0
                } else {
                    6500.0 - t * 5500.0
                };
                let (r, g, b) = kelvin_to_rgb(k);
                let (r0, g0, b0) = kelvin_to_rgb(6500.0);
                let tint = tint.clamp(-1.0, 1.0) * 0.3;
                let m = [
                    [r / r0, 0.0, 0.0, 0.0],
                    [0.0, (g / g0) * (1.0 - tint), 0.0, 0.0],
                    [0.0, 0.0, b / b0, 0.0],
                ];
                Op::Matrix { m, mono: false }
            }
            Adjustment::ChannelMixer { matrix, monochrome } => Op::Matrix {
                m: *matrix,
                mono: *monochrome,
            },
            Adjustment::BlackWhite { weights, tint } => Op::BlackWhite {
                w: *weights,
                tint: *tint,
            },
            Adjustment::Invert => Op::Luts {
                master: Some(build_lut(|v| 1.0 - v)),
                rgb: None,
            },
            Adjustment::Threshold { level } => Op::Threshold(level.clamp(0.0, 1.0)),
            Adjustment::Posterize { levels } => {
                let n = (*levels).clamp(2, 255) as f32 - 1.0;
                Op::Luts {
                    master: Some(build_lut(|v| (v * n + 0.5).floor() / n)),
                    rgb: None,
                }
            }
            Adjustment::GradientMap { gradient, reverse } => {
                let mut t: Vec<[f32; 4]> = gradient
                    .table()
                    .iter()
                    .map(|c| [c.r, c.g, c.b, c.a])
                    .collect();
                if *reverse {
                    t.reverse();
                }
                Op::GradientMap(t)
            }
            Adjustment::PhotoFilter {
                color,
                density,
                preserve_luminosity,
            } => Op::PhotoFilter {
                color: *color,
                density: density.clamp(0.0, 1.0),
                preserve: *preserve_luminosity,
            },
            Adjustment::SelectiveColor {
                reds,
                yellows,
                greens,
                cyans,
                blues,
                magentas,
                whites,
                neutrals,
                blacks,
                absolute,
            } => Op::Selective {
                ranges: [
                    *reds, *yellows, *greens, *cyans, *blues, *magentas, *whites, *neutrals,
                    *blacks,
                ],
                absolute: *absolute,
            },
            Adjustment::Lut3d { size, data } => {
                if adj.validate().is_ok() {
                    Op::Lut3d {
                        size: *size as usize,
                        data: data.clone(),
                    }
                } else {
                    Op::Identity
                }
            }
        };
        PreparedAdjustment { op }
    }

    /// One tone table of [`LUT_SIZE`] entries for every channel (Equalize).
    pub fn from_table(table: Vec<f32>) -> Self {
        let op = if table.len() == LUT_SIZE {
            Op::Luts {
                master: Some(table),
                rgb: None,
            }
        } else {
            Op::Identity
        };
        PreparedAdjustment { op }
    }

    /// The prepared tables and parameters, for executors other than [`Self::apply_rgb`].
    pub fn view(&self) -> PreparedView<'_> {
        match &self.op {
            Op::Identity => PreparedView::Identity,
            Op::Luts { master, rgb } => PreparedView::Luts {
                master: master.as_deref(),
                rgb: rgb
                    .as_ref()
                    .map(|l| [l[0].as_slice(), l[1].as_slice(), l[2].as_slice()]),
            },
            Op::Exposure {
                mul,
                offset,
                inv_gamma,
            } => PreparedView::Exposure {
                mul: *mul,
                offset: *offset,
                inv_gamma: *inv_gamma,
            },
            Op::HueSat {
                hue,
                sat,
                light,
                colorize,
            } => PreparedView::HueSat {
                hue: *hue,
                sat: *sat,
                light: *light,
                colorize: *colorize,
            },
            Op::Vibrance { vib, sat } => PreparedView::Vibrance {
                vib: *vib,
                sat: *sat,
            },
            Op::ColorBalance { shifts, preserve } => PreparedView::ColorBalance {
                shifts: *shifts,
                preserve: *preserve,
            },
            Op::Matrix { m, mono } => PreparedView::Matrix { m: *m, mono: *mono },
            Op::BlackWhite { w, tint } => PreparedView::BlackWhite {
                weights: [w.reds, w.yellows, w.greens, w.cyans, w.blues, w.magentas],
                tint: *tint,
            },
            Op::Threshold(t) => PreparedView::Threshold(*t),
            Op::GradientMap(t) => PreparedView::GradientMap(t),
            Op::PhotoFilter {
                color,
                density,
                preserve,
            } => PreparedView::PhotoFilter {
                color: *color,
                density: *density,
                preserve: *preserve,
            },
            Op::Selective { ranges, absolute } => PreparedView::Selective {
                ranges,
                absolute: *absolute,
            },
            Op::Lut3d { size, data } => PreparedView::Lut3d { size: *size, data },
        }
    }

    /// Applies the adjustment to one straight-alpha color.
    #[inline]
    pub fn apply_rgb(&self, c: [f32; 3]) -> [f32; 3] {
        match &self.op {
            Op::Identity => c,
            Op::Luts { master, rgb } => {
                let mut o = c;
                if let Some(m) = master {
                    for v in o.iter_mut() {
                        *v = lut_lookup(m, *v);
                    }
                }
                if let Some(l) = rgb {
                    for k in 0..3 {
                        o[k] = lut_lookup(&l[k], o[k]);
                    }
                }
                o
            }
            Op::Exposure {
                mul,
                offset,
                inv_gamma,
            } => {
                let mut o = [0.0; 3];
                for k in 0..3 {
                    let lin = srgb_to_linear(c[k]) * mul + offset;
                    o[k] = linear_to_srgb(lin.max(0.0).powf(*inv_gamma)).clamp(0.0, 1.0);
                }
                o
            }
            Op::HueSat {
                hue,
                sat,
                light,
                colorize,
            } => {
                let (h, s, l) = rgb_to_hsl(c[0], c[1], c[2]);
                let (h, s) = if *colorize {
                    (hue.rem_euclid(360.0), (0.25 + *sat * 0.75).clamp(0.0, 1.0))
                } else {
                    let s2 = if *sat >= 0.0 {
                        s + (1.0 - s) * *sat * s.sqrt()
                    } else {
                        s * (1.0 + *sat)
                    };
                    (h + hue, s2.clamp(0.0, 1.0))
                };
                let l = if *light >= 0.0 {
                    l + (1.0 - l) * *light
                } else {
                    l * (1.0 + *light)
                };
                let (r, g, b) = hsl_to_rgb(h, s, l.clamp(0.0, 1.0));
                [r, g, b]
            }
            Op::Vibrance { vib, sat } => {
                let l = luminosity(c[0], c[1], c[2]);
                let mx = c[0].max(c[1]).max(c[2]);
                let mn = c[0].min(c[1]).min(c[2]);
                let cur_sat = mx - mn;
                // Vibrance boosts low-saturation colors more than saturated ones.
                let amt = 1.0 + *sat + *vib * (1.0 - cur_sat);
                [
                    (l + (c[0] - l) * amt).clamp(0.0, 1.0),
                    (l + (c[1] - l) * amt).clamp(0.0, 1.0),
                    (l + (c[2] - l) * amt).clamp(0.0, 1.0),
                ]
            }
            Op::ColorBalance { shifts, preserve } => {
                let l = luminosity(c[0], c[1], c[2]);
                // Tonal weights (smooth bands as in classic color balance).
                let ws = (1.0 - l * 2.5).clamp(0.0, 1.0);
                let wh = ((l - 0.6) * 2.5).clamp(0.0, 1.0);
                let wm = 1.0 - ws - wh;
                let mut o = c;
                for k in 0..3 {
                    let d = shifts[0][k] * ws + shifts[1][k] * wm + shifts[2][k] * wh;
                    o[k] = (o[k] + d * 0.5).clamp(0.0, 1.0);
                }
                if *preserve {
                    let l2 = luminosity(o[0], o[1], o[2]);
                    let d = l - l2;
                    o = [
                        (o[0] + d).clamp(0.0, 1.0),
                        (o[1] + d).clamp(0.0, 1.0),
                        (o[2] + d).clamp(0.0, 1.0),
                    ];
                }
                o
            }
            Op::Matrix { m, mono } => {
                let mut o = [0.0; 3];
                for k in 0..3 {
                    o[k] = (m[k][0] * c[0] + m[k][1] * c[1] + m[k][2] * c[2] + m[k][3])
                        .clamp(0.0, 1.0);
                }
                if *mono { [o[0], o[0], o[0]] } else { o }
            }
            Op::BlackWhite { w, tint } => {
                // Hue-sector weighted grayscale (classic "black & white" mixer).
                let (h, s, _l) = rgb_to_hsl(c[0], c[1], c[2]);
                let sectors = [w.reds, w.yellows, w.greens, w.cyans, w.blues, w.magentas];
                let pos = h / 60.0;
                let i0 = pos.floor() as usize % 6;
                let i1 = (i0 + 1) % 6;
                let t = pos - pos.floor();
                let wgt = sectors[i0] * (1.0 - t) + sectors[i1] * t;
                let base = luminosity(c[0], c[1], c[2]);
                let gray = (base + base * wgt * s).clamp(0.0, 1.0);
                match tint {
                    Some(tc) => {
                        let (th, ts, _) = rgb_to_hsl(tc[0], tc[1], tc[2]);
                        let (r, g, b) = hsl_to_rgb(th, ts, gray);
                        [r, g, b]
                    }
                    None => [gray, gray, gray],
                }
            }
            Op::Threshold(t) => {
                let v = if luminosity(c[0], c[1], c[2]) >= *t {
                    1.0
                } else {
                    0.0
                };
                [v, v, v]
            }
            Op::GradientMap(table) => {
                let l = luminosity(c[0], c[1], c[2]).clamp(0.0, 1.0);
                let g = table[(l * (table.len() - 1) as f32 + 0.5) as usize];
                // Gradient opacity mixes over the original color.
                [
                    c[0] + (g[0] - c[0]) * g[3],
                    c[1] + (g[1] - c[1]) * g[3],
                    c[2] + (g[2] - c[2]) * g[3],
                ]
            }
            Op::PhotoFilter {
                color,
                density,
                preserve,
            } => {
                let l = luminosity(c[0], c[1], c[2]);
                let mut o = [0.0; 3];
                for k in 0..3 {
                    o[k] = c[k] + (c[k] * color[k] - c[k]) * density;
                }
                if *preserve {
                    let l2 = luminosity(o[0], o[1], o[2]).max(1e-6);
                    let s = l / l2;
                    for v in o.iter_mut() {
                        *v = (*v * s).clamp(0.0, 1.0);
                    }
                }
                o
            }
            Op::Selective { ranges, absolute } => selective_color(c, ranges, *absolute),
            Op::Lut3d { size, data } => lut3d_sample(c, *size, data),
        }
    }

    /// Applies the adjustment to every pixel of a premultiplied buffer.
    pub fn apply(&self, buf: &mut ImageBuf) {
        if matches!(self.op, Op::Identity) {
            return;
        }
        let pixels = buf.data.len() / 4;
        engine_core::par::rows_mut(&mut buf.data, 4 * 4096, pixels, |_, block| {
            for p in block.chunks_exact_mut(4) {
                let a = p[3];
                if a <= 0.0 {
                    continue;
                }
                let inv = 1.0 / a;
                let c = self.apply_rgb([p[0] * inv, p[1] * inv, p[2] * inv]);
                p[0] = c[0] * a;
                p[1] = c[1] * a;
                p[2] = c[2] * a;
            }
        });
    }
}

fn selective_color(c: [f32; 3], ranges: &[[f32; 4]; 9], absolute: bool) -> [f32; 3] {
    let mx = c[0].max(c[1]).max(c[2]);
    let mn = c[0].min(c[1]).min(c[2]);
    let mid = c[0] + c[1] + c[2] - mx - mn;
    let mut cmy = [1.0 - c[0], 1.0 - c[1], 1.0 - c[2]];
    let mut apply = |adj: &[f32; 4], amount: f32| {
        if amount <= 0.0 {
            return;
        }
        for k in 0..3 {
            let base = if absolute { 1.0 } else { cmy[k] };
            let delta = (adj[k] + adj[3]) * base * amount;
            cmy[k] = (cmy[k] + delta).clamp(0.0, 1.0);
        }
    };
    // Primary/secondary hue membership: amount = max - mid for the dominant
    // primary, mid - min for the secondary (standard formulation).
    let (r, g, b) = (c[0], c[1], c[2]);
    if r == mx {
        apply(&ranges[0], mx - mid);
    }
    if g == mx {
        apply(&ranges[2], mx - mid);
    }
    if b == mx {
        apply(&ranges[4], mx - mid);
    }
    if b == mn {
        apply(&ranges[1], mid - mn);
    }
    if r == mn {
        apply(&ranges[3], mid - mn);
    }
    if g == mn {
        apply(&ranges[5], mid - mn);
    }
    // Whites / neutrals / blacks.
    apply(&ranges[6], ((mn - 0.5) * 2.0).clamp(0.0, 1.0));
    apply(&ranges[7], 1.0 - ((mx - 0.5).abs() + (mn - 0.5).abs()));
    apply(&ranges[8], ((0.5 - mx) * 2.0).clamp(0.0, 1.0));
    [1.0 - cmy[0], 1.0 - cmy[1], 1.0 - cmy[2]]
}

fn lut3d_sample(c: [f32; 3], size: usize, data: &[f32]) -> [f32; 3] {
    let n = (size - 1) as f32;
    let fx = c[0].clamp(0.0, 1.0) * n;
    let fy = c[1].clamp(0.0, 1.0) * n;
    let fz = c[2].clamp(0.0, 1.0) * n;
    let (x0, y0, z0) = (fx as usize, fy as usize, fz as usize);
    let (x1, y1, z1) = (
        (x0 + 1).min(size - 1),
        (y0 + 1).min(size - 1),
        (z0 + 1).min(size - 1),
    );
    let (tx, ty, tz) = (fx - x0 as f32, fy - y0 as f32, fz - z0 as f32);
    let at = |x: usize, y: usize, z: usize, k: usize| data[((z * size + y) * size + x) * 3 + k];
    let mut o = [0.0; 3];
    for k in 0..3 {
        let c00 = at(x0, y0, z0, k) * (1.0 - tx) + at(x1, y0, z0, k) * tx;
        let c10 = at(x0, y1, z0, k) * (1.0 - tx) + at(x1, y1, z0, k) * tx;
        let c01 = at(x0, y0, z1, k) * (1.0 - tx) + at(x1, y0, z1, k) * tx;
        let c11 = at(x0, y1, z1, k) * (1.0 - tx) + at(x1, y1, z1, k) * tx;
        let c0 = c00 * (1.0 - ty) + c10 * ty;
        let c1 = c01 * (1.0 - ty) + c11 * ty;
        o[k] = (c0 * (1.0 - tz) + c1 * tz).clamp(0.0, 1.0);
    }
    o
}

/// Parses an Adobe/IRIDAS `.cube` 3D LUT file.
pub fn parse_cube(text: &str) -> Result<Adjustment, String> {
    let mut size = 0usize;
    let mut data = Vec::new();
    let mut dmin = [0.0f32; 3];
    let mut dmax = [1.0f32; 3];
    for line in text.lines().take(400_000) {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(first) = parts.next() else { continue };
        match first {
            "TITLE" => {}
            "LUT_3D_SIZE" => {
                size = parts
                    .next()
                    .and_then(|v| v.parse().ok())
                    .ok_or("invalid LUT_3D_SIZE")?;
                if !(2..=65).contains(&size) {
                    return Err("unsupported LUT_3D_SIZE".into());
                }
                data.reserve(size * size * size * 3);
            }
            "LUT_1D_SIZE" => return Err("1D LUTs are not supported".into()),
            "DOMAIN_MIN" | "DOMAIN_MAX" => {
                let v: Vec<f32> = parts.filter_map(|v| v.parse().ok()).collect();
                if v.len() != 3 {
                    return Err("invalid domain".into());
                }
                let t = if first == "DOMAIN_MIN" {
                    &mut dmin
                } else {
                    &mut dmax
                };
                t.copy_from_slice(&v);
            }
            _ => {
                let v: Vec<f32> = std::iter::once(first)
                    .chain(parts)
                    .filter_map(|v| v.parse().ok())
                    .collect();
                if v.len() != 3 {
                    return Err(format!("invalid LUT entry: {line}"));
                }
                if size == 0 || data.len() >= size * size * size * 3 {
                    return Err("LUT data exceeds declared size".into());
                }
                for k in 0..3 {
                    let span = (dmax[k] - dmin[k]).max(1e-6);
                    data.push(((v[k] - dmin[k]) / span).clamp(0.0, 1.0));
                }
            }
        }
    }
    let adj = Adjustment::Lut3d {
        size: size as u32,
        data,
    };
    adj.validate()?;
    Ok(adj)
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_core::geom::IRect;

    fn apply(adj: &Adjustment, c: [f32; 3]) -> [f32; 3] {
        adj.prepare().apply_rgb(c)
    }

    #[test]
    fn invert_and_threshold() {
        assert_eq!(
            apply(&Adjustment::Invert, [0.0, 1.0, 0.25]),
            [1.0, 0.0, 0.75]
        );
        assert_eq!(
            apply(&Adjustment::Threshold { level: 0.5 }, [0.6, 0.6, 0.6]),
            [1.0; 3]
        );
        assert_eq!(
            apply(&Adjustment::Threshold { level: 0.5 }, [0.4, 0.4, 0.4]),
            [0.0; 3]
        );
    }

    #[test]
    fn levels_identity_and_black_point() {
        let id = Adjustment::Levels {
            master: LevelsChannel::default(),
            red: LevelsChannel::default(),
            green: LevelsChannel::default(),
            blue: LevelsChannel::default(),
        };
        let c = apply(&id, [0.3, 0.6, 0.9]);
        assert!((c[0] - 0.3).abs() < 1e-6 && (c[2] - 0.9).abs() < 1e-6);
        let bp = Adjustment::Levels {
            master: LevelsChannel {
                in_black: 0.2,
                ..Default::default()
            },
            red: LevelsChannel::default(),
            green: LevelsChannel::default(),
            blue: LevelsChannel::default(),
        };
        let c = apply(&bp, [0.1, 0.6, 1.0]);
        assert!(c[0].abs() < 1e-4 && (c[1] - 0.5).abs() < 1e-3 && (c[2] - 1.0).abs() < 1e-4);
    }

    #[test]
    fn exposure_one_stop_doubles_linear() {
        let e = Adjustment::Exposure {
            exposure: 1.0,
            offset: 0.0,
            gamma: 1.0,
        };
        let c = apply(&e, [0.5, 0.5, 0.5]);
        let lin = srgb_to_linear(c[0]);
        assert!((lin - 2.0 * srgb_to_linear(0.5)).abs() < 1e-3);
    }

    #[test]
    fn hue_rotation_by_120() {
        let h = Adjustment::HueSaturation {
            hue: 120.0,
            saturation: 0.0,
            lightness: 0.0,
            colorize: false,
        };
        let c = apply(&h, [1.0, 0.0, 0.0]);
        assert!(
            c[0] < 1e-3 && (c[1] - 1.0).abs() < 1e-3 && c[2] < 1e-3,
            "{c:?}"
        );
    }

    #[test]
    fn desaturate_fully() {
        let h = Adjustment::HueSaturation {
            hue: 0.0,
            saturation: -1.0,
            lightness: 0.0,
            colorize: false,
        };
        let c = apply(&h, [0.9, 0.2, 0.4]);
        assert!((c[0] - c[1]).abs() < 1e-4 && (c[1] - c[2]).abs() < 1e-4);
    }

    #[test]
    fn alpha_untouched_and_premultiplied_respected() {
        let mut b = ImageBuf::new(IRect::new(0, 0, 1, 1)).expect("alloc");
        b.set(0, 0, [0.25, 0.0, 0.0, 0.5]);
        Adjustment::Invert.prepare().apply(&mut b);
        let p = b.get(0, 0);
        assert_eq!(p[3], 0.5);
        assert!((p[0] - 0.25).abs() < 1e-4 && (p[1] - 0.5).abs() < 1e-4);
    }

    #[test]
    fn cube_parser_identity() {
        let mut s = String::from("TITLE \"id\"\nLUT_3D_SIZE 2\n");
        for b in 0..2 {
            for g in 0..2 {
                for r in 0..2 {
                    s.push_str(&format!("{r} {g} {b}\n"));
                }
            }
        }
        let adj = parse_cube(&s).expect("parses");
        let c = apply(&adj, [0.3, 0.6, 0.9]);
        assert!(
            (c[0] - 0.3).abs() < 1e-5 && (c[1] - 0.6).abs() < 1e-5 && (c[2] - 0.9).abs() < 1e-5
        );
        assert!(parse_cube("LUT_3D_SIZE 2\n0 0 0\n").is_err());
        assert!(parse_cube("LUT_3D_SIZE 99999\n").is_err());
    }

    #[test]
    fn posterize_validation() {
        assert!(Adjustment::Posterize { levels: 1 }.validate().is_err());
        let c = apply(&Adjustment::Posterize { levels: 2 }, [0.4, 0.6, 0.0]);
        assert_eq!(c, [0.0, 1.0, 0.0]);
    }
}
