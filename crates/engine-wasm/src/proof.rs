//! View ▸ Proof Setup, Proof Colors and Gamut Warning, the CMYK readout of
//! the Info panel, and CMYK export. The CMYK profile is the user's: none is
//! built in.

use crate::color::{color_err, kept_profile};
use crate::host::{CHANNELS_NOT_SAVED, DocState, EngineHost, ExportOptions, export_pixels};
use engine_color::ColorSpace;
use engine_color::cmyk::{CmykProfile, ProofIntent, Separation};
use engine_color::lab::LabConverter;
use engine_core::error::{EngineError, EngineResult};
use engine_core::pixel::BitDepth;
use engine_document::ImageMode;
use engine_document::mode::{gray_of, rgb_to_cmyk};
use engine_render::display::ViewLut;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// Proof Colors and Gamut Warning of one document, and the intent of its
/// proof and CMYK readouts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProofView {
    #[serde(default)]
    pub colors: bool,
    #[serde(default)]
    pub gamut: bool,
    #[serde(default)]
    pub intent: ProofIntent,
}

/// The Proof Setup profile. `serial` tells profiles apart in cache keys.
pub struct Loaded {
    pub serial: u64,
    pub profile: CmykProfile,
}

static SERIAL: AtomicU64 = AtomicU64::new(1);

/// Photoshop's default gamut warning color, 50 % gray.
const WARNING: [u8; 3] = [128, 128, 128];

/// A document's view transforms (see [`view_lut`]), with their keys.
#[derive(Default)]
pub struct LutCache {
    frame: Option<(String, Arc<ViewLut>)>,
    thumbnail: Option<(String, Arc<ViewLut>)>,
}

/// The last separation made for readouts, with its space, intent and
/// profile.
#[derive(Default)]
pub struct SeparationCache(Option<((ColorSpace, ProofIntent, u64), Arc<Separation>)>);

/// The view transform of a document: Duotone inks, then the soft proof
/// (`profile`, when the document's Proof Colors or Gamut Warning is on).
/// `None` when pixels are shown as they are. Thumbnails get the inks only.
pub fn view_lut(
    profile: Option<&Loaded>,
    st: &mut DocState,
    thumbnail: bool,
) -> EngineResult<Option<Arc<ViewLut>>> {
    let duo = match st.doc.mode() {
        ImageMode::Duotone(d) => Some(d.clone()),
        _ => None,
    };
    let space = st.doc.color_space;
    let proof = if thumbnail {
        ProofView::default()
    } else {
        st.proof
    };
    let profile = profile.filter(|_| proof.colors || proof.gamut);
    let slot = if thumbnail {
        &mut st.view_luts.thumbnail
    } else {
        &mut st.view_luts.frame
    };
    if duo.is_none() && profile.is_none() {
        *slot = None;
        return Ok(None);
    }
    let key = serde_json::to_string(&(&duo, space, profile.map(|p| (p.serial, proof))))
        .unwrap_or_default();
    if let Some((k, l)) = slot.as_ref()
        && *k == key
    {
        return Ok(Some(l.clone()));
    }
    let mut colors = ViewLut::grid();
    if let Some(d) = &duo {
        for c in &mut colors {
            *c = d.render(gray_of(space, *c));
        }
    }
    let samples: Vec<([f32; 3], bool)> = match profile {
        Some(p) => p
            .profile
            .proof(space, proof.intent)
            .and_then(|pr| pr.apply(&colors))
            .map_err(color_err)?
            .into_iter()
            .zip(&colors)
            .map(|((shown, out), c)| (if proof.colors { shown } else { *c }, proof.gamut && out))
            .collect(),
        None => colors.into_iter().map(|c| (c, false)).collect(),
    };
    let lut = Arc::new(ViewLut::from_samples(WARNING, &samples));
    *slot = Some((key, lut.clone()));
    Ok(Some(lut))
}

impl EngineHost {
    /// View ▸ Proof Setup: loads a CMYK profile. Returns its description.
    pub fn set_proof_profile(&mut self, bytes: &[u8]) -> EngineResult<String> {
        let profile = CmykProfile::parse(bytes).map_err(color_err)?;
        let description = profile.description().to_string();
        self.proof_profile = Some(Arc::new(Loaded {
            serial: SERIAL.fetch_add(1, Ordering::Relaxed),
            profile,
        }));
        self.separation = SeparationCache::default();
        Ok(description)
    }

    /// Forgets the CMYK profile; proofs are turned off.
    pub fn clear_proof_profile(&mut self) {
        self.proof_profile = None;
        self.separation = SeparationCache::default();
        for st in self.docs.values_mut() {
            st.proof.colors = false;
            st.proof.gamut = false;
        }
    }

    /// Proof Colors, Gamut Warning and intent of a document's view. The
    /// transform is built now, so a failing profile is reported here.
    pub fn set_proof(&mut self, doc_id: u32, view: ProofView) -> EngineResult<()> {
        if (view.colors || view.gamut) && self.proof_profile.is_none() {
            return Err(EngineError::InvalidParameter(
                "choose a CMYK profile in View ▸ Proof Setup first".into(),
            ));
        }
        let profile = self.proof_profile.clone();
        let st = self.doc_mut(doc_id)?;
        let before = st.proof;
        st.proof = view;
        if let Err(e) = view_lut(profile.as_deref(), st, false) {
            st.proof = before;
            return Err(e);
        }
        Ok(())
    }

    /// The CMYK ink amounts (0–1) of a color in a document's space, with
    /// the Proof Setup profile and the document's proof intent. In CMYK
    /// Color mode without a Proof Setup profile, uses the document's
    /// analytical separation settings; otherwise returns `None`.
    pub fn cmyk_of(&mut self, doc_id: u32, rgb: [f32; 3]) -> EngineResult<Option<[f32; 4]>> {
        let Some(loaded) = self.proof_profile.clone() else {
            let st = self.doc(doc_id)?;
            if let ImageMode::Cmyk(s) = st.doc.mode() {
                return Ok(Some(rgb_to_cmyk(rgb, *s)));
            }
            return Ok(None);
        };
        let st = self.doc(doc_id)?;
        let key = (st.doc.color_space, st.proof.intent, loaded.serial);
        let sep = match &self.separation.0 {
            Some((k, s)) if *k == key => s.clone(),
            _ => {
                let s = Arc::new(loaded.profile.separation(key.0, key.1).map_err(color_err)?);
                self.separation.0 = Some((key, s.clone()));
                s
            }
        };
        let ink = sep
            .convert(&[rgb[0], rgb[1], rgb[2], 1.0])
            .map_err(color_err)?;
        Ok(Some([ink[0], ink[1], ink[2], ink[3]]))
    }

    /// CIE L*a*b* values (`[L*, a*, b*]`) of a color in the document's working space.
    pub fn lab_of(&self, doc_id: u32, rgb: [f32; 3]) -> EngineResult<[f32; 3]> {
        let st = self.doc(doc_id)?;
        Ok(LabConverter::new(st.doc.color_space).to_lab(rgb))
    }
}

/// Exports CMYK separations of the composite, flattened, as TIFF or PSD,
/// with the Proof Setup profile embedded.
pub fn export_cmyk(
    host: &mut EngineHost,
    doc_id: u32,
    opts: &ExportOptions,
    intent: ProofIntent,
) -> EngineResult<engine_codecs::Encoded> {
    let loaded = host.proof_profile.clone().ok_or_else(|| {
        EngineError::InvalidParameter("choose a CMYK profile in View ▸ Proof Setup first".into())
    })?;
    let format = opts.encode.format;
    if !matches!(
        format,
        engine_codecs::Format::Tiff | engine_codecs::Format::Psd
    ) {
        return Err(EngineError::InvalidParameter(
            "CMYK files are written as TIFF or PSD".into(),
        ));
    }
    let st = host.doc_mut(doc_id)?;
    let doc = &st.doc;
    let (mut buf, w, h) = export_pixels(doc, opts)?;
    let mut warnings = Vec::new();
    if let ImageMode::Duotone(d) = doc.mode() {
        for p in buf.data.chunks_exact_mut(4) {
            let c = d.render(p[0]);
            p[..3].copy_from_slice(&c);
        }
    }
    // Separations have no transparency: flatten over the background.
    let bg = opts.encode.background;
    if buf.data.chunks_exact(4).any(|p| p[3] < 1.0) {
        warnings.push(
            "CMYK files are written without transparency; transparent areas were filled with the background color."
                .to_string(),
        );
        for p in buf.data.chunks_exact_mut(4) {
            let a = p[3].clamp(0.0, 1.0);
            p[0] = p[0] * a + bg.r * (1.0 - a);
            p[1] = p[1] * a + bg.g * (1.0 - a);
            p[2] = p[2] * a + bg.b * (1.0 - a);
            p[3] = 1.0;
        }
    }
    // Pixels described by a kept profile are first brought into a space
    // wide enough for any press.
    let space = match kept_profile(doc) {
        Some(p) => {
            p.converter(ColorSpace::Rec2020)
                .and_then(|c| c.convert(&mut buf.data))
                .map_err(color_err)?;
            ColorSpace::Rec2020
        }
        None => doc.color_space,
    };
    let ink = loaded
        .profile
        .separation(space, intent)
        .and_then(|s| s.convert(&buf.data))
        .map_err(color_err)?;
    let sixteen = match opts.encode.depth.unwrap_or(doc.depth()) {
        BitDepth::U8 => false,
        BitDepth::U16 => true,
        BitDepth::F32 => {
            warnings.push("CMYK files are written with 16 bits per channel.".to_string());
            true
        }
    };
    let icc = opts
        .encode
        .embed_icc
        .then(|| loaded.profile.bytes().as_slice());
    let bytes = match format {
        engine_codecs::Format::Psd => {
            if doc.root().len() > 1 {
                warnings.push("CMYK PSD files are flattened.".to_string());
            }
            engine_interchange::psd::write_cmyk(w, h, doc.dpi, &ink, sixteen, icc)
        }
        _ => engine_codecs::encode_cmyk_tiff(w, h, &ink, sixteen, icc)?,
    };
    if !doc.channels().is_empty() {
        warnings.push(CHANNELS_NOT_SAVED.into());
    }
    Ok(engine_codecs::Encoded {
        bytes,
        mime: format.mime(),
        warnings,
    })
}
