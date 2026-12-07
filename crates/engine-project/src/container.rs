//! Binary container: header, independently compressed resources, index.
//!
//! ```text
//! offset  size  field
//! 0       8     magic "RVLPROJ\0"
//! 8       2     major version (LE)
//! 10      2     minor version (LE)
//! 12      4     flags (reserved, 0)
//! 16      8     index offset (LE)
//! 24      8     index length, compressed (LE)
//! 32      8     index length, uncompressed (LE)
//! 40      4     CRC-32 of the compressed index
//! 44      4     CRC-32 of bytes 0..44
//! 48      16    reserved (zero)
//! 64      …     resources (concatenated)
//! …             index (LZ4 block-compressed JSON)
//! ```
//!
//! Every resource can be located and verified on its own through the index,
//! so readers can access e.g. the thumbnail without decoding anything else.

use engine_core::error::{EngineError, EngineResult};
use serde::{Deserialize, Serialize};

pub const MAGIC: &[u8; 8] = b"RVLPROJ\0";
pub const MAJOR: u16 = 1;
pub const MINOR: u16 = 0;
pub const HEADER_LEN: usize = 64;
/// Upper bound for any single uncompressed resource (guards decompression bombs).
pub const MAX_RESOURCE_BYTES: u64 = 512 * 1024 * 1024;
const MAX_INDEX_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Codec {
    Store,
    Lz4,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ResourceEntry {
    pub id: u32,
    pub kind: String,
    pub offset: u64,
    pub length: u64,
    pub raw_length: u64,
    pub codec: Codec,
    pub crc32: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct Index {
    pub resources: Vec<ResourceEntry>,
}

fn err(msg: impl Into<String>) -> EngineError {
    EngineError::Project(msg.into())
}

pub struct Writer {
    buf: Vec<u8>,
    index: Index,
    next_id: u32,
}

impl Default for Writer {
    fn default() -> Self {
        Self::new()
    }
}

impl Writer {
    pub fn new() -> Self {
        Writer {
            buf: vec![0u8; HEADER_LEN],
            index: Index::default(),
            next_id: 0,
        }
    }

    /// Adds a resource and returns its id. Data that does not shrink under
    /// LZ4 (already-compressed images) is stored as-is.
    pub fn add(&mut self, kind: &str, data: &[u8], compress: bool) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        let compressed = if compress {
            Some(lz4_flex::block::compress(data))
        } else {
            None
        };
        let (codec, bytes): (Codec, &[u8]) = match &compressed {
            Some(c) if c.len() < data.len() => (Codec::Lz4, c),
            _ => (Codec::Store, data),
        };
        let offset = self.buf.len() as u64;
        self.buf.extend_from_slice(bytes);
        self.index.resources.push(ResourceEntry {
            id,
            kind: kind.to_string(),
            offset,
            length: bytes.len() as u64,
            raw_length: data.len() as u64,
            codec,
            crc32: crc32fast::hash(bytes),
        });
        id
    }

    pub fn finish(mut self) -> EngineResult<Vec<u8>> {
        let json = serde_json::to_vec(&self.index).map_err(|e| err(e.to_string()))?;
        let comp = lz4_flex::block::compress(&json);
        let index_offset = self.buf.len() as u64;
        self.buf.extend_from_slice(&comp);
        let mut h = [0u8; HEADER_LEN];
        h[0..8].copy_from_slice(MAGIC);
        h[8..10].copy_from_slice(&MAJOR.to_le_bytes());
        h[10..12].copy_from_slice(&MINOR.to_le_bytes());
        h[16..24].copy_from_slice(&index_offset.to_le_bytes());
        h[24..32].copy_from_slice(&(comp.len() as u64).to_le_bytes());
        h[32..40].copy_from_slice(&(json.len() as u64).to_le_bytes());
        h[40..44].copy_from_slice(&crc32fast::hash(&comp).to_le_bytes());
        let hcrc = crc32fast::hash(&h[0..44]);
        h[44..48].copy_from_slice(&hcrc.to_le_bytes());
        self.buf[..HEADER_LEN].copy_from_slice(&h);
        Ok(self.buf)
    }
}

pub struct Reader<'a> {
    data: &'a [u8],
    pub major: u16,
    pub minor: u16,
    pub index: Index,
}

fn u64_at(b: &[u8], o: usize) -> u64 {
    let mut a = [0u8; 8];
    a.copy_from_slice(&b[o..o + 8]);
    u64::from_le_bytes(a)
}

fn u32_at(b: &[u8], o: usize) -> u32 {
    let mut a = [0u8; 4];
    a.copy_from_slice(&b[o..o + 4]);
    u32::from_le_bytes(a)
}

impl<'a> Reader<'a> {
    pub fn open(data: &'a [u8]) -> EngineResult<Reader<'a>> {
        if data.len() < HEADER_LEN || &data[0..8] != MAGIC {
            return Err(err("not a RasterVeil project"));
        }
        if crc32fast::hash(&data[0..44]) != u32_at(data, 44) {
            return Err(err("project header is corrupted"));
        }
        let major = u16::from_le_bytes([data[8], data[9]]);
        let minor = u16::from_le_bytes([data[10], data[11]]);
        if major > MAJOR {
            return Err(err(format!(
                "project format {major}.{minor} is newer than this editor supports ({MAJOR}.{MINOR})"
            )));
        }
        let off = u64_at(data, 16);
        let len = u64_at(data, 24);
        let raw = u64_at(data, 32);
        let end = off
            .checked_add(len)
            .ok_or_else(|| err("invalid index location"))?;
        if off < HEADER_LEN as u64 || end > data.len() as u64 || raw > MAX_INDEX_BYTES {
            return Err(err("invalid index location"));
        }
        let comp = &data[off as usize..end as usize];
        if crc32fast::hash(comp) != u32_at(data, 40) {
            return Err(err("project index is corrupted"));
        }
        let json = lz4_flex::block::decompress(comp, raw as usize)
            .map_err(|_| err("project index is corrupted"))?;
        let index: Index =
            serde_json::from_slice(&json).map_err(|e| err(format!("invalid index: {e}")))?;
        for r in &index.resources {
            let e = r
                .offset
                .checked_add(r.length)
                .ok_or_else(|| err("invalid resource location"))?;
            if r.offset < HEADER_LEN as u64 || e > off || r.raw_length > MAX_RESOURCE_BYTES {
                return Err(err(format!("resource {} lies outside the data area", r.id)));
            }
        }
        Ok(Reader {
            data,
            major,
            minor,
            index,
        })
    }

    pub fn entry(&self, id: u32) -> EngineResult<&ResourceEntry> {
        // Ids are dense and ordered when written by this implementation;
        // fall back to a search for foreign writers.
        match self.index.resources.get(id as usize) {
            Some(e) if e.id == id => Ok(e),
            _ => self
                .index
                .resources
                .iter()
                .find(|e| e.id == id)
                .ok_or_else(|| err(format!("missing resource {id}"))),
        }
    }

    /// Reads and verifies a resource.
    pub fn read(&self, id: u32) -> EngineResult<Vec<u8>> {
        let e = self.entry(id)?;
        let bytes = &self.data[e.offset as usize..(e.offset + e.length) as usize];
        if crc32fast::hash(bytes) != e.crc32 {
            return Err(err(format!(
                "resource {id} ({}) failed its integrity check",
                e.kind
            )));
        }
        let out = match e.codec {
            Codec::Store => bytes.to_vec(),
            Codec::Lz4 => lz4_flex::block::decompress(bytes, e.raw_length as usize)
                .map_err(|_| err(format!("resource {id} is corrupted")))?,
        };
        if out.len() as u64 != e.raw_length {
            return Err(err(format!("resource {id} has the wrong size")));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_corruption() {
        let mut w = Writer::new();
        let a = w.add("a", b"hello hello hello hello hello", true);
        let b = w.add("b", &[1, 2, 3], true);
        let bytes = w.finish().expect("finish");
        let r = Reader::open(&bytes).expect("open");
        assert_eq!(r.read(a).expect("a"), b"hello hello hello hello hello");
        assert_eq!(r.read(b).expect("b"), vec![1, 2, 3]);
        // Flip a byte inside resource b.
        let mut bad = bytes.clone();
        let off = r.entry(b).expect("entry").offset as usize;
        bad[off] ^= 0xFF;
        let r2 = Reader::open(&bad).expect("index still valid");
        assert!(r2.read(b).is_err());
        assert!(r2.read(a).is_ok(), "other resources stay readable");
        // Header corruption.
        let mut bad = bytes.clone();
        bad[20] ^= 1;
        assert!(Reader::open(&bad).is_err());
        // Truncation.
        assert!(Reader::open(&bytes[..bytes.len() - 3]).is_err());
    }

    #[test]
    fn future_major_version_rejected() {
        let mut bytes = Writer::new().finish().expect("finish");
        bytes[8] = 9;
        let crc = crc32fast::hash(&bytes[0..44]);
        bytes[44..48].copy_from_slice(&crc.to_le_bytes());
        let e = Reader::open(&bytes).err().expect("error");
        assert!(e.to_string().contains("newer"));
    }
}
