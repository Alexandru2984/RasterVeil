//! CMYK output profiles chosen by the user: soft proofing (Proof Colors and
//! Gamut Warning) and CMYK separations for export. No CMYK profile is built
//! in; one must be loaded (a press or printer profile from its vendor).

use crate::icc::{IccError, ProfileKind, builtin, read_device_profile, transform_options};
use crate::lab::LabConverter;
use crate::spaces::ColorSpace;
use moxcms::{ColorProfile, Layout, RenderingIntent, TransformF64Executor};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// A color is out of gamut when a relative colorimetric round trip through
/// the profile moves it by more than this CIE 1976 ΔE*ab.
pub const GAMUT_DELTA_E: f32 = 3.0;

/// Colors per transform call: bounds the temporary buffers.
const CHUNK: usize = 4096;

/// Rendering intent of separations and of the soft proof. moxcms treats
/// Absolute Colorimetric as Relative (no paper white scaling), so it is
/// not offered.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProofIntent {
    Perceptual,
    #[default]
    RelativeColorimetric,
    Saturation,
}

impl ProofIntent {
    fn moxcms(self) -> RenderingIntent {
        match self {
            ProofIntent::Perceptual => RenderingIntent::Perceptual,
            ProofIntent::RelativeColorimetric => RenderingIntent::RelativeColorimetric,
            ProofIntent::Saturation => RenderingIntent::Saturation,
        }
    }
}

/// A parsed CMYK output profile and its bytes (embedded in CMYK files).
pub struct CmykProfile {
    inner: ColorProfile,
    bytes: Arc<Vec<u8>>,
    description: String,
}

impl std::fmt::Debug for CmykProfile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CmykProfile")
            .field("description", &self.description)
            .finish()
    }
}

fn exec(
    from: &ColorProfile,
    from_layout: Layout,
    to: &ColorProfile,
    to_layout: Layout,
    intent: RenderingIntent,
) -> Result<Arc<TransformF64Executor>, IccError> {
    let options = moxcms::TransformOptions {
        rendering_intent: intent,
        ..transform_options()
    };
    from.create_transform_f64(from_layout, to, to_layout, options)
        .map_err(|e| IccError::Unsupported(format!("no conversion is possible: {e}")))
}

/// Runs `exec` over `src` (`a` values per color) into `dst` (`b` per
/// color), in chunks.
fn run(
    exec: &TransformF64Executor,
    src: &[f64],
    a: usize,
    dst: &mut [f64],
    b: usize,
) -> Result<(), IccError> {
    for (s, d) in src.chunks(CHUNK * a).zip(dst.chunks_mut(CHUNK * b)) {
        exec.transform(s, d)
            .map_err(|e| IccError::Unsupported(e.to_string()))?;
    }
    Ok(())
}

impl CmykProfile {
    /// Parses a CMYK profile; other kinds are `Unsupported`.
    pub fn parse(bytes: &[u8]) -> Result<CmykProfile, IccError> {
        let (mut inner, kind, description) = read_device_profile(bytes)?;
        // ICC: without the tables of an intent, A2B0 and B2A0 serve.
        let (a2b, b2a) = (
            inner.lut_a_to_b_perceptual.clone(),
            inner.lut_b_to_a_perceptual.clone(),
        );
        for lut in [
            &mut inner.lut_a_to_b_colorimetric,
            &mut inner.lut_a_to_b_saturation,
        ] {
            if lut.is_none() {
                lut.clone_from(&a2b);
            }
        }
        for lut in [
            &mut inner.lut_b_to_a_colorimetric,
            &mut inner.lut_b_to_a_saturation,
        ] {
            if lut.is_none() {
                lut.clone_from(&b2a);
            }
        }
        if kind != ProfileKind::Cmyk {
            return Err(IccError::Unsupported(format!(
                "“{description}” is a {} profile; a CMYK output profile is needed",
                kind.label()
            )));
        }
        let p = CmykProfile {
            inner,
            bytes: Arc::new(bytes.to_vec()),
            description,
        };
        // Both directions must work: a profile without usable tables
        // fails here, not when it is first used.
        let rgb = builtin(ColorSpace::Srgb);
        exec(
            &rgb,
            Layout::Rgb,
            &p.inner,
            Layout::Rgba,
            RenderingIntent::RelativeColorimetric,
        )?;
        exec(
            &p.inner,
            Layout::Rgba,
            &rgb,
            Layout::Rgb,
            RenderingIntent::RelativeColorimetric,
        )?;
        Ok(p)
    }

    pub fn description(&self) -> &str {
        &self.description
    }

    pub fn bytes(&self) -> &Arc<Vec<u8>> {
        &self.bytes
    }

    /// Separation of colors in `from` into this profile's inks.
    pub fn separation(
        &self,
        from: ColorSpace,
        intent: ProofIntent,
    ) -> Result<Separation, IccError> {
        Ok(Separation {
            exec: exec(
                &builtin(from),
                Layout::Rgb,
                &self.inner,
                Layout::Rgba,
                intent.moxcms(),
            )?,
        })
    }

    /// Converts CMYK ink amounts (0–1, four values per pixel) to encoded
    /// RGB in `to` (three values per pixel).
    pub fn to_rgb(
        &self,
        to: ColorSpace,
        intent: ProofIntent,
        cmyk: &[f32],
    ) -> Result<Vec<f32>, IccError> {
        let xform = exec(
            &self.inner,
            Layout::Rgba,
            &builtin(to),
            Layout::Rgb,
            intent.moxcms(),
        )?;
        let src: Vec<f64> = cmyk.iter().map(|&v| f64::from(v.clamp(0.0, 1.0))).collect();
        let mut dst = vec![0f64; src.len() / 4 * 3];
        run(&*xform, &src, 4, &mut dst, 3)?;
        Ok(dst.iter().map(|&v| (v as f32).clamp(0.0, 1.0)).collect())
    }

    /// The soft proof of colors in `space`: how they print, shown back in
    /// `space` (relative colorimetric, as Photoshop shows a proof without
    /// paper simulation), and whether they are out of gamut.
    pub fn proof(&self, space: ColorSpace, intent: ProofIntent) -> Result<Proof, IccError> {
        let rgb = builtin(space);
        let wide = builtin(ColorSpace::Rec2020);
        let rel = RenderingIntent::RelativeColorimetric;
        Ok(Proof {
            to_cmyk: exec(
                &rgb,
                Layout::Rgb,
                &self.inner,
                Layout::Rgba,
                intent.moxcms(),
            )?,
            back: exec(&self.inner, Layout::Rgba, &rgb, Layout::Rgb, rel)?,
            check_to: exec(&rgb, Layout::Rgb, &self.inner, Layout::Rgba, rel)?,
            check_back: exec(&self.inner, Layout::Rgba, &wide, Layout::Rgb, rel)?,
            lab_in: LabConverter::new(space),
            lab_out: LabConverter::new(ColorSpace::Rec2020),
        })
    }
}

/// Converts colors to CMYK ink amounts.
pub struct Separation {
    exec: Arc<TransformF64Executor>,
}

impl Separation {
    /// Straight RGBA encoded in the source space → C, M, Y, K ink amounts
    /// in 0–1 (four per pixel). Alpha is not used.
    pub fn convert(&self, rgba: &[f32]) -> Result<Vec<f32>, IccError> {
        let src: Vec<f64> = rgba
            .chunks_exact(4)
            .flat_map(|p| [0, 1, 2].map(|i| f64::from(p[i].clamp(0.0, 1.0))))
            .collect();
        let mut dst = vec![0f64; src.len() / 3 * 4];
        run(&*self.exec, &src, 3, &mut dst, 4)?;
        Ok(dst.iter().map(|&v| (v as f32).clamp(0.0, 1.0)).collect())
    }
}

/// A soft proof (see [`CmykProfile::proof`]).
pub struct Proof {
    to_cmyk: Arc<TransformF64Executor>,
    back: Arc<TransformF64Executor>,
    check_to: Arc<TransformF64Executor>,
    check_back: Arc<TransformF64Executor>,
    lab_in: LabConverter,
    lab_out: LabConverter,
}

impl Proof {
    /// For encoded RGB colors: the printed appearance (encoded, same
    /// space) and whether the color is out of the profile's gamut.
    pub fn apply(&self, rgb: &[[f32; 3]]) -> Result<Vec<([f32; 3], bool)>, IccError> {
        let src: Vec<f64> = rgb
            .iter()
            .flat_map(|c| c.map(|v| f64::from(v.clamp(0.0, 1.0))))
            .collect();
        let n = rgb.len();
        let mut cmyk = vec![0f64; n * 4];
        let mut shown = vec![0f64; n * 3];
        run(&*self.to_cmyk, &src, 3, &mut cmyk, 4)?;
        run(&*self.back, &cmyk, 4, &mut shown, 3)?;
        // The gamut check is colorimetric whatever the proof's intent:
        // perceptual intents move in-gamut colors too.
        let mut back = vec![0f64; n * 3];
        run(&*self.check_to, &src, 3, &mut cmyk, 4)?;
        run(&*self.check_back, &cmyk, 4, &mut back, 3)?;
        Ok((0..n)
            .map(|i| {
                let c = |v: &[f64]| [0, 1, 2].map(|k| v[i * 3 + k] as f32);
                let a = self.lab_in.to_lab(rgb[i].map(|v| v.clamp(0.0, 1.0)));
                let b = self.lab_out.to_lab(c(&back));
                let de =
                    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt();
                (c(&shown).map(|v| v.clamp(0.0, 1.0)), de > GAMUT_DELTA_E)
            })
            .collect())
    }
}

/// A made-up CMYK profile for tests of this and other crates.
#[cfg(any(test, feature = "test-support"))]
pub mod testing {
    use crate::lab::LabConverter;
    use crate::spaces::ColorSpace;
    use moxcms::ColorProfile;
    use moxcms::{
        DataColorSpace, LutDataType, LutStore, LutType, LutWarehouse, Matrix3d, ProfileClass,
        ProfileText, Xyzd,
    };

    /// Ink absorbance (of its complementary channel) and the black ink's.
    const INK: f64 = 0.9;
    const BLACK: f64 = 0.92;

    /// A made-up printer for tests: each colored ink absorbs `INK` of one
    /// linear sRGB channel, black `BLACK` of all three.
    fn print(c: [f64; 4]) -> [f64; 3] {
        let s = 1.0 - BLACK * c[3];
        [0, 1, 2].map(|i| (1.0 - INK * c[i]) * s)
    }

    /// Its separation: black only where a channel is darker than a
    /// colored ink can make it.
    fn separate(lin: [f64; 3]) -> [f64; 4] {
        let lo = lin.iter().cloned().fold(1.0, f64::min).max(0.0);
        let s = (lo / (1.0 - INK)).clamp(1.0 - BLACK, 1.0);
        let k = (1.0 - s) / BLACK;
        let c = lin.map(|v| ((1.0 - v / s) / INK).clamp(0.0, 1.0));
        [c[0], c[1], c[2], k]
    }

    fn lab_of_linear(lin: [f64; 3]) -> [f64; 3] {
        let lab = LabConverter::new(ColorSpace::LinearSrgb).to_lab(lin.map(|v| v as f32));
        lab.map(f64::from)
    }

    fn linear_of_lab(lab: [f64; 3]) -> [f64; 3] {
        LabConverter::new(ColorSpace::LinearSrgb)
            .from_lab(lab.map(|v| v as f32))
            .map(f64::from)
    }

    fn q(v: f64) -> u16 {
        (v.clamp(0.0, 1.0) * 65535.0).round() as u16
    }

    fn identity_tables(channels: usize) -> LutStore {
        LutStore::Store16((0..channels).flat_map(|_| [0, 65535]).collect())
    }

    /// The test printer as an ICC v4 output profile with a Lab connection
    /// space (lut16 A2B0 and B2A0 tables). For tests only: it describes no
    /// real press.
    pub fn cmyk_profile() -> Vec<u8> {
        // Lab encoding of v4: L / 100, (a + 128) / 255, (b + 128) / 255.
        // The Lab values are relative to D65; the test only needs moxcms to
        // read back what it was given.
        let enc = |lab: [f64; 3]| {
            [
                lab[0] / 100.0,
                (lab[1] + 128.0) / 255.0,
                (lab[2] + 128.0) / 255.0,
            ]
        };
        let dec = |v: [f64; 3]| [v[0] * 100.0, v[1] * 255.0 - 128.0, v[2] * 255.0 - 128.0];
        let n4 = 9usize;
        let mut a2b = Vec::with_capacity(n4.pow(4) * 3);
        for c in 0..n4 {
            for m in 0..n4 {
                for y in 0..n4 {
                    for k in 0..n4 {
                        let ink = [c, m, y, k].map(|v| v as f64 / (n4 - 1) as f64);
                        a2b.extend(enc(lab_of_linear(print(ink))).map(q));
                    }
                }
            }
        }
        let n3 = 17usize;
        let mut b2a = Vec::with_capacity(n3.pow(3) * 4);
        for l in 0..n3 {
            for a in 0..n3 {
                for b in 0..n3 {
                    let v = [l, a, b].map(|v| v as f64 / (n3 - 1) as f64);
                    let lin = linear_of_lab(dec(v)).map(|v| v.clamp(0.0, 1.0));
                    b2a.extend(separate(lin).map(q));
                }
            }
        }
        let lut = |inputs: u8, outputs: u8, grid: usize, clut: Vec<u16>| {
            LutWarehouse::Lut(LutDataType {
                num_input_channels: inputs,
                num_output_channels: outputs,
                num_clut_grid_points: grid as u8,
                matrix: Matrix3d::IDENTITY,
                num_input_table_entries: 2,
                num_output_table_entries: 2,
                input_table: identity_tables(inputs as usize),
                clut_table: LutStore::Store16(clut),
                output_table: identity_tables(outputs as usize),
                lut_type: LutType::Lut16,
            })
        };
        let to_pcs = lut(4, 3, n4, a2b);
        let from_pcs = lut(3, 4, n3, b2a);
        let mut p = ColorProfile::default();
        p.pcs = DataColorSpace::Lab;
        p.color_space = DataColorSpace::Cmyk;
        p.profile_class = ProfileClass::OutputDevice;
        p.white_point = Xyzd::new(0.9642, 1.0, 0.8249);
        p.media_white_point = Some(Xyzd::new(0.9642, 1.0, 0.8249));
        // Only A2B0 and B2A0, as some real profiles: they serve every
        // intent.
        p.lut_a_to_b_perceptual = Some(to_pcs);
        p.lut_b_to_a_perceptual = Some(from_pcs);
        p.description = Some(ProfileText::PlainString("Test press".into()));
        p.encode().expect("encode")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cmyk_profiles_separate_and_proof() {
        let bytes = testing::cmyk_profile();
        let p = CmykProfile::parse(&bytes).expect("parse");
        assert_eq!(p.description(), "Test press");
        // RGB profiles are not CMYK profiles.
        let rgb = crate::icc::profile_bytes(ColorSpace::Srgb).expect("srgb");
        assert!(matches!(
            CmykProfile::parse(&rgb),
            Err(IccError::Unsupported(_))
        ));

        let sep = p
            .separation(ColorSpace::Srgb, ProofIntent::RelativeColorimetric)
            .expect("separation");
        let ink = sep
            .convert(&[1.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.5, 0.5, 0.5, 1.0])
            .expect("convert");
        // White is paper; black uses the black ink; a mid gray is
        // printed with colored inks only.
        assert!(ink[..4].iter().all(|v| *v < 0.02), "{:?}", &ink[..4]);
        assert!(ink[7] > 0.9, "{:?}", &ink[4..8]);
        assert!(ink[11] < 0.05, "{:?}", &ink[8..]);

        let proof = p
            .proof(ColorSpace::Srgb, ProofIntent::RelativeColorimetric)
            .expect("proof");
        let r = proof
            .apply(&[
                [0.5, 0.5, 0.5],
                [0.6, 0.45, 0.4],
                [0.0, 0.0, 1.0],
                [1.0, 0.0, 0.0],
            ])
            .expect("apply");
        // In-gamut colors print as they are, within the tables' precision.
        for (i, c) in [[0.5f32, 0.5, 0.5], [0.6, 0.45, 0.4]].iter().enumerate() {
            assert!(!r[i].1, "{c:?} is in gamut");
            assert!(
                r[i].0.iter().zip(c).all(|(a, b)| (a - b).abs() < 0.03),
                "{:?} → {:?}",
                c,
                r[i].0
            );
        }
        // Saturated primaries need more than one ink can absorb.
        assert!(r[2].1 && r[3].1, "{:?}", &r[2..]);
        assert!(r[3].0[1] > 0.1, "the proof of red is duller: {:?}", r[3].0);
    }
}
