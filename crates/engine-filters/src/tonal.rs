//! Image-statistics adjustments: Auto Tone, Auto Contrast and Auto Color
//! (levels found from the histogram), Equalize, Match Color (Reinhard color
//! transfer) and Replace Color.
//!
//! The statistics are taken from straight, encoded RGB samples of the pixels
//! the command applies to; `engine-tools` collects them.

use crate::adjust::{Adjustment, LevelsChannel, PreparedAdjustment};
use crate::curves::LUT_SIZE;
use engine_color::LabConverter;
use engine_color::spaces::ColorSpace;
use engine_core::buffer::ImageBuf;
use engine_core::error::EngineResult;
use engine_core::geom::IRect;
use engine_core::par::rows_mut;
use engine_core::pixel::luminosity;
use serde::{Deserialize, Serialize};

/// Histogram bins: enough for 16-bit documents to find their end points.
const BINS: usize = 4096;

fn bin(v: f32) -> usize {
    ((v.clamp(0.0, 1.0) * (BINS - 1) as f32).round() as usize).min(BINS - 1)
}

/// Value of the bin below which at most `clip` of `total` samples lie.
fn low_point(hist: &[u64], total: u64, clip: f32) -> f32 {
    let limit = (total as f64 * clip as f64) as u64;
    let mut acc = 0;
    for (i, &n) in hist.iter().enumerate() {
        acc += n;
        if acc > limit {
            return i as f32 / (BINS - 1) as f32;
        }
    }
    1.0
}

/// Value of the bin above which at most `clip` of `total` samples lie.
fn high_point(hist: &[u64], total: u64, clip: f32) -> f32 {
    let limit = (total as f64 * clip as f64) as u64;
    let mut acc = 0;
    for (i, &n) in hist.iter().enumerate().rev() {
        acc += n;
        if acc > limit {
            return i as f32 / (BINS - 1) as f32;
        }
    }
    0.0
}

// ------------------------------------------------------------------ auto

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AutoMethod {
    /// Auto Tone: each channel's darkest and lightest values become black
    /// and white (Photoshop's *Enhance Per Channel Contrast*).
    #[default]
    Tone,
    /// Auto Contrast: the darkest and lightest values of all channels
    /// together, so colors keep their balance (*Enhance Monochromatic
    /// Contrast*).
    Contrast,
    /// Auto Color: the average darkest and lightest colors become black and
    /// white (*Find Dark & Light Colors*).
    Color,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutoOptions {
    pub method: AutoMethod,
    /// Make the average near-neutral midtone gray by adjusting each
    /// channel's gamma.
    pub snap_neutral: bool,
    /// Fraction of samples allowed to clip to black, 0–0.1.
    pub clip_shadows: f32,
    /// Fraction of samples allowed to clip to white, 0–0.1.
    pub clip_highlights: f32,
}

impl Default for AutoOptions {
    fn default() -> Self {
        AutoOptions::for_method(AutoMethod::Tone)
    }
}

impl AutoOptions {
    /// The settings of Image ▸ Auto Tone, Auto Contrast and Auto Color.
    pub fn for_method(method: AutoMethod) -> Self {
        AutoOptions {
            method,
            snap_neutral: method == AutoMethod::Color,
            clip_shadows: 0.001,
            clip_highlights: 0.001,
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        for v in [self.clip_shadows, self.clip_highlights] {
            if !(v.is_finite() && (0.0..=0.1).contains(&v)) {
                return Err("clipping must be between 0 and 10 %".into());
            }
        }
        Ok(())
    }

    /// History label.
    pub fn name(&self) -> &'static str {
        match self.method {
            AutoMethod::Tone => "Auto Tone",
            AutoMethod::Contrast => "Auto Contrast",
            AutoMethod::Color => "Auto Color",
        }
    }
}

/// End points closer than this leave a channel unchanged.
const MIN_SPAN: f32 = 2.0 / 255.0;

fn stretch(lo: f32, hi: f32) -> LevelsChannel {
    if hi - lo < MIN_SPAN {
        return LevelsChannel::default();
    }
    LevelsChannel {
        in_black: lo,
        in_white: hi,
        ..LevelsChannel::default()
    }
}

/// The Levels adjustment that Auto Tone, Auto Contrast or Auto Color
/// computes for `samples` (straight encoded RGB).
pub fn auto_levels(samples: &[[f32; 3]], o: &AutoOptions) -> Adjustment {
    let mut ch = [LevelsChannel::default(); 3];
    let mut master = LevelsChannel::default();
    let n = samples.len() as u64;
    if n > 0 {
        let (cs, chh) = (
            o.clip_shadows.clamp(0.0, 0.1),
            o.clip_highlights.clamp(0.0, 0.1),
        );
        match o.method {
            AutoMethod::Tone => {
                let mut hist = vec![[0u64; 3]; BINS];
                for s in samples {
                    for k in 0..3 {
                        hist[bin(s[k])][k] += 1;
                    }
                }
                for (k, c) in ch.iter_mut().enumerate() {
                    let h: Vec<u64> = hist.iter().map(|b| b[k]).collect();
                    *c = stretch(low_point(&h, n, cs), high_point(&h, n, chh));
                }
            }
            AutoMethod::Contrast => {
                let mut hist = vec![0u64; BINS];
                for s in samples {
                    for v in s {
                        hist[bin(*v)] += 1;
                    }
                }
                master = stretch(low_point(&hist, 3 * n, cs), high_point(&hist, 3 * n, chh));
            }
            AutoMethod::Color => {
                let lum = |s: &[f32; 3]| luminosity(s[0], s[1], s[2]);
                let mut hist = vec![0u64; BINS];
                for s in samples {
                    hist[bin(lum(s))] += 1;
                }
                // At least one sample on each side, even with no clipping.
                let lo = low_point(&hist, n, cs);
                let hi = high_point(&hist, n, chh);
                let mean = |keep: &dyn Fn(f32) -> bool| {
                    let (mut acc, mut c) = ([0f64; 3], 0u64);
                    for s in samples.iter().filter(|s| keep(lum(s))) {
                        for k in 0..3 {
                            acc[k] += s[k] as f64;
                        }
                        c += 1;
                    }
                    acc.map(|v| (v / c.max(1) as f64) as f32)
                };
                let half = 0.5 / (BINS - 1) as f32;
                let dark = mean(&|l| l <= lo + half);
                let light = mean(&|l| l >= hi - half);
                for k in 0..3 {
                    ch[k] = stretch(dark[k], light[k]);
                }
            }
        }
        if o.snap_neutral {
            snap_neutral(samples, &master, &mut ch);
        }
    }
    Adjustment::Levels {
        master,
        red: ch[0],
        green: ch[1],
        blue: ch[2],
    }
}

/// Sets each channel's gamma so that the average of the most neutral
/// midtones (after the end points) becomes gray, keeping its lightness.
fn snap_neutral(samples: &[[f32; 3]], master: &LevelsChannel, ch: &mut [LevelsChannel; 3]) {
    let mut mid: Vec<([f32; 3], f32)> = samples
        .iter()
        .map(|s| {
            let m = [0, 1, 2].map(|k| ch[k].map(master.map(s[k])));
            let (mx, mn) = (m[0].max(m[1]).max(m[2]), m[0].min(m[1]).min(m[2]));
            (m, (mx + mn) / 2.0, mx - mn)
        })
        .filter(|(_, l, _)| (0.2..=0.8).contains(l))
        .map(|(m, _, c)| (m, c))
        .collect();
    if mid.len() < 16 {
        return;
    }
    mid.sort_by(|a, b| a.1.total_cmp(&b.1));
    let take = (mid.len() / 10).max(16);
    let near = &mid[..take];
    // Strongly colored images have no neutral to snap to: the most neutral
    // tenth must be within about 38 levels of gray.
    if near[take - 1].1 > 0.15 {
        return;
    }
    let mut acc = [0f64; 3];
    for (m, _) in near {
        for k in 0..3 {
            acc[k] += m[k] as f64;
        }
    }
    let avg = acc.map(|v| (v / take as f64) as f32);
    let gray = (avg[0] + avg[1] + avg[2]) / 3.0;
    if !(0.05..=0.95).contains(&gray) {
        return;
    }
    for k in 0..3 {
        if (0.01..=0.99).contains(&avg[k]) {
            // avg^(1/γ) = gray.
            ch[k].gamma = (avg[k].ln() / gray.ln()).clamp(0.5, 2.0);
        }
    }
}

// --------------------------------------------------------------- equalize

/// Equalize: a tone table (`LUT_SIZE` entries) that spreads the combined
/// histogram of the three channels evenly from black to white. The same
/// table applies to every channel, so hues keep their balance. `None` when
/// the samples have a single value.
pub fn equalize_table(samples: &[[f32; 3]]) -> Option<Vec<f32>> {
    let mut hist = vec![0u64; LUT_SIZE];
    for s in samples {
        for v in s {
            hist[((v.clamp(0.0, 1.0) * (LUT_SIZE - 1) as f32).round() as usize)
                .min(LUT_SIZE - 1)] += 1;
        }
    }
    let total: u64 = hist.iter().sum();
    let first = hist.iter().position(|&n| n > 0)?;
    let base = hist[first];
    if total == base {
        return None;
    }
    let mut acc = 0u64;
    let span = (total - base) as f64;
    Some(
        hist.iter()
            .enumerate()
            .map(|(i, &n)| {
                acc += n;
                if i < first {
                    0.0
                } else {
                    ((acc - base) as f64 / span) as f32
                }
            })
            .collect(),
    )
}

// ------------------------------------------------------------ match color

/// Mean and standard deviation of L*, a* and b*.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ColorStats {
    pub mean: [f32; 3],
    pub deviation: [f32; 3],
}

impl ColorStats {
    fn valid(&self) -> bool {
        self.mean
            .iter()
            .chain(&self.deviation)
            .all(|v| v.is_finite())
            && self.deviation.iter().all(|v| *v >= 0.0)
    }
}

/// Lab statistics of `samples` (straight encoded RGB in `space`).
pub fn color_stats(samples: &[[f32; 3]], space: ColorSpace) -> Option<ColorStats> {
    if samples.is_empty() {
        return None;
    }
    let conv = LabConverter::new(space);
    let (mut sum, mut sq) = ([0f64; 3], [0f64; 3]);
    for s in samples {
        let lab = conv.to_lab(*s);
        for k in 0..3 {
            sum[k] += lab[k] as f64;
            sq[k] += (lab[k] as f64).powi(2);
        }
    }
    let n = samples.len() as f64;
    let mean = sum.map(|v| v / n);
    Some(ColorStats {
        mean: mean.map(|v| v as f32),
        deviation: [0, 1, 2].map(|k| (sq[k] / n - mean[k] * mean[k]).max(0.0).sqrt() as f32),
    })
}

/// Match Color: moves the target's Lab statistics to the source's
/// (Reinhard, Ashikhmin, Gooch and Shirley, *Color Transfer between
/// Images*, 2001), then scales lightness and color.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MatchColor {
    /// Statistics of the source image; `None` to only neutralize.
    pub source: Option<ColorStats>,
    /// Compute the target's statistics from the selection only.
    pub use_target_selection: bool,
    /// Lightness exponent, 0.01–2 (1 unchanged; higher is brighter).
    pub luminance: f32,
    /// Chroma scale, 0–2 (0 gives gray).
    pub intensity: f32,
    /// Blend back towards the original, 0–1.
    pub fade: f32,
    /// Move the average color to neutral gray.
    pub neutralize: bool,
    /// Statistics of the pixels being changed, measured by the engine.
    #[serde(skip)]
    pub target: Option<ColorStats>,
    #[serde(skip)]
    pub space: ColorSpace,
}

impl Default for MatchColor {
    fn default() -> Self {
        MatchColor {
            source: None,
            use_target_selection: true,
            luminance: 1.0,
            intensity: 1.0,
            fade: 0.0,
            neutralize: false,
            target: None,
            space: ColorSpace::Srgb,
        }
    }
}

impl MatchColor {
    pub fn validate(&self) -> Result<(), String> {
        let ok = |v: f32, lo: f32, hi: f32| v.is_finite() && (lo..=hi).contains(&v);
        if !ok(self.luminance, 0.01, 2.0) {
            return Err("luminance must be between 1 and 200".into());
        }
        if !ok(self.intensity, 0.0, 2.0) {
            return Err("color intensity must be between 0 and 200".into());
        }
        if !ok(self.fade, 0.0, 1.0) {
            return Err("fade must be between 0 and 100".into());
        }
        if self.source.is_some_and(|s| !s.valid()) {
            return Err("invalid source statistics".into());
        }
        Ok(())
    }

    pub fn apply(&self, input: &ImageBuf, out: IRect) -> EngineResult<ImageBuf> {
        let mut dst = crop(input, out)?;
        let conv = LabConverter::new(self.space);
        // Per channel: lab' = (lab − from) · scale + to.
        let t = self.target.unwrap_or(ColorStats {
            mean: [50.0, 0.0, 0.0],
            deviation: [1.0; 3],
        });
        let (mut from, mut scale, mut to) = (t.mean, [1.0f32; 3], t.mean);
        if let Some(s) = self.source {
            for k in 0..3 {
                scale[k] = if t.deviation[k] > 1e-3 {
                    (s.deviation[k] / t.deviation[k]).clamp(0.0, 10.0)
                } else {
                    1.0
                };
                to[k] = s.mean[k];
            }
        }
        if self.neutralize {
            to[1] = 0.0;
            to[2] = 0.0;
        }
        if self.target.is_none() {
            from = to;
        }
        let inv_lum = 1.0 / self.luminance;
        let (intensity, fade) = (self.intensity, self.fade);
        map_straight(&mut dst, |c| {
            let lab = conv.to_lab(c);
            let mut m = [0, 1, 2].map(|k| (lab[k] - from[k]) * scale[k] + to[k]);
            m[0] = 100.0 * (m[0].clamp(0.0, 100.0) / 100.0).powf(inv_lum);
            m[1] *= intensity;
            m[2] *= intensity;
            let rgb = conv.from_lab(m);
            [0, 1, 2].map(|k| rgb[k] + (c[k] - rgb[k]) * fade)
        });
        Ok(dst)
    }
}

// ---------------------------------------------------------- replace color

/// Replace Color: a Color Range selection of the sampled colors, shifted in
/// hue, saturation and lightness as Hue/Saturation does.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReplaceColor {
    /// Sampled colors (straight encoded RGB, 0–1), 1–16 of them.
    pub colors: Vec<[f32; 3]>,
    /// Distance in 8-bit levels at which a color stops being selected, 0–200.
    pub fuzziness: f32,
    pub hue: f32,
    pub saturation: f32,
    pub lightness: f32,
}

impl Default for ReplaceColor {
    fn default() -> Self {
        ReplaceColor {
            colors: vec![[1.0, 0.0, 0.0]],
            fuzziness: 40.0,
            hue: 0.0,
            saturation: 0.0,
            lightness: 0.0,
        }
    }
}

pub const MAX_REPLACE_COLORS: usize = 16;

impl ReplaceColor {
    pub fn validate(&self) -> Result<(), String> {
        if self.colors.is_empty() || self.colors.len() > MAX_REPLACE_COLORS {
            return Err(format!(
                "Replace Color takes 1 to {MAX_REPLACE_COLORS} colors"
            ));
        }
        if !self
            .colors
            .iter()
            .flatten()
            .all(|v| v.is_finite() && (0.0..=1.0).contains(v))
        {
            return Err("colors must be between 0 and 1".into());
        }
        let ok = |v: f32, lo: f32, hi: f32| v.is_finite() && (lo..=hi).contains(&v);
        if !ok(self.fuzziness, 0.0, 200.0) {
            return Err("fuzziness must be between 0 and 200".into());
        }
        if !ok(self.hue, -180.0, 180.0)
            || !ok(self.saturation, -1.0, 1.0)
            || !ok(self.lightness, -1.0, 1.0)
        {
            return Err("hue, saturation or lightness out of range".into());
        }
        Ok(())
    }

    /// How much `c` is selected, 0–1 (as Select ▸ Color Range).
    pub fn weight(&self, c: [f32; 3]) -> f32 {
        let fz = self.fuzziness.max(0.5);
        self.colors
            .iter()
            .map(|s| {
                let d = ((c[0] - s[0]).powi(2) + (c[1] - s[1]).powi(2) + (c[2] - s[2]).powi(2))
                    .sqrt()
                    * 255.0;
                (1.0 - d / fz).clamp(0.0, 1.0)
            })
            .fold(0.0, f32::max)
    }

    pub fn apply(&self, input: &ImageBuf, out: IRect) -> EngineResult<ImageBuf> {
        let mut dst = crop(input, out)?;
        let shift = PreparedAdjustment::new(&Adjustment::HueSaturation {
            hue: self.hue,
            saturation: self.saturation,
            lightness: self.lightness,
            colorize: false,
        });
        map_straight(&mut dst, |c| {
            let w = self.weight(c);
            if w <= 0.0 {
                return c;
            }
            let r = shift.apply_rgb(c);
            [0, 1, 2].map(|k| c[k] + (r[k] - c[k]) * w)
        });
        Ok(dst)
    }
}

// ----------------------------------------------------------------- shared

fn crop(input: &ImageBuf, out: IRect) -> EngineResult<ImageBuf> {
    if input.rect == out {
        Ok(input.clone())
    } else {
        input.crop(out)
    }
}

/// Applies `f` to every pixel's straight color; alpha is kept.
fn map_straight(buf: &mut ImageBuf, f: impl Fn([f32; 3]) -> [f32; 3] + Sync) {
    let w = buf.rect.w.max(0) as usize;
    let pixels = buf.data.len() / 4;
    rows_mut(&mut buf.data, w * 4, pixels, |_, row| {
        for p in row.chunks_exact_mut(4) {
            let a = p[3];
            if a <= 0.0 {
                continue;
            }
            let c = [p[0] / a, p[1] / a, p[2] / a].map(|v| v.clamp(0.0, 1.0));
            let o = f(c);
            for k in 0..3 {
                p[k] = o[k].clamp(0.0, 1.0) * a;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn levels(a: &Adjustment) -> (LevelsChannel, [LevelsChannel; 3]) {
        match a {
            Adjustment::Levels {
                master,
                red,
                green,
                blue,
            } => (*master, [*red, *green, *blue]),
            _ => panic!("not levels"),
        }
    }

    /// A low-contrast image with a blue cast: values 0.3–0.7, blue +0.1.
    fn cast() -> Vec<[f32; 3]> {
        (0..1000)
            .map(|i| {
                let v = 0.3 + 0.4 * (i as f32 / 999.0);
                [v, v, (v + 0.1).min(1.0)]
            })
            .collect()
    }

    #[test]
    fn auto_tone_stretches_each_channel() {
        let (master, ch) = levels(&auto_levels(
            &cast(),
            &AutoOptions::for_method(AutoMethod::Tone),
        ));
        assert_eq!(master, LevelsChannel::default());
        assert!((ch[0].in_black - 0.3).abs() < 0.01 && (ch[0].in_white - 0.7).abs() < 0.01);
        assert!((ch[2].in_black - 0.4).abs() < 0.01 && (ch[2].in_white - 0.8).abs() < 0.01);
    }

    #[test]
    fn auto_contrast_keeps_the_balance() {
        let (master, ch) = levels(&auto_levels(
            &cast(),
            &AutoOptions::for_method(AutoMethod::Contrast),
        ));
        assert_eq!(ch, [LevelsChannel::default(); 3]);
        assert!((master.in_black - 0.3).abs() < 0.01 && (master.in_white - 0.8).abs() < 0.01);
    }

    #[test]
    fn auto_color_removes_a_cast() {
        // A cast that differs in the midtones: blue is lifted by a gamma, so
        // only the midtone snap can neutralize it.
        let s: Vec<[f32; 3]> = (0..2000)
            .map(|i| {
                let v = i as f32 / 1999.0;
                [v, v, v.powf(0.8)]
            })
            .collect();
        let adj = auto_levels(&s, &AutoOptions::for_method(AutoMethod::Color));
        let p = PreparedAdjustment::new(&adj);
        let o = p.apply_rgb([0.5, 0.5, 0.5f32.powf(0.8)]);
        assert!((o[2] - o[0]).abs() < 0.02, "{o:?}");
        let tone = auto_levels(&s, &AutoOptions::for_method(AutoMethod::Tone));
        let o = PreparedAdjustment::new(&tone).apply_rgb([0.5, 0.5, 0.5f32.powf(0.8)]);
        assert!(o[2] - o[0] > 0.05, "Auto Tone keeps a midtone cast: {o:?}");
    }

    #[test]
    fn clipping_ignores_outliers() {
        let mut s = cast();
        s.push([0.0; 3]);
        let o = AutoOptions {
            clip_shadows: 0.005,
            ..AutoOptions::for_method(AutoMethod::Contrast)
        };
        let (master, _) = levels(&auto_levels(&s, &o));
        assert!(master.in_black > 0.29, "{master:?}");
        let (master, _) = levels(&auto_levels(
            &s,
            &AutoOptions {
                clip_shadows: 0.0,
                ..o
            },
        ));
        assert!(master.in_black < 0.01);
    }

    #[test]
    fn flat_images_are_left_alone() {
        for m in [AutoMethod::Tone, AutoMethod::Contrast, AutoMethod::Color] {
            let (master, ch) = levels(&auto_levels(&[[0.5; 3]; 100], &AutoOptions::for_method(m)));
            assert_eq!(master, LevelsChannel::default());
            assert_eq!(ch, [LevelsChannel::default(); 3], "{m:?}");
        }
        // One color: each channel alone is flat.
        for m in [AutoMethod::Tone, AutoMethod::Color] {
            let (_, ch) = levels(&auto_levels(
                &[[0.4, 0.5, 0.6]; 100],
                &AutoOptions::for_method(m),
            ));
            assert_eq!(ch, [LevelsChannel::default(); 3], "{m:?}");
        }
        assert!(equalize_table(&[[0.5; 3]; 10]).is_none());
    }

    #[test]
    fn equalize_spreads_values() {
        // Most values crowded in the shadows.
        let s: Vec<[f32; 3]> = (0..1000).map(|i| [(i as f32 / 999.0).powi(2); 3]).collect();
        let t = equalize_table(&s).expect("table");
        let at = |v: f32| t[(v * (LUT_SIZE - 1) as f32).round() as usize];
        assert_eq!(at(0.0), 0.0);
        assert!((at(1.0) - 1.0).abs() < 1e-6);
        // The median input maps to about half.
        let median = 0.5f32.powi(2);
        assert!((at(median) - 0.5).abs() < 0.02, "{}", at(median));
        assert!(t.windows(2).all(|w| w[1] >= w[0]));
    }

    fn image(colors: &[[f32; 3]]) -> ImageBuf {
        let r = IRect::new(0, 0, colors.len() as i32, 1);
        let mut b = ImageBuf::new(r).expect("alloc");
        for (i, c) in colors.iter().enumerate() {
            b.set(i as i32, 0, [c[0], c[1], c[2], 1.0]);
        }
        b
    }

    #[test]
    fn match_color_transfers_statistics() {
        let target: Vec<[f32; 3]> = (0..100)
            .map(|i| [0.3 + 0.002 * i as f32, 0.4, 0.5])
            .collect();
        let source: Vec<[f32; 3]> = (0..100)
            .map(|i| [0.8, 0.5 + 0.003 * i as f32, 0.2])
            .collect();
        let mc = MatchColor {
            source: color_stats(&source, ColorSpace::Srgb),
            target: color_stats(&target, ColorSpace::Srgb),
            ..MatchColor::default()
        };
        let img = image(&target);
        let out = mc.apply(&img, img.rect).expect("apply");
        let result: Vec<[f32; 3]> = out
            .data
            .chunks_exact(4)
            .map(|p| [p[0], p[1], p[2]])
            .collect();
        let got = color_stats(&result, ColorSpace::Srgb).expect("stats");
        let want = mc.source.expect("source");
        for k in 0..3 {
            assert!((got.mean[k] - want.mean[k]).abs() < 1.0, "{got:?} {want:?}");
            assert!(
                (got.deviation[k] - want.deviation[k]).abs() < 1.0,
                "{got:?} {want:?}"
            );
        }
        // Fade 1 keeps the original.
        let faded = MatchColor {
            fade: 1.0,
            ..mc.clone()
        }
        .apply(&img, img.rect)
        .expect("apply");
        for (a, b) in faded.data.iter().zip(&img.data) {
            assert!((a - b).abs() < 1e-4);
        }
    }

    #[test]
    fn neutralize_removes_a_cast_and_intensity_zero_is_gray() {
        let target: Vec<[f32; 3]> = (0..100)
            .map(|i| [0.5 + 0.003 * i as f32, 0.45, 0.3])
            .collect();
        let img = image(&target);
        let mc = MatchColor {
            neutralize: true,
            target: color_stats(&target, ColorSpace::Srgb),
            ..MatchColor::default()
        };
        let out = mc.apply(&img, img.rect).expect("apply");
        let result: Vec<[f32; 3]> = out
            .data
            .chunks_exact(4)
            .map(|p| [p[0], p[1], p[2]])
            .collect();
        let s = color_stats(&result, ColorSpace::Srgb).expect("stats");
        assert!(s.mean[1].abs() < 1.0 && s.mean[2].abs() < 1.0, "{s:?}");
        let gray = MatchColor {
            intensity: 0.0,
            ..mc
        }
        .apply(&img, img.rect)
        .expect("apply");
        for p in gray.data.chunks_exact(4) {
            assert!(
                (p[0] - p[1]).abs() < 2e-3 && (p[1] - p[2]).abs() < 2e-3,
                "{p:?}"
            );
        }
    }

    #[test]
    fn replace_color_changes_only_the_sampled_color() {
        let img = image(&[[0.9, 0.1, 0.1], [0.1, 0.2, 0.9], [0.85, 0.15, 0.1]]);
        let rc = ReplaceColor {
            colors: vec![[0.9, 0.1, 0.1]],
            fuzziness: 40.0,
            hue: 120.0,
            ..ReplaceColor::default()
        };
        let out = rc.apply(&img, img.rect).expect("apply");
        let px = |i: i32| out.get(i, 0);
        assert!(
            px(0)[1] > 0.8 && px(0)[0] < 0.2,
            "red became green: {:?}",
            px(0)
        );
        assert_eq!(px(1), img.get(1, 0), "blue is untouched");
        let w = rc.weight([0.85, 0.15, 0.1]);
        assert!(w > 0.0 && w < 1.0, "a nearby color is partly selected: {w}");
        assert!(
            ReplaceColor {
                colors: vec![],
                ..rc.clone()
            }
            .validate()
            .is_err()
        );
    }
}
