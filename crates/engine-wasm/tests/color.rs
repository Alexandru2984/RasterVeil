//! Color management through the engine host: embedded ICC profiles when
//! opening and placing images, and profiles and sRGB conversion on export.

use engine_codecs::{DecodedImage, Pixels};
use engine_color::ColorSpace;
use engine_color::icc::{Profile, profile_bytes};
use engine_color::spaces::Conversion;
use engine_wasm::color::ProfilePolicy;
use engine_wasm::commands::Command;
use engine_wasm::host::{EngineHost, ExportOptions};
use moxcms::{ColorProfile, ProfileText, Xyzd, curve_from_gamma};
use serde_json::{Value, json};

/// Straight RGBA test pixels (2 × 2), one of them half transparent.
const PX: [[f32; 4]; 4] = [
    [0.8, 0.3, 0.1, 1.0],
    [0.2, 0.6, 0.9, 1.0],
    [0.5, 0.5, 0.5, 0.5],
    [1.0, 0.0, 0.0, 1.0],
];

/// 16-bit quantization step: tolerance for values that went through PNG.
const STEP: f32 = 1.5 / 65535.0;

fn png(pixels: &[[f32; 4]], icc: Option<&[u8]>) -> Vec<u8> {
    let data: Vec<u16> = pixels
        .iter()
        .flatten()
        .map(|v| (v * 65535.0).round() as u16)
        .collect();
    let opts: engine_codecs::EncodeOptions = serde_json::from_value(json!({
        "format": "png", "depth": "u16", "embed_icc": icc.is_some()
    }))
    .expect("options");
    engine_codecs::encode(2, 2, &Pixels::U16(data), icc, &opts)
        .expect("encode")
        .bytes
}

fn quantized() -> Vec<[f32; 4]> {
    PX.iter()
        .map(|p| p.map(|v| (v * 65535.0).round() / 65535.0))
        .collect()
}

/// A ProPhoto-like matrix profile: wider than every built-in space.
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

fn info(h: &EngineHost, doc: u32) -> Value {
    h.info(doc).expect("info")
}

fn export(h: &mut EngineHost, doc: u32, to_srgb: bool) -> (DecodedImage, Vec<String>) {
    let opts: ExportOptions = serde_json::from_value(json!({
        "format": "png", "depth": "u16", "embed_icc": true, "convert_to_srgb": to_srgb
    }))
    .expect("options");
    let out = h.export(doc, &opts).expect("export");
    let img =
        engine_codecs::decode(&out.bytes, &engine_codecs::DecodeLimits::default()).expect("decode");
    (img, out.warnings)
}

fn pixels(img: &DecodedImage) -> Vec<[f32; 4]> {
    (0..img.pixels.len_pixels())
        .map(|i| img.pixels.get(i))
        .collect()
}

fn assert_close(got: &[[f32; 4]], want: &[[f32; 4]], tol: f32, what: &str) {
    for (g, w) in got.iter().zip(want) {
        for k in 0..4 {
            assert!(
                (g[k] - w[k]).abs() <= tol,
                "{what}: got {g:?}, expected {w:?}"
            );
        }
    }
}

/// `conv` applied to the quantized test pixels.
fn converted(conv: &dyn engine_color::PixelConverter) -> Vec<[f32; 4]> {
    let mut v: Vec<f32> = quantized().into_iter().flatten().collect();
    conv.convert_straight(&mut v).expect("convert");
    v.chunks_exact(4)
        .map(|p| [p[0], p[1], p[2], p[3]])
        .collect()
}

#[test]
fn a_profile_of_a_built_in_space_tags_the_document_and_is_kept() {
    let adobe = profile_bytes(ColorSpace::AdobeRgb).expect("profile");
    let mut h = EngineHost::new();
    let (doc, warnings) = h
        .open_image(&png(&PX, Some(&adobe)), "a.png", ProfilePolicy::Convert)
        .expect("open");
    let i = info(&h, doc);
    assert_eq!(i["colorSpace"], "adobe-rgb");
    assert_eq!(i["iccProfile"]["matches"], "adobe-rgb");
    assert_eq!(i["iccProfile"]["applied"], true);
    assert!(
        warnings.iter().any(|w| w.contains("Adobe RGB")),
        "{warnings:?}"
    );

    // Exported unchanged, with the original profile.
    let (img, _) = export(&mut h, doc, false);
    assert_close(&pixels(&img), &quantized(), STEP, "unchanged");
    assert_eq!(img.icc_profile.as_deref(), Some(adobe.as_slice()));

    // Converted to sRGB for the web, with an sRGB profile.
    let (img, _) = export(&mut h, doc, true);
    let want = converted(&Conversion::new(ColorSpace::AdobeRgb, ColorSpace::Srgb));
    assert_close(&pixels(&img), &want, 2.0 * STEP, "to sRGB");
    let p = Profile::parse(img.icc_profile.as_deref().expect("profile")).expect("parse");
    assert_eq!(p.info().matches, Some(ColorSpace::Srgb));
}

#[test]
fn other_profiles_are_converted_into_the_smallest_space_holding_them() {
    let pro = prophoto();
    let mut h = EngineHost::new();
    let (doc, warnings) = h
        .open_image(&png(&PX, Some(&pro)), "p.png", ProfilePolicy::Convert)
        .expect("open");
    let i = info(&h, doc);
    assert_eq!(i["colorSpace"], "rec2020");
    assert_eq!(
        i["iccProfile"],
        Value::Null,
        "the profile no longer applies"
    );
    assert!(
        warnings.iter().any(|w| w
            .contains("Converted from the embedded profile “Test ProPhoto” to Rec. ITU-R BT.2020")),
        "{warnings:?}"
    );
    let profile = Profile::parse(&pro).expect("parse");
    let want = converted(&profile.converter(ColorSpace::Rec2020).expect("converter"));
    let (img, _) = export(&mut h, doc, false);
    assert_close(&pixels(&img), &want, 2.0 * STEP, "converted");
    assert!((want[0][0] - PX[0][0]).abs() > 0.01, "the values changed");
    // The neutral (half-transparent) pixel stays neutral, alpha unchanged.
    let g = want[2];
    assert!((g[0] - g[1]).abs() < 1e-3 && (g[1] - g[2]).abs() < 1e-3);
    assert!((g[3] - 0.5).abs() <= STEP);
    // Exports describe the new working space.
    let p = Profile::parse(img.icc_profile.as_deref().expect("profile")).expect("parse");
    assert_eq!(p.info().matches, Some(ColorSpace::Rec2020));
    // One undo step is not left behind by opening.
    assert_eq!(i["modified"], false);
}

#[test]
fn a_kept_profile_can_be_applied_later() {
    let pro = prophoto();
    let mut h = EngineHost::new();
    let (doc, warnings) = h
        .open_image(&png(&PX, Some(&pro)), "k.png", ProfilePolicy::Keep)
        .expect("open");
    assert!(
        warnings.iter().any(|w| w.contains("was not applied")),
        "{warnings:?}"
    );
    let i = info(&h, doc);
    assert_eq!(i["colorSpace"], "srgb");
    assert_eq!(i["iccProfile"]["description"], "Test ProPhoto");
    assert_eq!(i["iccProfile"]["applied"], false);
    let (img, _) = export(&mut h, doc, false);
    assert_close(&pixels(&img), &quantized(), STEP, "kept values");
    assert_eq!(
        img.icc_profile.as_deref(),
        Some(pro.as_slice()),
        "kept profile exported"
    );

    // Converting for the web starts from the kept profile, not from sRGB.
    let profile = Profile::parse(&pro).expect("parse");
    let (img, _) = export(&mut h, doc, true);
    let want = converted(&profile.converter(ColorSpace::Srgb).expect("converter"));
    assert_close(&pixels(&img), &want, 2.0 * STEP, "kept → sRGB");

    // Converting the document applies the kept profile, into the space the
    // document info suggests for it.
    assert_eq!(i["iccProfile"]["suggested"], "rec2020");
    let cmd: Command = serde_json::from_value(
        json!({"cmd": "set-color-space", "space": "rec2020", "convert": true}),
    )
    .expect("cmd");
    h.execute(doc, cmd).expect("apply");
    let i = info(&h, doc);
    assert_eq!(i["colorSpace"], "rec2020");
    assert_eq!(i["iccProfile"], Value::Null);
    let want = converted(&profile.converter(ColorSpace::Rec2020).expect("converter"));
    let (img, _) = export(&mut h, doc, false);
    assert_close(&pixels(&img), &want, 2.0 * STEP, "applied");

    // Undo restores the kept profile and the original values.
    let undo: Command = serde_json::from_value(json!({"cmd": "undo"})).expect("cmd");
    h.execute(doc, undo).expect("undo");
    let i = info(&h, doc);
    assert_eq!(i["colorSpace"], "srgb");
    assert_eq!(i["iccProfile"]["applied"], false);
}

#[test]
fn damaged_and_mismatched_profiles_are_ignored_safely() {
    let mut h = EngineHost::new();
    let junk = vec![b'x'; 300];
    let (doc, warnings) = h
        .open_image(&png(&PX, Some(&junk)), "j.png", ProfilePolicy::Convert)
        .expect("open");
    assert!(
        warnings.iter().any(|w| w.contains("ignored")),
        "{warnings:?}"
    );
    let i = info(&h, doc);
    assert_eq!(i["colorSpace"], "srgb");
    assert_eq!(
        i["iccProfile"],
        Value::Null,
        "a damaged profile is not exported"
    );
    let (img, _) = export(&mut h, doc, false);
    assert_close(&pixels(&img), &quantized(), STEP, "unchanged");

    // A gray profile on a color image does not describe it.
    let gray = ColorProfile::new_gray_with_gamma(2.2)
        .encode()
        .expect("encode");
    let (doc, warnings) = h
        .open_image(&png(&PX, Some(&gray)), "g.png", ProfilePolicy::Convert)
        .expect("open");
    assert!(
        warnings.iter().any(|w| w.contains("grayscale")),
        "{warnings:?}"
    );
    assert_eq!(info(&h, doc)["colorSpace"], "srgb");

    // On a gray image it is applied: neutral values, converted.
    let grays = [
        [0.5, 0.5, 0.5, 1.0],
        [0.2, 0.2, 0.2, 1.0],
        [1.0; 4],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let (doc, _) = h
        .open_image(&png(&grays, Some(&gray)), "n.png", ProfilePolicy::Convert)
        .expect("open");
    assert_eq!(info(&h, doc)["colorSpace"], "srgb");
    let (img, _) = export(&mut h, doc, false);
    let mid = pixels(&img)[0];
    let want = ColorSpace::Srgb.encode(0.5f32.powf(2.2));
    assert!(
        (mid[0] - want).abs() < 2e-3 && mid[0] == mid[1] && mid[1] == mid[2],
        "{mid:?}"
    );
}

#[test]
fn placed_images_are_converted_into_the_document_space() {
    let mut h = EngineHost::new();
    let doc = h
        .create_document("p3", 2, 2, Some(engine_core::pixel::BitDepth::U16), None)
        .expect("doc");
    let assign: Command = serde_json::from_value(
        json!({"cmd": "set-color-space", "space": "display-p3", "convert": false}),
    )
    .expect("cmd");
    h.execute(doc, assign).expect("assign");
    // Untagged: taken as sRGB.
    let (_, warnings) = h
        .import_layer(
            doc,
            &png(&PX, None),
            "untagged",
            false,
            ProfilePolicy::Convert,
        )
        .expect("place");
    assert!(
        warnings.iter().any(|w| w.contains("from sRGB")),
        "{warnings:?}"
    );
    let (img, _) = export(&mut h, doc, false);
    let want = converted(&Conversion::new(ColorSpace::Srgb, ColorSpace::DisplayP3));
    assert_close(&pixels(&img), &want, 2.0 * STEP, "placed sRGB");
}

#[test]
fn exports_name_their_profile_or_say_they_cannot() {
    let mut h = EngineHost::new();
    let (doc, _) = h
        .open_image(&png(&PX, None), "u.png", ProfilePolicy::Convert)
        .expect("open");
    // An untagged sRGB image exports with an sRGB profile when asked.
    let (img, _) = export(&mut h, doc, false);
    let p = Profile::parse(img.icc_profile.as_deref().expect("profile")).expect("parse");
    assert_eq!(p.info().matches, Some(ColorSpace::Srgb));
    // BMP cannot carry one.
    let opts: ExportOptions =
        serde_json::from_value(json!({"format": "bmp", "embed_icc": true})).expect("options");
    let out = h.export(doc, &opts).expect("export");
    assert!(
        out.warnings
            .iter()
            .any(|w| w.contains("cannot carry a color profile")),
        "{:?}",
        out.warnings
    );
    // WebP and TIFF carry it.
    for format in ["webp", "tiff"] {
        let opts: ExportOptions =
            serde_json::from_value(json!({"format": format, "embed_icc": true})).expect("options");
        let out = h.export(doc, &opts).expect("export");
        let img = engine_codecs::decode(&out.bytes, &engine_codecs::DecodeLimits::default())
            .expect("decode");
        assert!(img.icc_profile.is_some(), "{format} profile");
    }
}
