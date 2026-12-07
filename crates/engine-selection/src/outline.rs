//! Selection outlines ("marching ants") as pixel-edge segments.

use engine_core::geom::IRect;
use engine_core::mask::MaskGrid;

/// Axis-aligned boundary segments `[x0, y0, x1, y1]` (document coordinates)
/// between pixels with coverage ≥ 50% and pixels below it, restricted to
/// `region`. Collinear runs are merged. Returns `None` if more than
/// `max_segments` would be produced (callers then show a bounding box).
pub fn outline(m: &MaskGrid, region: IRect, max_segments: usize) -> Option<Vec<[i32; 4]>> {
    let r = match m.nonzero_bounds() {
        Some(b) => b.inflate(1).intersect(&region.inflate(1)),
        None => region.inflate(1),
    };
    if r.is_empty() {
        return Some(Vec::new());
    }
    let data = m.read_u8(r);
    let (w, h) = (r.w as usize, r.h as usize);
    let inside = |x: isize, y: isize| -> bool {
        if x < 0 || y < 0 || x >= w as isize || y >= h as isize {
            false
        } else {
            data[y as usize * w + x as usize] >= 128
        }
    };
    let mut segs = Vec::new();
    // Horizontal edges: between row y-1 and y.
    for y in 0..=h as isize {
        let mut run: Option<isize> = None;
        for x in 0..=w as isize {
            let edge = x < w as isize && inside(x, y - 1) != inside(x, y);
            match (edge, run) {
                (true, None) => run = Some(x),
                (false, Some(s)) => {
                    segs.push([
                        r.x + s as i32,
                        r.y + y as i32,
                        r.x + x as i32,
                        r.y + y as i32,
                    ]);
                    run = None;
                }
                _ => {}
            }
        }
        if segs.len() > max_segments {
            return None;
        }
    }
    // Vertical edges: between column x-1 and x.
    for x in 0..=w as isize {
        let mut run: Option<isize> = None;
        for y in 0..=h as isize {
            let edge = y < h as isize && inside(x - 1, y) != inside(x, y);
            match (edge, run) {
                (true, None) => run = Some(y),
                (false, Some(s)) => {
                    segs.push([
                        r.x + x as i32,
                        r.y + s as i32,
                        r.x + x as i32,
                        r.y + y as i32,
                    ]);
                    run = None;
                }
                _ => {}
            }
        }
        if segs.len() > max_segments {
            return None;
        }
    }
    Some(segs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rectangle_has_four_segments() {
        let mut m = MaskGrid::new(0);
        m.fill_rect(IRect::new(10, 20, 30, 40), 255);
        let segs = outline(&m, IRect::new(0, 0, 100, 100), 1000).expect("segments");
        assert_eq!(segs.len(), 4);
        assert!(segs.contains(&[10, 20, 40, 20]));
        assert!(segs.contains(&[10, 20, 10, 60]));
    }
}
