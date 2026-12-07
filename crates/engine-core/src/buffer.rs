//! Contiguous working buffers used by processing code.
//!
//! Tiles are the storage representation; operations read the region they need
//! into an [`ImageBuf`] (premultiplied `f32` RGBA), process it, and write it
//! back. Buffers carry their document-space origin so that callers can mix
//! buffers produced for different regions without index arithmetic errors.

use crate::error::{EngineError, EngineResult};
use crate::geom::IRect;
use crate::memory::{MemCategory, MemoryTracker, check_budget};

/// Premultiplied RGBA `f32` image covering `rect` in some coordinate space.
pub struct ImageBuf {
    pub rect: IRect,
    pub data: Vec<f32>,
}

impl ImageBuf {
    /// Allocates a transparent buffer. Fails when the rectangle is
    /// unreasonably large or the memory budget would be exceeded.
    pub fn new(rect: IRect) -> EngineResult<Self> {
        let len = checked_len(rect, 4)?;
        check_budget((len * 4) as u64)?;
        MemoryTracker::alloc(MemCategory::WorkingBuffers, len * 4);
        Ok(ImageBuf {
            rect,
            data: vec![0.0; len],
        })
    }

    pub fn width(&self) -> usize {
        self.rect.w.max(0) as usize
    }

    pub fn height(&self) -> usize {
        self.rect.h.max(0) as usize
    }

    #[inline]
    pub fn index(&self, x: i32, y: i32) -> Option<usize> {
        if !self.rect.contains(x, y) {
            return None;
        }
        Some((((y - self.rect.y) as usize) * self.width() + (x - self.rect.x) as usize) * 4)
    }

    #[inline]
    pub fn get(&self, x: i32, y: i32) -> [f32; 4] {
        match self.index(x, y) {
            Some(i) => [
                self.data[i],
                self.data[i + 1],
                self.data[i + 2],
                self.data[i + 3],
            ],
            None => [0.0; 4],
        }
    }

    /// Clamped sampling (edge pixels extend outward).
    #[inline]
    pub fn get_clamped(&self, x: i32, y: i32) -> [f32; 4] {
        if self.rect.is_empty() {
            return [0.0; 4];
        }
        let cx = x.clamp(self.rect.x, self.rect.right() - 1);
        let cy = y.clamp(self.rect.y, self.rect.bottom() - 1);
        self.get(cx, cy)
    }

    #[inline]
    pub fn set(&mut self, x: i32, y: i32, px: [f32; 4]) {
        if let Some(i) = self.index(x, y) {
            self.data[i..i + 4].copy_from_slice(&px);
        }
    }

    pub fn row(&self, y: i32) -> &[f32] {
        let w = self.width() * 4;
        let off = (y - self.rect.y) as usize * w;
        &self.data[off..off + w]
    }

    pub fn row_mut(&mut self, y: i32) -> &mut [f32] {
        let w = self.width() * 4;
        let off = (y - self.rect.y) as usize * w;
        &mut self.data[off..off + w]
    }

    pub fn fill(&mut self, px: [f32; 4]) {
        for c in self.data.chunks_exact_mut(4) {
            c.copy_from_slice(&px);
        }
    }

    /// Copies the overlapping part of `src` into this buffer.
    pub fn copy_from(&mut self, src: &ImageBuf) {
        let r = self.rect.intersect(&src.rect);
        if r.is_empty() {
            return;
        }
        let n = r.w as usize * 4;
        for y in r.y..r.bottom() {
            let si = src.index(r.x, y).unwrap_or(0);
            let di = self.index(r.x, y).unwrap_or(0);
            self.data[di..di + n].copy_from_slice(&src.data[si..si + n]);
        }
    }

    /// Extracts a sub-rectangle into a new buffer.
    pub fn crop(&self, rect: IRect) -> EngineResult<ImageBuf> {
        let mut out = ImageBuf::new(rect)?;
        out.copy_from(self);
        Ok(out)
    }

    /// Converts to straight-alpha RGBA8 (for export/thumbnails).
    pub fn to_rgba8(&self) -> Vec<u8> {
        let mut out = vec![0u8; self.width() * self.height() * 4];
        for (o, p) in out.chunks_exact_mut(4).zip(self.data.chunks_exact(4)) {
            let a = p[3];
            if a <= 0.0 {
                continue;
            }
            let inv = 1.0 / a;
            o[0] = crate::pixel::f32_to_u8(p[0] * inv);
            o[1] = crate::pixel::f32_to_u8(p[1] * inv);
            o[2] = crate::pixel::f32_to_u8(p[2] * inv);
            o[3] = crate::pixel::f32_to_u8(a);
        }
        out
    }

    /// Builds a buffer from straight-alpha RGBA8 data.
    pub fn from_rgba8(rect: IRect, data: &[u8]) -> EngineResult<ImageBuf> {
        let mut buf = ImageBuf::new(rect)?;
        if data.len() != buf.data.len() {
            return Err(EngineError::InvalidParameter(
                "pixel data length mismatch".into(),
            ));
        }
        for (o, p) in buf.data.chunks_exact_mut(4).zip(data.chunks_exact(4)) {
            let a = crate::pixel::U8_TO_F32[p[3] as usize];
            o[0] = crate::pixel::U8_TO_F32[p[0] as usize] * a;
            o[1] = crate::pixel::U8_TO_F32[p[1] as usize] * a;
            o[2] = crate::pixel::U8_TO_F32[p[2] as usize] * a;
            o[3] = a;
        }
        Ok(buf)
    }

    /// Converts premultiplied data in place to straight alpha.
    pub fn unpremultiply(&mut self) {
        for p in self.data.chunks_exact_mut(4) {
            let a = p[3];
            if a > 0.0 {
                let inv = 1.0 / a;
                p[0] *= inv;
                p[1] *= inv;
                p[2] *= inv;
            } else {
                p[0] = 0.0;
                p[1] = 0.0;
                p[2] = 0.0;
            }
        }
    }

    /// Converts straight-alpha data in place to premultiplied.
    pub fn premultiply(&mut self) {
        for p in self.data.chunks_exact_mut(4) {
            let a = p[3];
            p[0] *= a;
            p[1] *= a;
            p[2] *= a;
        }
    }

    /// Bounding box of pixels with non-zero alpha.
    pub fn opaque_bounds(&self) -> IRect {
        let (w, h) = (self.width(), self.height());
        let (mut l, mut t, mut r, mut b) = (usize::MAX, usize::MAX, 0usize, 0usize);
        for y in 0..h {
            for x in 0..w {
                if self.data[(y * w + x) * 4 + 3] > 0.0 {
                    l = l.min(x);
                    r = r.max(x + 1);
                    t = t.min(y);
                    b = b.max(y + 1);
                }
            }
        }
        if l == usize::MAX {
            return IRect::EMPTY;
        }
        IRect::new(
            self.rect.x + l as i32,
            self.rect.y + t as i32,
            (r - l) as i32,
            (b - t) as i32,
        )
    }
}

impl Drop for ImageBuf {
    fn drop(&mut self) {
        MemoryTracker::free(MemCategory::WorkingBuffers, self.data.len() * 4);
    }
}

impl Clone for ImageBuf {
    fn clone(&self) -> Self {
        MemoryTracker::alloc(MemCategory::WorkingBuffers, self.data.len() * 4);
        ImageBuf {
            rect: self.rect,
            data: self.data.clone(),
        }
    }
}

/// Single-channel coverage buffer in `[0, 1]` (selections, masks, brush stamps).
#[derive(Clone)]
pub struct MaskBuf {
    pub rect: IRect,
    pub data: Vec<f32>,
}

impl MaskBuf {
    pub fn new(rect: IRect, fill: f32) -> EngineResult<Self> {
        let len = checked_len(rect, 1)?;
        check_budget((len * 4) as u64)?;
        Ok(MaskBuf {
            rect,
            data: vec![fill; len],
        })
    }

    pub fn width(&self) -> usize {
        self.rect.w.max(0) as usize
    }

    pub fn height(&self) -> usize {
        self.rect.h.max(0) as usize
    }

    #[inline]
    pub fn get(&self, x: i32, y: i32) -> f32 {
        if !self.rect.contains(x, y) {
            return 0.0;
        }
        self.data[((y - self.rect.y) as usize) * self.width() + (x - self.rect.x) as usize]
    }

    #[inline]
    pub fn get_clamped(&self, x: i32, y: i32) -> f32 {
        if self.rect.is_empty() {
            return 0.0;
        }
        self.get(
            x.clamp(self.rect.x, self.rect.right() - 1),
            y.clamp(self.rect.y, self.rect.bottom() - 1),
        )
    }

    #[inline]
    pub fn set(&mut self, x: i32, y: i32, v: f32) {
        if self.rect.contains(x, y) {
            let w = self.width();
            self.data[((y - self.rect.y) as usize) * w + (x - self.rect.x) as usize] = v;
        }
    }

    /// Bounding box of non-zero coverage.
    pub fn nonzero_bounds(&self) -> IRect {
        let w = self.width();
        let (mut l, mut t, mut r, mut b) = (usize::MAX, usize::MAX, 0usize, 0usize);
        for (i, v) in self.data.iter().enumerate() {
            if *v > 0.0 {
                let (x, y) = (i % w, i / w);
                l = l.min(x);
                r = r.max(x + 1);
                t = t.min(y);
                b = b.max(y + 1);
            }
        }
        if l == usize::MAX {
            return IRect::EMPTY;
        }
        IRect::new(
            self.rect.x + l as i32,
            self.rect.y + t as i32,
            (r - l) as i32,
            (b - t) as i32,
        )
    }
}

/// Number of elements for a buffer of `channels` per pixel, with overflow and
/// sanity checks. Rejects buffers above 1 Gi elements outright.
pub fn checked_len(rect: IRect, channels: usize) -> EngineResult<usize> {
    if rect.w < 0 || rect.h < 0 {
        return Err(EngineError::InvalidDimensions {
            width: rect.w as u64,
            height: rect.h as u64,
        });
    }
    let len = (rect.w as usize)
        .checked_mul(rect.h as usize)
        .and_then(|v| v.checked_mul(channels))
        .filter(|v| *v <= (1usize << 30))
        .ok_or(EngineError::InvalidDimensions {
            width: rect.w as u64,
            height: rect.h as u64,
        })?;
    Ok(len)
}
