//! Artboards in PSD files: the `artb` (also `artd`, `abdd`) tagged block of
//! a top-level group, a version number then a descriptor with
//! `artboardRect` (a `classFloatRect` of `Top `, `Left`, `Btom`, `Rght`),
//! `artboardBackgroundType` and the custom color `Clr ` (`RGBC`, 0–255).
//!
//! Background types follow Photoshop's scripting values: 1 white, 2 black,
//! 3 transparent, 4 the custom color. Opaque backgrounds are written as
//! type 4 with their color, which every reader takes as the custom color.

use crate::common::Cur;
use crate::descriptor::{self, Descriptor, Value, write};
use engine_core::geom::IRect;
use engine_core::pixel::Rgba;
use engine_document::layer::Artboard;

const VERSION: u32 = 16;

/// The artboard of a block; `None` when it cannot be read or is out of range.
pub(crate) fn read(data: &[u8]) -> Option<Artboard> {
    let mut c = Cur::new("artboard", data);
    let _version = c.u32().ok()?;
    let d = descriptor::read(&mut c).ok()?;
    let r = d.descriptor("artboardRect")?;
    let edge = |k: &str| {
        r.number(k)
            .filter(|v| v.is_finite() && v.abs() < 1e9)
            .map(f64::round)
    };
    let (l, t, rt, b) = (edge("Left")?, edge("Top ")?, edge("Rght")?, edge("Btom")?);
    let rect = IRect::from_ltrb(l as i32, t as i32, rt as i32, b as i32);
    let opaque = |r: f32, g: f32, b: f32| Some(Rgba { r, g, b, a: 1.0 });
    let background = match d.number("artboardBackgroundType").map(|v| v as i64) {
        Some(1) => opaque(1.0, 1.0, 1.0),
        Some(2) => opaque(0.0, 0.0, 0.0),
        Some(4) => d.descriptor("Clr ").and_then(|c| {
            let ch = |k: &str| {
                c.number(k)
                    .filter(|v| (0.0..=255.0).contains(v))
                    .map(|v| (v / 255.0) as f32)
            };
            opaque(ch("Rd  ")?, ch("Grn ")?, ch("Bl  ")?)
        }),
        _ => None,
    };
    let a = Artboard { rect, background };
    a.is_valid().then_some(a)
}

/// The `artb` block of an artboard.
pub(crate) fn write(a: &Artboard) -> Vec<u8> {
    let r = a.rect;
    let num = |v: i32| Value::Double(v as f64);
    let rect = Descriptor {
        class: "classFloatRect".into(),
        items: vec![
            ("Top ".into(), num(r.y)),
            ("Left".into(), num(r.x)),
            ("Btom".into(), num(r.bottom())),
            ("Rght".into(), num(r.right())),
        ],
    };
    let (kind, [red, green, blue]) = match a.background {
        Some(c) => (
            4,
            [c.r, c.g, c.b].map(|v| (v.clamp(0.0, 1.0) * 255.0) as f64),
        ),
        None => (3, [255.0; 3]),
    };
    let color = Descriptor {
        class: "RGBC".into(),
        items: vec![
            ("Rd  ".into(), Value::Double(red)),
            ("Grn ".into(), Value::Double(green)),
            ("Bl  ".into(), Value::Double(blue)),
        ],
    };
    let mut out = VERSION.to_be_bytes().to_vec();
    write::descriptor(
        &mut out,
        "artboard",
        &[
            ("artboardRect", Value::Descriptor(rect)),
            ("guideIndeces", Value::List(Vec::new())),
            ("artboardPresetName", Value::Text(String::new())),
            ("Clr ", Value::Descriptor(color)),
            ("artboardBackgroundType", Value::Integer(kind)),
        ],
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_round_trip_and_read_every_background_type() {
        let teal = Rgba {
            r: 0.0,
            g: 0.5,
            b: 0.75,
            a: 1.0,
        };
        for bg in [Some(teal), None, Some(Rgba::WHITE)] {
            let a = Artboard {
                rect: IRect::new(-20, 30, 640, 480),
                background: bg,
            };
            let back = read(&write(&a)).expect("read");
            assert_eq!(back.rect, a.rect);
            let close = |x: Option<Rgba>, y: Option<Rgba>| match (x, y) {
                (Some(x), Some(y)) => [x.r - y.r, x.g - y.g, x.b - y.b]
                    .iter()
                    .all(|d| d.abs() < 0.003),
                (x, y) => x.is_none() && y.is_none(),
            };
            assert!(
                close(back.background, bg),
                "{bg:?} read as {:?}",
                back.background
            );
        }
        // Types 1 (white) and 2 (black), and an unknown type (transparent).
        let block = |kind: i32| {
            let mut out = VERSION.to_be_bytes().to_vec();
            let rect = Descriptor {
                class: "classFloatRect".into(),
                items: ["Top ", "Left", "Btom", "Rght"]
                    .iter()
                    .zip([0.0, 0.0, 10.0, 20.0])
                    .map(|(k, v)| (k.to_string(), Value::Double(v)))
                    .collect(),
            };
            write::descriptor(
                &mut out,
                "artboard",
                &[
                    ("artboardRect", Value::Descriptor(rect)),
                    ("artboardBackgroundType", Value::Integer(kind)),
                ],
            );
            read(&out).expect("read")
        };
        assert_eq!(block(1).background, Some(Rgba::WHITE));
        assert_eq!(block(2).background.map(|c| (c.r, c.a)), Some((0.0, 1.0)));
        assert_eq!(block(3).background, None);
        assert_eq!(block(9).background, None);
        assert_eq!(block(1).rect, IRect::new(0, 0, 20, 10));
        // Damaged or out-of-range blocks are not artboards.
        assert!(read(&[0, 0, 0, 16, 1]).is_none());
        let mut empty = write(&Artboard {
            rect: IRect::new(0, 0, 5, 5),
            background: None,
        });
        let n = empty.len();
        empty.truncate(n - 10);
        assert!(read(&empty).is_none());
    }
}
