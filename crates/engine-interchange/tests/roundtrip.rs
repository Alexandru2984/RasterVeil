//! Export → import round trips for PSD and OpenRaster.

use engine_core::blend::BlendMode;
use engine_core::buffer::ImageBuf;
use engine_core::geom::IRect;
use engine_core::ids::LayerId;
use engine_core::mask::MaskGrid;
use engine_core::pixel::BitDepth;
use engine_document::Document;
use engine_document::layer::{Layer, LayerKind, LayerMask, RasterContent};
use engine_interchange::{Limits, ora, psd};
use engine_render::composite::{CompositeOptions, composite_region};

/// Straight RGBA gradient with partial transparency over `rect`.
fn pixels(rect: IRect, depth: BitDepth, seed: f32) -> RasterContent {
    let mut buf = ImageBuf::new(rect).expect("buf");
    for (i, p) in buf.data.chunks_exact_mut(4).enumerate() {
        let x = (i % rect.w as usize) as f32 / rect.w as f32;
        let y = (i / rect.w as usize) as f32 / rect.h as f32;
        let a = 0.25 + 0.75 * ((x + y + seed) * 0.5).fract();
        p.copy_from_slice(&[x * a, y * a, seed.fract() * a, a]);
    }
    let mut rc = RasterContent::new(depth);
    rc.pixels.write_from(&buf, rect, (0, 0));
    rc
}

fn add(doc: &mut Document, parent: Option<LayerId>, index: usize, mut l: Layer) -> LayerId {
    l.id = doc.alloc_id();
    let id = l.id;
    doc.insert_layer(l, parent, index).expect("insert");
    id
}

/// A document exercising groups, masks, blend modes, opacity, fill,
/// visibility, clipping and Unicode names.
fn sample(depth: BitDepth) -> Document {
    let mut doc = Document::new("sample", 300, 200, depth).expect("doc");
    doc.begin("setup");
    let tmp = LayerId(0);
    add(
        &mut doc,
        None,
        0,
        Layer::new(
            tmp,
            "Base",
            LayerKind::Raster(pixels(IRect::new(0, 0, 300, 200), depth, 0.1)),
        ),
    );
    let group = add(
        &mut doc,
        None,
        1,
        Layer::new(
            tmp,
            "Grüppe ✓",
            LayerKind::Group {
                children: vec![],
                pass_through: false,
                expanded: true,
            },
        ),
    );
    let mut a = Layer::new(
        tmp,
        "Multiply",
        LayerKind::Raster(pixels(IRect::new(-20, 30, 180, 120), depth, 0.4)),
    );
    a.blend_mode = BlendMode::Multiply;
    a.opacity = 0.6;
    let mut grid = MaskGrid::new(255);
    grid.fill_rect(IRect::new(0, 0, 60, 200), 0);
    a.mask = Some(LayerMask {
        grid,
        offset: (0, 0),
        enabled: true,
        linked: true,
        density: 1.0,
        feather: 0.0,
    });
    add(&mut doc, Some(group), 0, a);
    let mut b = Layer::new(
        tmp,
        "Clipped soft light",
        LayerKind::Raster(pixels(IRect::new(100, 50, 150, 100), depth, 0.7)),
    );
    b.blend_mode = BlendMode::SoftLight;
    b.clipped = true;
    // 0.6 = 153/255 is exact in PSD, which stores opacities as bytes.
    b.fill_opacity = 0.6;
    add(&mut doc, Some(group), 1, b);
    let mut hidden = Layer::new(
        tmp,
        "Hidden",
        LayerKind::Raster(pixels(IRect::new(10, 10, 40, 40), depth, 0.9)),
    );
    hidden.visible = false;
    add(&mut doc, None, 2, hidden);
    doc.commit();
    doc
}

fn names(doc: &Document, ids: &[LayerId], out: &mut Vec<String>) {
    for id in ids {
        let l = doc.layer(*id).expect("layer");
        out.push(l.name.clone());
        if let LayerKind::Group { children, .. } = &l.kind {
            out.push("[".into());
            names(doc, children, out);
            out.push("]".into());
        }
    }
}

fn find<'a>(doc: &'a Document, name: &str) -> &'a Layer {
    doc.layers()
        .find(|l| l.name == name)
        .expect("layer by name")
}

fn max_diff(a: &Document, b: &Document) -> f32 {
    let ca = composite_region(a, a.canvas_rect(), &CompositeOptions::default()).expect("a");
    let cb = composite_region(b, b.canvas_rect(), &CompositeOptions::default()).expect("b");
    ca.data
        .iter()
        .zip(cb.data.iter())
        .map(|(x, y)| (x - y).abs())
        .fold(0.0, f32::max)
}

#[test]
fn psd_round_trip_preserves_structure_and_pixels() {
    for depth in [BitDepth::U8, BitDepth::U16] {
        let doc = sample(depth);
        let out = psd::write(&doc).expect("write");
        assert_eq!(&out.bytes[..4], b"8BPS");
        let back = psd::read(&out.bytes, "back", &Limits::default())
            .expect("read")
            .document;
        assert_eq!(back.depth(), depth);
        assert_eq!((back.width(), back.height()), (300, 200));
        let (mut n1, mut n2) = (vec![], vec![]);
        names(&doc, doc.root(), &mut n1);
        names(&back, back.root(), &mut n2);
        assert_eq!(n1, n2, "layer tree");
        let m = find(&back, "Multiply");
        assert_eq!(m.blend_mode, BlendMode::Multiply);
        assert!((m.opacity - 0.6).abs() < 0.003);
        assert!(m.mask.is_some());
        let c = find(&back, "Clipped soft light");
        assert!(c.clipped);
        assert_eq!(c.blend_mode, BlendMode::SoftLight);
        assert!((c.fill_opacity - 0.6).abs() < 0.003);
        assert!(!find(&back, "Hidden").visible);
        let tol = if depth == BitDepth::U8 {
            3.0 / 255.0
        } else {
            2e-4
        };
        let d = max_diff(&doc, &back);
        assert!(d <= tol, "{depth:?}: composite differs by {d}");
    }
}

/// Adds two alpha channels: a hard square and a horizontal ramp.
fn add_channels(doc: &mut Document) {
    doc.transact("channels", |d| {
        let mut sq = MaskGrid::new(0);
        sq.fill_rect(IRect::new(20, 30, 40, 50), 255);
        let a = d.add_channel("Sky ✓", sq)?;
        let c = d.channel_mut(a)?;
        c.color = [0, 128, 255];
        c.opacity = 0.3;
        let mut ramp = engine_core::buffer::MaskBuf::new(IRect::new(0, 0, 300, 200), 0.0)?;
        for (i, v) in ramp.data.iter_mut().enumerate() {
            *v = (i % 300) as f32 / 299.0;
        }
        let mut g = MaskGrid::new(0);
        g.write_from(&ramp, ramp.rect, (0, 0));
        d.add_channel("Ramp", g)?;
        Ok(())
    })
    .expect("channels");
}

fn check_channels(back: &Document) {
    let ch = back.channels();
    assert_eq!(ch.len(), 2);
    assert_eq!(ch[0].name, "Sky ✓");
    assert_eq!((ch[0].color, ch[0].opacity), ([0, 128, 255], 0.3));
    assert_eq!((ch[0].mask.get(25, 35), ch[0].mask.get(10, 10)), (255, 0));
    assert_eq!(ch[1].name, "Ramp");
    for x in [0, 150, 299] {
        let want = (x as f32 / 299.0 * 255.0).round() as i32;
        assert!((ch[1].mask.get(x, 7) as i32 - want).abs() <= 1, "x={x}");
    }
}

#[test]
fn psd_round_trip_keeps_alpha_channels() {
    for depth in [BitDepth::U8, BitDepth::U16] {
        // Layered file: channels follow the composite's transparency.
        let mut doc = sample(depth);
        add_channels(&mut doc);
        let out = psd::write(&doc).expect("write");
        let back = psd::read(&out.bytes, "back", &Limits::default()).expect("read");
        check_channels(&back.document);
        assert!(back.warnings.is_empty(), "{:?}", back.warnings);
        // Flattened file: the transparency channel is unnamed and skipped.
        let mut flat = Document::new("flat", 300, 200, depth).expect("doc");
        add_channels(&mut flat);
        let out = psd::write(&flat).expect("write");
        let back = psd::read(&out.bytes, "back", &Limits::default()).expect("read");
        check_channels(&back.document);
        // Ids continue after the imported channels.
        let mut d = back.document;
        let id = d
            .transact("n", |d| d.add_channel("New", MaskGrid::new(0)))
            .expect("add");
        assert_eq!(id, 3);
    }
}

#[test]
fn ora_round_trip_preserves_structure_and_pixels() {
    for depth in [BitDepth::U8, BitDepth::U16] {
        let doc = sample(depth);
        let out = ora::write(&doc).expect("write");
        assert_eq!(&out.bytes[30..38], b"mimetype");
        assert!(
            out.warnings.iter().any(|w| w.contains("clipping")),
            "{:?}",
            out.warnings
        );
        let back = ora::read(&out.bytes, "back", &Limits::default())
            .expect("read")
            .document;
        assert_eq!(back.depth(), depth);
        let (mut n1, mut n2) = (vec![], vec![]);
        names(&doc, doc.root(), &mut n1);
        names(&back, back.root(), &mut n2);
        assert_eq!(n1, n2, "layer tree");
        assert_eq!(find(&back, "Multiply").blend_mode, BlendMode::Multiply);
        assert!(!find(&back, "Hidden").visible);
        // Without clipping the images differ; compare a document without it.
        let mut unclipped = sample(depth);
        unclipped.begin("unclip");
        let id = find(&unclipped, "Clipped soft light").id;
        unclipped.layer_mut(id).expect("l").clipped = false;
        unclipped.commit();
        let tol = if depth == BitDepth::U8 {
            3.0 / 255.0
        } else {
            2e-4
        };
        let d = max_diff(&unclipped, &back);
        assert!(d <= tol, "{depth:?}: composite differs by {d}");
    }
}

#[test]
fn malformed_input_is_rejected_without_panicking() {
    let doc = sample(BitDepth::U8);
    let psd_bytes = psd::write(&doc).expect("psd").bytes;
    let ora_bytes = ora::write(&doc).expect("ora").bytes;
    let limits = Limits::default();
    for cut in [0, 10, 26, 40, 100, psd_bytes.len() / 2, psd_bytes.len() - 1] {
        let _ = psd::read(&psd_bytes[..cut], "x", &limits);
    }
    for cut in [0, 10, 50, ora_bytes.len() / 2, ora_bytes.len() - 1] {
        let _ = ora::read(&ora_bytes[..cut], "x", &limits);
    }
    let mut flipped = psd_bytes.clone();
    for i in (30..flipped.len()).step_by(97) {
        flipped[i] ^= 0x5a;
    }
    let _ = psd::read(&flipped, "x", &limits);
    let small = Limits {
        max_dimension: 100,
        ..Limits::default()
    };
    assert!(psd::read(&psd_bytes, "x", &small).is_err());
    assert!(ora::read(&ora_bytes, "x", &small).is_err());
}

/// Grays every color of the document and sets Grayscale, as Image ▸ Mode does.
struct Gray;
impl engine_color::PixelConverter for Gray {
    fn convert_straight(&self, rgba: &mut [f32]) -> Result<(), engine_color::icc::IccError> {
        for p in rgba.chunks_exact_mut(4) {
            let g =
                engine_document::mode::gray_of(engine_color::ColorSpace::Srgb, [p[0], p[1], p[2]]);
            p[..3].fill(g);
        }
        Ok(())
    }
}

#[test]
fn psd_round_trip_keeps_grayscale_and_indexed_modes() {
    use engine_document::mode::{ImageMode, IndexedColors};
    let mut doc = sample(BitDepth::U8);
    doc.transact("gray", |d| {
        d.map_colors(&Gray)?;
        d.set_mode(ImageMode::Grayscale)
    })
    .expect("gray");
    let out = psd::write(&doc).expect("write");
    // Mode 1, two channels (gray and transparency).
    assert_eq!(u16::from_be_bytes([out.bytes[24], out.bytes[25]]), 1);
    assert_eq!(u16::from_be_bytes([out.bytes[12], out.bytes[13]]), 2);
    let back = psd::read(&out.bytes, "back", &Limits::default())
        .expect("read")
        .document;
    assert_eq!(back.mode(), &ImageMode::Grayscale);
    let (mut n1, mut n2) = (vec![], vec![]);
    names(&doc, doc.root(), &mut n1);
    names(&back, back.root(), &mut n2);
    assert_eq!(n1, n2, "layer tree");
    let d = max_diff(&doc, &back);
    assert!(d <= 3.0 / 255.0, "composite differs by {d}");

    // Indexed: a flat image on a three-color table with transparency.
    let mut doc = Document::new("i", 40, 20, BitDepth::U8).expect("doc");
    let table = vec![[255, 0, 0], [0, 128, 0], [0, 0, 255]];
    doc.transact("setup", |d| {
        let id = d.alloc_id();
        let mut rc = RasterContent::new(BitDepth::U8);
        let mut b = ImageBuf::new(IRect::new(0, 0, 40, 20))?;
        for y in 0..20 {
            for x in 0..40 {
                let c = table[(x / 10) as usize % 3];
                let a = if x >= 30 { 0.0 } else { 1.0 };
                b.set(
                    x,
                    y,
                    [
                        c[0] as f32 / 255.0 * a,
                        c[1] as f32 / 255.0 * a,
                        c[2] as f32 / 255.0 * a,
                        a,
                    ],
                );
            }
        }
        rc.pixels.write_from(&b, b.rect, (0, 0));
        d.insert_above(Layer::new(id, "Index", LayerKind::Raster(rc)), None)?;
        d.set_mode(ImageMode::Indexed(IndexedColors {
            palette: table.clone(),
            transparency: true,
        }))
    })
    .expect("indexed");
    let out = psd::write(&doc).expect("write");
    assert_eq!(u16::from_be_bytes([out.bytes[24], out.bytes[25]]), 2);
    let back = psd::read(&out.bytes, "back", &Limits::default())
        .expect("read")
        .document;
    assert_eq!(
        back.mode(),
        &ImageMode::Indexed(IndexedColors {
            palette: table,
            transparency: true
        })
    );
    assert_eq!(max_diff(&doc, &back), 0.0);
}

#[test]
fn psd_round_trip_keeps_lab_and_cmyk_modes() {
    use engine_document::mode::{CmykSettings, ImageMode, Projector};
    // Layered Lab PSD (8-bit and 16-bit).
    for depth in [BitDepth::U8, BitDepth::U16] {
        let mut doc = sample(depth);
        doc.transact("lab", |d| d.set_mode(ImageMode::Lab))
            .expect("lab");
        let out = psd::write(&doc).expect("write lab");
        // Mode 9 (Lab), 4 channels (L, a, b, alpha).
        assert_eq!(u16::from_be_bytes([out.bytes[24], out.bytes[25]]), 9);
        assert_eq!(u16::from_be_bytes([out.bytes[12], out.bytes[13]]), 4);
        let back = psd::read(&out.bytes, "back", &Limits::default())
            .expect("read lab")
            .document;
        assert_eq!(back.mode(), &ImageMode::Lab);
        let (mut n1, mut n2) = (vec![], vec![]);
        names(&doc, doc.root(), &mut n1);
        names(&back, back.root(), &mut n2);
        assert_eq!(n1, n2, "layer tree");
        let d = max_diff(&doc, &back);
        // 8-bit integer Lab (1-unit a*/b* steps) quantizes dark sRGB values
        // more coarsely than 16-bit Lab.
        let tol = if depth == BitDepth::U8 {
            0.05
        } else {
            2.0 / 255.0
        };
        assert!(d <= tol, "lab {depth:?} differs by {d}");
    }

    // Layered CMYK PSD (8-bit).
    let mut doc = sample(BitDepth::U8);
    let cmyk_mode = ImageMode::Cmyk(CmykSettings::default());
    let proj = Projector::new(&cmyk_mode, doc.color_space);
    struct Proj(Projector);
    impl engine_color::PixelConverter for Proj {
        fn convert_straight(&self, rgba: &mut [f32]) -> Result<(), engine_color::icc::IccError> {
            for p in rgba.chunks_exact_mut(4) {
                let c = self.0.color([p[0], p[1], p[2]]);
                p[..3].copy_from_slice(&c);
            }
            Ok(())
        }
    }
    doc.transact("cmyk", |d| {
        d.map_colors(&Proj(proj))?;
        d.set_mode(cmyk_mode.clone())
    })
    .expect("cmyk");
    let out = psd::write(&doc).expect("write cmyk");
    // Mode 4 (CMYK), 5 channels (C, M, Y, K, alpha).
    assert_eq!(u16::from_be_bytes([out.bytes[24], out.bytes[25]]), 4);
    assert_eq!(u16::from_be_bytes([out.bytes[12], out.bytes[13]]), 5);
    let back = psd::read(&out.bytes, "back", &Limits::default())
        .expect("read cmyk")
        .document;
    assert_eq!(back.mode(), &cmyk_mode);
    let (mut n1, mut n2) = (vec![], vec![]);
    names(&doc, doc.root(), &mut n1);
    names(&back, back.root(), &mut n2);
    assert_eq!(n1, n2, "layer tree");
    let d = max_diff(&doc, &back);
    assert!(d <= 4.0 / 255.0, "cmyk differs by {d}");

    // Flattened CMYK PSD produced by write_cmyk (with embedded ICC profile).
    let icc = engine_color::cmyk::testing::cmyk_profile();
    let flat = psd::write_cmyk(
        4,
        2,
        72.0,
        &[0.0, 0.0, 0.0, 0.0].repeat(8),
        false,
        Some(&icc),
    );
    let imported = psd::read(&flat, "flat", &Limits::default())
        .expect("read flat cmyk")
        .document;
    assert_eq!(imported.mode(), &cmyk_mode);
}

#[test]
fn psd_round_trip_keeps_editable_text_layers() {
    use engine_core::pixel::Rgba;
    use engine_document::layer::{
        TextAlign, TextCaps, TextContent, TextRun, TextStyle, TextWarp, WarpStyle,
    };

    let mut doc = Document::new("type", 320, 180, BitDepth::U8).expect("doc");
    doc.transact("setup", |d| {
        let bg = d.alloc_id();
        let mut rc = RasterContent::new(BitDepth::U8);
        let mut b = ImageBuf::new(IRect::new(0, 0, 320, 180))?;
        b.fill([1.0, 1.0, 1.0, 1.0]);
        rc.pixels.write_from(&b, b.rect, (0, 0));
        d.insert_above(Layer::new(bg, "Background", LayerKind::Raster(rc)), None)?;

        let mut base = TextStyle::new("Roboto", 32.0);
        base.color = Rgba::new(0.1, 0.2, 0.7, 1.0);
        base.align = TextAlign::Center;
        base.bold = true;
        let mut emphasis = base.clone();
        emphasis.italic = true;
        emphasis.caps = TextCaps::All;
        emphasis.color = Rgba::new(0.9, 0.1, 0.1, 1.0);

        let mut cache = RasterContent::new(BitDepth::U8);
        let mut tb = ImageBuf::new(IRect::new(20, 30, 120, 40))?;
        tb.fill([0.1, 0.2, 0.7, 1.0]);
        cache.pixels.write_from(&tb, tb.rect, (0, 0));

        let tid = d.alloc_id();
        let tc = TextContent {
            style: base,
            text: "Hello\nRasterVeil".into(),
            origin: (20.0, 30.0),
            box_width: Some(260.0),
            box_height: Some(110.0),
            runs: vec![TextRun {
                start: 6,
                end: 16,
                style: emphasis,
            }],
            path: None,
            warp: Some(TextWarp {
                style: WarpStyle::Arc,
                vertical: false,
                bend: 0.4,
                horizontal_distortion: 0.0,
                vertical_distortion: 0.0,
            }),
            cache,
            cache_valid: true,
            layout: None,
        };
        d.insert_above(Layer::new(tid, "Headline", LayerKind::Text(tc)), None)?;
        Ok(())
    })
    .expect("setup");

    let out = psd::write(&doc).expect("write psd");
    assert!(
        !out.warnings
            .iter()
            .any(|w| w.contains("exported as pixels")),
        "text layer should not warn about rasterization: {:?}",
        out.warnings
    );
    let back = psd::read(&out.bytes, "back", &Limits::default()).expect("read psd");
    assert!(
        !back
            .warnings
            .iter()
            .any(|w| w.contains("imported as pixels")),
        "unexpected warnings: {:?}",
        back.warnings
    );
    let hl = find(&back.document, "Headline");
    let LayerKind::Text(t) = &hl.kind else {
        panic!(
            "expected editable Text layer, got {:?}",
            hl.kind.type_name()
        );
    };
    assert_eq!(t.text, "Hello\nRasterVeil");
    assert_eq!(t.box_width, Some(260.0));
    assert_eq!(t.box_height, Some(110.0));
    assert_eq!(t.style.font_family, "Roboto");
    assert!(t.style.bold);
    assert_eq!(t.style.align, TextAlign::Center);
    assert_eq!(t.runs.len(), 1);
    assert_eq!(t.runs[0].style.caps, TextCaps::All);
    assert!(t.runs[0].style.italic);
    assert_eq!(t.warp.map(|w| w.style), Some(WarpStyle::Arc));
    // Rendered preview cache survives alongside editable TySh metadata.
    assert!(t.cache_valid);
    assert!((max_diff(&doc, &back.document)) <= 2.0 / 255.0);
}

#[test]
fn psd_round_trip_keeps_vector_masks_and_paths() {
    use engine_document::layer::PathCmd;
    use engine_document::paths::{PathOp, VectorMask, VectorPath};
    let mut doc = sample(BitDepth::U8);
    let star = VectorPath {
        commands: vec![
            PathCmd::MoveTo { x: 40.0, y: 30.0 },
            PathCmd::CubicTo {
                x1: 120.0,
                y1: 10.0,
                x2: 220.0,
                y2: 40.0,
                x: 260.0,
                y: 120.0,
            },
            PathCmd::LineTo { x: 60.0, y: 170.0 },
            PathCmd::Close,
            PathCmd::MoveTo { x: 100.0, y: 80.0 },
            PathCmd::LineTo { x: 140.0, y: 80.0 },
            PathCmd::LineTo { x: 140.0, y: 120.0 },
            PathCmd::LineTo { x: 100.0, y: 120.0 },
            PathCmd::Close,
        ],
        ops: vec![PathOp::Combine, PathOp::Subtract],
    };
    let multiply = find(&doc, "Multiply").id;
    let hidden = find(&doc, "Hidden").id;
    doc.transact("paths", |d| {
        let mut vm = VectorMask::new(star.clone(), false);
        vm.density = 0.8;
        vm.feather = 1.5;
        d.layer_mut(multiply)?.vector_mask = Some(vm);
        // Reveal All, unlinked and disabled.
        let mut reveal = VectorMask::new(VectorPath::default(), true);
        reveal.linked = false;
        reveal.enabled = false;
        d.layer_mut(hidden)?.vector_mask = Some(reveal);
        d.add_path("Outline", star.clone(), false)?;
        d.add_path("Work Path", star.clone(), true)?;
        Ok(())
    })
    .expect("setup");
    let out = psd::write(&doc).expect("write");
    let back = psd::read(&out.bytes, "back", &Limits::default())
        .expect("read")
        .document;
    let near = |a: &VectorPath, b: &VectorPath| {
        assert_eq!(a.ops, b.ops);
        assert_eq!(a.commands.len(), b.commands.len());
        for (x, y) in a.commands.iter().zip(&b.commands) {
            let s = format!("{x:?}");
            let t = format!("{y:?}");
            assert_eq!(s.split(' ').next(), t.split(' ').next(), "{s} vs {t}");
        }
    };
    let m = find(&back, "Multiply");
    let vm = m.vector_mask.as_ref().expect("vector mask");
    near(&vm.path, &star);
    assert!(!vm.invert && vm.enabled && vm.linked);
    assert!((vm.density - 0.8).abs() < 0.003 && (vm.feather - 1.5).abs() < 1e-6);
    // The layer mask stays a layer mask.
    assert!(m.mask.is_some());
    let r = find(&back, "Hidden")
        .vector_mask
        .as_ref()
        .expect("reveal all");
    assert!(r.invert && r.path.is_empty() && !r.enabled && !r.linked);
    let paths = back.paths();
    assert_eq!(paths.len(), 2);
    assert_eq!((paths[0].name.as_str(), paths[0].work), ("Outline", false));
    assert_eq!((paths[1].name.as_str(), paths[1].work), ("Work Path", true));
    near(&paths[0].path, &star);
    let d = max_diff(&doc, &back);
    assert!(d <= 3.0 / 255.0, "composite differs by {d}");
}

#[test]
fn psd_keeps_artboards_and_ora_warns() {
    use engine_core::pixel::Rgba;
    use engine_document::layer::Artboard;
    let mut doc = sample(BitDepth::U8);
    let group = find(&doc, "Grüppe ✓").id;
    let board = Artboard {
        rect: IRect::new(15, 25, 200, 120),
        background: Some(Rgba {
            r: 0.2,
            g: 0.6,
            b: 0.8,
            a: 1.0,
        }),
    };
    doc.transact("artboard", |d| {
        d.layer_mut(group)?.artboard = Some(board);
        Ok(())
    })
    .expect("setup");
    let out = psd::write(&doc).expect("write");
    let back = psd::read(&out.bytes, "back", &Limits::default())
        .expect("read")
        .document;
    let a = find(&back, "Grüppe ✓").artboard.expect("artboard");
    assert_eq!(a.rect, board.rect);
    let (c, d) = (
        a.background.expect("color"),
        board.background.expect("color"),
    );
    assert!(
        [c.r - d.r, c.g - d.g, c.b - d.b]
            .iter()
            .all(|v| v.abs() < 0.003)
    );
    let diff = max_diff(&doc, &back);
    assert!(diff <= 3.0 / 255.0, "composite differs by {diff}");
    // A transparent artboard.
    doc.transact("clear", |d| {
        d.layer_mut(group)?.artboard = Some(Artboard {
            background: None,
            ..board
        });
        Ok(())
    })
    .expect("transparent");
    let out = psd::write(&doc).expect("write");
    let back = psd::read(&out.bytes, "back", &Limits::default())
        .expect("read")
        .document;
    assert_eq!(
        find(&back, "Grüppe ✓").artboard.map(|a| a.background),
        Some(None)
    );
    // OpenRaster has no artboards.
    let ora = ora::write(&doc).expect("ora");
    assert!(ora.warnings.iter().any(|w| w.contains("rtboard")));
}
