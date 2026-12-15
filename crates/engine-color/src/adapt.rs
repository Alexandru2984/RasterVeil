//! Chromatic adaptation and white points: 3×3 matrix helpers, the linear
//! Bradford transform, the Planckian locus and correlated color
//! temperature.

pub type Mat3 = [[f64; 3]; 3];

pub const IDENTITY: Mat3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

/// CIE 1931 xy of D50 and D65 (as used by ICC and sRGB).
pub const D50_XY: [f64; 2] = [0.345_70, 0.358_50];
pub const D65_XY: [f64; 2] = [0.312_70, 0.329_00];

pub fn mat_mul(a: &Mat3, b: &Mat3) -> Mat3 {
    let mut o = [[0.0; 3]; 3];
    for (i, row) in o.iter_mut().enumerate() {
        for (j, v) in row.iter_mut().enumerate() {
            *v = (0..3).map(|k| a[i][k] * b[k][j]).sum();
        }
    }
    o
}

pub fn mat_vec(m: &Mat3, v: [f64; 3]) -> [f64; 3] {
    [0, 1, 2].map(|i| m[i][0] * v[0] + m[i][1] * v[1] + m[i][2] * v[2])
}

pub fn diag(v: [f64; 3]) -> Mat3 {
    [[v[0], 0.0, 0.0], [0.0, v[1], 0.0], [0.0, 0.0, v[2]]]
}

/// Inverse of `m`, or `None` when it is singular.
pub fn invert(m: &Mat3) -> Option<Mat3> {
    let [[a, b, c], [d, e, f], [g, h, i]] = *m;
    let co = [e * i - f * h, -(d * i - f * g), d * h - e * g];
    let det = a * co[0] + b * co[1] + c * co[2];
    if !det.is_finite() || det.abs() < 1e-20 {
        return None;
    }
    let k = 1.0 / det;
    Some([
        [co[0] * k, -(b * i - c * h) * k, (b * f - c * e) * k],
        [co[1] * k, (a * i - c * g) * k, -(a * f - c * d) * k],
        [co[2] * k, -(a * h - b * g) * k, (a * e - b * d) * k],
    ])
}

/// XYZ (Y = 1) of chromaticity `xy`.
pub fn xy_to_xyz([x, y]: [f64; 2]) -> [f64; 3] {
    let y = y.max(1e-9);
    [x / y, 1.0, (1.0 - x - y) / y]
}

pub fn xyz_to_xy([x, y, z]: [f64; 3]) -> [f64; 2] {
    let s = x + y + z;
    if s.abs() < 1e-12 {
        D50_XY
    } else {
        [x / s, y / s]
    }
}

/// CIE 1960 uv of `xy`.
pub fn xy_to_uv([x, y]: [f64; 2]) -> [f64; 2] {
    let d = -2.0 * x + 12.0 * y + 3.0;
    [4.0 * x / d, 6.0 * y / d]
}

pub fn uv_to_xy([u, v]: [f64; 2]) -> [f64; 2] {
    let d = 2.0 * u - 8.0 * v + 4.0;
    [3.0 * u / d, 2.0 * v / d]
}

/// CIE 1931 xy of the Planckian locus at `t` kelvin (Kim et al. 2002),
/// valid from 1667 K to 25000 K.
pub fn planck_xy(t: f64) -> [f64; 2] {
    let t = t.clamp(1667.0, 25000.0);
    let (t2, t3) = (t * t, t * t * t);
    let x = if t <= 4000.0 {
        -0.266_123_9e9 / t3 - 0.234_358_9e6 / t2 + 0.877_695_6e3 / t + 0.179_910
    } else {
        -3.025_846_9e9 / t3 + 2.107_037_9e6 / t2 + 0.222_634_7e3 / t + 0.240_390
    };
    let (x2, x3) = (x * x, x * x * x);
    let y = if t <= 2222.0 {
        -1.106_381_4 * x3 - 1.348_110_20 * x2 + 2.185_558_32 * x - 0.202_196_83
    } else if t <= 4000.0 {
        -0.954_947_6 * x3 - 1.374_185_93 * x2 + 2.091_370_15 * x - 0.167_488_67
    } else {
        3.081_758_0 * x3 - 5.873_386_70 * x2 + 3.751_129_97 * x - 0.370_014_83
    };
    [x, y]
}

/// Illuminant at `t` kelvin moved `duv` across the Planckian locus in CIE
/// 1960 uv (along its isotherm; positive is greener), as CIE xy.
pub fn illuminant_xy(t: f64, duv: f64) -> [f64; 2] {
    let uv = xy_to_uv(planck_xy(t));
    let (a, b) = (xy_to_uv(planck_xy(t * 1.01)), xy_to_uv(planck_xy(t / 1.01)));
    let (tu, tv) = (a[0] - b[0], a[1] - b[1]);
    let n = tu.hypot(tv).max(1e-12);
    // The normal pointing to larger v (toward green).
    let (nu, nv) = if tu <= 0.0 {
        (tv / n, -tu / n)
    } else {
        (-tv / n, tu / n)
    };
    uv_to_xy([uv[0] + nu * duv, uv[1] + nv * duv])
}

/// Correlated color temperature of `xy` in kelvin (McCamy 1992; within a
/// few kelvin of the locus from 2000 K to 12500 K).
pub fn cct(xy: [f64; 2]) -> f64 {
    let n = (xy[0] - 0.3320) / (0.1858 - xy[1]);
    (449.0 * n * n * n + 3525.0 * n * n + 6823.3 * n + 5520.33).clamp(1000.0, 50000.0)
}

const BRADFORD: Mat3 = [
    [0.8951, 0.2664, -0.1614],
    [-0.7502, 1.7135, 0.0367],
    [0.0389, -0.0685, 1.0296],
];

/// Linear Bradford: XYZ → XYZ adapting colors seen under white `src` to
/// white `dst` (both XYZ).
pub fn bradford(src: [f64; 3], dst: [f64; 3]) -> Mat3 {
    let (s, d) = (mat_vec(&BRADFORD, src), mat_vec(&BRADFORD, dst));
    let scale = diag([d[0] / s[0], d[1] / s[1], d[2] / s[2]]);
    let inv = invert(&BRADFORD).unwrap_or(IDENTITY);
    mat_mul(&inv, &mat_mul(&scale, &BRADFORD))
}

/// Bradford adaptation between chromaticities.
pub fn bradford_xy(src: [f64; 2], dst: [f64; 2]) -> Mat3 {
    bradford(xy_to_xyz(src), xy_to_xyz(dst))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inverse_and_bradford_round_trip() {
        let m = [[0.9, 0.2, -0.1], [0.1, 1.1, 0.05], [0.02, -0.1, 0.8]];
        let p = mat_mul(&m, &invert(&m).expect("invertible"));
        for (i, row) in p.iter().enumerate() {
            for (j, v) in row.iter().enumerate() {
                assert!((v - if i == j { 1.0 } else { 0.0 }).abs() < 1e-12);
            }
        }
        // D65 white maps to D50 white.
        let a = bradford_xy(D65_XY, D50_XY);
        let w = mat_vec(&a, xy_to_xyz(D65_XY));
        let d50 = xy_to_xyz(D50_XY);
        assert!((0..3).all(|k| (w[k] - d50[k]).abs() < 1e-9));
    }

    #[test]
    fn locus_and_temperature_agree() {
        for t in [2856.0, 4000.0, 5003.0, 6504.0, 9000.0] {
            let est = cct(planck_xy(t));
            assert!((est - t).abs() / t < 0.01, "{t} → {est}");
        }
        assert!((cct(D65_XY) - 6504.0).abs() < 20.0);
        let [x, y] = planck_xy(6504.0);
        assert!((x - 0.3135).abs() < 0.002 && (y - 0.3236).abs() < 0.002);
        // Tint moves across the locus: greener raises v.
        let g = xy_to_uv(illuminant_xy(5000.0, 0.01));
        let n = xy_to_uv(planck_xy(5000.0));
        assert!(g[1] > n[1]);
    }
}
