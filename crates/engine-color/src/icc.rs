//! Embedded ICC profiles, read with moxcms.
//!
//! An RGB or gray profile that came with an image is identified (does it
//! reproduce one of the built-in working spaces?) and can convert the
//! image's pixels into a built-in space. CMYK, Lab and other device spaces,
//! device links and abstract profiles cannot describe the RGBA pixels the
//! decoders produce; they are reported as unsupported. Parsing is bounded
//! in size, and every failure is an error value, never a panic.

use crate::spaces::{ColorSpace, Conversion};
use moxcms::{
    ColorProfile, DataColorSpace, Layout, LocalizableString, ParsingOptions, ProfileClass,
    ProfileText, RenderingIntent, TransformF64Executor, TransformOptions, curve_from_gamma,
};
use serde::Serialize;
use std::fmt;
use std::sync::Arc;

/// Larger profiles are refused. Real profiles stay far below this (display
/// and working-space profiles are a few KiB, printer profiles a few MiB).
pub const MAX_PROFILE_BYTES: usize = 4 << 20;
/// Bound on the lookup tables a profile may declare (bytes).
const MAX_CLUT_BYTES: usize = 4_000_000;
/// Bound on the entries of one tone curve.
const MAX_TRC_ENTRIES: usize = 65_536;
/// Whether two encoded values in `space` agree: within half an 8-bit step,
/// or within `linear` in linear light. The second bound covers the deep
/// shadows of pure gamma curves, whose infinite slope at black magnifies
/// tiny differences (such as the rounding of a profile's 16.16 fixed-point
/// colorants) into large encoded ones.
fn same_color(space: ColorSpace, a: f32, b: f32, linear: f32) -> bool {
    (a - b).abs() < 0.002 || (space.decode(a) - space.decode(b)).abs() < linear
}

/// A profile reproduces a built-in space when every sampled color agrees
/// within this in linear light (0.01 % of full scale), or encoded as above.
const MATCH_LINEAR: f32 = 1e-4;

/// The data color space of a profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProfileKind {
    Rgb,
    Gray,
    Cmyk,
    Lab,
    Other,
}

impl ProfileKind {
    pub fn label(self) -> &'static str {
        match self {
            ProfileKind::Rgb => "RGB",
            ProfileKind::Gray => "grayscale",
            ProfileKind::Cmyk => "CMYK",
            ProfileKind::Lab => "Lab",
            ProfileKind::Other => "device",
        }
    }
}

/// What a profile says about itself, for display and for decisions.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileInfo {
    /// The profile's description tag ("Adobe RGB (1998)"), or a generic
    /// name when it has none.
    pub description: String,
    pub kind: ProfileKind,
    /// ICC version, "2.1" or "4.3".
    pub version: String,
    /// The built-in working space whose conversions the profile reproduces.
    pub matches: Option<ColorSpace>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IccError {
    /// The bytes are not a readable ICC profile.
    Malformed(String),
    /// A valid profile that cannot describe RGBA image pixels.
    Unsupported(String),
}

impl fmt::Display for IccError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IccError::Malformed(m) => write!(f, "damaged color profile: {m}"),
            IccError::Unsupported(m) => write!(f, "unsupported color profile: {m}"),
        }
    }
}

impl std::error::Error for IccError {}

/// A parsed RGB or gray profile.
pub struct Profile {
    inner: ColorProfile,
    info: ProfileInfo,
    /// The smallest built-in space that holds the profile's gamut.
    suggested: ColorSpace,
}

impl fmt::Debug for Profile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Profile").field("info", &self.info).finish()
    }
}

impl Profile {
    /// Parses a profile. CMYK, Lab and other non-RGB, non-gray profiles,
    /// device links, abstract and named-color profiles are `Unsupported`;
    /// their kind is in the message.
    pub fn parse(bytes: &[u8]) -> Result<Profile, IccError> {
        let (inner, kind, description) = read_device_profile(bytes)?;
        if !matches!(kind, ProfileKind::Rgb | ProfileKind::Gray) {
            return Err(IccError::Unsupported(format!(
                "“{description}” is a {} profile",
                kind.label()
            )));
        }
        let v = u32::from(inner.version());
        let version = format!("{}.{}", (v >> 24) & 0xff, (v >> 20) & 0xf);
        let mut profile = Profile {
            inner,
            info: ProfileInfo {
                description,
                kind,
                version,
                matches: None,
            },
            suggested: ColorSpace::Rec2020,
        };
        // Building a transform validates the profile: one without usable
        // curves or tables fails here, not later. Either a candidate's
        // transform or the gamut measurement builds one. Each costs tens
        // of milliseconds (moxcms fills 64Ki-entry tables), so the gamut
        // is measured only without a match.
        profile.info.matches = profile.find_match()?;
        profile.suggested = match profile.info.matches {
            Some(space) => space,
            // Neutral colors fit every space; the sRGB candidate's
            // transform validated the profile.
            None if kind == ProfileKind::Gray => ColorSpace::Srgb,
            None => profile.gamut_space()?,
        };
        Ok(profile)
    }

    pub fn info(&self) -> &ProfileInfo {
        &self.info
    }

    /// A conversion from pixels described by this profile into `to`
    /// (relative colorimetric; results are clipped to the destination).
    pub fn converter(&self, to: ColorSpace) -> Result<IccConverter, IccError> {
        let gray = self.info.kind == ProfileKind::Gray;
        let src = if gray {
            Layout::GrayAlpha
        } else {
            Layout::Rgba
        };
        let exec = self
            .inner
            .create_transform_f64(src, &builtin(to), Layout::Rgba, transform_options())
            .map_err(|e| IccError::Unsupported(format!("no conversion is possible: {e}")))?;
        Ok(IccConverter { exec, gray })
    }

    /// The smallest built-in space whose gamut holds every color the
    /// profile can encode: sRGB, then Display P3, Adobe RGB and Rec. 2020.
    /// Rec. 2020 when none does (colors beyond it are clipped). The space
    /// the profile reproduces, when it matches one.
    pub fn suggested_space(&self) -> ColorSpace {
        self.suggested
    }

    fn gamut_space(&self) -> Result<ColorSpace, IccError> {
        // Linear Rec. 2020 holds the candidates' gamuts; the test then uses
        // exact matrices between linear spaces.
        let exec = self
            .inner
            .create_transform_f64(
                if self.info.kind == ProfileKind::Gray {
                    Layout::GrayAlpha
                } else {
                    Layout::Rgba
                },
                &linear(ColorProfile::new_bt2020()),
                Layout::Rgba,
                transform_options(),
            )
            .map_err(|e| IccError::Unsupported(format!("no conversion is possible: {e}")))?;
        let samples = self.samples(4);
        let mut lin = vec![0f64; samples.len() / self.channels() * 4];
        exec.transform(&samples, &mut lin)
            .map_err(|e| IccError::Unsupported(e.to_string()))?;
        for space in [
            ColorSpace::Srgb,
            ColorSpace::DisplayP3,
            ColorSpace::AdobeRgb,
        ] {
            let m = Conversion::new(ColorSpace::Rec2020, space).matrix();
            let inside = lin.chunks_exact(4).all(|p| {
                (0..3).all(|i| {
                    let v = m[i][0] as f64 * p[0] + m[i][1] as f64 * p[1] + m[i][2] as f64 * p[2];
                    (-0.003..=1.003).contains(&v)
                })
            });
            if inside {
                return Ok(space);
            }
        }
        Ok(ColorSpace::Rec2020)
    }

    fn channels(&self) -> usize {
        if self.info.kind == ProfileKind::Gray {
            2
        } else {
            4
        }
    }

    /// A grid of `steps + 1` levels per channel (a ramp for gray), with
    /// opaque alpha, in the profile's layout.
    fn samples(&self, steps: u32) -> Vec<f64> {
        let level = |i: u32| f64::from(i) / f64::from(steps);
        let mut out = Vec::new();
        if self.info.kind == ProfileKind::Gray {
            for i in 0..=steps * 8 {
                out.extend([f64::from(i) / f64::from(steps * 8), 1.0]);
            }
        } else {
            for r in 0..=steps {
                for g in 0..=steps {
                    for b in 0..=steps {
                        out.extend([level(r), level(g), level(b), 1.0]);
                    }
                }
            }
        }
        out
    }

    /// The built-in space this profile reproduces, if any.
    fn find_match(&self) -> Result<Option<ColorSpace>, IccError> {
        let samples = self.samples(8);
        let n = samples.len() / self.channels();
        let candidates: &[ColorSpace] = if self.info.kind == ProfileKind::Gray {
            // A gray profile with the sRGB curve is "sGray": neutral sRGB.
            &[ColorSpace::Srgb]
        } else {
            &[
                ColorSpace::Srgb,
                ColorSpace::DisplayP3,
                ColorSpace::AdobeRgb,
                ColorSpace::Rec2020,
                ColorSpace::LinearSrgb,
            ]
        };
        // A matrix/TRC profile can only reproduce spaces with nearly its
        // colorants. The bound is loose: colorants 0.02 apart already
        // differ by several 8-bit steps in the primaries, so no candidate
        // the full comparison would accept is skipped.
        let shaper = self.inner.is_matrix_shaper()
            && self.inner.lut_a_to_b_perceptual.is_none()
            && self.inner.lut_a_to_b_colorimetric.is_none()
            && self.inner.lut_a_to_b_saturation.is_none();
        let near = |space: ColorSpace| {
            let b = builtin(space);
            let pairs = [
                (self.inner.red_colorant, b.red_colorant),
                (self.inner.green_colorant, b.green_colorant),
                (self.inner.blue_colorant, b.blue_colorant),
            ];
            pairs.iter().all(|(p, q)| {
                (p.x - q.x).abs() < 0.02 && (p.y - q.y).abs() < 0.02 && (p.z - q.z).abs() < 0.02
            })
        };
        for &space in candidates {
            if shaper && !near(space) {
                continue;
            }
            let conv = self.converter(space)?;
            let mut out = vec![0f64; n * 4];
            conv.exec
                .transform(&samples, &mut out)
                .map_err(|e| IccError::Unsupported(e.to_string()))?;
            let same = samples
                .chunks_exact(self.channels())
                .zip(out.chunks_exact(4))
                .all(|(s, o)| {
                    (0..3).all(|i| {
                        let want = if self.channels() == 2 { s[0] } else { s[i] };
                        same_color(space, o[i] as f32, want as f32, MATCH_LINEAR)
                    })
                });
            if same {
                return Ok(Some(space));
            }
        }
        Ok(None)
    }
}

/// Converts pixels from an embedded profile into a built-in space.
pub struct IccConverter {
    exec: Arc<TransformF64Executor>,
    gray: bool,
}

/// Pixels per transform call: bounds the temporary buffers.
const CHUNK: usize = 4096;

impl IccConverter {
    /// Converts straight (not premultiplied) RGBA in place. Alpha is kept.
    /// Input is clipped to [0, 1] first, and so is the result. A gray
    /// source reads the red channel (decoders expand gray to R = G = B).
    pub fn convert(&self, rgba: &mut [f32]) -> Result<(), IccError> {
        let ch = if self.gray { 2 } else { 4 };
        let mut src = Vec::with_capacity(CHUNK * ch);
        let mut dst = vec![0f64; CHUNK * 4];
        for chunk in rgba.chunks_mut(CHUNK * 4) {
            let n = chunk.len() / 4;
            src.clear();
            for p in chunk.chunks_exact(4) {
                let c = |v: f32| f64::from(v.clamp(0.0, 1.0));
                if self.gray {
                    src.extend([c(p[0]), 1.0]);
                } else {
                    src.extend([c(p[0]), c(p[1]), c(p[2]), 1.0]);
                }
            }
            self.exec
                .transform(&src, &mut dst[..n * 4])
                .map_err(|e| IccError::Unsupported(e.to_string()))?;
            for (p, o) in chunk.chunks_exact_mut(4).zip(dst.chunks_exact(4)) {
                for i in 0..3 {
                    p[i] = (o[i] as f32).clamp(0.0, 1.0);
                }
            }
        }
        Ok(())
    }
}

/// An ICC profile (v4) describing a built-in working space, for embedding
/// in exported files.
pub fn profile_bytes(space: ColorSpace) -> Result<Vec<u8>, IccError> {
    let mut p = builtin(space);
    p.description = Some(ProfileText::Localizable(vec![LocalizableString {
        language: "en".into(),
        country: "US".into(),
        value: space.label().into(),
    }]));
    p.encode().map_err(|e| IccError::Malformed(e.to_string()))
}

/// A gray profile for grayscale files: the tone curve of `space` or, when
/// given, of the RGB profile `rgb` (its green channel), with a D50 white.
pub fn gray_profile_bytes(space: ColorSpace, rgb: Option<&[u8]>) -> Result<Vec<u8>, IccError> {
    let from = rgb
        .and_then(|b| ColorProfile::new_from_slice(b).ok())
        .filter(|p| p.color_space == moxcms::DataColorSpace::Rgb && p.green_trc.is_some());
    let label = match &from {
        Some(_) => "Gray (embedded profile tone curve)".to_string(),
        None => format!("Gray ({} tone curve)", space.label()),
    };
    let trc = from
        .and_then(|p| p.green_trc)
        .or_else(|| builtin(space).green_trc)
        .ok_or_else(|| IccError::Unsupported("the color space has no tone curve".into()))?;
    let mut p = ColorProfile::new_gray_with_gamma(1.0);
    p.gray_trc = Some(trc);
    p.description = Some(ProfileText::Localizable(vec![LocalizableString {
        language: "en".into(),
        country: "US".into(),
        value: label,
    }]));
    p.encode().map_err(|e| IccError::Malformed(e.to_string()))
}

/// Reads a profile within the size bounds: one that describes device
/// colors (not a device link, abstract or named-color profile) through an
/// XYZ or Lab connection space. Returns its kind and description.
pub(crate) fn read_device_profile(
    bytes: &[u8],
) -> Result<(ColorProfile, ProfileKind, String), IccError> {
    if bytes.len() > MAX_PROFILE_BYTES {
        return Err(IccError::Malformed(format!(
            "{} bytes, more than the {} MiB allowed",
            bytes.len(),
            MAX_PROFILE_BYTES >> 20
        )));
    }
    let options = ParsingOptions {
        max_profile_size: MAX_PROFILE_BYTES + 1,
        max_allowed_clut_size: MAX_CLUT_BYTES,
        max_allowed_trc_size: MAX_TRC_ENTRIES,
    };
    let inner = ColorProfile::new_from_slice_with_options(bytes, options)
        .map_err(|e| IccError::Malformed(e.to_string()))?;
    let kind = match inner.color_space {
        DataColorSpace::Rgb => ProfileKind::Rgb,
        DataColorSpace::Gray => ProfileKind::Gray,
        DataColorSpace::Cmyk => ProfileKind::Cmyk,
        DataColorSpace::Lab => ProfileKind::Lab,
        _ => ProfileKind::Other,
    };
    let description = describe(&inner, kind);
    match inner.profile_class {
        ProfileClass::DeviceLink | ProfileClass::Abstract | ProfileClass::Named => {
            return Err(IccError::Unsupported(format!(
                "“{description}” is a {} profile, which does not describe image pixels",
                match inner.profile_class {
                    ProfileClass::DeviceLink => "device link",
                    ProfileClass::Abstract => "abstract",
                    _ => "named color",
                }
            )));
        }
        _ => {}
    }
    if !matches!(inner.pcs, DataColorSpace::Xyz | DataColorSpace::Lab) {
        return Err(IccError::Malformed(
            "the connection space is neither XYZ nor Lab".into(),
        ));
    }
    Ok((inner, kind, description))
}

pub(crate) fn transform_options() -> TransformOptions {
    TransformOptions {
        rendering_intent: RenderingIntent::RelativeColorimetric,
        // The profile's curves decide, not a CICP tag that may disagree.
        allow_use_cicp_transfer: false,
        prefer_fixed_point: false,
        ..TransformOptions::default()
    }
}

/// moxcms' profile for a built-in space; it matches `engine-color`'s
/// definitions (primaries, D65 white, transfer function).
pub(crate) fn builtin(space: ColorSpace) -> ColorProfile {
    match space {
        ColorSpace::Srgb => ColorProfile::new_srgb(),
        ColorSpace::DisplayP3 => ColorProfile::new_display_p3(),
        ColorSpace::AdobeRgb => ColorProfile::new_adobe_rgb(),
        ColorSpace::Rec2020 => ColorProfile::new_bt2020(),
        ColorSpace::LinearSrgb => linear(ColorProfile::new_srgb()),
    }
}

fn linear(mut p: ColorProfile) -> ColorProfile {
    let one = curve_from_gamma(1.0);
    p.red_trc = Some(one.clone());
    p.green_trc = Some(one.clone());
    p.blue_trc = Some(one);
    p.cicp = None;
    p
}

fn describe(p: &ColorProfile, kind: ProfileKind) -> String {
    let text = match &p.description {
        Some(ProfileText::PlainString(s)) => s.clone(),
        Some(ProfileText::Localizable(v)) => v
            .iter()
            .find(|s| s.language.eq_ignore_ascii_case("en"))
            .or(v.first())
            .map(|s| s.value.clone())
            .unwrap_or_default(),
        Some(ProfileText::Description(d)) => {
            if d.ascii_string.trim().is_empty() {
                d.unicode_string.clone()
            } else {
                d.ascii_string.clone()
            }
        }
        None => String::new(),
    };
    let clean: String = text
        .chars()
        .filter(|c| !c.is_control())
        .take(120)
        .collect::<String>()
        .trim()
        .to_string();
    if clean.is_empty() {
        format!("Unnamed {} profile", kind.label())
    } else {
        clean
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use moxcms::{ProfileText, Xyzd};

    const SPACES: [ColorSpace; 5] = [
        ColorSpace::Srgb,
        ColorSpace::DisplayP3,
        ColorSpace::AdobeRgb,
        ColorSpace::Rec2020,
        ColorSpace::LinearSrgb,
    ];

    /// Tone curves equal up to the ICC format's fixed-point precision.
    fn same_curve(a: &Option<moxcms::ToneReprCurve>, b: &Option<moxcms::ToneReprCurve>) -> bool {
        use moxcms::ToneReprCurve::{Lut, Parametric};
        match (a, b) {
            (Some(Parametric(x)), Some(Parametric(y))) => {
                x.len() == y.len() && x.iter().zip(y).all(|(a, b)| (a - b).abs() < 1e-3)
            }
            (Some(Lut(x)), Some(Lut(y))) => x == y,
            _ => false,
        }
    }

    #[test]
    fn gray_profiles_carry_the_tone_curve() {
        for space in [
            ColorSpace::Srgb,
            ColorSpace::AdobeRgb,
            ColorSpace::LinearSrgb,
        ] {
            let bytes = gray_profile_bytes(space, None).expect("gray profile");
            let p = ColorProfile::new_from_slice(&bytes).expect("parse");
            assert_eq!(p.color_space, moxcms::DataColorSpace::Gray);
            assert!(
                same_curve(&p.gray_trc, &builtin(space).green_trc),
                "{space:?}"
            );
        }
        let rgb = profile_bytes(ColorSpace::AdobeRgb).expect("rgb");
        let bytes = gray_profile_bytes(ColorSpace::Srgb, Some(&rgb)).expect("from rgb");
        let p = ColorProfile::new_from_slice(&bytes).expect("parse");
        assert!(same_curve(
            &p.gray_trc,
            &builtin(ColorSpace::AdobeRgb).green_trc
        ));
    }

    #[test]
    fn built_in_profiles_are_recognized() {
        for space in SPACES {
            let bytes = profile_bytes(space).expect("encode");
            let p = Profile::parse(&bytes).expect("parse");
            assert_eq!(p.info().matches, Some(space), "{space:?}");
            assert_eq!(p.info().kind, ProfileKind::Rgb);
            assert_eq!(p.info().description, space.label());
            assert_eq!(p.suggested_space(), space);
        }
    }

    #[test]
    fn icc_conversions_agree_with_the_built_in_ones() {
        // moxcms (D50 connection space, 16.16 fixed-point colorants) and
        // engine-color (exact D65 matrices) must give the same results
        // between built-in spaces. Measured: at most 6·10⁻⁴ in linear
        // light (Rec. 2020 → sRGB), from the colorants' rounding.
        for from in SPACES {
            let p = Profile::parse(&profile_bytes(from).expect("encode")).expect("parse");
            for to in SPACES {
                let conv = p.converter(to).expect("converter");
                let reference = Conversion::new(from, to);
                let mut px = Vec::new();
                for i in 0..=10 {
                    for j in 0..=10 {
                        let (a, b) = (i as f32 / 10.0, j as f32 / 10.0);
                        px.extend([a, b, 1.0 - a, 0.5]);
                    }
                }
                let before = px.clone();
                conv.convert(&mut px).expect("convert");
                for (o, s) in px.chunks_exact(4).zip(before.chunks_exact(4)) {
                    let r = reference.convert([s[0], s[1], s[2]]);
                    for k in 0..3 {
                        assert!(
                            same_color(to, o[k], r[k], 1e-3),
                            "{from:?} → {to:?}: {s:?} gives {o:?}, expected {r:?}"
                        );
                    }
                    assert_eq!(o[3], 0.5, "alpha is kept");
                }
            }
        }
    }

    /// A matrix/TRC profile with ProPhoto-like primaries (wider than
    /// Rec. 2020 in green and blue) and gamma 1.8.
    fn prophoto() -> Vec<u8> {
        let mut p = ColorProfile::new_srgb();
        p.red_colorant = Xyzd::new(0.7977, 0.2880, 0.0);
        p.green_colorant = Xyzd::new(0.1352, 0.7119, 0.0);
        p.blue_colorant = Xyzd::new(0.0313, 0.0001, 0.8249);
        let g = curve_from_gamma(1.8);
        p.red_trc = Some(g.clone());
        p.green_trc = Some(g.clone());
        p.blue_trc = Some(g);
        p.cicp = None;
        p.description = Some(ProfileText::PlainString("Test ProPhoto".into()));
        p.encode().expect("encode")
    }

    #[test]
    fn a_wide_profile_converts_into_rec2020() {
        let p = Profile::parse(&prophoto()).expect("parse");
        assert_eq!(p.info().matches, None);
        assert_eq!(p.info().description, "Test ProPhoto");
        assert_eq!(p.suggested_space(), ColorSpace::Rec2020);
        // White and black stay white and black; a mid gray stays neutral.
        let conv = p.converter(ColorSpace::Rec2020).expect("converter");
        let mut px = vec![1.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.5, 0.5, 0.5, 1.0];
        conv.convert(&mut px).expect("convert");
        assert!(px[..3].iter().all(|v| (v - 1.0).abs() < 2e-3), "{px:?}");
        assert!(px[4..7].iter().all(|v| v.abs() < 2e-3), "{px:?}");
        assert!((px[8] - px[9]).abs() < 2e-3 && (px[9] - px[10]).abs() < 2e-3);
        // Gamma 1.8 mid gray (linear 0.287) in the Rec. 709 curve.
        let lin = 0.5f32.powf(1.8);
        let want = ColorSpace::Rec2020.encode(lin);
        assert!((px[8] - want).abs() < 3e-3, "{} vs {want}", px[8]);
    }

    #[test]
    fn a_narrow_profile_stays_in_srgb() {
        // sRGB primaries with gamma 2.2: not sRGB, but inside its gamut.
        let mut p = ColorProfile::new_srgb();
        let g = curve_from_gamma(2.2);
        p.red_trc = Some(g.clone());
        p.green_trc = Some(g.clone());
        p.blue_trc = Some(g);
        p.cicp = None;
        let p = Profile::parse(&p.encode().expect("encode")).expect("parse");
        assert_eq!(p.info().matches, None);
        assert_eq!(p.suggested_space(), ColorSpace::Srgb);
    }

    #[test]
    fn gray_profiles_convert_to_neutral_colors() {
        let mut g = ColorProfile::new_gray_with_gamma(2.2);
        g.description = Some(ProfileText::PlainString("Gray Gamma 2.2".into()));
        let p = Profile::parse(&g.encode().expect("encode")).expect("parse");
        assert_eq!(p.info().kind, ProfileKind::Gray);
        assert_eq!(p.info().matches, None);
        let conv = p.converter(ColorSpace::Srgb).expect("converter");
        let mut px = vec![0.5, 0.5, 0.5, 1.0, 1.0, 1.0, 1.0, 0.25];
        conv.convert(&mut px).expect("convert");
        let want = ColorSpace::Srgb.encode(0.5f32.powf(2.2));
        for k in 0..3 {
            assert!((px[k] - want).abs() < 3e-3, "{px:?} vs {want}");
            assert!((px[4 + k] - 1.0).abs() < 2e-3);
        }
        assert_eq!(px[7], 0.25);
    }

    #[test]
    fn damaged_and_unsupported_profiles_are_errors() {
        assert!(matches!(Profile::parse(&[]), Err(IccError::Malformed(_))));
        assert!(matches!(
            Profile::parse(&[0u8; 200]),
            Err(IccError::Malformed(_))
        ));
        let good = profile_bytes(ColorSpace::AdobeRgb).expect("encode");
        for cut in [10, 128, 132, good.len() / 2, good.len() - 1] {
            // Truncations either fail cleanly or still parse (a tag may be
            // optional); they never panic.
            let _ = Profile::parse(&good[..cut]);
        }
        let mut huge = good.clone();
        huge.resize(MAX_PROFILE_BYTES + 1, 0);
        assert!(matches!(Profile::parse(&huge), Err(IccError::Malformed(_))));
        // A CMYK header: the data color space signature is 'CMYK'.
        let mut cmyk = good.clone();
        cmyk[16..20].copy_from_slice(b"CMYK");
        match Profile::parse(&cmyk) {
            Err(IccError::Unsupported(m)) => assert!(m.contains("CMYK"), "{m}"),
            Err(IccError::Malformed(_)) => {}
            other => panic!("CMYK profile accepted: {other:?}"),
        }
        // A device link class: 'link'.
        let mut link = good;
        link[12..16].copy_from_slice(b"link");
        assert!(Profile::parse(&link).is_err());
    }
}
