//! Puppet Warp: As-Rigid-As-Possible (ARAP) 2D mesh deformation.
//!
//! Builds a triangular mesh over the layer's opaque content, solves for
//! deformed vertex positions that preserve local triangle rigidity (or
//! similarity in Distort mode) while pulling placed pins to their target
//! positions and rotations, and rasterizes the deformed triangles with
//! per-vertex depth buffering so overlapping parts respect pin depth.

use crate::region::editable_raster;
use engine_core::buffer::ImageBuf;
use engine_core::error::{EngineError, EngineResult};
use engine_core::geom::IRect;
use engine_core::ids::LayerId;
use engine_document::Document;
use engine_document::layer::RasterContent;
use engine_filters::resample::{Filter, sample};
use serde::{Deserialize, Serialize};

/// Largest working pixel area accepted for Puppet Warp.
pub const MAX_PUPPET_PIXELS: u64 = 16_000_000;
/// Most pins allowed in a single Puppet Warp.
pub const MAX_PUPPET_PINS: usize = 256;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PuppetMode {
    Rigid,
    #[default]
    Normal,
    Distort,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PuppetDensity {
    Fewer,
    #[default]
    Normal,
    More,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PuppetPin {
    /// Pin position on the original layer (document pixels).
    pub src: [f64; 2],
    /// Target position after deformation (document pixels).
    pub dst: [f64; 2],
    /// Optional rotation around the pin in degrees.
    #[serde(default)]
    pub rotation: f64,
    /// Depth ordering when deformed parts overlap (higher renders in front).
    #[serde(default)]
    pub depth: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PuppetWarpOptions {
    pub pins: Vec<PuppetPin>,
    #[serde(default)]
    pub mode: PuppetMode,
    #[serde(default)]
    pub density: PuppetDensity,
    /// Padding around opaque content, in pixels (0–50).
    #[serde(default = "default_expansion")]
    pub expansion: f32,
    #[serde(default = "default_filter")]
    pub filter: Filter,
}

fn default_expansion() -> f32 {
    2.0
}

fn default_filter() -> Filter {
    Filter::Bilinear
}

#[derive(Clone, Debug)]
struct Mesh {
    /// Rest vertex positions (document space).
    rest: Vec<[f64; 2]>,
    /// Active triangles (indices into `rest`).
    tris: Vec<[usize; 3]>,
    /// Weighted undirected adjacency per vertex: `(neighbor, weight)`.
    adj: Vec<Vec<(usize, f64)>>,
}

/// Builds a triangular grid covering the opaque parts of `src` (expanded by `expansion` px).
fn build_mesh(
    src: &ImageBuf,
    bounds: IRect,
    density: PuppetDensity,
    expansion: f32,
    pins: &[PuppetPin],
) -> Mesh {
    let target_divs: usize = match density {
        PuppetDensity::Fewer => 12,
        PuppetDensity::Normal => 20,
        PuppetDensity::More => 30,
    };
    let max_side = bounds.w.max(bounds.h).max(1) as f64;
    let cell = (max_side / target_divs as f64).max(4.0);
    let nx = ((bounds.w as f64 / cell).ceil() as usize).clamp(2, 36);
    let ny = ((bounds.h as f64 / cell).ceil() as usize).clamp(2, 36);
    let dx = bounds.w as f64 / nx as f64;
    let dy = bounds.h as f64 / ny as f64;

    let mut grid_pts = Vec::with_capacity((nx + 1) * (ny + 1));
    for iy in 0..=ny {
        let y = bounds.y as f64 + iy as f64 * dy;
        for ix in 0..=nx {
            let x = bounds.x as f64 + ix as f64 * dx;
            grid_pts.push([x, y]);
        }
    }

    let pad = expansion.ceil() as i32;
    let cell_has_content = |ix: usize, iy: usize| -> bool {
        let x0 = (bounds.x + (ix as f64 * dx).floor() as i32 - pad).max(src.rect.x);
        let y0 = (bounds.y + (iy as f64 * dy).floor() as i32 - pad).max(src.rect.y);
        let x1 = (bounds.x + ((ix + 1) as f64 * dx).ceil() as i32 + pad).min(src.rect.right());
        let y1 = (bounds.y + ((iy + 1) as f64 * dy).ceil() as i32 + pad).min(src.rect.bottom());
        // Include any cell containing a pin so pins always bind to the mesh.
        for pin in pins {
            let cx0 = bounds.x as f64 + ix as f64 * dx - 1.0;
            let cy0 = bounds.y as f64 + iy as f64 * dy - 1.0;
            let cx1 = bounds.x as f64 + (ix + 1) as f64 * dx + 1.0;
            let cy1 = bounds.y as f64 + (iy + 1) as f64 * dy + 1.0;
            if pin.src[0] >= cx0 && pin.src[0] <= cx1 && pin.src[1] >= cy0 && pin.src[1] <= cy1 {
                return true;
            }
        }
        if x0 >= x1 || y0 >= y1 {
            return false;
        }
        let step_x = ((x1 - x0) / 8).max(1);
        let step_y = ((y1 - y0) / 8).max(1);
        let mut y = y0;
        while y < y1 {
            let row = src.row(y);
            let mut x = x0;
            while x < x1 {
                let a = row[(x - src.rect.x) as usize * 4 + 3];
                if a > 1e-3 {
                    return true;
                }
                x += step_x;
            }
            y += step_y;
        }
        false
    };

    let vid = |ix: usize, iy: usize| iy * (nx + 1) + ix;
    let mut raw_tris = Vec::with_capacity(nx * ny * 2);
    for iy in 0..ny {
        for ix in 0..nx {
            if !cell_has_content(ix, iy) {
                continue;
            }
            let v00 = vid(ix, iy);
            let v10 = vid(ix + 1, iy);
            let v01 = vid(ix, iy + 1);
            let v11 = vid(ix + 1, iy + 1);
            if (ix + iy) % 2 == 0 {
                raw_tris.push([v00, v10, v11]);
                raw_tris.push([v00, v11, v01]);
            } else {
                raw_tris.push([v00, v10, v01]);
                raw_tris.push([v10, v11, v01]);
            }
        }
    }

    // Compact vertex list to active vertices only.
    let mut remap = vec![usize::MAX; grid_pts.len()];
    let mut rest = Vec::new();
    let mut tris = Vec::with_capacity(raw_tris.len());
    for tri in raw_tris {
        let mut out = [0usize; 3];
        for (k, &v) in tri.iter().enumerate() {
            if remap[v] == usize::MAX {
                remap[v] = rest.len();
                rest.push(grid_pts[v]);
            }
            out[k] = remap[v];
        }
        tris.push(out);
    }

    let n = rest.len();
    let mut adj: Vec<Vec<(usize, f64)>> = vec![Vec::new(); n];
    let add_edge = |adj: &mut [Vec<(usize, f64)>], a: usize, b: usize, w: f64| {
        if let Some(e) = adj[a].iter_mut().find(|(nb, _)| *nb == b) {
            e.1 += w;
        } else {
            adj[a].push((b, w));
        }
    };
    let diag_thresh = (dx * dx + dy * dy) * 0.75;
    for &[a, b, c] in &tris {
        for (u, v) in [(a, b), (b, c), (c, a)] {
            let d2 = (rest[u][0] - rest[v][0]).powi(2) + (rest[u][1] - rest[v][1]).powi(2);
            // Axis edges get weight 1.0, diagonals 0.5 for isotropic stiffness.
            let w = if d2 > diag_thresh { 0.5 } else { 1.0 };
            add_edge(&mut adj, u, v, w);
            add_edge(&mut adj, v, u, w);
        }
    }

    Mesh { rest, tris, adj }
}

/// Barycentric coordinates of `p` in triangle `(a, b, c)`, or `None` if degenerate.
fn barycentric(p: [f64; 2], a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> Option<[f64; 3]> {
    let v0x = b[0] - a[0];
    let v0y = b[1] - a[1];
    let v1x = c[0] - a[0];
    let v1y = c[1] - a[1];
    let v2x = p[0] - a[0];
    let v2y = p[1] - a[1];
    let det = v0x * v1y - v1x * v0y;
    if det.abs() < 1e-12 {
        return None;
    }
    let inv = 1.0 / det;
    let v = (v2x * v1y - v1x * v2y) * inv;
    let w = (v0x * v2y - v2x * v0y) * inv;
    let u = 1.0 - v - w;
    Some([u, v, w])
}

#[derive(Clone, Debug)]
struct PinBinding {
    verts: [usize; 3],
    bary: [f64; 3],
    dst: [f64; 2],
    rotation_rad: f64,
}

/// Binds each pin to its enclosing triangle (or nearest vertex fallback).
fn bind_pins(mesh: &Mesh, pins: &[PuppetPin]) -> Vec<PinBinding> {
    let mut bindings = Vec::with_capacity(pins.len());
    for pin in pins {
        let mut found = None;
        for &tri in &mesh.tris {
            if let Some(b) = barycentric(
                pin.src,
                mesh.rest[tri[0]],
                mesh.rest[tri[1]],
                mesh.rest[tri[2]],
            ) && b[0] >= -1e-6
                && b[1] >= -1e-6
                && b[2] >= -1e-6
            {
                found = Some((tri, b));
                break;
            }
        }
        let (verts, bary) = match found {
            Some(pair) => pair,
            None => {
                // Pin lies slightly outside active mesh: snap to nearest vertex.
                let nearest = mesh
                    .rest
                    .iter()
                    .enumerate()
                    .min_by(|(_, a), (_, b)| {
                        let da = (a[0] - pin.src[0]).powi(2) + (a[1] - pin.src[1]).powi(2);
                        let db = (b[0] - pin.src[0]).powi(2) + (b[1] - pin.src[1]).powi(2);
                        da.total_cmp(&db)
                    })
                    .map(|(i, _)| i)
                    .unwrap_or(0);
                ([nearest, nearest, nearest], [1.0, 0.0, 0.0])
            }
        };
        bindings.push(PinBinding {
            verts,
            bary,
            dst: pin.dst,
            rotation_rad: pin.rotation.to_radians(),
        });
    }
    bindings
}

/// Solves `(L + P) x = rhs` via Jacobi-preconditioned conjugate gradient,
/// warm-started from `x`. `L` is the weighted graph Laplacian and `P` is the
/// pin barycentric penalty `lambda * sum_k (b_k b_k^T)`.
fn solve_pcg(
    mesh: &Mesh,
    bindings: &[PinBinding],
    lambda: f64,
    rhs: &[f64],
    x: &mut [f64],
    max_iter: usize,
) {
    let n = mesh.rest.len();
    if n == 0 {
        return;
    }
    let mut diag = vec![0.0; n];
    for (i, nbs) in mesh.adj.iter().enumerate() {
        diag[i] = nbs.iter().map(|&(_, w)| w).sum::<f64>();
    }
    for b in bindings {
        // Combine duplicate vertices cleanly if snapped to a single vertex.
        for a in 0..3 {
            let va = b.verts[a];
            for c in 0..3 {
                if b.verts[c] == va {
                    diag[va] += lambda * b.bary[a] * b.bary[c];
                }
            }
        }
    }
    let inv_diag: Vec<f64> = diag
        .iter()
        .map(|&d| if d > 1e-12 { 1.0 / d } else { 1.0 })
        .collect();

    let matvec = |v: &[f64], out: &mut [f64]| {
        for i in 0..n {
            let mut sum = 0.0;
            let vi = v[i];
            for &(j, w) in &mesh.adj[i] {
                sum += w * (vi - v[j]);
            }
            out[i] = sum;
        }
        for b in bindings {
            let dot =
                b.bary[0] * v[b.verts[0]] + b.bary[1] * v[b.verts[1]] + b.bary[2] * v[b.verts[2]];
            let s = lambda * dot;
            for k in 0..3 {
                out[b.verts[k]] += s * b.bary[k];
            }
        }
    };

    let mut ap = vec![0.0; n];
    matvec(x, &mut ap);
    let mut r = vec![0.0; n];
    let mut z = vec![0.0; n];
    let mut p = vec![0.0; n];
    let mut rz = 0.0;
    for i in 0..n {
        r[i] = rhs[i] - ap[i];
        z[i] = r[i] * inv_diag[i];
        p[i] = z[i];
        rz += r[i] * z[i];
    }
    if rz <= 1e-14 {
        return;
    }
    let tol = 1e-10 * rz.max(1.0);
    for _ in 0..max_iter {
        matvec(&p, &mut ap);
        let pap: f64 = p.iter().zip(&ap).map(|(a, b)| a * b).sum();
        if pap <= 1e-20 {
            break;
        }
        let alpha = rz / pap;
        let mut rz_next = 0.0;
        for i in 0..n {
            x[i] += alpha * p[i];
            r[i] -= alpha * ap[i];
            z[i] = r[i] * inv_diag[i];
            rz_next += r[i] * z[i];
        }
        if rz_next <= tol {
            break;
        }
        let beta = rz_next / rz;
        for i in 0..n {
            p[i] = z[i] + beta * p[i];
        }
        rz = rz_next;
    }
}

/// Solves ARAP deformation for the mesh vertices.
fn solve_arap(
    mesh: &Mesh,
    pins: &[PuppetPin],
    bindings: &[PinBinding],
    mode: PuppetMode,
) -> Vec<[f64; 2]> {
    let n = mesh.rest.len();
    if n == 0 || pins.is_empty() {
        return mesh.rest.clone();
    }
    // Single pin: exact rigid translation + rotation around the pin.
    if pins.len() == 1 {
        let pin = pins[0];
        let (s, c) = pin.rotation.to_radians().sin_cos();
        return mesh
            .rest
            .iter()
            .map(|p| {
                let rx = p[0] - pin.src[0];
                let ry = p[1] - pin.src[1];
                [pin.dst[0] + rx * c - ry * s, pin.dst[1] + rx * s + ry * c]
            })
            .collect();
    }

    // Connected components so components with 0 pins stay fixed and
    // components with 1 pin move rigidly instead of becoming singular.
    let mut comp = vec![usize::MAX; n];
    let mut comp_count = 0usize;
    let mut stack = Vec::new();
    for i in 0..n {
        if comp[i] != usize::MAX {
            continue;
        }
        comp[i] = comp_count;
        stack.push(i);
        while let Some(u) = stack.pop() {
            for &(v, _) in &mesh.adj[u] {
                if comp[v] == usize::MAX {
                    comp[v] = comp_count;
                    stack.push(v);
                }
            }
        }
        comp_count += 1;
    }
    let mut comp_pins: Vec<Vec<usize>> = vec![Vec::new(); comp_count];
    for (pi, b) in bindings.iter().enumerate() {
        let c = comp[b.verts[0]];
        comp_pins[c].push(pi);
    }

    // Initial guess: shift by mean pin displacement per component.
    let mut cur_x = vec![0.0; n];
    let mut cur_y = vec![0.0; n];
    for i in 0..n {
        let cp = &comp_pins[comp[i]];
        if cp.is_empty() {
            cur_x[i] = mesh.rest[i][0];
            cur_y[i] = mesh.rest[i][1];
        } else {
            let (mut ddx, mut ddy) = (0.0, 0.0);
            for &pi in cp {
                ddx += pins[pi].dst[0] - pins[pi].src[0];
                ddy += pins[pi].dst[1] - pins[pi].src[1];
            }
            let k = cp.len() as f64;
            cur_x[i] = mesh.rest[i][0] + ddx / k;
            cur_y[i] = mesh.rest[i][1] + ddy / k;
        }
    }

    // Explicit pin rotation bias per vertex.
    let mut pin_rot: Vec<Option<(f64, f64)>> = vec![None; n];
    for b in bindings {
        if b.rotation_rad.abs() > 1e-6 {
            let (s, c) = b.rotation_rad.sin_cos();
            for &v in &b.verts {
                pin_rot[v] = Some((c, s));
            }
        }
    }

    // Add gentle anchoring for unpinned components so the global matrix stays SPD.
    let mut full_bindings = bindings.to_vec();
    for (ci, cp) in comp_pins.iter().enumerate() {
        if cp.is_empty()
            && let Some(v) = comp.iter().position(|&c| c == ci)
        {
            full_bindings.push(PinBinding {
                verts: [v, v, v],
                bary: [1.0, 0.0, 0.0],
                dst: mesh.rest[v],
                rotation_rad: 0.0,
            });
        }
    }

    let (iters, lambda, allow_scale, rot_bias) = match mode {
        PuppetMode::Rigid => (12, 800.0, false, 0.85),
        PuppetMode::Normal => (8, 500.0, false, 0.65),
        PuppetMode::Distort => (6, 400.0, true, 0.45),
    };

    // Per-vertex 2x2 local transform: [a, -b; b, a] stored as (a, b).
    let mut local = vec![(1.0f64, 0.0f64); n];
    let mut rhs_x = vec![0.0; n];
    let mut rhs_y = vec![0.0; n];

    // Step 0: pure Laplacian warm-start (identity local rotations) before ARAP iterations.
    for iter in 0..=iters {
        if iter > 0 {
            for i in 0..n {
                let mut a = 0.0;
                let mut b = 0.0;
                let mut denom = 0.0;
                for &(j, w) in &mesh.adj[i] {
                    let dx = mesh.rest[i][0] - mesh.rest[j][0];
                    let dy = mesh.rest[i][1] - mesh.rest[j][1];
                    let px = cur_x[i] - cur_x[j];
                    let py = cur_y[i] - cur_y[j];
                    a += w * (dx * px + dy * py);
                    b += w * (dx * py - dy * px);
                    denom += w * (dx * dx + dy * dy);
                }
                let norm = a.hypot(b);
                let (mut ca, mut cb) = if norm > 1e-12 {
                    let s = if allow_scale && denom > 1e-12 {
                        (norm / denom).clamp(0.35, 3.0)
                    } else {
                        1.0
                    };
                    (a / norm * s, b / norm * s)
                } else {
                    (1.0, 0.0)
                };
                if let Some((rc, rs)) = pin_rot[i] {
                    ca = ca * (1.0 - rot_bias) + rc * rot_bias;
                    cb = cb * (1.0 - rot_bias) + rs * rot_bias;
                    if !allow_scale {
                        let rn = ca.hypot(cb);
                        if rn > 1e-12 {
                            ca /= rn;
                            cb /= rn;
                        }
                    }
                }
                local[i] = (ca, cb);
            }
        }

        // Assemble RHS: 0.5 * sum_j w_ij (R_i + R_j) (p_i - p_j) + pin penalties.
        rhs_x.fill(0.0);
        rhs_y.fill(0.0);
        for i in 0..n {
            let (ai, bi) = local[i];
            let mut sx = 0.0;
            let mut sy = 0.0;
            for &(j, w) in &mesh.adj[i] {
                let (aj, bj) = local[j];
                let ca = 0.5 * (ai + aj);
                let cb = 0.5 * (bi + bj);
                let dx = mesh.rest[i][0] - mesh.rest[j][0];
                let dy = mesh.rest[i][1] - mesh.rest[j][1];
                sx += w * (ca * dx - cb * dy);
                sy += w * (cb * dx + ca * dy);
            }
            rhs_x[i] = sx;
            rhs_y[i] = sy;
        }
        for b in &full_bindings {
            for k in 0..3 {
                rhs_x[b.verts[k]] += lambda * b.bary[k] * b.dst[0];
                rhs_y[b.verts[k]] += lambda * b.bary[k] * b.dst[1];
            }
        }
        let pcg_iters = if iter == 0 { 120 } else { 40 };
        solve_pcg(mesh, &full_bindings, lambda, &rhs_x, &mut cur_x, pcg_iters);
        solve_pcg(mesh, &full_bindings, lambda, &rhs_y, &mut cur_y, pcg_iters);
    }

    (0..n).map(|i| [cur_x[i], cur_y[i]]).collect()
}

/// Computes per-vertex depth via inverse-distance weighting of pins.
fn vertex_depths(rest: &[[f64; 2]], pins: &[PuppetPin]) -> Vec<f32> {
    if pins.is_empty() {
        return vec![0.0; rest.len()];
    }
    if pins.iter().all(|p| (p.depth - pins[0].depth).abs() < 1e-6) {
        return vec![pins[0].depth; rest.len()];
    }
    rest.iter()
        .map(|p| {
            let mut num = 0.0f64;
            let mut den = 0.0f64;
            for pin in pins {
                let d2 = (p[0] - pin.src[0]).powi(2) + (p[1] - pin.src[1]).powi(2);
                if d2 < 1e-6 {
                    return pin.depth;
                }
                let w = 1.0 / d2;
                num += w * pin.depth as f64;
                den += w;
            }
            (num / den.max(1e-12)) as f32
        })
        .collect()
}

/// Applies Puppet Warp to a raster layer as one undoable transaction.
pub fn puppet_warp(doc: &mut Document, id: LayerId, opts: &PuppetWarpOptions) -> EngineResult<()> {
    if opts.pins.len() > MAX_PUPPET_PINS {
        return Err(EngineError::InvalidParameter(
            "too many Puppet Warp pins".into(),
        ));
    }
    if !(opts.expansion.is_finite() && (0.0..=50.0).contains(&opts.expansion)) {
        return Err(EngineError::InvalidParameter(
            "expansion must be between 0 and 50 px".into(),
        ));
    }
    for p in &opts.pins {
        if !(p.src[0].is_finite()
            && p.src[1].is_finite()
            && p.dst[0].is_finite()
            && p.dst[1].is_finite()
            && p.rotation.is_finite()
            && p.depth.is_finite())
        {
            return Err(EngineError::InvalidParameter(
                "invalid Puppet Warp pin".into(),
            ));
        }
    }
    if opts.pins.is_empty() {
        return Err(EngineError::Noop("place at least one pin to warp"));
    }

    let rc = editable_raster(doc, id)?.clone();
    let src_bounds = rc
        .pixels
        .content_bounds()
        .translate(rc.offset.0, rc.offset.1);
    if src_bounds.is_empty() {
        return Err(EngineError::Noop("the layer is empty"));
    }
    let pad = opts.expansion.ceil() as i32;
    let mesh_bounds = src_bounds.inflate(pad);
    if mesh_bounds.area() > MAX_PUPPET_PIXELS {
        return Err(EngineError::InvalidParameter(
            "layer is too large for Puppet Warp (16 MP max)".into(),
        ));
    }

    let mut src = ImageBuf::new(mesh_bounds)?;
    rc.pixels.read_into(&mut src, rc.offset);

    let mesh = build_mesh(&src, mesh_bounds, opts.density, opts.expansion, &opts.pins);
    if mesh.tris.is_empty() {
        return Err(EngineError::Noop("no mesh content to warp"));
    }
    let bindings = bind_pins(&mesh, &opts.pins);
    let deformed = solve_arap(&mesh, &opts.pins, &bindings, opts.mode);
    let depths = vertex_depths(&mesh.rest, &opts.pins);

    // Output bounds clamped to a safe margin around the canvas.
    let canvas = doc.canvas_rect();
    let limit = canvas.inflate(canvas.w.max(canvas.h).max(1024));
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for p in &deformed {
        if !(p[0].is_finite() && p[1].is_finite()) {
            return Err(EngineError::InvalidParameter("warp diverged".into()));
        }
        min_x = min_x.min(p[0]);
        min_y = min_y.min(p[1]);
        max_x = max_x.max(p[0]);
        max_y = max_y.max(p[1]);
    }
    let dst_rect = IRect::from_ltrb(
        min_x.floor() as i32 - 1,
        min_y.floor() as i32 - 1,
        max_x.ceil() as i32 + 1,
        max_y.ceil() as i32 + 1,
    )
    .intersect(&limit);
    if dst_rect.is_empty() {
        return Err(EngineError::InvalidParameter(
            "warped layer lies outside the allowed area".into(),
        ));
    }
    if dst_rect.area() > MAX_PUPPET_PIXELS {
        return Err(EngineError::InvalidParameter(
            "warped output exceeds 16 MP limit".into(),
        ));
    }

    let mut out = ImageBuf::new(dst_rect)?;
    let out_w = dst_rect.w as usize;
    let out_h = dst_rect.h as usize;
    let mut zbuf = vec![f32::NEG_INFINITY; out_w * out_h];

    for &[i0, i1, i2] in &mesh.tris {
        let (da, db, dc) = (deformed[i0], deformed[i1], deformed[i2]);
        let (sa, sb, sc) = (mesh.rest[i0], mesh.rest[i1], mesh.rest[i2]);
        let (za, zb, zc) = (depths[i0], depths[i1], depths[i2]);

        let tx0 = (da[0].min(db[0]).min(dc[0]).floor() as i32).max(dst_rect.x);
        let ty0 = (da[1].min(db[1]).min(dc[1]).floor() as i32).max(dst_rect.y);
        let tx1 = (da[0].max(db[0]).max(dc[0]).ceil() as i32).min(dst_rect.right());
        let ty1 = (da[1].max(db[1]).max(dc[1]).ceil() as i32).min(dst_rect.bottom());
        if tx0 >= tx1 || ty0 >= ty1 {
            continue;
        }
        let v0x = db[0] - da[0];
        let v0y = db[1] - da[1];
        let v1x = dc[0] - da[0];
        let v1y = dc[1] - da[1];
        let det = v0x * v1y - v1x * v0y;
        if det.abs() < 1e-9 {
            continue;
        }
        let inv = 1.0 / det;

        for y in ty0..ty1 {
            let py = y as f64 + 0.5 - da[1];
            let ry = (y - dst_rect.y) as usize;
            let row = out.row_mut(y);
            for x in tx0..tx1 {
                let px = x as f64 + 0.5 - da[0];
                let v = (px * v1y - v1x * py) * inv;
                let w = (v0x * py - px * v0y) * inv;
                let u = 1.0 - v - w;
                if u < -1e-4 || v < -1e-4 || w < -1e-4 {
                    continue;
                }
                let z = u as f32 * za + v as f32 * zb + w as f32 * zc;
                let rx = (x - dst_rect.x) as usize;
                let zi = ry * out_w + rx;
                if z < zbuf[zi] {
                    continue;
                }
                let sx = (u * sa[0] + v * sb[0] + w * sc[0]) as f32;
                let sy = (u * sa[1] + v * sb[1] + w * sc[1]) as f32;
                let px_rgba = sample(&src, sx, sy, opts.filter);
                // Preserve transparent background beneath overlapping opaque pixels.
                if px_rgba[3] <= 1e-4 && zbuf[zi] > f32::NEG_INFINITY {
                    continue;
                }
                zbuf[zi] = z;
                row[rx * 4..rx * 4 + 4].copy_from_slice(&px_rgba);
            }
        }
    }

    let depth = doc.depth();
    let mut new_rc = RasterContent::new(depth);
    new_rc.pixels.write_from(&out, dst_rect, (0, 0));

    doc.transact("Puppet Warp", |d| {
        let l = d.layer_mut(id)?;
        let before = l.affected_bounds(canvas);
        if let Some(r) = l.raster_mut() {
            *r = new_rc;
        }
        let after = l.affected_bounds(canvas);
        d.mark_dirty(before.union(&after).intersect(&canvas));
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_core::pixel::BitDepth;

    fn bar_doc() -> (Document, LayerId) {
        let mut doc = Document::new("Puppet", 160, 160, BitDepth::U8).expect("doc");
        let rect = IRect::new(30, 60, 100, 40);
        let mut buf = ImageBuf::new(rect).expect("buf");
        buf.fill([0.2, 0.6, 0.9, 1.0]);
        let id = doc
            .transact("draw", |d| {
                let id = d.new_raster_layer("L", None)?;
                let l = d.layer_mut(id)?;
                l.raster_mut()
                    .expect("raster")
                    .pixels
                    .write_from(&buf, rect, (0, 0));
                Ok(id)
            })
            .expect("draw");
        (doc, id)
    }

    #[test]
    fn identity_pins_preserve_layer() {
        let (mut doc, id) = bar_doc();
        let before = doc
            .layer(id)
            .expect("l")
            .raster()
            .expect("r")
            .pixels
            .pixel(80, 80);
        puppet_warp(
            &mut doc,
            id,
            &PuppetWarpOptions {
                pins: vec![
                    PuppetPin {
                        src: [40.0, 80.0],
                        dst: [40.0, 80.0],
                        rotation: 0.0,
                        depth: 0.0,
                    },
                    PuppetPin {
                        src: [120.0, 80.0],
                        dst: [120.0, 80.0],
                        rotation: 0.0,
                        depth: 0.0,
                    },
                ],
                mode: PuppetMode::Normal,
                density: PuppetDensity::Normal,
                expansion: 2.0,
                filter: Filter::Bilinear,
            },
        )
        .expect("warp");
        let after = doc
            .layer(id)
            .expect("l")
            .raster()
            .expect("r")
            .pixels
            .pixel(80, 80);
        assert!((after.r - before.r).abs() < 0.02 && (after.a - 1.0).abs() < 0.02);
    }

    #[test]
    fn moving_right_pin_bends_bar_upward_and_is_undoable() {
        let (mut doc, id) = bar_doc();
        puppet_warp(
            &mut doc,
            id,
            &PuppetWarpOptions {
                pins: vec![
                    PuppetPin {
                        src: [40.0, 80.0],
                        dst: [40.0, 80.0],
                        rotation: 0.0,
                        depth: 0.0,
                    },
                    PuppetPin {
                        src: [120.0, 80.0],
                        dst: [120.0, 40.0],
                        rotation: 0.0,
                        depth: 0.0,
                    },
                ],
                mode: PuppetMode::Rigid,
                density: PuppetDensity::Normal,
                expansion: 2.0,
                filter: Filter::Bilinear,
            },
        )
        .expect("warp");
        let rc = doc.layer(id).expect("l").raster().expect("r");
        // Left pin stays anchored near (40, 80); right end moved up near (120, 40).
        assert!(rc.pixels.pixel(40, 80).a > 0.8);
        assert!(rc.pixels.pixel(120, 40).a > 0.8);
        assert!(rc.pixels.pixel(120, 95).a < 0.1);
        assert!(doc.undo());
        assert!(
            doc.layer(id)
                .expect("l")
                .raster()
                .expect("r")
                .pixels
                .pixel(120, 40)
                .a
                < 0.1
        );
    }

    #[test]
    fn pin_depth_orders_overlapping_parts() {
        let mut doc = Document::new("Depth", 140, 100, BitDepth::U8).expect("doc");
        let rect = IRect::new(20, 30, 100, 40);
        let mut buf = ImageBuf::new(rect).expect("buf");
        for y in rect.y..rect.bottom() {
            let row = buf.row_mut(y);
            for x in rect.x..rect.right() {
                let i = (x - rect.x) as usize * 4;
                if x < 70 {
                    row[i..i + 4].copy_from_slice(&[1.0, 0.0, 0.0, 1.0]); // red left half
                } else {
                    row[i..i + 4].copy_from_slice(&[0.0, 0.0, 1.0, 1.0]); // blue right half
                }
            }
        }
        let id = doc
            .transact("draw", |d| {
                let id = d.new_raster_layer("L", None)?;
                d.layer_mut(id)?
                    .raster_mut()
                    .expect("r")
                    .pixels
                    .write_from(&buf, rect, (0, 0));
                Ok(id)
            })
            .expect("draw");
        // Swing the blue right half around an elbow so it overlaps the red left half cleanly.
        let mut run_fold = |right_depth: f32| {
            puppet_warp(
                &mut doc,
                id,
                &PuppetWarpOptions {
                    pins: vec![
                        PuppetPin {
                            src: [35.0, 50.0],
                            dst: [35.0, 50.0],
                            rotation: 0.0,
                            depth: 0.0,
                        },
                        PuppetPin {
                            src: [70.0, 50.0],
                            dst: [70.0, 25.0],
                            rotation: 0.0,
                            depth: 0.0,
                        },
                        PuppetPin {
                            src: [105.0, 50.0],
                            dst: [35.0, 50.0],
                            rotation: 160.0,
                            depth: right_depth,
                        },
                    ],
                    mode: PuppetMode::Normal,
                    density: PuppetDensity::Normal,
                    expansion: 1.0,
                    filter: Filter::Nearest,
                },
            )
            .expect("fold");
            let px = doc
                .layer(id)
                .expect("l")
                .raster()
                .expect("r")
                .pixels
                .pixel(35, 50);
            assert!(doc.undo());
            px
        };
        let blue_front = run_fold(2.0);
        assert!(
            blue_front.b > 0.8 && blue_front.r < 0.2,
            "expected blue on top, got {blue_front:?}"
        );
        let red_front = run_fold(-2.0);
        assert!(
            red_front.r > 0.8 && red_front.b < 0.2,
            "expected red on top, got {red_front:?}"
        );
    }
}
