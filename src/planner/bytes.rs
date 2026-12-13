//! Numbers and lists of numbers to and from bytes, for the files this crate
//! writes for itself. Every number is little-endian, a count is 64 bits, and
//! a list is its count and then its values.
use std::io::{self, Read, Write};

/// What is read is not what this crate writes.
pub(crate) fn bad(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.to_string())
}

pub(crate) fn put_u8<W: Write>(w: &mut W, value: u8) -> io::Result<()> {
    w.write_all(&[value])
}

pub(crate) fn get_u8<R: Read>(r: &mut R) -> io::Result<u8> {
    let mut bytes = [0u8; 1];
    r.read_exact(&mut bytes)?;
    Ok(bytes[0])
}

pub(crate) fn put_len<W: Write>(w: &mut W, value: usize) -> io::Result<()> {
    w.write_all(&(value as u64).to_le_bytes())
}

pub(crate) fn get_len<R: Read>(r: &mut R) -> io::Result<usize> {
    let mut bytes = [0u8; 8];
    r.read_exact(&mut bytes)?;
    usize::try_from(u64::from_le_bytes(bytes)).map_err(|_| bad("a count is too large for this machine"))
}

pub(crate) fn put_f64<W: Write>(w: &mut W, value: f64) -> io::Result<()> {
    w.write_all(&value.to_le_bytes())
}

pub(crate) fn get_f64<R: Read>(r: &mut R) -> io::Result<f64> {
    let mut bytes = [0u8; 8];
    r.read_exact(&mut bytes)?;
    Ok(f64::from_le_bytes(bytes))
}

macro_rules! lists {
    ($put:ident, $get:ident, $kind:ty) => {
        pub(crate) fn $put<W: Write>(w: &mut W, values: &[$kind]) -> io::Result<()> {
            put_len(w, values.len())?;
            let mut buffer = Vec::with_capacity(8192);
            for chunk in values.chunks(1024) {
                buffer.clear();
                for value in chunk {
                    buffer.extend_from_slice(&value.to_le_bytes());
                }
                w.write_all(&buffer)?;
            }
            Ok(())
        }

        /// A count that is wrong (a file cut short, or not one of ours) is an
        /// error and not a request for that much memory: no more is taken
        /// than the file has.
        pub(crate) fn $get<R: Read>(r: &mut R) -> io::Result<Vec<$kind>> {
            const SIZE: usize = std::mem::size_of::<$kind>();
            let count = get_len(r)?;
            let wanted = count.checked_mul(SIZE).ok_or_else(|| bad("a list is too long"))?;
            let mut bytes = Vec::new();
            Read::take(&mut *r, wanted as u64).read_to_end(&mut bytes)?;
            if bytes.len() != wanted {
                return Err(bad("the file ends before a list does"));
            }
            Ok(bytes.chunks_exact(SIZE).map(|b| <$kind>::from_le_bytes(b.try_into().unwrap())).collect())
        }
    };
}

lists!(put_u8s, get_u8s, u8);
lists!(put_u32s, get_u32s, u32);
lists!(put_u64s, get_u64s, u64);
lists!(put_f32s, get_f32s, f32);
lists!(put_f64s, get_f64s, f64);

pub(crate) fn put_text<W: Write>(w: &mut W, text: &str) -> io::Result<()> {
    put_u8s(w, text.as_bytes())
}

pub(crate) fn get_text<R: Read>(r: &mut R) -> io::Result<String> {
    String::from_utf8(get_u8s(r)?).map_err(|_| bad("a text is not UTF-8"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_written_is_read_back() {
        let mut bytes = Vec::new();
        put_u8(&mut bytes, 7).unwrap();
        put_len(&mut bytes, 123_456_789).unwrap();
        put_f64(&mut bytes, -0.5).unwrap();
        put_text(&mut bytes, "caf\u{e9}").unwrap();
        let many: Vec<f32> = (0..3000).map(|i| i as f32 * 0.25).collect();
        put_f32s(&mut bytes, &many).unwrap();
        put_f64s(&mut bytes, &[1.5, f64::INFINITY]).unwrap();
        put_u32s(&mut bytes, &[1, u32::MAX]).unwrap();
        put_u64s(&mut bytes, &[]).unwrap();
        let r = &mut bytes.as_slice();
        assert_eq!((get_u8(r).unwrap(), get_len(r).unwrap(), get_f64(r).unwrap()), (7, 123_456_789, -0.5));
        assert_eq!(get_text(r).unwrap(), "caf\u{e9}");
        assert_eq!(get_f32s(r).unwrap(), many);
        assert_eq!(get_f64s(r).unwrap(), vec![1.5, f64::INFINITY]);
        assert_eq!(get_u32s(r).unwrap(), vec![1, u32::MAX]);
        assert!(get_u64s(r).unwrap().is_empty() && r.is_empty());
    }

    #[test]
    fn a_list_cut_short_is_an_error_and_not_memory() {
        let mut bytes = Vec::new();
        put_len(&mut bytes, usize::MAX / 16).unwrap();
        bytes.extend_from_slice(&[0u8; 24]);
        assert!(get_f64s(&mut bytes.as_slice()).is_err());
        assert!(get_len(&mut [1u8, 2].as_slice()).is_err());
    }
}
