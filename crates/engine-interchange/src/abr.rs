//! Adobe Photoshop brush files (`.abr`).
//!
//! * Versions 1 and 2 (Photoshop 6 and earlier) list brushes one after
//!   another; sampled brushes are imported, computed ones are skipped
//!   (their round tip is trivial to recreate).
//! * Versions 6 and later keep the tip images in an `8BIM samp` section and
//!   the presets (name, tip shape and dynamics) in an `8BIM desc` action
//!   descriptor whose `sampledData` entries name the images by UUID.
//!
//! Tips are 8- or 16-bit grayscale, raw or PackBits-compressed per row.
//! Patterns (`patt`) used by brush textures are not imported. The input is
//! untrusted: sizes are bounded and every read is checked.

use crate::common::Cur;
use crate::descriptor::{self, Descriptor, Value};
use crate::packbits;
use engine_core::error::{EngineError, EngineResult};
use serde::Serialize;

/// Largest tip side imported.
pub const MAX_TIP_SIDE: u32 = 5000;
/// Most tips imported from one file.
pub const MAX_TIPS: usize = 2000;
/// Most decoded tip bytes imported from one file.
pub const MAX_TIP_BYTES: usize = 512 << 20;

/// A tip image: one coverage byte per pixel, 255 paints fully.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AbrTip {
    pub width: u32,
    pub height: u32,
    #[serde(skip)]
    pub data: Vec<u8>,
}

/// A brush tip and its settings.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct AbrShape {
    /// Index into [`AbrFile::tips`]; `None` is a computed round tip.
    pub tip: Option<usize>,
    pub diameter: f32,
    /// Computed tips, `0–1`.
    pub hardness: f32,
    /// Degrees, counterclockwise.
    pub angle: f32,
    /// `0–1`.
    pub roundness: f32,
    /// Fraction of the diameter.
    pub spacing: f32,
    pub flip_x: bool,
    pub flip_y: bool,
}

/// What drives a dynamic setting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum AbrControl {
    #[default]
    Off,
    Fade,
    Pressure,
    Tilt,
    /// A control RasterVeil does not have (stylus wheel, rotation…).
    Other,
}

/// One varying setting: random jitter (`0–1`) plus a control.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct AbrVariation {
    pub jitter: f32,
    pub control: AbrControl,
    /// Fade steps, when the control is `fade`.
    pub fade: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct AbrDual {
    pub shape: AbrShape,
    /// Photoshop's blend mode key (`Mltp`, `Drkn`, `Ovrl`, `CDdg`, `CBrn`,
    /// `linearBurn`, `hardMix`, `linearHeight`).
    pub mode: String,
    pub scatter: f32,
    pub both_axes: bool,
    pub count: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct AbrColor {
    pub fg_bg: AbrVariation,
    pub hue: f32,
    pub saturation: f32,
    pub brightness: f32,
    /// `−1–1`.
    pub purity: f32,
    pub per_tip: bool,
}

/// The dynamics of a preset; sections that are off are `None`.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct AbrDynamics {
    pub size: Option<AbrVariation>,
    pub min_size: f32,
    pub angle: Option<AbrVariation>,
    pub roundness: Option<AbrVariation>,
    pub min_roundness: f32,
    pub flip_x_jitter: bool,
    pub flip_y_jitter: bool,
    pub scatter: Option<f32>,
    pub both_axes: bool,
    pub count: u32,
    pub count_jitter: f32,
    pub opacity: Option<AbrVariation>,
    pub flow: Option<AbrVariation>,
    pub color: Option<AbrColor>,
    pub dual: Option<AbrDual>,
    /// The preset uses a texture (not imported).
    pub texture: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct AbrPreset {
    pub name: String,
    pub shape: AbrShape,
    pub dynamics: AbrDynamics,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct AbrFile {
    pub version: u16,
    pub presets: Vec<AbrPreset>,
    pub tips: Vec<AbrTip>,
    pub warnings: Vec<String>,
}

const LABEL: &str = "ABR";

fn err(msg: impl std::fmt::Display) -> EngineError {
    EngineError::Decode(format!("{LABEL}: {msg}"))
}

/// Reads an ABR file.
pub fn read_abr(bytes: &[u8]) -> EngineResult<AbrFile> {
    let mut c = Cur::new(LABEL, bytes);
    let version = c.u16()?;
    let mut file = AbrFile {
        version,
        ..AbrFile::default()
    };
    match version {
        1 | 2 => read_v12(&mut c, &mut file)?,
        6 | 7 | 10 => read_v6(&mut c, &mut file)?,
        v => return Err(err(format!("version {v} is not supported"))),
    }
    if file.presets.is_empty() {
        return Err(err("the file holds no brushes RasterVeil can import"));
    }
    Ok(file)
}

/// Decodes a tip image of `depth` bits, raw or PackBits per row, to 8 bits.
fn read_image(
    c: &mut Cur,
    width: u32,
    height: u32,
    depth: u16,
    file: &AbrFile,
) -> EngineResult<AbrTip> {
    if width == 0 || height == 0 || width > MAX_TIP_SIDE || height > MAX_TIP_SIDE {
        return Err(err(format!("a {width}×{height} tip is out of range")));
    }
    let bpp = match depth {
        8 => 1,
        16 => 2,
        d => return Err(err(format!("{d}-bit tips are not supported"))),
    };
    let held: usize = file.tips.iter().map(|t| t.data.len()).sum();
    let (w, h) = (width as usize, height as usize);
    if held + w * h > MAX_TIP_BYTES || file.tips.len() >= MAX_TIPS {
        return Err(err("the file holds more tip data than RasterVeil imports"));
    }
    let row = w * bpp;
    let compressed = c.u8()? != 0;
    let raw = if compressed {
        let mut lens = Vec::with_capacity(h);
        for _ in 0..h {
            lens.push(c.u16()? as usize);
        }
        let mut out = Vec::with_capacity(row * h);
        for n in lens {
            let packed = c.take(n)?;
            out.extend(packbits::unpack(packed, row).ok_or_else(|| err("a tip row is corrupt"))?);
        }
        out
    } else {
        c.take(row * h)?.to_vec()
    };
    let data = if bpp == 2 {
        raw.chunks_exact(2).map(|p| p[0]).collect()
    } else {
        raw
    };
    Ok(AbrTip {
        width,
        height,
        data,
    })
}

fn read_v12(c: &mut Cur, file: &mut AbrFile) -> EngineResult<()> {
    let count = c.u16()?;
    let mut computed = 0;
    for i in 0..count {
        let ty = c.u16()?;
        let size = c.u32()? as usize;
        let body = c.take(size)?;
        if ty != 2 {
            computed += 1;
            continue;
        }
        let mut b = Cur::new(LABEL, body);
        let _misc = b.u32()?;
        let spacing = b.u16()?;
        let name = if file.version == 2 {
            let n = b.u32()? as usize;
            if n > b.left() / 2 {
                return Err(err("a brush name is longer than the data"));
            }
            let units: Vec<u16> = b
                .take(n * 2)?
                .chunks_exact(2)
                .map(|p| u16::from_be_bytes([p[0], p[1]]))
                .collect();
            String::from_utf16_lossy(&units)
                .trim_end_matches('\0')
                .to_string()
        } else {
            String::new()
        };
        let _antialias = b.u8()?;
        b.skip(8)?; // bounds as 16-bit values
        let (top, left, bottom, right) = (b.i32()?, b.i32()?, b.i32()?, b.i32()?);
        let depth = b.u16()?;
        let (w, h) = (
            u32::try_from(right as i64 - left as i64).unwrap_or(0),
            u32::try_from(bottom as i64 - top as i64).unwrap_or(0),
        );
        match read_image(&mut b, w, h, depth, file) {
            Ok(tip) => {
                let diameter = tip.width.max(tip.height) as f32;
                file.tips.push(tip);
                file.presets.push(AbrPreset {
                    name: if name.is_empty() {
                        format!("Sampled Brush {}", i + 1)
                    } else {
                        name
                    },
                    shape: AbrShape {
                        tip: Some(file.tips.len() - 1),
                        diameter,
                        hardness: 1.0,
                        angle: 0.0,
                        roundness: 1.0,
                        spacing: (spacing as f32 / 100.0).clamp(0.01, 10.0),
                        flip_x: false,
                        flip_y: false,
                    },
                    dynamics: AbrDynamics::default(),
                });
            }
            Err(e) => file
                .warnings
                .push(format!("Brush {} was skipped: {e}", i + 1)),
        }
    }
    if computed > 0 {
        file.warnings.push(format!(
            "{computed} computed brushes were skipped; use the round tip instead"
        ));
    }
    Ok(())
}

fn read_v6(c: &mut Cur, file: &mut AbrFile) -> EngineResult<()> {
    let sub = c.u16()?;
    if sub != 1 && sub != 2 {
        return Err(err(format!("subversion {sub} is not supported")));
    }
    // Tips by UUID.
    let mut by_id: Vec<(String, usize)> = Vec::new();
    let mut desc: Option<Descriptor> = None;
    while c.left() >= 12 {
        if &c.key()? != b"8BIM" {
            return Err(err("a section has no 8BIM signature"));
        }
        let name = c.key()?;
        let size = c.u32()? as usize;
        let body = c.take(size.min(c.left()))?;
        match &name {
            b"samp" => read_samples(body, sub, file, &mut by_id)?,
            b"desc" => {
                let mut d = Cur::new(LABEL, body);
                let _version = d.u32()?;
                match descriptor::read(&mut d) {
                    Ok(v) => desc = Some(v),
                    Err(e) => file
                        .warnings
                        .push(format!("The brush settings could not be read: {e}")),
                }
            }
            b"patt" => file
                .warnings
                .push("Brush texture patterns are not imported".into()),
            _ => {}
        }
        // Sections are padded to even lengths.
        if size % 2 == 1 && c.left() > 0 && c.d[c.p] == 0 {
            c.skip(1)?;
        }
    }
    match desc.as_ref().and_then(|d| d.list("Brsh")) {
        Some(list) => {
            for v in list {
                let Value::Descriptor(p) = v else { continue };
                match preset(p, &by_id) {
                    Some(pr) => file.presets.push(pr),
                    None => file.warnings.push(format!(
                        "“{}” was skipped: its tip is missing",
                        p.text("Nm  ").unwrap_or("A brush")
                    )),
                }
            }
        }
        None => {
            // No presets: one default preset per tip.
            for (n, &(_, i)) in by_id.iter().enumerate() {
                let t = &file.tips[i];
                file.presets.push(AbrPreset {
                    name: format!("Sampled Brush {}", n + 1),
                    shape: AbrShape {
                        tip: Some(i),
                        diameter: t.width.max(t.height) as f32,
                        hardness: 1.0,
                        roundness: 1.0,
                        spacing: 0.25,
                        ..AbrShape::default()
                    },
                    dynamics: AbrDynamics::default(),
                });
            }
        }
    }
    Ok(())
}

fn read_samples(
    body: &[u8],
    sub: u16,
    file: &mut AbrFile,
    by_id: &mut Vec<(String, usize)>,
) -> EngineResult<()> {
    let mut s = Cur::new(LABEL, body);
    let mut n = 0;
    while s.left() >= 4 {
        let size = s.u32()? as usize;
        // Each sample is padded to a multiple of four bytes.
        let padded = size.div_ceil(4) * 4;
        let sample = s.take(size)?;
        s.skip((padded - size).min(s.left()))?;
        n += 1;
        let mut b = Cur::new(LABEL, sample);
        // A Pascal string holding the UUID, then data whose size depends
        // on the subversion.
        let id_len = b.u8()? as usize;
        let id: String = b.take(id_len)?.iter().map(|&c| c as char).collect();
        let header: usize = if sub == 1 { 47 } else { 301 };
        b.skip(
            header
                .checked_sub(1 + id_len)
                .ok_or_else(|| err("a tip identifier is too long"))?,
        )?;
        let (top, left, bottom, right) = (b.i32()?, b.i32()?, b.i32()?, b.i32()?);
        let depth = b.u16()?;
        let (w, h) = (
            u32::try_from(right as i64 - left as i64).unwrap_or(0),
            u32::try_from(bottom as i64 - top as i64).unwrap_or(0),
        );
        match read_image(&mut b, w, h, depth, file) {
            Ok(tip) => {
                file.tips.push(tip);
                by_id.push((id, file.tips.len() - 1));
            }
            Err(e) => file.warnings.push(format!("Tip {n} was skipped: {e}")),
        }
    }
    Ok(())
}

fn percent(d: &Descriptor, key: &str) -> Option<f32> {
    d.number(key).map(|v| v as f32 / 100.0)
}

fn tip_shape(b: &Descriptor, by_id: &[(String, usize)]) -> Option<AbrShape> {
    let tip = match b.text("sampledData") {
        Some(id) => Some(by_id.iter().find(|(k, _)| k == id)?.1),
        None => None,
    };
    Some(AbrShape {
        tip,
        diameter: b.number("Dmtr").unwrap_or(30.0).clamp(1.0, 5000.0) as f32,
        hardness: percent(b, "Hrdn").unwrap_or(1.0).clamp(0.0, 1.0),
        angle: b.number("Angl").unwrap_or(0.0) as f32,
        roundness: percent(b, "Rndn").unwrap_or(1.0).clamp(0.01, 1.0),
        spacing: percent(b, "Spcn").unwrap_or(0.25).clamp(0.01, 10.0),
        flip_x: b.bool("flipX").unwrap_or(false),
        flip_y: b.bool("flipY").unwrap_or(false),
    })
}

fn variation(d: &Descriptor, key: &str) -> AbrVariation {
    let Some(v) = d.descriptor(key) else {
        return AbrVariation::default();
    };
    AbrVariation {
        jitter: percent(v, "jitter").unwrap_or(0.0).clamp(0.0, 1.0),
        control: match v.number("bVTy").unwrap_or(0.0) as i32 {
            0 => AbrControl::Off,
            1 => AbrControl::Fade,
            2 => AbrControl::Pressure,
            3 => AbrControl::Tilt,
            _ => AbrControl::Other,
        },
        fade: v.number("fStp").unwrap_or(25.0).clamp(1.0, 9999.0) as u32,
    }
}

fn preset(p: &Descriptor, by_id: &[(String, usize)]) -> Option<AbrPreset> {
    let name = p.text("Nm  ").unwrap_or("Brush").to_string();
    let shape = tip_shape(p.descriptor("Brsh")?, by_id)?;
    let on = |key: &str| p.bool(key).unwrap_or(false);
    let mut dy = AbrDynamics {
        count: 1,
        ..AbrDynamics::default()
    };
    if on("useTipDynamics") {
        dy.size = Some(variation(p, "szVr"));
        dy.min_size = percent(p, "minimumDiameter").unwrap_or(0.0).clamp(0.0, 1.0);
        dy.angle = Some(variation(p, "angleDynamics"));
        dy.roundness = Some(variation(p, "roundnessDynamics"));
        dy.min_roundness = percent(p, "minimumRoundness")
            .unwrap_or(0.25)
            .clamp(0.0, 1.0);
        dy.flip_x_jitter = on("flipX");
        dy.flip_y_jitter = on("flipY");
    }
    if on("useScatter") {
        // Scatter goes up to 1000 %.
        let s = p
            .descriptor("scatterDynamics")
            .and_then(|v| v.number("jitter"))
            .unwrap_or(0.0);
        dy.scatter = Some((s as f32 / 100.0).clamp(0.0, 10.0));
        dy.both_axes = on("bothAxes");
        dy.count = p.number("Cnt ").unwrap_or(1.0).clamp(1.0, 16.0) as u32;
        dy.count_jitter = variation(p, "countDynamics").jitter;
    }
    if on("usePaintDynamics") {
        dy.opacity = Some(variation(p, "opVr"));
        dy.flow = Some(variation(p, "prVr"));
    }
    if on("useColorDynamics") {
        dy.color = Some(AbrColor {
            fg_bg: variation(p, "clVr"),
            hue: percent(p, "H   ").unwrap_or(0.0).clamp(0.0, 1.0),
            saturation: percent(p, "Strt").unwrap_or(0.0).clamp(0.0, 1.0),
            brightness: percent(p, "Brgh").unwrap_or(0.0).clamp(0.0, 1.0),
            purity: percent(p, "purity").unwrap_or(0.0).clamp(-1.0, 1.0),
            per_tip: p.bool("colorDynamicsPerTip").unwrap_or(true),
        });
    }
    if let Some(d) = p.descriptor("dualBrush")
        && d.bool("useDualBrush").unwrap_or(false)
        && let Some(s) = d.descriptor("Brsh").and_then(|b| tip_shape(b, by_id))
    {
        dy.dual = Some(AbrDual {
            shape: s,
            mode: d.enumerated("BlnM").unwrap_or("Mltp").to_string(),
            scatter: d
                .descriptor("scatterDynamics")
                .and_then(|v| v.number("jitter"))
                .map_or(0.0, |v| (v as f32 / 100.0).clamp(0.0, 10.0)),
            both_axes: d.bool("bothAxes").unwrap_or(false),
            count: d.number("Cnt ").unwrap_or(1.0).clamp(1.0, 16.0) as u32,
        });
    }
    dy.texture = on("useTexture");
    Some(AbrPreset {
        name,
        shape,
        dynamics: dy,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::descriptor::write;

    fn be16(v: u16) -> [u8; 2] {
        v.to_be_bytes()
    }
    fn be32(v: u32) -> [u8; 4] {
        v.to_be_bytes()
    }

    /// A 3×2 tip, rows packed with PackBits.
    fn packed_image(out: &mut Vec<u8>) {
        out.push(1); // compressed
        let rows: [&[u8]; 2] = [&[0, 128, 255], &[255, 255, 255]];
        let mut packed = Vec::new();
        for r in rows {
            let mut p = Vec::new();
            packbits::pack(r, &mut p);
            out.extend_from_slice(&be16(p.len() as u16));
            packed.push(p);
        }
        for p in packed {
            out.extend_from_slice(&p);
        }
    }

    fn v2_file() -> Vec<u8> {
        v2_file_with_right(23)
    }

    fn v2_file_with_right(right: u32) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(&be32(0)); // misc
        body.extend_from_slice(&be16(40)); // spacing %
        write::unicode(&mut body, "Chalk\0");
        body.push(1); // antialias
        body.extend_from_slice(&[0; 8]);
        for v in [10u32, 20, 12, right] {
            body.extend_from_slice(&be32(v)); // top, left, bottom, right
        }
        body.extend_from_slice(&be16(8));
        packed_image(&mut body);
        let mut f = Vec::new();
        f.extend_from_slice(&be16(2));
        f.extend_from_slice(&be16(2));
        // A computed brush, skipped.
        f.extend_from_slice(&be16(1));
        f.extend_from_slice(&be32(4));
        f.extend_from_slice(&[0; 4]);
        f.extend_from_slice(&be16(2));
        f.extend_from_slice(&be32(body.len() as u32));
        f.extend_from_slice(&body);
        f
    }

    #[test]
    fn reads_version_2_sampled_brushes() {
        let f = read_abr(&v2_file()).expect("abr");
        assert_eq!(f.version, 2);
        assert_eq!(f.presets.len(), 1);
        let p = &f.presets[0];
        assert_eq!(p.name, "Chalk");
        assert_eq!(p.shape.spacing, 0.4);
        assert_eq!(p.shape.diameter, 3.0);
        let t = &f.tips[p.shape.tip.expect("tip")];
        assert_eq!((t.width, t.height), (3, 2));
        assert_eq!(t.data, vec![0, 128, 255, 255, 255, 255]);
        assert_eq!(f.warnings.len(), 1, "{:?}", f.warnings);
    }

    fn section(out: &mut Vec<u8>, name: &[u8; 4], body: &[u8]) {
        out.extend_from_slice(b"8BIM");
        out.extend_from_slice(name);
        out.extend_from_slice(&be32(body.len() as u32));
        out.extend_from_slice(body);
    }

    fn v6_file(uuid: &str) -> Vec<u8> {
        // Sample: Pascal UUID, padding to 47 bytes, bounds, depth, image.
        let mut sample = Vec::new();
        sample.push(uuid.len() as u8);
        sample.extend_from_slice(uuid.as_bytes());
        sample.extend_from_slice(&vec![0; 47 - 1 - uuid.len()]);
        for v in [0u32, 0, 2, 3] {
            sample.extend_from_slice(&be32(v));
        }
        sample.extend_from_slice(&be16(16));
        sample.push(0); // raw
        sample.extend_from_slice(&[0, 1, 0x80, 0, 0xFF, 0xFF, 0xFF, 0, 0x10, 0, 0, 0]);
        let mut samp = Vec::new();
        samp.extend_from_slice(&be32(sample.len() as u32));
        samp.extend_from_slice(&sample);
        while samp.len() % 4 != 0 {
            samp.push(0);
        }

        let pct = |v: f64| Value::UnitFloat {
            unit: "#Prc".into(),
            value: v,
        };
        let px = |v: f64| Value::UnitFloat {
            unit: "#Pxl".into(),
            value: v,
        };
        let d = |class: &str, items: Vec<(&str, Value)>| {
            Value::Descriptor(Descriptor {
                class: class.into(),
                items: items.into_iter().map(|(k, v)| (k.to_string(), v)).collect(),
            })
        };
        let sampled = d(
            "sampledBrush",
            vec![
                ("Dmtr", px(60.0)),
                (
                    "Angl",
                    Value::UnitFloat {
                        unit: "#Ang".into(),
                        value: 30.0,
                    },
                ),
                ("Rndn", pct(50.0)),
                ("Spcn", pct(15.0)),
                ("flipX", Value::Bool(true)),
                ("sampledData", Value::Text(uuid.into())),
            ],
        );
        let computed = d(
            "computedBrush",
            vec![("Dmtr", px(12.0)), ("Hrdn", pct(0.0)), ("Spcn", pct(25.0))],
        );
        let variation = |jitter: f64, control: i32| {
            d(
                "brVr",
                vec![
                    ("bVTy", Value::Integer(control)),
                    ("fStp", Value::Integer(40)),
                    ("jitter", pct(jitter)),
                ],
            )
        };
        let presets = Value::List(vec![
            d(
                "brushPreset",
                vec![
                    ("Nm  ", Value::Text("Leaf".into())),
                    ("Brsh", sampled),
                    ("useTipDynamics", Value::Bool(true)),
                    ("szVr", variation(20.0, 2)),
                    ("minimumDiameter", pct(10.0)),
                    ("angleDynamics", variation(50.0, 0)),
                    ("roundnessDynamics", variation(0.0, 0)),
                    ("useScatter", Value::Bool(true)),
                    ("scatterDynamics", variation(150.0, 0)),
                    ("Cnt ", Value::Integer(3)),
                    ("bothAxes", Value::Bool(true)),
                    ("usePaintDynamics", Value::Bool(true)),
                    ("opVr", variation(30.0, 1)),
                    ("prVr", variation(0.0, 2)),
                    ("useColorDynamics", Value::Bool(true)),
                    ("clVr", variation(100.0, 0)),
                    ("H   ", pct(10.0)),
                    ("purity", pct(-50.0)),
                    (
                        "dualBrush",
                        d(
                            "dualBrush",
                            vec![
                                ("useDualBrush", Value::Bool(true)),
                                ("Brsh", computed.clone()),
                                (
                                    "BlnM",
                                    Value::Enum {
                                        type_id: "BlnM".into(),
                                        value: "Drkn".into(),
                                    },
                                ),
                                ("Cnt ", Value::Integer(2)),
                            ],
                        ),
                    ),
                ],
            ),
            d(
                "brushPreset",
                vec![
                    ("Nm  ", Value::Text("Hard Round".into())),
                    ("Brsh", computed),
                ],
            ),
            d(
                "brushPreset",
                vec![
                    ("Nm  ", Value::Text("Missing".into())),
                    (
                        "Brsh",
                        d(
                            "sampledBrush",
                            vec![("sampledData", Value::Text("nope".into()))],
                        ),
                    ),
                ],
            ),
        ]);
        let mut desc = Vec::new();
        desc.extend_from_slice(&be32(16));
        write::descriptor(&mut desc, "null", &[("Brsh", presets)]);

        let mut f = Vec::new();
        f.extend_from_slice(&be16(6));
        f.extend_from_slice(&be16(1));
        section(&mut f, b"samp", &samp);
        section(&mut f, b"desc", &desc);
        f
    }

    #[test]
    fn reads_version_6_presets_and_dynamics() {
        let uuid = "8f9d5b0a-1c2e-4f3a-9b8c-7d6e5f4a3b2c";
        let f = read_abr(&v6_file(uuid)).expect("abr");
        assert_eq!(f.tips.len(), 1);
        assert_eq!((f.tips[0].width, f.tips[0].height), (3, 2));
        // 16-bit samples keep their high byte.
        assert_eq!(f.tips[0].data, vec![0, 128, 255, 255, 16, 0]);
        assert_eq!(f.presets.len(), 2);
        assert!(f.warnings.iter().any(|w| w.contains("Missing")));

        let leaf = &f.presets[0];
        assert_eq!(leaf.name, "Leaf");
        assert_eq!(leaf.shape.tip, Some(0));
        assert_eq!(leaf.shape.diameter, 60.0);
        assert_eq!(leaf.shape.angle, 30.0);
        assert_eq!(leaf.shape.roundness, 0.5);
        assert_eq!(leaf.shape.spacing, 0.15);
        assert!(leaf.shape.flip_x);
        let dy = &leaf.dynamics;
        let size = dy.size.expect("size");
        assert_eq!((size.jitter, size.control), (0.2, AbrControl::Pressure));
        assert_eq!(dy.min_size, 0.1);
        assert_eq!(dy.angle.expect("angle").jitter, 0.5);
        assert_eq!(dy.scatter, Some(1.5));
        assert!(dy.both_axes);
        assert_eq!(dy.count, 3);
        let op = dy.opacity.expect("opacity");
        assert_eq!(
            (op.jitter, op.control, op.fade),
            (0.3, AbrControl::Fade, 40)
        );
        assert_eq!(dy.flow.expect("flow").control, AbrControl::Pressure);
        let color = dy.color.as_ref().expect("color");
        assert_eq!(
            (color.fg_bg.jitter, color.hue, color.purity),
            (1.0, 0.1, -0.5)
        );
        let dual = dy.dual.as_ref().expect("dual");
        assert_eq!(dual.mode, "Drkn");
        assert_eq!(dual.count, 2);
        assert_eq!(dual.shape.tip, None);
        assert_eq!(dual.shape.diameter, 12.0);

        let round = &f.presets[1];
        assert_eq!(round.name, "Hard Round");
        assert_eq!(round.shape.tip, None);
        assert_eq!(round.shape.hardness, 0.0);
        assert_eq!(round.dynamics.size, None);
    }

    #[test]
    fn rejects_bad_files() {
        assert!(read_abr(&[]).is_err());
        assert!(read_abr(&[0, 9, 0, 0]).is_err());
        for f in [v2_file(), v6_file("abc")] {
            // Truncations never panic.
            for n in 0..f.len() {
                let _ = read_abr(&f[..n]);
            }
        }
        // A tip larger than the limit is skipped, leaving nothing to import.
        let big = v2_file_with_right(20 + MAX_TIP_SIDE + 100);
        assert!(read_abr(&big).is_err());
    }
}
