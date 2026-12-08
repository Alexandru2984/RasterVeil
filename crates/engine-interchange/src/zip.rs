//! Minimal ZIP container support for OpenRaster: stored and deflated
//! entries, no ZIP64, no encryption. Every size is checked against the
//! input and the caller's limit, and CRCs are verified.

use engine_core::error::{EngineError, EngineResult};

fn err(msg: impl std::fmt::Display) -> EngineError {
    EngineError::Decode(format!("ZIP: {msg}"))
}

fn u16_at(d: &[u8], o: usize) -> EngineResult<u16> {
    d.get(o..o + 2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .ok_or_else(|| err("archive is truncated"))
}

fn u32_at(d: &[u8], o: usize) -> EngineResult<u32> {
    d.get(o..o + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .ok_or_else(|| err("archive is truncated"))
}

struct Entry {
    name: String,
    method: u16,
    crc: u32,
    compressed: usize,
    size: usize,
    offset: usize,
}

pub(crate) struct ZipReader<'a> {
    data: &'a [u8],
    entries: Vec<Entry>,
}

impl<'a> ZipReader<'a> {
    pub(crate) fn new(data: &'a [u8], max_entries: usize) -> EngineResult<Self> {
        const EOCD: u32 = 0x0605_4b50;
        if data.len() < 22 {
            return Err(err("archive is truncated"));
        }
        let lowest = data.len().saturating_sub(22 + 65_535);
        let eocd = (lowest..=data.len() - 22)
            .rev()
            .find(|&o| u32_at(data, o).is_ok_and(|v| v == EOCD))
            .ok_or_else(|| err("end of central directory not found"))?;
        let count = u16_at(data, eocd + 10)? as usize;
        let cd_size = u32_at(data, eocd + 12)? as usize;
        let cd_offset = u32_at(data, eocd + 16)? as usize;
        if count == 0xFFFF || cd_offset == 0xFFFF_FFFF {
            return Err(err("ZIP64 archives are not supported"));
        }
        if count > max_entries {
            return Err(err(format!("too many entries ({count})")));
        }
        let cd = data
            .get(cd_offset..cd_offset.saturating_add(cd_size))
            .ok_or_else(|| err("central directory is out of bounds"))?;
        let mut entries = Vec::with_capacity(count);
        let mut o = 0;
        for _ in 0..count {
            if u32_at(cd, o)? != 0x0201_4b50 {
                return Err(err("invalid central directory entry"));
            }
            let flags = u16_at(cd, o + 8)?;
            if flags & 1 != 0 {
                return Err(err("encrypted entries are not supported"));
            }
            let name_len = u16_at(cd, o + 28)? as usize;
            let extra_len = u16_at(cd, o + 30)? as usize;
            let comment_len = u16_at(cd, o + 32)? as usize;
            let name = cd
                .get(o + 46..o + 46 + name_len)
                .ok_or_else(|| err("archive is truncated"))?;
            entries.push(Entry {
                name: String::from_utf8_lossy(name).into_owned(),
                method: u16_at(cd, o + 10)?,
                crc: u32_at(cd, o + 16)?,
                compressed: u32_at(cd, o + 20)? as usize,
                size: u32_at(cd, o + 24)? as usize,
                offset: u32_at(cd, o + 42)? as usize,
            });
            o += 46 + name_len + extra_len + comment_len;
        }
        Ok(ZipReader { data, entries })
    }

    pub(crate) fn contains(&self, name: &str) -> bool {
        self.entries.iter().any(|e| e.name == name)
    }

    /// Reads and verifies an entry. Fails if it is larger than `limit`.
    pub(crate) fn read(&self, name: &str, limit: usize) -> EngineResult<Vec<u8>> {
        let name = name.trim_start_matches("./");
        let e = self
            .entries
            .iter()
            .find(|e| e.name == name)
            .ok_or_else(|| err(format!("missing entry {name}")))?;
        if e.size > limit {
            return Err(err(format!("entry {name} is too large")));
        }
        if u32_at(self.data, e.offset)? != 0x0403_4b50 {
            return Err(err("invalid local header"));
        }
        let start = e.offset
            + 30
            + u16_at(self.data, e.offset + 26)? as usize
            + u16_at(self.data, e.offset + 28)? as usize;
        let raw = self
            .data
            .get(start..start.saturating_add(e.compressed))
            .ok_or_else(|| err("entry data is out of bounds"))?;
        let out = match e.method {
            0 if raw.len() == e.size => raw.to_vec(),
            0 => return Err(err("stored entry size mismatch")),
            8 => miniz_oxide::inflate::decompress_to_vec_with_limit(raw, e.size)
                .map_err(|_| err(format!("entry {name} is corrupt")))?,
            m => return Err(err(format!("compression method {m} is not supported"))),
        };
        if out.len() != e.size || crc32fast::hash(&out) != e.crc {
            return Err(err(format!("entry {name} failed its checksum")));
        }
        Ok(out)
    }
}

/// Writes stored (uncompressed) entries; the images inside are already
/// compressed. Timestamps are fixed for reproducible output.
#[derive(Default)]
pub(crate) struct ZipWriter {
    out: Vec<u8>,
    central: Vec<u8>,
    count: u16,
}

impl ZipWriter {
    pub(crate) fn add(&mut self, name: &str, data: &[u8]) -> EngineResult<()> {
        let too_big = || EngineError::Encode("ZIP: archive exceeds 4 GiB".into());
        let size = u32::try_from(data.len()).map_err(|_| too_big())?;
        let offset = u32::try_from(self.out.len()).map_err(|_| too_big())?;
        self.count = self
            .count
            .checked_add(1)
            .ok_or_else(|| EngineError::Encode("ZIP: too many entries".into()))?;
        let crc = crc32fast::hash(data);
        let name_len = name.len() as u16;
        // Version 2.0, no flags, stored, 1980-01-01 00:00.
        let common = |v: &mut Vec<u8>| {
            v.extend_from_slice(&20u16.to_le_bytes());
            v.extend_from_slice(&0u16.to_le_bytes());
            v.extend_from_slice(&0u16.to_le_bytes());
            v.extend_from_slice(&0u16.to_le_bytes());
            v.extend_from_slice(&0x21u16.to_le_bytes());
            v.extend_from_slice(&crc.to_le_bytes());
            v.extend_from_slice(&size.to_le_bytes());
            v.extend_from_slice(&size.to_le_bytes());
            v.extend_from_slice(&name_len.to_le_bytes());
            v.extend_from_slice(&0u16.to_le_bytes());
        };
        self.out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        common(&mut self.out);
        self.out.extend_from_slice(name.as_bytes());
        self.out.extend_from_slice(data);

        self.central
            .extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        self.central.extend_from_slice(&20u16.to_le_bytes());
        common(&mut self.central);
        self.central.extend_from_slice(&[0; 6]); // comment length, disk, internal attributes
        self.central.extend_from_slice(&0u32.to_le_bytes());
        self.central.extend_from_slice(&offset.to_le_bytes());
        self.central.extend_from_slice(name.as_bytes());
        u32::try_from(self.out.len()).map_err(|_| too_big())?;
        Ok(())
    }

    pub(crate) fn finish(mut self) -> EngineResult<Vec<u8>> {
        let too_big = || EngineError::Encode("ZIP: archive exceeds 4 GiB".into());
        let cd_offset = u32::try_from(self.out.len()).map_err(|_| too_big())?;
        let cd_size = u32::try_from(self.central.len()).map_err(|_| too_big())?;
        self.out.extend_from_slice(&self.central);
        self.out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        self.out.extend_from_slice(&[0; 4]);
        self.out.extend_from_slice(&self.count.to_le_bytes());
        self.out.extend_from_slice(&self.count.to_le_bytes());
        self.out.extend_from_slice(&cd_size.to_le_bytes());
        self.out.extend_from_slice(&cd_offset.to_le_bytes());
        self.out.extend_from_slice(&0u16.to_le_bytes());
        Ok(self.out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_checks() {
        let mut w = ZipWriter::default();
        w.add("mimetype", b"image/openraster").expect("add");
        w.add("data/a.bin", &[1, 2, 3, 4]).expect("add");
        let bytes = w.finish().expect("finish");
        assert_eq!(&bytes[30..38], b"mimetype");
        let r = ZipReader::new(&bytes, 10).expect("read");
        assert!(r.contains("data/a.bin"));
        assert_eq!(r.read("data/a.bin", 100).expect("entry"), vec![1, 2, 3, 4]);
        assert!(r.read("data/a.bin", 3).is_err(), "limit enforced");
        assert!(r.read("missing", 100).is_err());
        assert!(ZipReader::new(&bytes, 1).is_err(), "entry limit enforced");

        let mut corrupt = bytes.clone();
        let pos = corrupt
            .windows(4)
            .position(|w| w == [1, 2, 3, 4])
            .expect("payload");
        corrupt[pos] = 9;
        let r = ZipReader::new(&corrupt, 10).expect("directory intact");
        assert!(r.read("data/a.bin", 100).is_err(), "crc mismatch detected");
    }

    #[test]
    fn reads_deflated_entries() {
        // Build a deflated entry by hand around a stored archive layout.
        let payload = b"hello hello hello hello".repeat(20);
        let deflated = miniz_oxide::deflate::compress_to_vec(&payload, 6);
        let mut w = ZipWriter::default();
        w.add("x", &deflated).expect("add");
        let mut bytes = w.finish().expect("finish");
        // Patch method (8) and uncompressed size in both headers, and the CRC.
        let crc = crc32fast::hash(&payload).to_le_bytes();
        let size = (payload.len() as u32).to_le_bytes();
        for (sig, method_at, crc_at, size_at) in
            [(0x0403_4b50u32, 8, 14, 22), (0x0201_4b50, 10, 16, 24)]
        {
            let o = bytes
                .windows(4)
                .position(|w| w == sig.to_le_bytes())
                .expect("header");
            bytes[o + method_at..o + method_at + 2].copy_from_slice(&8u16.to_le_bytes());
            bytes[o + crc_at..o + crc_at + 4].copy_from_slice(&crc);
            bytes[o + size_at..o + size_at + 4].copy_from_slice(&size);
        }
        let r = ZipReader::new(&bytes, 10).expect("read");
        assert_eq!(r.read("x", 1 << 20).expect("inflate"), payload);
        assert!(r.read("x", 10).is_err());
    }
}
