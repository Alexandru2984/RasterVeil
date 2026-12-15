//! Render filters: Clouds, Difference Clouds, Lens Flare and Lighting
//! Effects.

use engine_color::spaces::ColorSpace;
use engine_core::buffer::ImageBuf;
use engine_core::error::{EngineError, EngineResult};
use engine_core::geom::IRect;
use engine_core::par::for_each_row;
use engine_core::pixel::luminosity;
use engine_core::rng::hash01;
use serde::{Deserialize, Serialize};
use std::f32::consts::TAU;
use std::sync::OnceLock;

fn straight(p: [f32; 4]) -> [f32; 3] {
    if p[3] > 0.0 {
        [p[0] / p[3], p[1] / p[3], p[2] / p[3]]
    } else {
        [0.0; 3]
    }
}

fn color_ok(c: &[f32; 3]) -> bool {
    c.iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v))
}

// ------------------------------------------------------------------ clouds

/// Feature size of the coarsest octave, in pixels.
const CLOUD_PERIOD: f32 = 256.0;
const CLOUD_OCTAVES: u32 = 8;

fn gradients() -> &'static [[f32; 2]; 256] {
    static G: OnceLock<[[f32; 2]; 256]> = OnceLock::new();
    G.get_or_init(|| {
        std::array::from_fn(|i| {
            let a = i as f32 / 256.0 * TAU;
            [a.cos(), a.sin()]
        })
    })
}

/// Gradient noise (Perlin), about −0.7…0.7.
fn perlin(x: f32, y: f32, seed: u64, g: &[[f32; 2]; 256]) -> f32 {
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let (ix, iy) = (x0 as i32, y0 as i32);
    let dot = |i: i32, j: i32| {
        let d = g[(hash01(ix + i, iy + j, seed) * 256.0) as usize & 255];
        d[0] * (fx - i as f32) + d[1] * (fy - j as f32)
    };
    let fade = |t: f32| t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
    let (u, v) = (fade(fx), fade(fy));
    let a = dot(0, 0) + (dot(1, 0) - dot(0, 0)) * u;
    let b = dot(0, 1) + (dot(1, 1) - dot(0, 1)) * u;
    a + (b - a) * v
}

/// Fractal cloud value in 0–1 at a document position.
pub fn cloud(x: f32, y: f32, seed: u64) -> f32 {
    let g = gradients();
    let (mut sum, mut amp, mut freq) = (0.0f32, 1.0f32, 1.0 / CLOUD_PERIOD);
    for o in 0..CLOUD_OCTAVES {
        sum += amp * perlin(x * freq, y * freq, seed.wrapping_add(o as u64 * 0x9E37), g);
        amp *= 0.5;
        freq *= 2.0;
    }
    (0.5 + sum * 0.75).clamp(0.0, 1.0)
}

/// Clouds between the background (0) and foreground (1) colors; with
/// `difference`, blended with the image in Difference mode.
pub fn clouds(
    input: &ImageBuf,
    foreground: [f32; 3],
    background: [f32; 3],
    seed: u64,
    difference: bool,
    out: IRect,
) -> EngineResult<ImageBuf> {
    if !(color_ok(&foreground) && color_ok(&background)) {
        return Err(EngineError::InvalidParameter(
            "cloud colors out of range".into(),
        ));
    }
    let mut dst = ImageBuf::new(out)?;
    for_each_row(&mut dst, |y, row| {
        for (i, o) in row.chunks_exact_mut(4).enumerate() {
            let x = out.x + i as i32;
            let t = cloud(x as f32 + 0.5, y as f32 + 0.5, seed);
            let c: [f32; 3] =
                std::array::from_fn(|k| background[k] + (foreground[k] - background[k]) * t);
            if difference {
                let p = input.get(x, y);
                let s = straight(p);
                for k in 0..3 {
                    o[k] = (s[k] - c[k]).abs() * p[3];
                }
                o[3] = p[3];
            } else {
                o.copy_from_slice(&[c[0], c[1], c[2], 1.0]);
            }
        }
    });
    Ok(dst)
}

// -------------------------------------------------------------- lens flare

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FlareLens {
    /// 50–300 mm zoom: star rays, a rainbow ring and many ghosts.
    #[default]
    Zoom,
    /// 35 mm prime: a soft glow and a few ghosts.
    Prime35,
    /// 105 mm prime: a bright core, a ring and hexagonal ghosts.
    Prime105,
    /// Movie prime: a long horizontal streak.
    MoviePrime,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LensFlare {
    pub center: [f32; 2],
    /// 0.1–3 (10–300 %).
    pub brightness: f32,
    pub lens: FlareLens,
    #[serde(skip)]
    pub space: ColorSpace,
}

struct Ghost {
    /// Position along the line from the flare through the image center
    /// (0 the flare, 1 the center).
    at: f32,
    /// Radius in thousandths of the image diagonal.
    radius: f32,
    color: [f32; 3],
    strength: f32,
}

const fn ghost(at: f32, radius: f32, color: [f32; 3], strength: f32) -> Ghost {
    Ghost {
        at,
        radius,
        color,
        strength,
    }
}

struct FlareStyle {
    /// Core and glow radii, in thousandths of the diagonal.
    core: f32,
    glow: f32,
    tint: [f32; 3],
    rays: u32,
    ring: Option<f32>,
    streak: bool,
    hexagonal: bool,
    ghosts: &'static [Ghost],
}

const ZOOM_GHOSTS: [Ghost; 7] = [
    ghost(0.35, 9.0, [0.3, 0.6, 1.0], 0.12),
    ghost(0.55, 5.0, [1.0, 0.6, 0.2], 0.15),
    ghost(0.8, 22.0, [0.4, 1.0, 0.5], 0.05),
    ghost(1.2, 14.0, [0.6, 0.4, 1.0], 0.07),
    ghost(1.45, 4.0, [1.0, 0.9, 0.5], 0.2),
    ghost(1.7, 30.0, [0.3, 0.5, 1.0], 0.04),
    ghost(2.1, 11.0, [1.0, 0.4, 0.3], 0.08),
];
const PRIME35_GHOSTS: [Ghost; 3] = [
    ghost(0.6, 12.0, [1.0, 0.7, 0.4], 0.07),
    ghost(1.3, 20.0, [0.5, 0.7, 1.0], 0.05),
    ghost(1.9, 8.0, [0.7, 1.0, 0.6], 0.08),
];
const PRIME105_GHOSTS: [Ghost; 5] = [
    ghost(0.45, 7.0, [0.5, 0.8, 1.0], 0.12),
    ghost(0.9, 16.0, [1.0, 0.8, 0.5], 0.07),
    ghost(1.25, 10.0, [0.7, 0.5, 1.0], 0.09),
    ghost(1.6, 24.0, [0.4, 1.0, 0.7], 0.05),
    ghost(2.0, 6.0, [1.0, 0.5, 0.4], 0.12),
];
const MOVIE_GHOSTS: [Ghost; 3] = [
    ghost(0.7, 10.0, [0.4, 0.6, 1.0], 0.08),
    ghost(1.4, 18.0, [0.4, 0.6, 1.0], 0.05),
    ghost(2.0, 7.0, [0.5, 0.7, 1.0], 0.1),
];

fn style(lens: FlareLens) -> FlareStyle {
    match lens {
        FlareLens::Zoom => FlareStyle {
            core: 12.0,
            glow: 60.0,
            tint: [1.0, 0.92, 0.8],
            rays: 12,
            ring: Some(110.0),
            streak: false,
            hexagonal: false,
            ghosts: &ZOOM_GHOSTS,
        },
        FlareLens::Prime35 => FlareStyle {
            core: 18.0,
            glow: 90.0,
            tint: [1.0, 0.9, 0.75],
            rays: 0,
            ring: None,
            streak: false,
            hexagonal: false,
            ghosts: &PRIME35_GHOSTS,
        },
        FlareLens::Prime105 => FlareStyle {
            core: 10.0,
            glow: 45.0,
            tint: [1.0, 0.95, 0.9],
            rays: 6,
            ring: Some(70.0),
            streak: false,
            hexagonal: true,
            ghosts: &PRIME105_GHOSTS,
        },
        FlareLens::MoviePrime => FlareStyle {
            core: 14.0,
            glow: 55.0,
            tint: [0.85, 0.92, 1.0],
            rays: 0,
            ring: None,
            streak: true,
            hexagonal: false,
            ghosts: &MOVIE_GHOSTS,
        },
    }
}

/// Rainbow color for `t` in 0 (red, outside) … 1 (violet, inside).
fn spectrum(t: f32) -> [f32; 3] {
    let h = t.clamp(0.0, 1.0) * 0.75;
    // HSV to RGB with full saturation and value.
    let f = |n: f32| {
        let k = (n + h * 6.0) % 6.0;
        1.0 - k.min(4.0 - k).clamp(0.0, 1.0)
    };
    [f(5.0), f(3.0), f(1.0)]
}

fn hex_reach(dx: f32, dy: f32) -> f32 {
    // Distance in units of a hexagon's corner radius.
    let a = dy.atan2(dx).rem_euclid(TAU / 6.0) - TAU / 12.0;
    (dx * dx + dy * dy).sqrt() * a.cos() / (TAU / 12.0).cos()
}

impl LensFlare {
    pub fn validate(&self) -> Result<(), String> {
        if self.center.iter().all(|v| v.is_finite() && v.abs() <= 1e7)
            && self.brightness.is_finite()
            && (0.1..=3.0).contains(&self.brightness)
        {
            Ok(())
        } else {
            Err("Lens Flare parameters out of range".into())
        }
    }

    /// Flare light (linear) at a position in a frame of the given center
    /// and diagonal.
    fn light(&self, s: &FlareStyle, x: f32, y: f32, mid: [f32; 2], diag: f32) -> [f32; 3] {
        let u = diag / 1000.0;
        let (dx, dy) = (x - self.center[0], y - self.center[1]);
        let d = (dx * dx + dy * dy).sqrt();
        let b = self.brightness;
        let mut l = [0.0f32; 3];
        let mut add = |c: [f32; 3], k: f32| {
            for i in 0..3 {
                l[i] += c[i] * k;
            }
        };
        let core =
            (-(d / (s.core * u)).powi(2)).exp() * 1.5 + 0.35 / (1.0 + (d / (s.glow * u)).powi(2));
        add(s.tint, b * core);
        if s.rays > 0 {
            let theta = dy.atan2(dx);
            let n = s.rays as f32;
            let ray = ((theta * n / 2.0).cos().abs()).powf(120.0) * (-d / (140.0 * u)).exp();
            add(s.tint, b * 0.6 * ray);
        }
        if s.streak {
            let k = (-(dy / (2.5 * u)).powi(2)).exp() * (-dx.abs() / (350.0 * u)).exp();
            add([0.55, 0.7, 1.0], b * 0.8 * k);
        }
        if let Some(r) = s.ring {
            let w = 7.0 * u;
            let t = (d - r * u) / w;
            if t.abs() < 3.0 {
                add(spectrum(0.5 - t / 6.0), b * 0.12 * (-(t * t)).exp());
            }
        }
        let axis = [mid[0] - self.center[0], mid[1] - self.center[1]];
        for g in s.ghosts {
            let gx = x - (self.center[0] + axis[0] * g.at);
            let gy = y - (self.center[1] + axis[1] * g.at);
            let rr = g.radius * u;
            let dist = if s.hexagonal {
                hex_reach(gx, gy)
            } else {
                (gx * gx + gy * gy).sqrt()
            };
            let edge = 1.0 - ((dist - rr * 0.85) / (rr * 0.3)).clamp(0.0, 1.0);
            if edge > 0.0 {
                add(g.color, b * g.strength * edge);
            }
        }
        l
    }

    pub fn apply(&self, input: &ImageBuf, out: IRect) -> EngineResult<ImageBuf> {
        self.validate().map_err(EngineError::InvalidParameter)?;
        let f = input.rect;
        let mid = [f.x as f32 + f.w as f32 / 2.0, f.y as f32 + f.h as f32 / 2.0];
        let diag = ((f.w as f32).powi(2) + (f.h as f32).powi(2))
            .sqrt()
            .max(1.0);
        let s = style(self.lens);
        let space = self.space;
        let mut dst = ImageBuf::new(out)?;
        for_each_row(&mut dst, |y, row| {
            for (i, o) in row.chunks_exact_mut(4).enumerate() {
                let x = out.x + i as i32;
                let p = input.get(x, y);
                if p[3] <= 0.0 {
                    o.copy_from_slice(&p);
                    continue;
                }
                let c = straight(p);
                let l = self.light(&s, x as f32 + 0.5, y as f32 + 0.5, mid, diag);
                for k in 0..3 {
                    let v = space.decode(c[k].clamp(0.0, 1.0)) + l[k];
                    o[k] = space.encode(v.clamp(0.0, 1.0)) * p[3];
                }
                o[3] = p[3];
            }
        });
        Ok(dst)
    }
}

// -------------------------------------------------------- lighting effects

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LightKind {
    Point,
    #[default]
    Spot,
    Infinite,
}

/// Image channel used as a height map (white is high).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TextureChannel {
    #[default]
    None,
    Luminosity,
    Red,
    Green,
    Blue,
    Alpha,
}

/// Lighting Effects: one light shading the image as a surface (Phong
/// shading in linear light), optionally embossed by a texture channel.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LightingEffects {
    pub light: LightKind,
    /// Point light: the position under the light. Spot light: where it
    /// points.
    pub center: [f32; 2],
    /// Direction the light comes from, in degrees (spot and infinite).
    pub direction: f32,
    /// Angle above the image plane, in degrees (spot and infinite).
    pub elevation: f32,
    /// Height of a point or spot light above the image, in pixels.
    pub height: f32,
    /// Spot cone half-angle in degrees.
    pub cone: f32,
    /// 0–1: how soft the cone's edge is.
    pub hotspot: f32,
    /// Point light reach in pixels.
    pub radius: f32,
    /// 0–2.
    pub intensity: f32,
    pub color: [f32; 3],
    /// 0–1.
    pub ambient: f32,
    /// 0–1.
    pub gloss: f32,
    /// 0–1: highlights take the surface color.
    pub metallic: f32,
    pub texture: TextureChannel,
    /// 0–100.
    pub texture_height: f32,
    #[serde(skip)]
    pub space: ColorSpace,
}

impl Default for LightingEffects {
    fn default() -> Self {
        LightingEffects {
            light: LightKind::Spot,
            center: [0.0, 0.0],
            direction: 135.0,
            elevation: 45.0,
            height: 500.0,
            cone: 35.0,
            hotspot: 0.5,
            radius: 500.0,
            intensity: 1.0,
            color: [1.0, 1.0, 1.0],
            ambient: 0.2,
            gloss: 0.3,
            metallic: 0.0,
            texture: TextureChannel::None,
            texture_height: 50.0,
            space: ColorSpace::default(),
        }
    }
}

fn norm(v: [f32; 3]) -> [f32; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if l > 0.0 {
        v.map(|c| c / l)
    } else {
        [0.0, 0.0, 1.0]
    }
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

impl LightingEffects {
    pub fn validate(&self) -> Result<(), String> {
        let unit = |v: f32| v.is_finite() && (0.0..=1.0).contains(&v);
        let ok = self.center.iter().all(|v| v.is_finite() && v.abs() <= 1e7)
            && self.direction.is_finite()
            && self.elevation.is_finite()
            && (1.0..=90.0).contains(&self.elevation)
            && self.height.is_finite()
            && (1.0..=1e6).contains(&self.height)
            && self.cone.is_finite()
            && (1.0..=89.0).contains(&self.cone)
            && unit(self.hotspot)
            && self.radius.is_finite()
            && (1.0..=1e7).contains(&self.radius)
            && self.intensity.is_finite()
            && (0.0..=2.0).contains(&self.intensity)
            && color_ok(&self.color)
            && unit(self.ambient)
            && unit(self.gloss)
            && unit(self.metallic)
            && self.texture_height.is_finite()
            && (0.0..=100.0).contains(&self.texture_height);
        if ok {
            Ok(())
        } else {
            Err("Lighting Effects parameters out of range".into())
        }
    }

    pub fn halo(&self) -> i32 {
        if self.texture == TextureChannel::None {
            0
        } else {
            1
        }
    }

    fn height_at(&self, input: &ImageBuf, x: i32, y: i32) -> f32 {
        let p = input.get_clamped(x, y);
        let c = straight(p);
        match self.texture {
            TextureChannel::None => 0.0,
            TextureChannel::Luminosity => luminosity(c[0], c[1], c[2]),
            TextureChannel::Red => c[0],
            TextureChannel::Green => c[1],
            TextureChannel::Blue => c[2],
            TextureChannel::Alpha => p[3],
        }
    }

    /// Light direction (towards the light) and its strength at a point.
    fn incident(&self, x: f32, y: f32) -> ([f32; 3], f32) {
        let (ds, dc) = self.direction.to_radians().sin_cos();
        let (es, ec) = self.elevation.to_radians().sin_cos();
        match self.light {
            LightKind::Infinite => ([dc * ec, ds * ec, es], 1.0),
            LightKind::Point => {
                let v = [self.center[0] - x, self.center[1] - y, self.height];
                let flat = (v[0] * v[0] + v[1] * v[1]).sqrt();
                let fall = (1.0 - (flat / self.radius).powi(2)).max(0.0);
                (norm(v), fall * fall)
            }
            LightKind::Spot => {
                // The source sits up the slope from where it points.
                let back = self.height / self.elevation.to_radians().tan();
                let src = [
                    self.center[0] + dc * back,
                    self.center[1] + ds * back,
                    self.height,
                ];
                let axis = norm([self.center[0] - src[0], self.center[1] - src[1], -src[2]]);
                let l = norm([src[0] - x, src[1] - y, src[2]]);
                let cos = -dot(l, axis);
                let edge = self.cone.to_radians().cos();
                let inner = (self.cone * (1.0 - self.hotspot)).to_radians().cos();
                let t = ((cos - edge) / (inner - edge).max(1e-6)).clamp(0.0, 1.0);
                (l, t * t * (3.0 - 2.0 * t))
            }
        }
    }

    pub fn apply(&self, input: &ImageBuf, out: IRect) -> EngineResult<ImageBuf> {
        self.validate().map_err(EngineError::InvalidParameter)?;
        let space = self.space;
        let bump = self.texture_height * 0.1;
        let shininess = 1.0 + 127.0 * self.gloss * self.gloss;
        let light = self.color.map(|v| space.decode(v));
        let mut dst = ImageBuf::new(out)?;
        for_each_row(&mut dst, |y, row| {
            for (i, o) in row.chunks_exact_mut(4).enumerate() {
                let x = out.x + i as i32;
                let p = input.get(x, y);
                if p[3] <= 0.0 {
                    o.copy_from_slice(&p);
                    continue;
                }
                let n = if self.texture == TextureChannel::None {
                    [0.0, 0.0, 1.0]
                } else {
                    let gx = self.height_at(input, x + 1, y) - self.height_at(input, x - 1, y);
                    let gy = self.height_at(input, x, y + 1) - self.height_at(input, x, y - 1);
                    norm([-gx * 0.5 * bump, -gy * 0.5 * bump, 1.0])
                };
                let (l, strength) = self.incident(x as f32 + 0.5, y as f32 + 0.5);
                let k = self.intensity * strength;
                let diffuse = dot(n, l).max(0.0) * k;
                let h = norm([l[0], l[1], l[2] + 1.0]);
                let spec = if self.gloss > 0.0 && dot(n, l) > 0.0 {
                    dot(n, h).max(0.0).powf(shininess) * self.gloss * k
                } else {
                    0.0
                };
                let c = straight(p).map(|v| space.decode(v.clamp(0.0, 1.0)));
                for j in 0..3 {
                    let tint = light[j] + (c[j] - light[j]) * self.metallic;
                    let v = c[j] * (self.ambient + diffuse * light[j]) + spec * tint;
                    o[j] = space.encode(v.clamp(0.0, 1.0)) * p[3];
                }
                o[3] = p[3];
            }
        });
        Ok(dst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gray(rect: IRect, v: f32) -> ImageBuf {
        let mut b = ImageBuf::new(rect).expect("buffer");
        b.fill([v, v, v, 1.0]);
        b
    }

    #[test]
    fn clouds_span_the_colors_and_tile_seamlessly() {
        let r = IRect::new(0, 0, 300, 200);
        let img = gray(r, 0.5);
        let out = clouds(&img, [1.0, 0.0, 0.0], [0.0, 0.0, 1.0], 3, false, r).expect("clouds");
        let reds: Vec<f32> = out.data.chunks_exact(4).map(|p| p[0]).collect();
        let lo = reds.iter().cloned().fold(1.0, f32::min);
        let hi = reds.iter().cloned().fold(0.0, f32::max);
        assert!(lo < 0.35 && hi > 0.65, "{lo} {hi}");
        for p in out.data.chunks_exact(4) {
            assert!((p[0] + p[2] - 1.0).abs() < 1e-5 && p[3] == 1.0);
        }
        // Chunks and seeds.
        let part = clouds(
            &img,
            [1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0],
            3,
            false,
            IRect::new(100, 50, 30, 30),
        )
        .expect("part");
        assert_eq!(part.get(110, 60), out.get(110, 60));
        let other = clouds(&img, [1.0, 0.0, 0.0], [0.0, 0.0, 1.0], 4, false, r).expect("other");
        assert_ne!(other.get(10, 10), out.get(10, 10));
        // Difference Clouds on black are the clouds.
        let black = gray(r, 0.0);
        let diff = clouds(&black, [1.0, 0.0, 0.0], [0.0, 0.0, 1.0], 3, true, r).expect("diff");
        assert!((diff.get(5, 5)[0] - out.get(5, 5)[0]).abs() < 1e-6);
    }

    #[test]
    fn lens_flare_brightens_around_its_center() {
        let r = IRect::new(0, 0, 200, 100);
        let img = gray(r, 0.2);
        for lens in [
            FlareLens::Zoom,
            FlareLens::Prime35,
            FlareLens::Prime105,
            FlareLens::MoviePrime,
        ] {
            let f = LensFlare {
                center: [50.0, 30.0],
                brightness: 1.0,
                lens,
                space: ColorSpace::default(),
            };
            let out = f.apply(&img, r).expect("flare");
            assert!(out.get(50, 30)[0] > 0.95, "{lens:?}");
            assert!(out.get(50, 30)[0] > out.get(190, 95)[0], "{lens:?}");
            assert!(out.get(199, 99)[0] >= 0.2 - 1e-6, "{lens:?}");
        }
        assert!(
            LensFlare {
                center: [0.0, 0.0],
                brightness: 5.0,
                lens: FlareLens::Zoom,
                space: ColorSpace::default()
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn lighting_follows_the_light() {
        let r = IRect::new(0, 0, 200, 200);
        let img = gray(r, 0.6);
        let point = LightingEffects {
            light: LightKind::Point,
            center: [50.0, 50.0],
            height: 50.0,
            radius: 120.0,
            gloss: 0.0,
            ..LightingEffects::default()
        };
        let out = point.apply(&img, r).expect("point");
        assert!(out.get(50, 50)[0] > out.get(120, 120)[0]);
        // Beyond the reach only ambient light is left.
        let amb = out.get(199, 199)[0];
        let expect = ColorSpace::default().encode(ColorSpace::default().decode(0.6) * 0.2);
        assert!((amb - expect).abs() < 1e-4, "{amb} {expect}");
        // A spot light lights where it points.
        let spot = LightingEffects {
            center: [150.0, 100.0],
            cone: 5.0,
            ..LightingEffects::default()
        };
        let out = spot.apply(&img, r).expect("spot");
        assert!(out.get(150, 100)[0] > out.get(20, 100)[0]);
        // A texture embosses: slopes facing the light get brighter.
        let mut ramp = ImageBuf::new(r).expect("buffer");
        for y in 0..200 {
            for x in 0..200 {
                let v = if (x / 20) % 2 == 0 { 0.3 } else { 0.7 };
                ramp.set(x, y, [v, v, v, 1.0]);
            }
        }
        let tex = LightingEffects {
            light: LightKind::Infinite,
            direction: 180.0,
            texture: TextureChannel::Luminosity,
            ..LightingEffects::default()
        };
        let lit = tex.apply(&ramp, r).expect("texture");
        // Edges at x=20 (up) and x=40 (down), lit from the left.
        assert!(lit.get(20, 5)[0] != lit.get(40, 5)[0]);
    }
}
