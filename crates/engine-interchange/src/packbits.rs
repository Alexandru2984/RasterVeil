//! PackBits run-length coding (Apple, used by PSD and TIFF).

/// Decodes `src` into exactly `out_len` bytes. Returns `None` when the data
/// is truncated or does not produce enough output.
pub(crate) fn unpack(src: &[u8], out_len: usize) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(out_len);
    let mut i = 0;
    while out.len() < out_len && i < src.len() {
        let n = src[i] as i8;
        i += 1;
        if n >= 0 {
            let len = n as usize + 1;
            out.extend_from_slice(src.get(i..i + len)?);
            i += len;
        } else if n != -128 {
            let len = (1 - n as isize) as usize;
            let v = *src.get(i)?;
            i += 1;
            out.resize(out.len() + len, v);
        }
    }
    if out.len() < out_len {
        return None;
    }
    out.truncate(out_len);
    Some(out)
}

/// Appends the PackBits encoding of `src` to `out`.
pub(crate) fn pack(src: &[u8], out: &mut Vec<u8>) {
    let n = src.len();
    let mut i = 0;
    while i < n {
        let mut run = 1;
        while i + run < n && run < 128 && src[i + run] == src[i] {
            run += 1;
        }
        // Runs of three or more are repeats; shorter runs stay in literals,
        // which keeps the output within n + ceil(n / 128) bytes.
        if run >= 3 {
            out.push((1 - run as i16) as i8 as u8);
            out.push(src[i]);
            i += run;
        } else {
            let start = i;
            i += 1;
            while i < n
                && i - start < 128
                && !(i + 2 < n && src[i] == src[i + 1] && src[i] == src[i + 2])
            {
                i += 1;
            }
            out.push((i - start - 1) as u8);
            out.extend_from_slice(&src[start..i]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn known_vector() {
        // Example from Apple Technical Note TN1023.
        let packed = [
            0xFE, 0xAA, 0x02, 0x80, 0x00, 0x2A, 0xFD, 0xAA, 0x03, 0x80, 0x00, 0x2A, 0x22, 0xF7,
            0xAA,
        ];
        let expect = [
            0xAA, 0xAA, 0xAA, 0x80, 0x00, 0x2A, 0xAA, 0xAA, 0xAA, 0xAA, 0x80, 0x00, 0x2A, 0x22,
            0xAA, 0xAA, 0xAA, 0xAA, 0xAA, 0xAA, 0xAA, 0xAA, 0xAA, 0xAA,
        ];
        assert_eq!(unpack(&packed, expect.len()).as_deref(), Some(&expect[..]));
    }

    #[test]
    fn truncated_input_is_rejected() {
        assert_eq!(unpack(&[0x05, 1, 2], 6), None);
        assert_eq!(unpack(&[0xFE], 3), None);
    }

    proptest! {
        #[test]
        fn round_trip(data in proptest::collection::vec(prop_oneof![Just(0u8), Just(7u8), any::<u8>()], 0..600)) {
            let mut packed = Vec::new();
            pack(&data, &mut packed);
            prop_assert!(packed.len() <= data.len() + data.len().div_ceil(128));
            prop_assert_eq!(unpack(&packed, data.len()), Some(data));
        }
    }
}
