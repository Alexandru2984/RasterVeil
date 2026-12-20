//! Minimal TIFF structure reader for DNG: IFDs and typed tag values, with
//! every offset and count checked against the file.

use engine_core::error::{EngineError, EngineResult};

fn bad(msg: &str) -> EngineError {
    EngineError::Decode(format!("DNG: {msg}"))
}

/// Largest number of values read from one tag.
const MAX_VALUES: usize = 1 << 24;
/// Largest number of entries in one IFD.
const MAX_ENTRIES: usize = 4096;

#[derive(Clone, Copy, Debug)]
pub struct Entry {
    pub tag: u16,
    pub typ: u16,
    pub count: u32,
    /// Absolute offset of the value bytes (inline values point into the
    /// entry itself).
    pub offset: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Ifd {
    pub entries: Vec<Entry>,
}

impl Ifd {
    pub fn get(&self, tag: u16) -> Option<&Entry> {
        self.entries.iter().find(|e| e.tag == tag)
    }
}

pub struct Tiff<'a> {
    pub data: &'a [u8],
    pub le: bool,
}

fn type_size(typ: u16) -> Option<usize> {
    Some(match typ {
        1 | 2 | 6 | 7 => 1,
        3 | 8 => 2,
        4 | 9 | 11 | 13 => 4,
        5 | 10 | 12 => 8,
        _ => return None,
    })
}

impl<'a> Tiff<'a> {
    /// Reads a standard TIFF header (`II*\0` or `MM\0*`); returns the reader
    /// and the first IFD's offset.
    pub fn new(data: &'a [u8]) -> EngineResult<(Tiff<'a>, usize)> {
        let le = match data.get(..4) {
            Some(b"II*\0") => true,
            Some(b"MM\0*") => false,
            _ => return Err(bad("not a TIFF file")),
        };
        Self::with_endian(data, le)
    }

    /// Reads a TIFF-like header with known byte order (`IIRO`/`IIRS` ORF,
    /// `II\x55\x00` RW2, etc.) and IFD 0 offset at bytes 4..8.
    pub fn with_endian(data: &'a [u8], le: bool) -> EngineResult<(Tiff<'a>, usize)> {
        let t = Tiff { data, le };
        let first = t.u32_at(4)? as usize;
        Ok((t, first))
    }

    pub fn bytes(&self, offset: usize, len: usize) -> EngineResult<&'a [u8]> {
        offset
            .checked_add(len)
            .and_then(|end| self.data.get(offset..end))
            .ok_or_else(|| bad("truncated file"))
    }

    pub fn u16_at(&self, o: usize) -> EngineResult<u16> {
        let b = self.bytes(o, 2)?;
        Ok(if self.le {
            u16::from_le_bytes([b[0], b[1]])
        } else {
            u16::from_be_bytes([b[0], b[1]])
        })
    }

    pub fn u32_at(&self, o: usize) -> EngineResult<u32> {
        let b = self.bytes(o, 4)?;
        let a = [b[0], b[1], b[2], b[3]];
        Ok(if self.le {
            u32::from_le_bytes(a)
        } else {
            u32::from_be_bytes(a)
        })
    }

    fn u64_at(&self, o: usize) -> EngineResult<u64> {
        let b = self.bytes(o, 8)?;
        let mut a = [0u8; 8];
        a.copy_from_slice(b);
        Ok(if self.le {
            u64::from_le_bytes(a)
        } else {
            u64::from_be_bytes(a)
        })
    }

    /// The IFD at `offset` and the offset of the next one (0 at the end).
    pub fn ifd(&self, offset: usize) -> EngineResult<(Ifd, usize)> {
        let n = self.u16_at(offset)? as usize;
        if n > MAX_ENTRIES {
            return Err(bad("too many tags"));
        }
        let mut entries = Vec::with_capacity(n);
        for i in 0..n {
            let o = offset + 2 + i * 12;
            let tag = self.u16_at(o)?;
            let typ = self.u16_at(o + 2)?;
            let count = self.u32_at(o + 4)?;
            let Some(size) = type_size(typ) else {
                continue;
            };
            let len = size
                .checked_mul(count as usize)
                .ok_or_else(|| bad("tag too large"))?;
            let value = if len <= 4 {
                o + 8
            } else {
                self.u32_at(o + 8)? as usize
            };
            entries.push(Entry {
                tag,
                typ,
                count,
                offset: value,
            });
        }
        let next = self.u32_at(offset + 2 + n * 12)? as usize;
        Ok((Ifd { entries }, next))
    }

    fn check_count(&self, e: &Entry) -> EngineResult<usize> {
        let n = e.count as usize;
        if n > MAX_VALUES {
            return Err(bad("tag too large"));
        }
        let size = type_size(e.typ).ok_or_else(|| bad("bad tag type"))?;
        self.bytes(e.offset, n * size)?;
        Ok(n)
    }

    /// Unsigned integer values (BYTE, SHORT, LONG).
    pub fn uints(&self, e: &Entry) -> EngineResult<Vec<u32>> {
        let n = self.check_count(e)?;
        (0..n)
            .map(|i| match e.typ {
                1 | 7 => Ok(self.data[e.offset + i] as u32),
                3 => self.u16_at(e.offset + i * 2).map(u32::from),
                4 | 13 => self.u32_at(e.offset + i * 4),
                _ => Err(bad("expected an integer tag")),
            })
            .collect()
    }

    pub fn uint(&self, e: &Entry) -> EngineResult<u32> {
        self.uints(e)?
            .first()
            .copied()
            .ok_or_else(|| bad("empty tag"))
    }

    /// Numeric values of any type, as f64.
    pub fn reals(&self, e: &Entry) -> EngineResult<Vec<f64>> {
        let n = self.check_count(e)?;
        (0..n)
            .map(|i| {
                Ok(match e.typ {
                    1 | 7 => self.data[e.offset + i] as f64,
                    6 => self.data[e.offset + i] as i8 as f64,
                    3 => self.u16_at(e.offset + i * 2)? as f64,
                    8 => self.u16_at(e.offset + i * 2)? as i16 as f64,
                    4 | 13 => self.u32_at(e.offset + i * 4)? as f64,
                    9 => self.u32_at(e.offset + i * 4)? as i32 as f64,
                    5 => {
                        let (a, b) = (
                            self.u32_at(e.offset + i * 8)?,
                            self.u32_at(e.offset + i * 8 + 4)?,
                        );
                        if b == 0 { 0.0 } else { a as f64 / b as f64 }
                    }
                    10 => {
                        let (a, b) = (
                            self.u32_at(e.offset + i * 8)? as i32,
                            self.u32_at(e.offset + i * 8 + 4)? as i32,
                        );
                        if b == 0 { 0.0 } else { a as f64 / b as f64 }
                    }
                    11 => f32::from_bits(self.u32_at(e.offset + i * 4)?) as f64,
                    12 => f64::from_bits(self.u64_at(e.offset + i * 8)?),
                    _ => return Err(bad("expected a numeric tag")),
                })
            })
            .collect()
    }

    pub fn raw(&self, e: &Entry) -> EngineResult<&'a [u8]> {
        let n = self.check_count(e)?;
        self.bytes(e.offset, n * type_size(e.typ).unwrap_or(1))
    }

    /// Reads a NUL-terminated ASCII tag (Make, Model, etc.), trimmed.
    pub fn ascii(&self, e: &Entry) -> Option<String> {
        let raw = self.raw(e).ok()?;
        let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
        std::str::from_utf8(&raw[..end])
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }
}

/// Reads big-endian values from an opcode list.
pub struct Be<'a> {
    pub data: &'a [u8],
    pub pos: usize,
}

impl<'a> Be<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Be { data, pos: 0 }
    }

    pub fn take(&mut self, n: usize) -> EngineResult<&'a [u8]> {
        let end = self
            .pos
            .checked_add(n)
            .filter(|e| *e <= self.data.len())
            .ok_or_else(|| bad("truncated opcode list"))?;
        let s = &self.data[self.pos..end];
        self.pos = end;
        Ok(s)
    }

    pub fn u32(&mut self) -> EngineResult<u32> {
        let b = self.take(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    pub fn u16(&mut self) -> EngineResult<u16> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }

    pub fn f32(&mut self) -> EngineResult<f32> {
        Ok(f32::from_bits(self.u32()?))
    }

    pub fn f64(&mut self) -> EngineResult<f64> {
        let b = self.take(8)?;
        let mut a = [0u8; 8];
        a.copy_from_slice(b);
        Ok(f64::from_be_bytes(a))
    }
}
