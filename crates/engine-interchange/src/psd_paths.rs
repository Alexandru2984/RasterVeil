//! Photoshop path records ("Path resource format" of the Photoshop File
//! Formats Specification): saved paths (image resources 2000–2997), the
//! work path (1025) and vector masks (`vmsk` / `vsms` layer blocks).
//!
//! A record is 26 bytes: a 2-byte selector and 24 bytes of data. Knots
//! hold three points (preceding control, anchor, leaving control), each as
//! vertical then horizontal 8.24 fixed-point fractions of the document
//! height and width. The subpath length record carries the path operation
//! after the knot count (undocumented; the layout follows psd-tools).

use engine_document::layer::PathCmd;
use engine_document::paths::{MAX_PATH_COMMANDS, PathOp, VectorPath};

const RECORD: usize = 26;
const FIXED: f64 = (1u32 << 24) as f64;

/// A path read from records, with the initial fill rule (1: the area
/// outside the path is filled).
pub(crate) struct Read {
    pub path: VectorPath,
    pub fill_all: bool,
    /// Records that could not be used (too long, truncated).
    pub dropped: bool,
}

fn i32_at(d: &[u8], at: usize) -> i32 {
    i32::from_be_bytes([d[at], d[at + 1], d[at + 2], d[at + 3]])
}

fn op_from(v: i16) -> PathOp {
    match v {
        0 => PathOp::Exclude,
        2 => PathOp::Subtract,
        3 => PathOp::Intersect,
        -1 => PathOp::Merge,
        _ => PathOp::Combine,
    }
}

fn op_code(op: PathOp) -> i16 {
    match op {
        PathOp::Exclude => 0,
        PathOp::Combine => 1,
        PathOp::Subtract => 2,
        PathOp::Intersect => 3,
        PathOp::Merge => -1,
    }
}

type Pt = (f32, f32);

struct Knot {
    before: Pt,
    anchor: Pt,
    after: Pt,
}

fn subpath_commands(knots: &[Knot], closed: bool, out: &mut Vec<PathCmd>) {
    let Some(first) = knots.first() else { return };
    out.push(PathCmd::MoveTo {
        x: first.anchor.0,
        y: first.anchor.1,
    });
    let seg = |a: &Knot, b: &Knot, out: &mut Vec<PathCmd>| {
        if a.after == a.anchor && b.before == b.anchor {
            out.push(PathCmd::LineTo {
                x: b.anchor.0,
                y: b.anchor.1,
            });
        } else {
            out.push(PathCmd::CubicTo {
                x1: a.after.0,
                y1: a.after.1,
                x2: b.before.0,
                y2: b.before.1,
                x: b.anchor.0,
                y: b.anchor.1,
            });
        }
    };
    for w in knots.windows(2) {
        seg(&w[0], &w[1], out);
    }
    if closed {
        if knots.len() > 1
            && let Some(last) = knots.last()
            && !(last.after == last.anchor && first.before == first.anchor)
        {
            seg(last, first, out);
        }
        out.push(PathCmd::Close);
    }
}

/// Reads path records into document coordinates.
pub(crate) fn read(data: &[u8], width: u32, height: u32) -> Read {
    let (w, h) = (width as f64, height as f64);
    let point = |d: &[u8], at: usize| -> Pt {
        let v = i32_at(d, at) as f64 / FIXED;
        let u = i32_at(d, at + 4) as f64 / FIXED;
        ((u * w) as f32, (v * h) as f32)
    };
    let mut out = Read {
        path: VectorPath::default(),
        fill_all: false,
        dropped: !data.len().is_multiple_of(RECORD),
    };
    let mut knots: Vec<Knot> = Vec::new();
    let mut closed = false;
    let mut remaining = 0usize;
    let finish = |knots: &mut Vec<Knot>, closed: bool, out: &mut Read| {
        if !knots.is_empty() {
            subpath_commands(knots, closed, &mut out.path.commands);
            knots.clear();
        }
    };
    for r in data.chunks_exact(RECORD) {
        let sel = u16::from_be_bytes([r[0], r[1]]);
        match sel {
            0 | 3 => {
                finish(&mut knots, closed, &mut out);
                closed = sel == 0;
                remaining = u16::from_be_bytes([r[2], r[3]]) as usize;
                let op = i16::from_be_bytes([r[4], r[5]]);
                // The ops of subpaths without knots are dropped with them.
                if remaining > 0 {
                    out.path.ops.push(op_from(op));
                }
            }
            1 | 2 | 4 | 5 if remaining > 0 => {
                remaining -= 1;
                knots.push(Knot {
                    before: point(r, 2),
                    anchor: point(r, 10),
                    after: point(r, 18),
                });
            }
            8 => out.fill_all = u16::from_be_bytes([r[2], r[3]]) == 1,
            _ => {}
        }
        if out.path.commands.len() > MAX_PATH_COMMANDS {
            out.path = VectorPath::default();
            out.dropped = true;
            return out;
        }
    }
    finish(&mut knots, closed, &mut out);
    // Keep the ops in step with the subpaths actually read.
    let n = out.path.subpath_count();
    out.path.ops.truncate(n);
    if out.path.ops.first() == Some(&PathOp::Merge) {
        out.path.ops[0] = PathOp::Combine;
    }
    out
}

fn put_point(out: &mut Vec<u8>, p: Pt, w: f64, h: f64) {
    let fix = |v: f64| (v * FIXED).round().clamp(i32::MIN as f64, i32::MAX as f64) as i32;
    out.extend_from_slice(&fix(p.1 as f64 / h).to_be_bytes());
    out.extend_from_slice(&fix(p.0 as f64 / w).to_be_bytes());
}

/// Whether a knot's handles point in opposite directions (a smooth point).
fn linked(k: &Knot) -> bool {
    let (a, b) = (
        (k.before.0 - k.anchor.0, k.before.1 - k.anchor.1),
        (k.after.0 - k.anchor.0, k.after.1 - k.anchor.1),
    );
    let (la, lb) = (a.0.hypot(a.1), b.0.hypot(b.1));
    if la < 1e-6 || lb < 1e-6 {
        return false;
    }
    let cross = (a.0 * b.1 - a.1 * b.0) / (la * lb);
    let dot = (a.0 * b.0 + a.1 * b.1) / (la * lb);
    cross.abs() < 1e-3 && dot < 0.0
}

/// Knots of one subpath's commands.
fn knots_of(cmds: &[PathCmd]) -> (Vec<Knot>, bool) {
    let mut knots: Vec<Knot> = Vec::new();
    let mut closed = false;
    for c in cmds {
        let cur = knots.last().map_or((0.0, 0.0), |k| k.anchor);
        match *c {
            PathCmd::MoveTo { x, y } => knots.push(Knot {
                before: (x, y),
                anchor: (x, y),
                after: (x, y),
            }),
            PathCmd::LineTo { x, y } => knots.push(Knot {
                before: (x, y),
                anchor: (x, y),
                after: (x, y),
            }),
            PathCmd::QuadTo { x1, y1, x, y } => {
                let c1 = (
                    cur.0 + (x1 - cur.0) * 2.0 / 3.0,
                    cur.1 + (y1 - cur.1) * 2.0 / 3.0,
                );
                let c2 = (x + (x1 - x) * 2.0 / 3.0, y + (y1 - y) * 2.0 / 3.0);
                if let Some(k) = knots.last_mut() {
                    k.after = c1;
                }
                knots.push(Knot {
                    before: c2,
                    anchor: (x, y),
                    after: (x, y),
                });
            }
            PathCmd::CubicTo {
                x1,
                y1,
                x2,
                y2,
                x,
                y,
            } => {
                if let Some(k) = knots.last_mut() {
                    k.after = (x1, y1);
                }
                knots.push(Knot {
                    before: (x2, y2),
                    anchor: (x, y),
                    after: (x, y),
                });
            }
            PathCmd::Close => closed = true,
        }
    }
    // An explicit segment back to the start merges into the first knot.
    if closed
        && knots.len() > 1
        && let Some(last) = knots.last()
        && last.anchor == knots[0].anchor
    {
        let before = last.before;
        knots.pop();
        knots[0].before = before;
    }
    (knots, closed)
}

/// Writes a path as records: the path fill rule record, the initial fill
/// rule and the subpaths.
pub(crate) fn write(p: &VectorPath, width: u32, height: u32, fill_all: bool) -> Vec<u8> {
    let (w, h) = (width.max(1) as f64, height.max(1) as f64);
    let mut out = Vec::new();
    let record = |head: [u8; 2], body: &[u8], out: &mut Vec<u8>| {
        out.extend_from_slice(&head);
        out.extend_from_slice(body);
        out.resize(out.len() + (24 - body.len()), 0);
    };
    record(6u16.to_be_bytes(), &[], &mut out);
    record(
        8u16.to_be_bytes(),
        &(fill_all as u16).to_be_bytes(),
        &mut out,
    );
    for (op, cmds) in p.subpaths() {
        let (knots, closed) = knots_of(cmds);
        if knots.is_empty() || knots.len() > u16::MAX as usize {
            continue;
        }
        let mut head = Vec::with_capacity(24);
        head.extend_from_slice(&(knots.len() as u16).to_be_bytes());
        head.extend_from_slice(&op_code(op).to_be_bytes());
        head.extend_from_slice(&1u16.to_be_bytes());
        record(if closed { 0u16 } else { 3 }.to_be_bytes(), &head, &mut out);
        for k in &knots {
            let sel: u16 = match (closed, linked(k)) {
                (true, true) => 1,
                (true, false) => 2,
                (false, true) => 4,
                (false, false) => 5,
            };
            let mut body = Vec::with_capacity(24);
            put_point(&mut body, k.before, w, h);
            put_point(&mut body, k.anchor, w, h);
            put_point(&mut body, k.after, w, h);
            record(sel.to_be_bytes(), &body, &mut out);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_round_trip() {
        let p = VectorPath {
            commands: vec![
                PathCmd::MoveTo { x: 10.0, y: 20.0 },
                PathCmd::CubicTo {
                    x1: 30.0,
                    y1: 0.0,
                    x2: 70.0,
                    y2: 0.0,
                    x: 90.0,
                    y: 20.0,
                },
                PathCmd::LineTo { x: 90.0, y: 80.0 },
                PathCmd::Close,
                PathCmd::MoveTo { x: 5.0, y: 5.0 },
                PathCmd::LineTo { x: 50.0, y: 60.0 },
            ],
            ops: vec![PathOp::Combine, PathOp::Subtract],
        };
        let bytes = write(&p, 100, 100, false);
        assert_eq!(bytes.len() % RECORD, 0);
        // Fill rule, initial fill, 2 subpath headers and 5 knots.
        assert_eq!(bytes.len() / RECORD, 9);
        let back = read(&bytes, 100, 100);
        assert!(!back.fill_all && !back.dropped);
        assert_eq!(back.path.ops, p.ops);
        assert_eq!(back.path.commands.len(), p.commands.len());
        for (a, b) in back.path.commands.iter().zip(&p.commands) {
            let pts = |c: &PathCmd| match *c {
                PathCmd::MoveTo { x, y } | PathCmd::LineTo { x, y } => vec![x, y],
                PathCmd::CubicTo {
                    x1,
                    y1,
                    x2,
                    y2,
                    x,
                    y,
                } => vec![x1, y1, x2, y2, x, y],
                PathCmd::QuadTo { x1, y1, x, y } => vec![x1, y1, x, y],
                PathCmd::Close => vec![],
            };
            let (pa, pb) = (pts(a), pts(b));
            assert_eq!(pa.len(), pb.len(), "{a:?} vs {b:?}");
            assert!(pa.iter().zip(&pb).all(|(u, v)| (u - v).abs() < 1e-3));
        }
    }

    #[test]
    fn truncated_and_oversized_records_are_bounded() {
        let mut bytes = write(&VectorPath::default(), 10, 10, true);
        assert!(read(&bytes, 10, 10).fill_all);
        bytes.push(0);
        assert!(read(&bytes, 10, 10).dropped);
        // A length record announcing knots that never come.
        let mut r = vec![0u8; RECORD];
        r[3] = 200;
        let p = read(&r, 10, 10);
        assert!(p.path.is_empty() && p.path.ops.is_empty());
    }
}
