//! Deterministic, seedable pseudo-random numbers.
//!
//! Serialized non-destructive operations (noise filters, dissolve, brush
//! scatter) must render identically after a save/load cycle and across
//! platforms, so the engine never uses OS randomness for image content.

/// SplitMix64 generator: tiny, fast, good statistical quality for image noise.
#[derive(Clone, Debug)]
pub struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    pub fn new(seed: u64) -> Self {
        SplitMix64 { state: seed }
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in `[0, 1)`.
    pub fn next_f32(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }

    /// Standard normal sample (Box–Muller).
    pub fn next_gaussian(&mut self) -> f32 {
        let u1 = (self.next_f32()).max(1e-7);
        let u2 = self.next_f32();
        (-2.0 * u1.ln()).sqrt() * (std::f32::consts::TAU * u2).cos()
    }
}

/// Stateless hash of integer coordinates to `[0, 1)`. Used where per-pixel
/// randomness must be independent of evaluation order (tiles render in any
/// order), e.g. the Dissolve blend mode and seeded noise.
#[inline]
pub fn hash01(x: i32, y: i32, seed: u64) -> f32 {
    let mut h = seed ^ 0x51_7C_C1_B7_27_22_0A_95;
    h ^= (x as u32 as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    h = h.rotate_left(31).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= (y as u32 as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    h = (h ^ (h >> 29)).wrapping_mul(0x94D0_49BB_1331_11EB);
    h ^= h >> 32;
    (h >> 40) as f32 / (1u64 << 24) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deterministic() {
        let mut a = SplitMix64::new(42);
        let mut b = SplitMix64::new(42);
        for _ in 0..100 {
            assert_eq!(a.next_u64(), b.next_u64());
        }
        assert_eq!(hash01(10, 20, 7), hash01(10, 20, 7));
        assert_ne!(hash01(10, 20, 7), hash01(11, 20, 7));
    }

    #[test]
    fn uniform_range_and_mean() {
        let mut r = SplitMix64::new(1);
        let n = 20000;
        let mut sum = 0.0f64;
        for _ in 0..n {
            let v = r.next_f32();
            assert!((0.0..1.0).contains(&v));
            sum += v as f64;
        }
        let mean = sum / n as f64;
        assert!((mean - 0.5).abs() < 0.02, "mean {mean}");
    }
}
