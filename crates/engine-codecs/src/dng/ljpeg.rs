//! JPEG as stored in DNG strips and tiles: lossless (ITU-T T.81 process
//! 14, Huffman-coded prediction differences) and, for compression 7 data
//! that is not lossless, sequential Huffman DCT with 8- or 12-bit samples
//! (as some CinemaDNG cameras write).

use engine_core::error::{EngineError, EngineResult};

fn bad(msg: &str) -> EngineError {
    EngineError::Decode(format!("lossless JPEG: {msg}"))
}

pub struct Decoded {
    /// Samples, row-major, components interleaved.
    pub samples: Vec<u16>,
    pub width: usize,
    pub height: usize,
    pub components: usize,
    pub bits: u32,
}

const LUT_BITS: u32 = 9;

/// A Huffman table (T.81 Annex C and F.2.2.3) with a lookup table for
/// short codes.
#[derive(Clone)]
struct Huffman {
    /// For each LUT_BITS-bit prefix: (code length, symbol); length 0 when
    /// the code is longer.
    lut: Vec<(u8, u8)>,
    maxcode: [i32; 18],
    valptr: [i32; 17],
    mincode: [i32; 17],
    values: Vec<u8>,
}

impl Huffman {
    fn new(counts: &[u8; 16], values: Vec<u8>) -> EngineResult<Huffman> {
        let total: usize = counts.iter().map(|c| *c as usize).sum();
        if total != values.len() || total > 256 {
            return Err(bad("bad Huffman table"));
        }
        let mut lut = vec![(0u8, 0u8); 1 << LUT_BITS];
        let mut maxcode = [-1i32; 18];
        let mut valptr = [0i32; 17];
        let mut mincode = [0i32; 17];
        let mut code = 0i32;
        let mut k = 0usize;
        for len in 1..=16usize {
            let n = counts[len - 1] as usize;
            if n > 0 {
                valptr[len] = k as i32;
                mincode[len] = code;
                for _ in 0..n {
                    if len as u32 <= LUT_BITS {
                        let shift = LUT_BITS - len as u32;
                        let base = (code as usize) << shift;
                        for e in lut.iter_mut().skip(base).take(1 << shift) {
                            *e = (len as u8, values[k]);
                        }
                    }
                    code += 1;
                    k += 1;
                }
                maxcode[len] = code - 1;
                if code > (1 << len) {
                    return Err(bad("bad Huffman table"));
                }
            }
            code <<= 1;
        }
        maxcode[17] = i32::MAX;
        Ok(Huffman {
            lut,
            maxcode,
            valptr,
            mincode,
            values,
        })
    }
}

/// Entropy-coded data with byte stuffing; a marker ends the data (zeros
/// are read past it).
struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
    acc: u64,
    n: u32,
    marker: bool,
}

impl<'a> Bits<'a> {
    fn new(data: &'a [u8], pos: usize) -> Self {
        Bits {
            data,
            pos,
            acc: 0,
            n: 0,
            marker: false,
        }
    }

    fn fill(&mut self) {
        while self.n <= 56 {
            let mut byte = 0u8;
            if !self.marker && self.pos < self.data.len() {
                byte = self.data[self.pos];
                if byte == 0xFF {
                    match self.data.get(self.pos + 1) {
                        Some(0x00) => self.pos += 2,
                        _ => {
                            self.marker = true;
                            byte = 0;
                        }
                    }
                } else {
                    self.pos += 1;
                }
            }
            self.acc |= (byte as u64) << (56 - self.n);
            self.n += 8;
        }
    }

    fn peek(&mut self, k: u32) -> u32 {
        if self.n < k {
            self.fill();
        }
        (self.acc >> (64 - k)) as u32
    }

    fn consume(&mut self, k: u32) {
        self.acc <<= k;
        self.n -= k;
    }

    fn bits(&mut self, k: u32) -> u32 {
        if k == 0 {
            return 0;
        }
        let v = self.peek(k);
        self.consume(k);
        v
    }

    fn symbol(&mut self, h: &Huffman) -> EngineResult<u8> {
        let p = self.peek(LUT_BITS) as usize;
        let (len, sym) = h.lut[p];
        if len > 0 {
            self.consume(len as u32);
            return Ok(sym);
        }
        let mut code = self.bits(LUT_BITS + 1) as i32;
        let mut len = LUT_BITS as usize + 1;
        while len <= 16 && code > h.maxcode[len] {
            code = (code << 1) | self.bits(1) as i32;
            len += 1;
        }
        if len > 16 {
            return Err(bad("bad Huffman code"));
        }
        let i = (h.valptr[len] + code - h.mincode[len]) as usize;
        h.values
            .get(i)
            .copied()
            .ok_or_else(|| bad("bad Huffman code"))
    }

    /// Skips to the restart marker after the current position.
    fn restart(&mut self) -> EngineResult<()> {
        // Bits left over belong to the interval just finished.
        let mut p = self.pos;
        while p + 1 < self.data.len()
            && !(self.data[p] == 0xFF && (0xD0..=0xD7).contains(&self.data[p + 1]))
        {
            p += 1;
        }
        if p + 1 >= self.data.len() {
            return Err(bad("missing restart marker"));
        }
        self.pos = p + 2;
        self.acc = 0;
        self.n = 0;
        self.marker = false;
        Ok(())
    }
}

struct Frame {
    /// Sequential DCT (SOF0/SOF1) rather than lossless (SOF3).
    dct: bool,
    precision: u8,
    width: usize,
    height: usize,
    ids: Vec<u8>,
    /// Quantization table of each component (DCT only).
    tq: Vec<usize>,
}

/// Decodes one lossless JPEG stream; at most `max_samples` samples.
pub fn decode(data: &[u8], max_samples: usize) -> EngineResult<Decoded> {
    if data.get(..2) != Some(&[0xFF, 0xD8]) {
        return Err(bad("missing start of image"));
    }
    let mut pos = 2;
    let mut tables: [Option<Huffman>; 4] = [None, None, None, None];
    let mut ac_tables: [Option<Huffman>; 4] = [None, None, None, None];
    let mut quant: [Option<[u16; 64]>; 4] = [None; 4];
    let mut frame: Option<Frame> = None;
    let mut restart = 0usize;
    loop {
        // Next marker (fill bytes allowed).
        while pos < data.len() && data[pos] != 0xFF {
            pos += 1;
        }
        while pos < data.len() && data[pos] == 0xFF {
            pos += 1;
        }
        let Some(&marker) = data.get(pos) else {
            return Err(bad("no scan"));
        };
        pos += 1;
        if marker == 0xD8 || (0xD0..=0xD7).contains(&marker) || marker == 0x01 {
            continue;
        }
        if marker == 0xD9 {
            return Err(bad("no scan"));
        }
        let len = data
            .get(pos..pos + 2)
            .map(|b| u16::from_be_bytes([b[0], b[1]]) as usize)
            .ok_or_else(|| bad("truncated"))?;
        let seg = data
            .get(pos + 2..pos + len.max(2))
            .ok_or_else(|| bad("truncated"))?;
        let body = pos + len;
        match marker {
            0xC0 | 0xC1 | 0xC3 => {
                if seg.len() < 6 {
                    return Err(bad("bad frame header"));
                }
                let n = seg[5] as usize;
                if n == 0 || n > 4 || seg.len() < 6 + n * 3 {
                    return Err(bad("bad frame header"));
                }
                let mut ids = Vec::with_capacity(n);
                let mut tq = Vec::with_capacity(n);
                for c in 0..n {
                    if seg[6 + c * 3 + 1] != 0x11 {
                        return Err(bad("subsampled components are not supported"));
                    }
                    ids.push(seg[6 + c * 3]);
                    tq.push((seg[6 + c * 3 + 2] & 3) as usize);
                }
                frame = Some(Frame {
                    dct: marker != 0xC3,
                    tq,
                    precision: seg[0],
                    height: u16::from_be_bytes([seg[1], seg[2]]) as usize,
                    width: u16::from_be_bytes([seg[3], seg[4]]) as usize,
                    ids,
                });
            }
            0xC2 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => {
                return Err(bad(
                    "progressive, hierarchical and arithmetic-coded JPEG are not supported",
                ));
            }
            0xDB => {
                let mut s = seg;
                while let Some(&pq) = s.first() {
                    let wide = pq >> 4 != 0;
                    let len = if wide { 129 } else { 65 };
                    let t = s.get(1..len).ok_or_else(|| bad("bad quantization table"))?;
                    let mut q = [0u16; 64];
                    for (k, v) in q.iter_mut().enumerate() {
                        *v = if wide {
                            u16::from_be_bytes([t[k * 2], t[k * 2 + 1]])
                        } else {
                            t[k] as u16
                        };
                    }
                    quant[(pq & 3) as usize] = Some(q);
                    s = &s[len..];
                }
            }
            0xC4 => {
                let mut s = seg;
                while !s.is_empty() {
                    if s.len() < 17 {
                        return Err(bad("bad Huffman table"));
                    }
                    let (class, id) = (s[0] >> 4, (s[0] & 15) as usize);
                    let mut counts = [0u8; 16];
                    counts.copy_from_slice(&s[1..17]);
                    let n: usize = counts.iter().map(|c| *c as usize).sum();
                    let values = s
                        .get(17..17 + n)
                        .ok_or_else(|| bad("bad Huffman table"))?
                        .to_vec();
                    if id < 4 {
                        let t = Some(Huffman::new(&counts, values)?);
                        if class == 0 {
                            tables[id] = t;
                        } else {
                            ac_tables[id] = t;
                        }
                    }
                    s = &s[17 + n..];
                }
            }
            0xDD => {
                if seg.len() < 2 {
                    return Err(bad("bad restart interval"));
                }
                restart = u16::from_be_bytes([seg[0], seg[1]]) as usize;
            }
            0xDA => {
                let f = frame.as_ref().ok_or_else(|| bad("scan before frame"))?;
                if f.dct {
                    return dct_scan(
                        data,
                        body,
                        seg,
                        f,
                        [&tables, &ac_tables],
                        &quant,
                        restart,
                        max_samples,
                    );
                }
                return scan(data, body, seg, f, &tables, restart, max_samples);
            }
            _ => {}
        }
        pos = body;
    }
}

fn scan(
    data: &[u8],
    start: usize,
    seg: &[u8],
    f: &Frame,
    tables: &[Option<Huffman>; 4],
    restart: usize,
    max_samples: usize,
) -> EngineResult<Decoded> {
    let ns = *seg.first().ok_or_else(|| bad("bad scan header"))? as usize;
    if ns != f.ids.len() || seg.len() < 1 + ns * 2 + 3 {
        return Err(bad("scans of some components are not supported"));
    }
    // Components in scan order with their tables.
    let mut huff = Vec::with_capacity(ns);
    for c in 0..ns {
        let td = (seg[2 + c * 2] >> 4) as usize;
        huff.push(
            tables
                .get(td)
                .and_then(|t| t.as_ref())
                .ok_or_else(|| bad("missing Huffman table"))?,
        );
    }
    let predictor = seg[1 + ns * 2];
    let pt = (seg[3 + ns * 2] & 15) as u32;
    if !(1..=7).contains(&predictor) {
        return Err(bad("unsupported predictor"));
    }
    let precision = f.precision as u32;
    if !(2..=16).contains(&precision) || pt >= precision {
        return Err(bad("unsupported precision"));
    }
    let (w, h) = (f.width, f.height);
    let total = w
        .checked_mul(h)
        .and_then(|v| v.checked_mul(ns))
        .filter(|v| *v > 0 && *v <= max_samples)
        .ok_or_else(|| bad("image too large or empty"))?;
    // Every sample takes at least one bit of entropy-coded data.
    if total > (data.len() - start).saturating_mul(8) {
        return Err(bad("image is larger than its data"));
    }
    let mut out = vec![0u16; total];
    let mut bits = Bits::new(data, start);
    let initial = 1i32 << (precision - pt - 1);
    let row_len = w * ns;
    let mut mcus = 0usize;
    // The first row of the image or of a restart interval predicts from
    // the left; the first MCU after a (re)start from `initial`.
    let mut reset_row = 0usize;
    for y in 0..h {
        for x in 0..w {
            let mut fresh = mcus == 0;
            if restart > 0 && mcus > 0 && mcus.is_multiple_of(restart) {
                bits.restart()?;
                reset_row = y;
                fresh = true;
            }
            for (c, table) in huff.iter().enumerate() {
                let ssss = bits.symbol(table)? as u32;
                let diff = match ssss {
                    0 => 0,
                    16 => 32768,
                    s if s < 16 => {
                        let v = bits.bits(s) as i32;
                        if v < (1 << (s - 1)) {
                            v - (1 << s) + 1
                        } else {
                            v
                        }
                    }
                    _ => return Err(bad("bad difference category")),
                };
                let i = y * row_len + x * ns + c;
                let ra = if x > 0 { out[i - ns] as i32 } else { 0 };
                let pred = if fresh {
                    initial
                } else if y == reset_row {
                    ra
                } else if x == 0 {
                    out[i - row_len] as i32
                } else {
                    let rb = out[i - row_len] as i32;
                    let rc = out[i - row_len - ns] as i32;
                    match predictor {
                        1 => ra,
                        2 => rb,
                        3 => rc,
                        4 => ra + rb - rc,
                        5 => ra + ((rb - rc) >> 1),
                        6 => rb + ((ra - rc) >> 1),
                        _ => (ra + rb) >> 1,
                    }
                };
                out[i] = (pred + diff) as u16;
            }
            mcus += 1;
        }
    }
    if pt > 0 {
        for v in out.iter_mut() {
            *v <<= pt;
        }
    }
    Ok(Decoded {
        samples: out,
        width: w,
        height: h,
        components: ns,
        bits: precision,
    })
}

/// Zigzag position → natural (row-major) index of an 8×8 block.
const ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20,
    13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59,
    52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

/// A received difference of category `s` (T.81 F.2.2.1 EXTEND).
fn extend(v: u32, s: u32) -> i32 {
    if s == 0 {
        0
    } else if v < (1 << (s - 1)) {
        v as i32 - (1 << s) + 1
    } else {
        v as i32
    }
}

/// One interleaved sequential DCT scan over every component (each H = V =
/// 1): MCUs of one 8×8 block per component.
#[allow(clippy::too_many_arguments)]
fn dct_scan(
    data: &[u8],
    start: usize,
    seg: &[u8],
    f: &Frame,
    [dc_tables, ac_tables]: [&[Option<Huffman>; 4]; 2],
    quant: &[Option<[u16; 64]>; 4],
    restart: usize,
    max_samples: usize,
) -> EngineResult<Decoded> {
    let ns = *seg.first().ok_or_else(|| bad("bad scan header"))? as usize;
    if ns != f.ids.len() || seg.len() < 1 + ns * 2 + 3 {
        return Err(bad("scans of some components are not supported"));
    }
    let precision = f.precision as u32;
    if precision != 8 && precision != 12 {
        return Err(bad("unsupported precision"));
    }
    let mut dc = Vec::with_capacity(ns);
    let mut ac = Vec::with_capacity(ns);
    let mut q = Vec::with_capacity(ns);
    for c in 0..ns {
        let t = seg[2 + c * 2];
        dc.push(
            dc_tables[(t >> 4) as usize & 3]
                .as_ref()
                .ok_or_else(|| bad("missing Huffman table"))?,
        );
        ac.push(
            ac_tables[(t & 15) as usize & 3]
                .as_ref()
                .ok_or_else(|| bad("missing Huffman table"))?,
        );
        q.push(quant[f.tq[c]].ok_or_else(|| bad("missing quantization table"))?);
    }
    let (w, h) = (f.width, f.height);
    let total = w
        .checked_mul(h)
        .and_then(|v| v.checked_mul(ns))
        .filter(|v| *v > 0 && *v <= max_samples)
        .ok_or_else(|| bad("image too large or empty"))?;
    let (bw, bh) = (w.div_ceil(8), h.div_ceil(8));
    // Every block takes at least two bits (a DC category and an end).
    if bw * bh * ns > (data.len() - start).saturating_mul(4) {
        return Err(bad("image is larger than its data"));
    }
    // Cosine table for the separable inverse DCT.
    let mut cos = [[0f32; 8]; 8];
    for (x, row) in cos.iter_mut().enumerate() {
        for (u, v) in row.iter_mut().enumerate() {
            let cu = if u == 0 {
                std::f32::consts::FRAC_1_SQRT_2
            } else {
                1.0
            };
            *v = cu * 0.5 * (((2 * x + 1) * u) as f32 * std::f32::consts::PI / 16.0).cos();
        }
    }
    let max = ((1u32 << precision) - 1) as f32;
    let shift = (1u32 << (precision - 1)) as f32;
    let mut out = vec![0u16; total];
    let mut bits = Bits::new(data, start);
    let mut pred = vec![0i32; ns];
    let mut mcus = 0usize;
    for by in 0..bh {
        for bx in 0..bw {
            if restart > 0 && mcus > 0 && mcus.is_multiple_of(restart) {
                bits.restart()?;
                pred.iter_mut().for_each(|p| *p = 0);
            }
            mcus += 1;
            for c in 0..ns {
                let mut coef = [0f32; 64];
                let t = bits.symbol(dc[c])? as u32;
                if t > 16 {
                    return Err(bad("bad DC category"));
                }
                pred[c] += extend(bits.bits(t), t);
                coef[0] = pred[c] as f32 * q[c][0] as f32;
                let mut k = 1;
                while k < 64 {
                    let rs = bits.symbol(ac[c])? as u32;
                    let (r, s) = (rs >> 4, rs & 15);
                    if s == 0 {
                        if r != 15 {
                            break;
                        }
                        k += 16;
                        continue;
                    }
                    k += r as usize;
                    if k > 63 {
                        return Err(bad("bad AC run"));
                    }
                    coef[ZIGZAG[k]] = extend(bits.bits(s), s) as f32 * q[c][k] as f32;
                    k += 1;
                }
                // Rows, then columns.
                let mut tmp = [0f32; 64];
                for y in 0..8 {
                    for x in 0..8 {
                        tmp[y * 8 + x] = (0..8).map(|u| cos[x][u] * coef[y * 8 + u]).sum();
                    }
                }
                for y in 0..8 {
                    let py = by * 8 + y;
                    if py >= h {
                        break;
                    }
                    for x in 0..8 {
                        let px = bx * 8 + x;
                        if px >= w {
                            break;
                        }
                        let v: f32 = (0..8).map(|v| cos[y][v] * tmp[v * 8 + x]).sum();
                        out[(py * w + px) * ns + c] = (v + shift).round().clamp(0.0, max) as u16;
                    }
                }
            }
        }
    }
    Ok(Decoded {
        samples: out,
        width: w,
        height: h,
        components: ns,
        bits: precision,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Encodes samples as lossless JPEG with predictor `pred` and one
    /// Huffman table covering all categories (a test encoder).
    pub(crate) fn encode(
        samples: &[u16],
        w: usize,
        h: usize,
        ncomp: usize,
        precision: u8,
        pred: u8,
        restart: usize,
    ) -> Vec<u8> {
        // Canonical table: categories 0..=16, lengths 4 and 5.
        let counts: [u8; 16] = [0, 0, 0, 15, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        let values: Vec<u8> = (0..=16).collect();
        let mut codes = [(0u32, 0u32); 17];
        let mut code = 0u32;
        let mut k = 0usize;
        for (li, n) in counts.iter().enumerate() {
            for _ in 0..*n {
                codes[values[k] as usize] = (code, li as u32 + 1);
                code += 1;
                k += 1;
            }
            code <<= 1;
        }
        let mut out = vec![0xFF, 0xD8];
        // DHT
        out.extend_from_slice(&[0xFF, 0xC4]);
        let len = 2 + 17 + values.len();
        out.extend_from_slice(&(len as u16).to_be_bytes());
        out.push(0x00);
        out.extend_from_slice(&counts);
        out.extend_from_slice(&values);
        // SOF3
        out.extend_from_slice(&[0xFF, 0xC3]);
        out.extend_from_slice(&((8 + 3 * ncomp) as u16).to_be_bytes());
        out.push(precision);
        out.extend_from_slice(&(h as u16).to_be_bytes());
        out.extend_from_slice(&(w as u16).to_be_bytes());
        out.push(ncomp as u8);
        for c in 0..ncomp {
            out.extend_from_slice(&[c as u8 + 1, 0x11, 0]);
        }
        if restart > 0 {
            out.extend_from_slice(&[0xFF, 0xDD, 0, 4]);
            out.extend_from_slice(&(restart as u16).to_be_bytes());
        }
        // SOS
        out.extend_from_slice(&[0xFF, 0xDA]);
        out.extend_from_slice(&((6 + 2 * ncomp) as u16).to_be_bytes());
        out.push(ncomp as u8);
        for c in 0..ncomp {
            out.extend_from_slice(&[c as u8 + 1, 0x00]);
        }
        out.extend_from_slice(&[pred, 0, 0]);
        let mut acc = 0u64;
        let mut nbits = 0u32;
        let mut buf: Vec<u8> = Vec::new();
        let flush = |acc: &mut u64, nbits: &mut u32, buf: &mut Vec<u8>| {
            while *nbits >= 8 {
                let b = ((*acc >> (*nbits - 8)) & 0xFF) as u8;
                buf.push(b);
                if b == 0xFF {
                    buf.push(0);
                }
                *nbits -= 8;
            }
        };
        let row = w * ncomp;
        let initial = 1i32 << (precision - 1);
        let mut mcus = 0usize;
        let mut reset_row = 0;
        let mut rst = 0u8;
        for y in 0..h {
            for x in 0..w {
                if restart > 0 && mcus > 0 && mcus.is_multiple_of(restart) {
                    if nbits > 0 {
                        let pad = 8 - nbits % 8;
                        if pad < 8 {
                            acc = (acc << pad) | ((1 << pad) - 1);
                            nbits += pad;
                        }
                    }
                    flush(&mut acc, &mut nbits, &mut buf);
                    buf.extend_from_slice(&[0xFF, 0xD0 + rst]);
                    rst = (rst + 1) % 8;
                    reset_row = y;
                }
                for c in 0..ncomp {
                    let i = y * row + x * ncomp + c;
                    let ra = if x > 0 { samples[i - ncomp] as i32 } else { 0 };
                    let p = if x == 0 && y == reset_row {
                        initial
                    } else if y == reset_row {
                        ra
                    } else if x == 0 {
                        samples[i - row] as i32
                    } else {
                        let rb = samples[i - row] as i32;
                        let rc = samples[i - row - ncomp] as i32;
                        match pred {
                            1 => ra,
                            2 => rb,
                            3 => rc,
                            4 => ra + rb - rc,
                            5 => ra + ((rb - rc) >> 1),
                            6 => rb + ((ra - rc) >> 1),
                            _ => (ra + rb) >> 1,
                        }
                    };
                    let mut d = (samples[i] as i32 - p) as i16 as i32;
                    let (ssss, bitsv) = if d == -32768 {
                        (16u32, 0u32)
                    } else {
                        let s = 32 - (d.unsigned_abs()).leading_zeros();
                        if d < 0 {
                            d += (1 << s) - 1;
                        }
                        (s, d as u32)
                    };
                    let (code, len) = codes[ssss as usize];
                    acc = (acc << len) | code as u64;
                    nbits += len;
                    if ssss > 0 && ssss < 16 {
                        acc = (acc << ssss) | (bitsv as u64 & ((1 << ssss) - 1));
                        nbits += ssss;
                    }
                    flush(&mut acc, &mut nbits, &mut buf);
                }
                mcus += 1;
            }
        }
        if nbits > 0 {
            let pad = 8 - nbits;
            acc = (acc << pad) | ((1 << pad) - 1);
            nbits += pad;
            flush(&mut acc, &mut nbits, &mut buf);
        }
        out.extend_from_slice(&buf);
        out.extend_from_slice(&[0xFF, 0xD9]);
        out
    }

    fn sample_data(w: usize, h: usize, ncomp: usize, precision: u8) -> Vec<u16> {
        let max = (1u32 << precision) - 1;
        (0..w * h * ncomp)
            .map(|i| {
                let (x, y) = ((i / ncomp) % w, i / ncomp / w);
                let v = (x * 37 + y * 101 + (i % ncomp) * 911 + (i * 7919) % 97) as u32;
                (v % (max + 1)) as u16
            })
            .collect()
    }

    #[test]
    fn round_trips_every_predictor() {
        for pred in 1..=7u8 {
            for (ncomp, precision) in [(1, 12), (2, 14), (3, 16), (4, 8)] {
                let (w, h) = (23, 11);
                let s = sample_data(w, h, ncomp, precision);
                let jpg = encode(&s, w, h, ncomp, precision, pred, 0);
                let d = decode(&jpg, 1 << 20).expect("decode");
                assert_eq!(d.samples.len(), w * h * ncomp);
                assert_eq!(d.samples, s, "predictor {pred}, {ncomp} components");
            }
        }
    }

    #[test]
    fn restart_intervals_reset_prediction() {
        let (w, h) = (16, 9);
        let s = sample_data(w, h, 2, 14);
        let jpg = encode(&s, w, h, 2, 14, 6, w * 2);
        let d = decode(&jpg, 1 << 20).expect("decode");
        assert_eq!(d.samples, s);
    }

    #[test]
    fn decodes_sequential_dct() {
        // An 8-bit grayscale baseline JPEG from the image crate; IDCT
        // implementations may differ by a rounding step.
        let (w, h) = (37u32, 21u32);
        let gray = image::GrayImage::from_fn(w, h, |x, y| {
            image::Luma([(x * 5 + y * 9 + (x * y) % 13) as u8])
        });
        let mut jpg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpg, 95)
            .encode_image(&gray)
            .expect("encode");
        let reference = image::load_from_memory(&jpg).expect("reference").to_luma8();
        let d = decode(&jpg, 1 << 20).expect("decode");
        assert_eq!(d.samples.len(), (w * h) as usize);
        let worst = d
            .samples
            .iter()
            .zip(reference.as_raw())
            .map(|(a, b)| (*a as i32 - *b as i32).abs())
            .max()
            .unwrap_or(0);
        assert!(worst <= 2, "largest difference {worst}");
    }

    #[test]
    fn rejects_garbage_and_limits() {
        assert!(decode(&[0xFF, 0xD8, 0xFF, 0xD9], 100).is_err());
        assert!(decode(b"not a jpeg", 100).is_err());
        let s = sample_data(8, 8, 1, 12);
        let jpg = encode(&s, 8, 8, 1, 12, 1, 0);
        assert!(decode(&jpg, 10).is_err(), "sample limit");
        // Truncated data decodes without panicking.
        for cut in [10, 40, jpg.len() / 2] {
            let _ = decode(&jpg[..cut], 1 << 20);
        }
    }
}
