//! Color management at the engine's boundaries: embedded ICC profiles when
//! images are opened or placed, profiles and sRGB conversion on export.
//! See `docs/architecture/color-management.md`.

use engine_color::icc::{IccError, Profile, ProfileKind};
use engine_color::spaces::Conversion;
use engine_color::{ColorSpace, PixelConverter};
use engine_core::error::{EngineError, EngineResult};
use engine_document::Document;
use engine_document::layer::LayerKind;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

/// What opening or placing an image does with an embedded profile that is
/// not one of the built-in working spaces.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProfilePolicy {
    /// Convert the pixels into a built-in working space.
    #[default]
    Convert,
    /// Keep the pixel values and the profile, without color management.
    Keep,
}

impl ProfilePolicy {
    pub fn parse(s: &str) -> EngineResult<Self> {
        match s {
            "" | "convert" => Ok(ProfilePolicy::Convert),
            "keep" => Ok(ProfilePolicy::Keep),
            other => Err(EngineError::InvalidParameter(format!(
                "unknown profile policy “{other}”"
            ))),
        }
    }
}

/// How the pixels of an incoming image are encoded.
enum Source {
    /// In a built-in space: untagged images (sRGB), unreadable or
    /// unusable profiles (sRGB), and profiles that reproduce a built-in
    /// space (`matched`).
    Space { space: ColorSpace, matched: bool },
    /// Described by a profile the policy says to keep, unapplied.
    Kept,
    /// Described by a profile to convert from.
    Profile(Box<Profile>),
}

pub(crate) fn color_err(e: IccError) -> EngineError {
    EngineError::InvalidParameter(e.to_string())
}

/// Classifies an embedded profile. `neutral` reports whether the pixels
/// are gray (R = G = B), which a gray profile requires.
fn classify(
    icc: Option<&[u8]>,
    policy: ProfilePolicy,
    neutral: impl FnOnce() -> bool,
    notes: &mut Vec<String>,
) -> Source {
    let unmatched = Source::Space {
        space: ColorSpace::Srgb,
        matched: false,
    };
    let Some(bytes) = icc else {
        return unmatched;
    };
    let p = match Profile::parse(bytes) {
        Ok(p) => p,
        Err(e) => {
            notes.push(format!(
                "The embedded color profile was ignored ({e}); the pixels are treated as sRGB."
            ));
            return unmatched;
        }
    };
    let info = p.info();
    if info.kind == ProfileKind::Gray && !neutral() {
        notes.push(format!(
            "The embedded profile “{}” is for grayscale images, but the image has color; it was ignored and the pixels are treated as sRGB.",
            info.description
        ));
        return unmatched;
    }
    if let Some(space) = info.matches {
        return Source::Space {
            space,
            matched: true,
        };
    }
    match policy {
        ProfilePolicy::Keep => {
            notes.push(format!(
                "The embedded profile “{}” was not applied (Edit ▸ Preferences ▸ Color): the pixel values are used unchanged, as if they were in the working space.",
                info.description
            ));
            Source::Kept
        }
        ProfilePolicy::Convert => Source::Profile(Box::new(p)),
    }
}

/// Whether every visible pixel of the document's raster content is gray.
fn document_is_neutral(doc: &Document) -> bool {
    doc.layers().all(|l| {
        let grid = match &l.kind {
            LayerKind::Raster(r) => &r.pixels,
            LayerKind::SmartObject(s) => &s.source.pixels,
            _ => return true,
        };
        grid.coords().into_iter().all(|c| {
            let Ok(mut buf) = engine_core::buffer::ImageBuf::new(c.rect()) else {
                return false;
            };
            grid.read_into(&mut buf, (0, 0));
            buf.data
                .chunks_exact(4)
                .all(|p| (p[0] - p[1]).abs() < 1e-6 && (p[1] - p[2]).abs() < 1e-6)
        })
    })
}

/// Applies the embedded profile of a document that was just opened (its
/// history is cleared afterwards). A profile that reproduces a built-in
/// space tags the document with it and is kept. Otherwise, per `policy`,
/// the pixels are converted into the smallest built-in space that holds
/// the profile's gamut, or kept unmanaged.
/// Drops an embedded gray profile kept after opening: the document's
/// pixels are RGB, which it cannot describe. Gray files get a profile with
/// the working space's tone curve when they are saved.
pub fn drop_gray_profile(doc: &mut Document) {
    if doc
        .metadata
        .icc_profile
        .as_ref()
        .is_some_and(|p| p.get(16..20) == Some(b"GRAY"))
    {
        doc.metadata.icc_profile = None;
    }
}

pub fn manage_opened(
    doc: &mut Document,
    policy: ProfilePolicy,
    notes: &mut Vec<String>,
) -> EngineResult<()> {
    let icc = doc.metadata.icc_profile.clone();
    match classify(
        icc.as_deref().map(Vec::as_slice),
        policy,
        || document_is_neutral(doc),
        notes,
    ) {
        Source::Space { space, matched } => {
            doc.color_space = space;
            if matched && space != ColorSpace::Srgb {
                notes.push(format!(
                    "The embedded profile describes {}; the document uses that working space.",
                    space.label()
                ));
            }
            if !matched {
                // Unreadable or inapplicable: it would mislabel exports.
                doc.metadata.icc_profile = None;
            }
        }
        Source::Kept => notes
            .push("The profile is kept with the document; Image ▸ Color Space applies it.".into()),
        Source::Profile(p) => {
            let space = p.suggested_space();
            let conv = p.converter(space).map_err(color_err)?;
            doc.transact("Convert from Profile", |d| d.convert_with(&conv, space))?;
            notes.push(format!(
                "Converted from the embedded profile “{}” to {}.",
                p.info().description,
                space.label()
            ));
        }
    }
    Ok(())
}

/// The conversion that brings an image's pixels into a document's working
/// space `to`, or `None` when they are already in it (or kept unmanaged).
pub fn into_space(
    icc: Option<&[u8]>,
    policy: ProfilePolicy,
    neutral: impl FnOnce() -> bool,
    to: ColorSpace,
    notes: &mut Vec<String>,
) -> EngineResult<Option<Box<dyn PixelConverter>>> {
    Ok(match classify(icc, policy, neutral, notes) {
        Source::Space { space: from, .. } if from == to => None,
        Source::Space { space: from, .. } => {
            notes.push(format!(
                "The image was converted from {} to the document's {}.",
                from.label(),
                to.label()
            ));
            Some(Box::new(Conversion::new(from, to)))
        }
        Source::Kept => None,
        Source::Profile(p) => {
            notes.push(format!(
                "The image was converted from its embedded profile “{}” to the document's {}.",
                p.info().description,
                to.label()
            ));
            Some(Box::new(p.converter(to).map_err(color_err)?))
        }
    })
}

/// The profile a document keeps without applying it: present, readable,
/// and not a description of the document's working space.
pub(crate) fn kept_profile(doc: &Document) -> Option<Profile> {
    let bytes = doc.metadata.icc_profile.as_deref()?;
    Profile::parse(bytes)
        .ok()
        .filter(|p| p.info().matches != Some(doc.color_space))
}

/// The conversion from the document's pixels into `to`: from a kept
/// profile when there is one, otherwise from the working space. `None` when
/// nothing changes.
pub fn document_converter(
    doc: &Document,
    to: ColorSpace,
) -> EngineResult<Option<Box<dyn PixelConverter>>> {
    if let Some(p) = kept_profile(doc) {
        return Ok(Some(Box::new(p.converter(to).map_err(color_err)?)));
    }
    Ok((doc.color_space != to).then(|| Box::new(Conversion::new(doc.color_space, to)) as _))
}

/// The profile to embed in an export whose pixels are in the document's
/// working space (`srgb`: converted to sRGB). The document's own profile
/// when it has one: it reproduces the working space, or describes kept
/// pixels. Otherwise a profile generated for the working space.
pub fn export_profile(doc: &Document, srgb: bool) -> EngineResult<Vec<u8>> {
    if srgb {
        return engine_color::icc::profile_bytes(ColorSpace::Srgb).map_err(color_err);
    }
    if let Some(p) = &doc.metadata.icc_profile {
        return Ok(p.to_vec());
    }
    engine_color::icc::profile_bytes(doc.color_space).map_err(color_err)
}

/// Cached description of a document's embedded profile, for document info
/// (parsing and matching a profile is too slow to repeat on every update).
#[derive(Default)]
pub struct ProfileInfoCache(Mutex<Option<CachedInfo>>);

/// The profile bytes and working space a description was made for.
type CachedInfo = (Arc<Vec<u8>>, ColorSpace, Value);

impl ProfileInfoCache {
    /// `{description, kind, version, matches, applied, suggested}`, or null
    /// without a profile. `applied` is false for a profile that is kept
    /// unapplied or cannot be read; `suggested` is the smallest built-in
    /// space that holds its gamut.
    pub fn info(&self, doc: &Document) -> Value {
        let Some(bytes) = doc.metadata.icc_profile.clone() else {
            return Value::Null;
        };
        let mut cache = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((b, space, v)) = cache.as_ref()
            && Arc::ptr_eq(b, &bytes)
            && *space == doc.color_space
        {
            return v.clone();
        }
        let v = match Profile::parse(&bytes) {
            Ok(p) => {
                let i = p.info();
                json!({
                    "description": i.description,
                    "kind": i.kind,
                    "version": i.version,
                    "matches": i.matches,
                    "applied": i.matches == Some(doc.color_space),
                    "suggested": p.suggested_space(),
                })
            }
            Err(e) => json!({
                "description": "Unreadable profile",
                "kind": Value::Null,
                "version": Value::Null,
                "matches": Value::Null,
                "applied": false,
                "suggested": Value::Null,
                "error": e.to_string(),
            }),
        };
        *cache = Some((bytes, doc.color_space, v.clone()));
        v
    }
}
