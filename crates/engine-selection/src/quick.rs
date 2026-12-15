//! Quick Selection: brushed pixels grow into the region they belong to.
//!
//! Interactive graph cut segmentation (Boykov and Jolly, ICCV 2001) with
//! Gaussian mixture color models (as in GrabCut, Rother et al. 2004),
//! solved locally around each brush stroke as in "Paint Selection" (Liu,
//! Sun and Shum, SIGGRAPH 2009): the existing selection and the brushed
//! pixels are fixed foreground, the color models decide the rest, and the
//! cut follows color edges. The region's border is not forced to the
//! background: that would make a cut through an object that extends past
//! the region cost more than a cut around the brush.

use crate::graphcut::GridGraph;
use engine_core::rng::SplitMix64;

/// Gaussian mixture over RGB with full covariances.
struct Gmm {
    comps: Vec<Component>,
}

struct Component {
    weight: f32,
    mean: [f32; 3],
    /// Inverse covariance `[xx, xy, xz, yy, yz, zz]`.
    inv: [f32; 6],
    /// `ln(weight) − ½·ln((2π)³·det Σ)`.
    log_norm: f32,
}

impl Gmm {
    /// Fits `k` components to `samples` by k-means++ seeding and a few
    /// k-means iterations (deterministic for a given `seed`).
    fn fit(samples: &[[f32; 3]], k: usize, seed: u64) -> Option<Gmm> {
        if samples.is_empty() {
            return None;
        }
        let k = k.min(samples.len());
        let mut rng = SplitMix64::new(seed);
        let d2 = |a: &[f32; 3], b: &[f32; 3]| {
            (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)
        };
        let mut centers = vec![samples[(rng.next_u64() % samples.len() as u64) as usize]];
        let mut best: Vec<f32> = samples.iter().map(|s| d2(s, &centers[0])).collect();
        while centers.len() < k {
            let total: f32 = best.iter().sum();
            if total <= 0.0 {
                break;
            }
            let mut t = rng.next_f32() * total;
            let mut pick = samples.len() - 1;
            for (i, b) in best.iter().enumerate() {
                t -= b;
                if t <= 0.0 {
                    pick = i;
                    break;
                }
            }
            centers.push(samples[pick]);
            for (b, s) in best.iter_mut().zip(samples) {
                *b = b.min(d2(s, &samples[pick]));
            }
        }
        let mut label = vec![0usize; samples.len()];
        for _ in 0..8 {
            for (l, s) in label.iter_mut().zip(samples) {
                *l = (0..centers.len())
                    .min_by(|&a, &b| d2(s, &centers[a]).total_cmp(&d2(s, &centers[b])))
                    .unwrap_or(0);
            }
            let mut sum = vec![[0.0f64; 4]; centers.len()];
            for (l, s) in label.iter().zip(samples) {
                for c in 0..3 {
                    sum[*l][c] += s[c] as f64;
                }
                sum[*l][3] += 1.0;
            }
            for (c, s) in centers.iter_mut().zip(&sum) {
                if s[3] > 0.0 {
                    *c = [
                        (s[0] / s[3]) as f32,
                        (s[1] / s[3]) as f32,
                        (s[2] / s[3]) as f32,
                    ];
                }
            }
        }
        let mut comps = Vec::new();
        for (j, mean) in centers.iter().enumerate() {
            let mut n = 0.0f64;
            let mut cov = [0.0f64; 6];
            for (l, s) in label.iter().zip(samples) {
                if *l != j {
                    continue;
                }
                let d = [
                    (s[0] - mean[0]) as f64,
                    (s[1] - mean[1]) as f64,
                    (s[2] - mean[2]) as f64,
                ];
                cov[0] += d[0] * d[0];
                cov[1] += d[0] * d[1];
                cov[2] += d[0] * d[2];
                cov[3] += d[1] * d[1];
                cov[4] += d[1] * d[2];
                cov[5] += d[2] * d[2];
                n += 1.0;
            }
            if n == 0.0 {
                continue;
            }
            // Regularized so flat regions do not give singular covariances.
            let reg = 1e-4;
            let c = [
                cov[0] / n + reg,
                cov[1] / n,
                cov[2] / n,
                cov[3] / n + reg,
                cov[4] / n,
                cov[5] / n + reg,
            ];
            let (ia, ib, ic) = (
                c[3] * c[5] - c[4] * c[4],
                c[2] * c[4] - c[1] * c[5],
                c[1] * c[4] - c[2] * c[3],
            );
            let det = c[0] * ia + c[1] * ib + c[2] * ic;
            if det <= 0.0 {
                continue;
            }
            let inv = [
                ia / det,
                ib / det,
                ic / det,
                (c[0] * c[5] - c[2] * c[2]) / det,
                (c[1] * c[2] - c[0] * c[4]) / det,
                (c[0] * c[3] - c[1] * c[1]) / det,
            ]
            .map(|v| v as f32);
            let weight = (n / samples.len() as f64) as f32;
            let log_norm =
                (weight as f64).ln() - 0.5 * ((2.0 * std::f64::consts::PI).powi(3) * det).ln();
            comps.push(Component {
                weight,
                mean: *mean,
                inv,
                log_norm: log_norm as f32,
            });
        }
        (!comps.is_empty()).then_some(Gmm { comps })
    }

    /// −ln p(color).
    fn cost(&self, c: &[f32; 3]) -> f32 {
        let mut best = f32::NEG_INFINITY;
        let mut terms = [0.0f32; 8];
        for (t, k) in terms.iter_mut().zip(&self.comps) {
            let d = [c[0] - k.mean[0], c[1] - k.mean[1], c[2] - k.mean[2]];
            let v = k.inv;
            let m = d[0] * (v[0] * d[0] + v[1] * d[1] + v[2] * d[2])
                + d[1] * (v[1] * d[0] + v[3] * d[1] + v[4] * d[2])
                + d[2] * (v[2] * d[0] + v[4] * d[1] + v[5] * d[2]);
            *t = k.log_norm - 0.5 * m;
            best = best.max(*t);
        }
        debug_assert!(self.comps.iter().all(|k| k.weight > 0.0));
        let sum: f32 = terms[..self.comps.len()]
            .iter()
            .map(|t| (t - best).exp())
            .sum();
        -(best + sum.ln())
    }
}

/// A region of interest for one Quick Selection step.
pub struct QuickRegion<'a> {
    pub w: usize,
    pub h: usize,
    /// Straight RGB, 0–1.
    pub rgb: &'a [[f32; 3]],
    /// Currently selected pixels (fixed foreground).
    pub selected: &'a [bool],
    /// Pixels under the brush (fixed foreground seeds).
    pub brush: &'a [bool],
}

/// Smoothness weight (GrabCut's γ for 0–1 colors, 4-connected).
const GAMMA: f32 = 50.0;
/// Components per color model.
const COMPONENTS: usize = 5;
/// At most this many samples per color model.
const MAX_SAMPLES: usize = 6000;

/// Returns the pixels of the region that end up selected: the existing
/// selection, plus the area connected to the brush that the cut assigns to
/// the foreground.
pub fn grow(r: &QuickRegion, seed: u64) -> Vec<bool> {
    let n = r.w * r.h;
    let fixed: Vec<bool> = (0..n).map(|i| r.selected[i] || r.brush[i]).collect();
    // Foreground model: the brushed pixels; background: the rest, sampled.
    let sample = |pick: &dyn Fn(usize) -> bool, salt: u64| -> Vec<[f32; 3]> {
        let idx: Vec<usize> = (0..n).filter(|&i| pick(i)).collect();
        let step = idx.len().div_ceil(MAX_SAMPLES).max(1);
        let mut rng = SplitMix64::new(seed ^ salt);
        let offset = (rng.next_u64() % step as u64) as usize;
        idx.iter()
            .skip(offset)
            .step_by(step)
            .map(|&i| r.rgb[i])
            .collect()
    };
    let fg = sample(&|i| r.brush[i], 0xF0);
    let bg = sample(&|i| !fixed[i], 0xB0);
    let (Some(fg_model), Some(bg_model)) = (
        Gmm::fit(&fg, COMPONENTS, seed ^ 1),
        Gmm::fit(&bg, COMPONENTS, seed ^ 2),
    ) else {
        // Nothing to separate: everything in reach of the brush is taken.
        return if bg.is_empty() { vec![true; n] } else { fixed };
    };
    // β = 1 / (2·⟨‖Iₚ − I_q‖²⟩) over neighbor pairs.
    let mut sum = 0.0f64;
    let mut pairs = 0usize;
    for y in 0..r.h {
        for x in 0..r.w {
            let i = y * r.w + x;
            if x + 1 < r.w {
                sum += dist2(&r.rgb[i], &r.rgb[i + 1]) as f64;
                pairs += 1;
            }
            if y + 1 < r.h {
                sum += dist2(&r.rgb[i], &r.rgb[i + r.w]) as f64;
                pairs += 1;
            }
        }
    }
    let beta = if sum > 0.0 {
        (pairs as f64 / (2.0 * sum)) as f32
    } else {
        0.0
    };
    let hard = 1e6f32;
    let mut g = GridGraph::new(r.w, r.h);
    for y in 0..r.h {
        for x in 0..r.w {
            let i = y * r.w + x;
            if fixed[i] {
                g.add_terminal(i, hard, 0.0);
            } else {
                // Cutting the source link labels the pixel background.
                let d = bg_model.cost(&r.rgb[i]) - fg_model.cost(&r.rgb[i]);
                if d > 0.0 {
                    g.add_terminal(i, d, 0.0);
                } else {
                    g.add_terminal(i, 0.0, -d);
                }
            }
            if x + 1 < r.w {
                g.set_edge(
                    i,
                    0,
                    GAMMA * (-beta * dist2(&r.rgb[i], &r.rgb[i + 1])).exp(),
                );
            }
            if y + 1 < r.h {
                g.set_edge(
                    i,
                    1,
                    GAMMA * (-beta * dist2(&r.rgb[i], &r.rgb[i + r.w])).exp(),
                );
            }
        }
    }
    let (_, side) = g.solve();
    // Keep only what is connected to the brush (and the old selection).
    let mut keep = fixed.clone();
    let mut stack: Vec<usize> = (0..n).filter(|&i| r.brush[i]).collect();
    while let Some(i) = stack.pop() {
        let (x, y) = (i % r.w, i / r.w);
        let mut visit = |j: usize| {
            if side[j] && !keep[j] {
                keep[j] = true;
                stack.push(j);
            }
        };
        if x > 0 {
            visit(i - 1);
        }
        if x + 1 < r.w {
            visit(i + 1);
        }
        if y > 0 {
            visit(i - r.w);
        }
        if y + 1 < r.h {
            visit(i + r.w);
        }
    }
    keep
}

#[inline]
fn dist2(a: &[f32; 3], b: &[f32; 3]) -> f32 {
    (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A noisy orange disc on a noisy teal background.
    fn scene(w: usize, h: usize) -> (Vec<[f32; 3]>, impl Fn(usize, usize) -> bool) {
        let inside = move |x: usize, y: usize| {
            let (dx, dy) = (x as f32 - w as f32 / 2.0, y as f32 - h as f32 / 2.0);
            dx * dx + dy * dy < (h as f32 * 0.3).powi(2)
        };
        let mut rng = SplitMix64::new(3);
        let rgb = (0..w * h)
            .map(|i| {
                let n = (rng.next_f32() - 0.5) * 0.12;
                if inside(i % w, i / w) {
                    [0.9 + n, 0.55 + n, 0.2 + n]
                } else {
                    [0.15 + n, 0.5 + n, 0.55 + n]
                }
            })
            .collect();
        (rgb, inside)
    }

    #[test]
    fn a_short_stroke_selects_the_whole_object() {
        let (w, h) = (80, 60);
        let (rgb, inside) = scene(w, h);
        let selected = vec![false; w * h];
        // A short stroke in the middle of the disc.
        let brush: Vec<bool> = (0..w * h)
            .map(|i| ((i % w) as i32 - 40).abs() <= 3 && ((i / w) as i32 - 30).abs() <= 2)
            .collect();
        let out = grow(
            &QuickRegion {
                w,
                h,
                rgb: &rgb,
                selected: &selected,
                brush: &brush,
            },
            9,
        );
        let mut wrong = 0;
        for y in 0..h {
            for x in 0..w {
                if out[y * w + x] != inside(x, y) {
                    wrong += 1;
                }
            }
        }
        // Only a few pixels along the anti-aliasing-free circle may differ.
        assert!(wrong < 40, "{wrong} pixels differ");
    }

    #[test]
    fn a_uniform_region_is_taken_whole_and_the_selection_is_kept() {
        let (w, h) = (60, 30);
        let rgb = vec![[0.5, 0.5, 0.5]; w * h];
        let selected: Vec<bool> = (0..w * h).map(|i| i % w < 5).collect();
        let brush: Vec<bool> = (0..w * h).map(|i| (i % w) == 30 && (i / w) == 15).collect();
        let out = grow(
            &QuickRegion {
                w,
                h,
                rgb: &rgb,
                selected: &selected,
                brush: &brush,
            },
            1,
        );
        assert!(out.iter().all(|&v| v));
    }

    #[test]
    fn an_object_larger_than_the_region_grows_to_the_region_border() {
        // An orange band across the whole region on teal: the brush in the
        // band selects all of it, up to the region's left and right ends.
        let (w, h) = (120, 40);
        let rgb: Vec<[f32; 3]> = (0..w * h)
            .map(|i| {
                if (10..30).contains(&(i / w)) {
                    [0.9, 0.55, 0.2]
                } else {
                    [0.15, 0.5, 0.55]
                }
            })
            .collect();
        let selected = vec![false; w * h];
        let brush: Vec<bool> = (0..w * h)
            .map(|i| ((i % w) as i32 - 60).abs() <= 4 && ((i / w) as i32 - 20).abs() <= 3)
            .collect();
        let out = grow(
            &QuickRegion {
                w,
                h,
                rgb: &rgb,
                selected: &selected,
                brush: &brush,
            },
            2,
        );
        for y in 0..h {
            for x in 0..w {
                assert_eq!(out[y * w + x], (10..30).contains(&y), "({x}, {y})");
            }
        }
    }

    #[test]
    fn identical_inputs_give_identical_results() {
        let (w, h) = (50, 40);
        let (rgb, _) = scene(w, h);
        let selected = vec![false; w * h];
        let brush: Vec<bool> = (0..w * h).map(|i| (i % w) == 25 && (i / w) == 20).collect();
        let r = QuickRegion {
            w,
            h,
            rgb: &rgb,
            selected: &selected,
            brush: &brush,
        };
        assert_eq!(grow(&r, 5), grow(&r, 5));
    }
}
