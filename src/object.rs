//! Decoding of isar's binary object layout (static header plus dynamic tail).
//!
//! Layout written by the isar Dart code:
//! - bytes 0..2: u16 little-endian static size (`S`),
//! - static area at the offsets returned by `isar_get_offsets`:
//!   bool = 1 byte (0 null, 1 false, 2 true), byte = 1 byte, long = 8 bytes,
//!   string = u24 absolute offset of the dynamic string (0 = null),
//! - dynamic string at that offset: u24 byte length followed by UTF-8 bytes.

/// Read-only view over one serialized isar object.
pub struct Obj<'a> {
    buf: &'a [u8],
}

impl<'a> Obj<'a> {
    /// Wraps one raw object buffer copied out of the core.
    pub fn new(buf: &'a [u8]) -> Self {
        Self { buf }
    }

    fn stored_static_size(&self) -> usize {
        self.buf
            .get(..2)
            .and_then(|head| <[u8; 2]>::try_from(head).ok())
            .map_or(0, |b| usize::from(u16::from_le_bytes(b)))
    }

    fn u24(&self, at: usize) -> Option<usize> {
        let end = at.checked_add(3)?;
        let bytes = self.buf.get(at..end)?;
        let b0 = usize::from(*bytes.first()?);
        let b1 = usize::from(*bytes.get(1)?);
        let b2 = usize::from(*bytes.get(2)?);
        Some(b0 | (b1 << 8) | (b2 << 16))
    }

    fn prop_offset(&self, offsets: &[u32], prop: usize) -> Option<usize> {
        let off = usize::try_from(*offsets.get(prop)?).ok()?;
        (off < self.stored_static_size()).then_some(off)
    }

    /// Reads a nullable bool property.
    pub fn bool(&self, offsets: &[u32], prop: usize) -> Option<bool> {
        let off = self.prop_offset(offsets, prop)?;
        match self.buf.get(off).copied()? {
            1 => Some(false),
            2 => Some(true),
            _ => None,
        }
    }

    /// Reads a byte property (enums store their index here).
    pub fn byte(&self, offsets: &[u32], prop: usize) -> Option<u8> {
        let off = self.prop_offset(offsets, prop)?;
        self.buf.get(off).copied()
    }

    /// Reads a nullable UTF-8 string property.
    pub fn string(&self, offsets: &[u32], prop: usize) -> Option<String> {
        let off = self.prop_offset(offsets, prop)?;
        let dynamic = self.u24(off)?;
        if dynamic == 0 {
            return None;
        }
        let len = self.u24(dynamic)?;
        let start = dynamic.checked_add(3)?;
        let end = start.checked_add(len)?;
        let bytes = self.buf.get(start..end)?;
        Some(String::from_utf8_lossy(bytes).into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::Obj;

    fn sample() -> Vec<u8> {
        // static size 8: [0..2]=8, bool true at 2, string ptr at 3, byte 7 at 7;
        // dynamic "hello" at offset 8 (u24 len + bytes).
        let mut buf = vec![8, 0, 2, 0, 0, 0, 0, 7];
        buf.extend_from_slice(&[5, 0, 0]);
        buf.extend_from_slice(b"hello");
        let ptr = 8u32.to_le_bytes();
        buf[3] = ptr[0];
        buf[4] = ptr[1];
        buf[5] = ptr[2];
        buf
    }

    #[test]
    fn decodes_bool_byte_and_string() {
        let buf = sample();
        let obj = Obj::new(&buf);
        let offsets = [2u32, 3, 7];
        assert_eq!(obj.bool(&offsets, 0), Some(true));
        assert_eq!(obj.string(&offsets, 1).as_deref(), Some("hello"));
        assert_eq!(obj.byte(&offsets, 2), Some(7));
    }

    #[test]
    fn returns_none_for_out_of_range_property() {
        let buf = sample();
        let obj = Obj::new(&buf);
        let offsets = [2u32];
        assert_eq!(obj.bool(&offsets, 1), None);
    }

    #[test]
    fn treats_zero_string_pointer_as_null() {
        let buf = [8u8, 0, 0, 0, 0, 0];
        let obj = Obj::new(&buf);
        let offsets = [2u32];
        assert_eq!(obj.string(&offsets, 0), None);
    }
}
