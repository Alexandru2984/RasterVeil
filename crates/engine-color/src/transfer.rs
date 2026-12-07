//! Transfer functions (EOTF/OETF).

/// IEC 61966-2-1 sRGB decoding (encoded → linear light).
#[inline]
pub fn srgb_to_linear(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

/// IEC 61966-2-1 sRGB encoding (linear light → encoded).
#[inline]
pub fn linear_to_srgb(v: f32) -> f32 {
    if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.max(0.0).powf(1.0 / 2.4) - 0.055
    }
}

/// Pure power-law gamma (Adobe RGB uses 563/256 ≈ 2.19921875).
#[inline]
pub fn gamma_decode(v: f32, gamma: f32) -> f32 {
    v.max(0.0).powf(gamma)
}

#[inline]
pub fn gamma_encode(v: f32, gamma: f32) -> f32 {
    v.max(0.0).powf(1.0 / gamma)
}

/// Rec. 709 / Rec. 2020 OETF inverse (encoded → scene linear).
#[inline]
pub fn rec709_to_linear(v: f32) -> f32 {
    if v < 0.081 {
        v / 4.5
    } else {
        ((v + 0.099) / 1.099).powf(1.0 / 0.45)
    }
}

#[inline]
pub fn linear_to_rec709(v: f32) -> f32 {
    if v < 0.018 {
        4.5 * v
    } else {
        1.099 * v.max(0.0).powf(0.45) - 0.099
    }
}

/// 256-entry table: sRGB-encoded u8 → linear f32.
pub fn srgb_u8_to_linear_table() -> [f32; 256] {
    let mut t = [0.0f32; 256];
    for (i, v) in t.iter_mut().enumerate() {
        *v = srgb_to_linear(i as f32 / 255.0);
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn srgb_roundtrip() {
        for i in 0..=255 {
            let v = i as f32 / 255.0;
            let r = linear_to_srgb(srgb_to_linear(v));
            assert!((r - v).abs() < 1e-5, "{v} -> {r}");
        }
        assert!((srgb_to_linear(0.5) - 0.214_041).abs() < 1e-5);
    }

    #[test]
    fn rec709_roundtrip() {
        for i in 0..=100 {
            let v = i as f32 / 100.0;
            assert!((linear_to_rec709(rec709_to_linear(v)) - v).abs() < 1e-4);
        }
    }
}
