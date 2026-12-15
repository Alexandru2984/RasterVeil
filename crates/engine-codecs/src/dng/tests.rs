//! Synthetic DNG files: a small TIFF writer, a lossless JPEG encoder (from
//! `ljpeg::tests`) and end-to-end checks of the developed pixels.

use super::*;
use crate::DecodeLimits;
use engine_color::adapt;

enum Val {
    U8(u16, Vec<u8>),
    U16(Vec<u16>),
    U32(Vec<u32>),
    Rat(Vec<f64>),
    SRat(Vec<f64>),
    F32(Vec<f32>),
}

struct Tag(u16, Val);

impl Tag {
    fn typ(&self) -> u16 {
        match &self.1 {
            Val::U8(t, _) => *t,
            Val::U16(_) => 3,
            Val::U32(_) => 4,
            Val::Rat(_) => 5,
            Val::SRat(_) => 10,
            Val::F32(_) => 11,
        }
    }

    fn count(&self) -> u32 {
        (match &self.1 {
            Val::U8(_, v) => v.len(),
            Val::U16(v) => v.len(),
            Val::U32(v) => v.len(),
            Val::Rat(v) | Val::SRat(v) => v.len(),
            Val::F32(v) => v.len(),
        }) as u32
    }

    fn bytes(&self, le: bool) -> Vec<u8> {
        let u16b = |v: u16| if le { v.to_le_bytes() } else { v.to_be_bytes() };
        let u32b = |v: u32| if le { v.to_le_bytes() } else { v.to_be_bytes() };
        match &self.1 {
            Val::U8(_, v) => v.clone(),
            Val::U16(v) => v.iter().flat_map(|x| u16b(*x)).collect(),
            Val::U32(v) => v.iter().flat_map(|x| u32b(*x)).collect(),
            Val::Rat(v) => v
                .iter()
                .flat_map(|x| [u32b((x * 1_000_000.0).round() as u32), u32b(1_000_000)].concat())
                .collect(),
            Val::SRat(v) => v
                .iter()
                .flat_map(|x| {
                    [
                        u32b((x * 1_000_000.0).round() as i32 as u32),
                        u32b(1_000_000),
                    ]
                    .concat()
                })
                .collect(),
            Val::F32(v) => v.iter().flat_map(|x| u32b(x.to_bits())).collect(),
        }
    }
}

fn short(tag: u16, v: &[u16]) -> Tag {
    Tag(tag, Val::U16(v.to_vec()))
}
fn long(tag: u16, v: &[u32]) -> Tag {
    Tag(tag, Val::U32(v.to_vec()))
}
fn rat(tag: u16, v: &[f64]) -> Tag {
    Tag(tag, Val::Rat(v.to_vec()))
}
fn srat(tag: u16, v: &[f64]) -> Tag {
    Tag(tag, Val::SRat(v.to_vec()))
}
fn bytes(tag: u16, v: &[u8]) -> Tag {
    Tag(tag, Val::U8(1, v.to_vec()))
}
fn undef(tag: u16, v: &[u8]) -> Tag {
    Tag(tag, Val::U8(7, v.to_vec()))
}
fn float(tag: u16, v: &[f32]) -> Tag {
    Tag(tag, Val::F32(v.to_vec()))
}

fn write_ifd(buf: &mut Vec<u8>, tags: &mut [Tag], le: bool) -> usize {
    tags.sort_by_key(|t| t.0);
    let u16b = |v: u16| if le { v.to_le_bytes() } else { v.to_be_bytes() };
    let u32b = |v: u32| if le { v.to_le_bytes() } else { v.to_be_bytes() };
    let start = buf.len();
    let mut data_at = start + 2 + tags.len() * 12 + 4;
    let mut data = Vec::new();
    buf.extend_from_slice(&u16b(tags.len() as u16));
    for t in tags.iter() {
        let b = t.bytes(le);
        buf.extend_from_slice(&u16b(t.0));
        buf.extend_from_slice(&u16b(t.typ()));
        buf.extend_from_slice(&u32b(t.count()));
        if b.len() <= 4 {
            let mut v = b.clone();
            v.resize(4, 0);
            buf.extend_from_slice(&v);
        } else {
            buf.extend_from_slice(&u32b(data_at as u32));
            data.extend_from_slice(&b);
            if b.len() % 2 == 1 {
                data.push(0);
            }
            data_at = start + 2 + tags.len() * 12 + 4 + data.len();
        }
    }
    buf.extend_from_slice(&u32b(0));
    buf.extend_from_slice(&data);
    start
}

/// A DNG with `main` tags in IFD 0 and the raw image (`raw` tags and data
/// `blocks`) either in IFD 0 too or in a SubIFD behind a thumbnail.
struct Dng {
    le: bool,
    main: Vec<Tag>,
    raw: Vec<Tag>,
    blocks: Vec<Vec<u8>>,
    tiled: bool,
    sub_ifd: bool,
}

impl Dng {
    fn build(mut self) -> Vec<u8> {
        let mut buf = if self.le {
            b"II*\0".to_vec()
        } else {
            b"MM\0*".to_vec()
        };
        buf.extend_from_slice(&[0; 4]);
        let (mut offsets, mut counts) = (Vec::new(), Vec::new());
        for b in &self.blocks {
            offsets.push(buf.len() as u32);
            counts.push(b.len() as u32);
            buf.extend_from_slice(b);
            if buf.len() % 2 == 1 {
                buf.push(0);
            }
        }
        let (ot, ct) = if self.tiled { (324, 325) } else { (273, 279) };
        self.raw.push(long(ot, &offsets));
        self.raw.push(long(ct, &counts));
        self.main.push(bytes(50706, &[1, 6, 0, 0]));
        let first = if self.sub_ifd {
            let raw_at = write_ifd(&mut buf, &mut self.raw, self.le);
            self.main.extend([
                long(254, &[1]),
                long(256, &[4]),
                long(257, &[4]),
                short(258, &[8, 8, 8]),
                short(259, &[1]),
                short(262, &[2]),
                short(277, &[3]),
                long(273, &[8]),
                long(279, &[48]),
                long(330, &[raw_at as u32]),
            ]);
            write_ifd(&mut buf, &mut self.main, self.le)
        } else {
            self.main.append(&mut self.raw);
            write_ifd(&mut buf, &mut self.main, self.le)
        };
        let f = if self.le {
            (first as u32).to_le_bytes()
        } else {
            (first as u32).to_be_bytes()
        };
        buf[4..8].copy_from_slice(&f);
        buf
    }
}

/// XYZ (D65) → linear Adobe RGB: the color matrix of a camera whose raw
/// channels are linear Adobe RGB.
fn adobe_camera() -> adapt::Mat3 {
    adapt::invert(&ColorSpace::AdobeRgb.primaries().to_xyz).expect("invertible")
}

fn color_tags(neutral: [f64; 3]) -> Vec<Tag> {
    let cm: Vec<f64> = adobe_camera().iter().flatten().copied().collect();
    vec![srat(50721, &cm), short(50778, &[21]), rat(50728, &neutral)]
}

fn cfa_tags(w: u32, h: u32, bits: u16) -> Vec<Tag> {
    vec![
        long(254, &[0]),
        long(256, &[w]),
        long(257, &[h]),
        short(258, &[bits]),
        short(259, &[1]),
        short(262, &[32803]),
        short(277, &[1]),
        short(33421, &[2, 2]),
        bytes(33422, &[0, 1, 1, 2]),
        short(50717, &[((1u32 << bits) - 1) as u16]),
    ]
}

/// A smooth field of linear camera colors.
fn field(x: usize, y: usize) -> [f32; 3] {
    [
        0.15 + 0.006 * x as f32,
        0.25 + 0.004 * y as f32,
        0.45 - 0.002 * (x + y) as f32,
    ]
}

fn bayer_samples(w: usize, h: usize, max: f32) -> Vec<u16> {
    let pat = [0usize, 1, 1, 2];
    (0..w * h)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            (field(x, y)[pat[(y % 2) * 2 + x % 2]] * max).round() as u16
        })
        .collect()
}

fn u16_bytes(v: &[u16], le: bool) -> Vec<u8> {
    v.iter()
        .flat_map(|x| if le { x.to_le_bytes() } else { x.to_be_bytes() })
        .collect()
}

fn rgb_at(img: &DecodedImage, x: usize, y: usize) -> [f32; 3] {
    let p = img.pixels.get(y * img.width as usize + x);
    [p[0], p[1], p[2]]
}

fn decode_ok(bytes: &[u8]) -> DecodedImage {
    decode(bytes, &DecodeLimits::default()).expect("decodes")
}

fn simple_bayer(le: bool, sub_ifd: bool) -> Vec<u8> {
    let (w, h) = (40usize, 30usize);
    let s = bayer_samples(w, h, 65535.0);
    Dng {
        le,
        main: color_tags([1.0, 1.0, 1.0]),
        raw: cfa_tags(w as u32, h as u32, 16),
        blocks: vec![u16_bytes(&s, le)],
        tiled: false,
        sub_ifd,
    }
    .build()
}

#[test]
fn renders_camera_colors_into_adobe_rgb() {
    for (le, sub) in [(true, false), (false, true)] {
        let bytes = simple_bayer(le, sub);
        assert!(is_dng(&bytes) && !is_proprietary_raw(&bytes));
        assert_eq!(crate::sniff(&bytes), Format::Dng);
        let img = decode_ok(&bytes);
        assert_eq!((img.width, img.height), (40, 30));
        assert_eq!(img.format, Format::Dng);
        assert!(img.icc_profile.is_some());
        assert!(img.warnings.is_empty(), "{:?}", img.warnings);
        // The camera's channels are linear Adobe RGB, so the output is the
        // field itself, gamma encoded.
        for (x, y) in [(5, 5), (20, 14), (33, 25)] {
            let got = rgb_at(&img, x, y);
            let want = field(x, y).map(|v| ColorSpace::AdobeRgb.encode(v));
            for c in 0..3 {
                assert!(
                    (got[c] - want[c]).abs() < 2e-3,
                    "({x},{y}) {c}: {got:?} vs {want:?}"
                );
            }
        }
    }
}

#[test]
fn forward_matrix_and_color_matrix_agree() {
    let (w, h) = (24usize, 20usize);
    let s = bayer_samples(w, h, 65535.0);
    let fm = adapt::mat_mul(
        &adapt::bradford_xy(adapt::D65_XY, adapt::D50_XY),
        &ColorSpace::AdobeRgb.primaries().to_xyz,
    );
    let mut main = color_tags([1.0, 1.0, 1.0]);
    main.push(srat(
        50964,
        &fm.iter().flatten().copied().collect::<Vec<_>>(),
    ));
    let with_fm = decode_ok(
        &Dng {
            le: true,
            main,
            raw: cfa_tags(w as u32, h as u32, 16),
            blocks: vec![u16_bytes(&s, true)],
            tiled: false,
            sub_ifd: false,
        }
        .build(),
    );
    let without = decode_ok(
        &Dng {
            le: true,
            main: color_tags([1.0, 1.0, 1.0]),
            raw: cfa_tags(w as u32, h as u32, 16),
            blocks: vec![u16_bytes(&s, true)],
            tiled: false,
            sub_ifd: false,
        }
        .build(),
    );
    for i in 0..(w * h) {
        let (a, b) = (with_fm.pixels.get(i), without.pixels.get(i));
        for c in 0..3 {
            assert!((a[c] - b[c]).abs() < 2e-3, "pixel {i}: {a:?} vs {b:?}");
        }
    }
}

#[test]
fn as_shot_neutral_renders_neutral() {
    // The camera saw white as (0.5, 1, 0.8): a patch with those ratios is
    // gray after development, whatever the matrix does to other colors.
    let (w, h) = (16usize, 16usize);
    let neutral = [0.5f32, 1.0, 0.8];
    let pat = [0usize, 1, 1, 2];
    let s: Vec<u16> = (0..w * h)
        .map(|i| (neutral[pat[(i / w % 2) * 2 + i % 2]] * 0.4 * 65535.0).round() as u16)
        .collect();
    let img = decode_ok(
        &Dng {
            le: true,
            main: color_tags([0.5, 1.0, 0.8]),
            raw: cfa_tags(w as u32, h as u32, 16),
            blocks: vec![u16_bytes(&s, true)],
            tiled: false,
            sub_ifd: false,
        }
        .build(),
    );
    let p = rgb_at(&img, 8, 8);
    assert!(
        (p[0] - p[1]).abs() < 2e-3 && (p[1] - p[2]).abs() < 2e-3,
        "{p:?}"
    );
    // 0.4 of the camera's white is 0.4 linear gray.
    assert!(
        (p[1] - ColorSpace::AdobeRgb.encode(0.4)).abs() < 3e-3,
        "{p:?}"
    );
}

/// Lossless JPEG tiles of 16×16 with two components per row of samples,
/// as DNG converters write them.
fn ljpeg_tiles(s: &[u16], w: usize, h: usize, tile: usize) -> Vec<Vec<u8>> {
    let mut blocks = Vec::new();
    for ty in (0..h).step_by(tile) {
        for tx in (0..w).step_by(tile) {
            let mut t = vec![0u16; tile * tile];
            for y in 0..tile {
                for x in 0..tile {
                    let (sx, sy) = ((tx + x).min(w - 1), (ty + y).min(h - 1));
                    t[y * tile + x] = s[sy * w + sx];
                }
            }
            blocks.push(ljpeg::tests::encode(&t, tile / 2, tile, 2, 16, 1, 0));
        }
    }
    blocks
}

#[test]
fn lossless_jpeg_tiles_match_uncompressed() {
    let (w, h) = (40usize, 30usize);
    let s = bayer_samples(w, h, 65535.0);
    let mut raw = cfa_tags(w as u32, h as u32, 16);
    raw.retain(|t| t.0 != 259);
    raw.extend([short(259, &[7]), long(322, &[16]), long(323, &[16])]);
    let tiled = decode_ok(
        &Dng {
            le: false,
            main: color_tags([1.0, 1.0, 1.0]),
            raw,
            blocks: ljpeg_tiles(&s, w, h, 16),
            tiled: true,
            sub_ifd: true,
        }
        .build(),
    );
    let plain = decode_ok(&simple_bayer(false, true));
    assert_eq!((tiled.width, tiled.height), (plain.width, plain.height));
    match (&tiled.pixels, &plain.pixels) {
        (Pixels::U16(a), Pixels::U16(b)) => assert_eq!(a, b),
        _ => panic!("16-bit output"),
    }
}

#[test]
fn packed_samples_black_levels_crop_and_orientation() {
    // 12-bit packed samples with a margin of 2 (active area), a per-phase
    // black level pattern, a linearization table that doubles values, a
    // default crop and a 90° rotation.
    let (w, h) = (36usize, 28usize);
    let (aw, ah) = (w - 4, h - 4);
    let black = [64.0f32, 80.0, 72.0, 96.0];
    let pat = [0usize, 1, 1, 2];
    let mut s = vec![0u16; w * h];
    for y in 0..ah {
        for x in 0..aw {
            let phase = (y % 2) * 2 + x % 2;
            let v = field(x, y)[pat[phase]] * (4095.0 - 96.0) + black[phase];
            // Stored at half value; the table doubles it.
            s[(y + 2) * w + x + 2] = (v / 2.0).round() as u16;
        }
    }
    let mut packed = Vec::new();
    for row in s.chunks(w) {
        for pair in row.chunks(2) {
            let (a, b) = (pair[0] as u32, pair[1] as u32);
            packed.extend_from_slice(&[
                (a >> 4) as u8,
                (((a & 15) << 4) | (b >> 8)) as u8,
                b as u8,
            ]);
        }
    }
    let table: Vec<u16> = (0..2048u32).map(|v| (v * 2) as u16).collect();
    let mut raw = cfa_tags(w as u32, h as u32, 12);
    raw.retain(|t| t.0 != 50717);
    raw.extend([
        long(50717, &[4095]),
        long(50829, &[2, 2, (h - 2) as u32, (w - 2) as u32]),
        short(50713, &[2, 2]),
        rat(50714, &black.map(|b| b as f64)),
        short(50712, &table),
        rat(50719, &[4.0, 2.0]),
        rat(50720, &[20.0, 16.0]),
    ]);
    let mut main = color_tags([1.0, 1.0, 1.0]);
    main.push(short(274, &[6]));
    let img = decode_ok(
        &Dng {
            le: true,
            main,
            raw,
            blocks: vec![packed],
            tiled: false,
            sub_ifd: false,
        }
        .build(),
    );
    // Rotated: 16 wide, 20 tall.
    assert_eq!((img.width, img.height), (16, 20));
    assert_eq!(img.orientation, 6);
    // Output (x, y) shows cropped (y, 15 - x), i.e. active (4 + y, 2 + 15 - x).
    for (x, y) in [(3usize, 5usize), (10, 12)] {
        let (ax, ay) = (4 + y, 2 + 15 - x);
        let want = field(ax, ay).map(|v| ColorSpace::AdobeRgb.encode(v));
        let got = rgb_at(&img, x, y);
        for c in 0..3 {
            assert!(
                (got[c] - want[c]).abs() < 4e-3,
                "({x},{y}) {c}: {got:?} vs {want:?}"
            );
        }
    }
}

fn linear_raw(
    le: bool,
    w: usize,
    h: usize,
    extra_main: Vec<Tag>,
    extra_raw: Vec<Tag>,
    block: Vec<u8>,
    bits: u16,
    format: u16,
) -> Vec<u8> {
    let mut main = color_tags([1.0, 1.0, 1.0]);
    main.extend(extra_main);
    let mut raw = vec![
        long(254, &[0]),
        long(256, &[w as u32]),
        long(257, &[h as u32]),
        short(258, &[bits, bits, bits]),
        short(262, &[34892]),
        short(277, &[3]),
        short(339, &[format, format, format]),
    ];
    if format != 3 {
        raw.push(long(50717, &[(1u32 << bits) - 1]));
    }
    raw.extend(extra_raw);
    if !raw.iter().any(|t| t.0 == 259) {
        raw.push(short(259, &[1]));
    }
    Dng {
        le,
        main,
        raw,
        blocks: vec![block],
        tiled: false,
        sub_ifd: false,
    }
    .build()
}

fn zlib(data: &[u8]) -> Vec<u8> {
    miniz_oxide::deflate::compress_to_vec_zlib(data, 6)
}

#[test]
fn deflate_with_predictors_and_float_samples() {
    let (w, h) = (12usize, 6usize);
    let colors: Vec<[f32; 3]> = (0..w * h).map(|i| field(i % w, i / w)).collect();
    // 16-bit integers with the DNG 2-sample horizontal predictor.
    let ints: Vec<u16> = colors
        .iter()
        .flatten()
        .map(|v| (v * 65535.0).round() as u16)
        .collect();
    let mut diff = Vec::new();
    for row in ints.chunks(w * 3) {
        for (i, v) in row.iter().enumerate() {
            let prev = if i >= 6 { row[i - 6] } else { 0 };
            diff.extend_from_slice(&v.wrapping_sub(prev).to_be_bytes());
        }
    }
    let a = linear_raw(
        false,
        w,
        h,
        vec![],
        vec![short(259, &[8]), short(317, &[34892])],
        zlib(&diff),
        16,
        1,
    );
    // 32-bit floats with the floating point predictor.
    let mut fdata = Vec::new();
    for row in colors.chunks(w) {
        let samples: Vec<[u8; 4]> = row
            .iter()
            .flatten()
            .map(|v| v.to_bits().to_be_bytes())
            .collect();
        let mut planes = Vec::new();
        for b in 0..4 {
            planes.extend(samples.iter().map(|s| s[b]));
        }
        for i in (3..planes.len()).rev() {
            planes[i] = planes[i].wrapping_sub(planes[i - 3]);
        }
        fdata.extend(planes);
    }
    let b = linear_raw(
        true,
        w,
        h,
        vec![],
        vec![short(259, &[8]), short(317, &[3])],
        zlib(&fdata),
        32,
        3,
    );
    // Half floats, uncompressed, little-endian.
    let halves: Vec<u8> = colors
        .iter()
        .flatten()
        .map(|v| {
            // f32 → f16 for normal values in 0–1.
            let bits = v.to_bits();
            let exp = ((bits >> 23) & 0xFF) as i32 - 127 + 15;
            let man = (bits >> 13) & 0x3FF;
            (((exp as u32) << 10) | man) as u16
        })
        .flat_map(|h| h.to_le_bytes())
        .collect();
    let c = linear_raw(true, w, h, vec![], vec![], halves, 16, 3);
    for bytes in [a, b, c] {
        let img = decode_ok(&bytes);
        for (x, y) in [(0, 0), (7, 3), (11, 5)] {
            let want = field(x, y).map(|v| ColorSpace::AdobeRgb.encode(v));
            let got = rgb_at(&img, x, y);
            for k in 0..3 {
                assert!(
                    (got[k] - want[k]).abs() < 2e-3,
                    "({x},{y}) {k}: {got:?} vs {want:?}"
                );
            }
        }
    }
}

fn flat_linear(v: [f32; 3], extra_main: Vec<Tag>, extra_raw: Vec<Tag>) -> DecodedImage {
    let (w, h) = (8usize, 8usize);
    let s: Vec<u16> = (0..w * h)
        .flat_map(|_| v.map(|c| (c * 65535.0).round() as u16))
        .collect();
    decode_ok(&linear_raw(
        true,
        w,
        h,
        extra_main,
        extra_raw,
        u16_bytes(&s, true),
        16,
        1,
    ))
}

#[test]
fn exposure_tone_curve_and_hue_sat_map() {
    let enc = |v: f32| ColorSpace::AdobeRgb.encode(v);
    // Baseline exposure +1: 0.2 becomes 0.4 (below the shoulder).
    let img = flat_linear([0.2; 3], vec![srat(50730, &[1.0])], vec![]);
    assert!((rgb_at(&img, 4, 4)[1] - enc(0.4)).abs() < 2e-3);
    // White stays white and the highlights roll off instead of clipping.
    let img = flat_linear([1.0; 3], vec![srat(50730, &[1.0])], vec![]);
    assert!(rgb_at(&img, 4, 4)[1] > 0.999);
    let img = flat_linear([0.45; 3], vec![srat(50730, &[1.0])], vec![]);
    let v = rgb_at(&img, 4, 4)[1];
    assert!(v < enc(0.9) && v > enc(0.8), "{v}");
    // Negative exposure darkens the shadows by its slope.
    let img = flat_linear([0.2; 3], vec![srat(50730, &[-1.0])], vec![]);
    assert!((rgb_at(&img, 4, 4)[1] - enc(0.1)).abs() < 2e-3);
    // A profile tone curve through (0.5, 0.25).
    let curve = float(50940, &[0.0, 0.0, 0.5, 0.25, 1.0, 1.0]);
    let img = flat_linear([0.5; 3], vec![curve], vec![]);
    assert!((rgb_at(&img, 4, 4)[1] - enc(0.25)).abs() < 2e-3);
    // A hue/sat map that removes all saturation keeps the value.
    let dims = long(50937, &[1, 2, 1]);
    let data = float(50938, &[0.0, 0.0, 1.0, 0.0, 0.0, 1.0]);
    let img = flat_linear([0.6, 0.3, 0.2], vec![dims, data], vec![]);
    let p = rgb_at(&img, 4, 4);
    assert!(
        (p[0] - p[1]).abs() < 2e-3 && (p[1] - p[2]).abs() < 2e-3,
        "{p:?}"
    );
}

fn opcode(id: u32, params: Vec<u8>) -> Vec<u8> {
    let mut v = Vec::new();
    for x in [id, 0x0103_0000, 0, params.len() as u32] {
        v.extend_from_slice(&x.to_be_bytes());
    }
    v.extend_from_slice(&params);
    v
}

fn opcode_list(ops: &[Vec<u8>]) -> Vec<u8> {
    let mut v = (ops.len() as u32).to_be_bytes().to_vec();
    for o in ops {
        v.extend_from_slice(o);
    }
    v
}

#[test]
fn opcode_lists_apply_and_report() {
    let enc = |v: f32| ColorSpace::AdobeRgb.encode(v);
    // ScalePerRow ×2 on every row (list 2), and an identity
    // WarpRectilinear (list 3) that is applied while sampling.
    let mut scale = Vec::new();
    for v in [0u32, 0, 8, 8, 0, 3, 1, 1, 8] {
        scale.extend_from_slice(&v.to_be_bytes());
    }
    for _ in 0..8 {
        scale.extend_from_slice(&2.0f32.to_be_bytes());
    }
    let mut warp = 1u32.to_be_bytes().to_vec();
    for v in [1.0f64, 0.0, 0.0, 0.0, 0.0, 0.0, 0.5, 0.5] {
        warp.extend_from_slice(&v.to_be_bytes());
    }
    let lists = vec![
        undef(51009, &opcode_list(&[opcode(12, scale)])),
        undef(51022, &opcode_list(&[opcode(1, warp)])),
        undef(51008, &opcode_list(&[opcode(4, vec![0; 8])])),
    ];
    let img = flat_linear([0.2; 3], vec![], lists);
    assert!((rgb_at(&img, 4, 4)[1] - enc(0.4)).abs() < 2e-3);
    assert!((rgb_at(&img, 0, 7)[1] - enc(0.4)).abs() < 2e-3);
    assert_eq!(img.warnings.len(), 1, "{:?}", img.warnings);
    assert!(img.warnings[0].contains("FixBadPixelsConstant"));
}

#[test]
fn proprietary_raw_and_bad_files() {
    // A TIFF with CFA data but no DNG version.
    let mut tiff = simple_bayer(true, false);
    let (t, first) = Tiff::new(&tiff).expect("tiff");
    let (ifd, _) = t.ifd(first).expect("ifd");
    let ver = ifd.get(DNG_VERSION).expect("version");
    let at = first
        + 2
        + ifd
            .entries
            .iter()
            .position(|e| e.tag == ver.tag)
            .expect("entry")
            * 12;
    tiff[at..at + 2].copy_from_slice(&50000u16.to_le_bytes());
    assert!(!is_dng(&tiff) && is_proprietary_raw(&tiff));
    assert_eq!(crate::sniff(&tiff), Format::Tiff);
    let err = crate::decode(&tiff, &DecodeLimits::default()).expect_err("proprietary raw");
    assert!(err.to_string().contains("DNG"), "{err}");
    // Limits apply before any allocation.
    let small = DecodeLimits {
        max_pixels: 100,
        ..DecodeLimits::default()
    };
    assert!(decode(&simple_bayer(true, false), &small).is_err());
    // Truncated and corrupted files fail cleanly.
    let good = simple_bayer(false, true);
    for cut in (0..good.len()).step_by(97) {
        let _ = decode(&good[..cut], &DecodeLimits::default());
    }
    let mut state = 0x2545_f491_u32;
    for _ in 0..300 {
        let mut b = good.clone();
        for _ in 0..4 {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            let i = state as usize % b.len();
            b[i] = (state >> 8) as u8;
        }
        let _ = decode(&b, &DecodeLimits::default());
    }
}

/// Writes small DNG files covering the decoder's main paths as seeds for
/// the `decode_image` fuzz target: `RV_DNG_SEEDS=<dir> cargo test -p
/// engine-codecs write_fuzz_seeds -- --ignored`.
#[test]
#[ignore = "writes fuzzing seeds"]
fn write_fuzz_seeds() {
    let dir = std::path::PathBuf::from(std::env::var_os("RV_DNG_SEEDS").expect("RV_DNG_SEEDS"));
    std::fs::create_dir_all(&dir).expect("seed dir");
    let (w, h) = (16usize, 12usize);
    let s = bayer_samples(w, h, 65535.0);
    let mut ljpeg_raw = cfa_tags(w as u32, h as u32, 16);
    ljpeg_raw.retain(|t| t.0 != 259);
    ljpeg_raw.extend([short(259, &[7]), long(322, &[16]), long(323, &[16])]);
    let ljpeg = Dng {
        le: false,
        main: color_tags([0.5, 1.0, 0.7]),
        raw: ljpeg_raw,
        blocks: ljpeg_tiles(&s, w, h, 16),
        tiled: true,
        sub_ifd: true,
    }
    .build();
    let px: Vec<u16> = (0..8 * 8)
        .flat_map(|i| [i as u16 * 900, 30000, 60000])
        .collect();
    let deflate = linear_raw(
        true,
        8,
        8,
        vec![],
        vec![short(259, &[8])],
        zlib(&u16_bytes(&px, true)),
        16,
        1,
    );
    let mut scale = Vec::new();
    for v in [0u32, 0, 8, 8, 0, 3, 1, 1, 8] {
        scale.extend_from_slice(&v.to_be_bytes());
    }
    for _ in 0..8 {
        scale.extend_from_slice(&1.5f32.to_be_bytes());
    }
    let mut warp = 1u32.to_be_bytes().to_vec();
    for v in [1.0f64, 0.01, 0.0, 0.0, 0.0, 0.0, 0.5, 0.5] {
        warp.extend_from_slice(&v.to_be_bytes());
    }
    let profile = linear_raw(
        true,
        8,
        8,
        vec![
            srat(50730, &[0.5]),
            float(50940, &[0.0, 0.0, 0.5, 0.3, 1.0, 1.0]),
            long(50937, &[2, 2, 1]),
            float(
                50938,
                &[
                    0.0, 1.0, 1.0, 10.0, 0.8, 1.0, 0.0, 1.0, 1.0, -10.0, 1.2, 1.0,
                ],
            ),
            short(274, &[8]),
        ],
        vec![
            undef(51009, &opcode_list(&[opcode(12, scale)])),
            undef(51022, &opcode_list(&[opcode(1, warp)])),
            undef(51008, &opcode_list(&[opcode(4, vec![0; 8])])),
        ],
        u16_bytes(&px, true),
        16,
        1,
    );
    for (name, bytes) in [
        ("bayer-le.dng", simple_bayer(true, false)),
        ("bayer-be-subifd.dng", simple_bayer(false, true)),
        ("ljpeg-tiles.dng", ljpeg),
        ("linear-deflate.dng", deflate),
        ("linear-profile-opcodes.dng", profile),
    ] {
        decode_ok(&bytes);
        std::fs::write(dir.join(name), bytes).expect("write seed");
    }
}
