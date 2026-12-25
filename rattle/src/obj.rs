//! Decoding of isar's binary object layout (static header plus dynamic tail).

/// Read-only view over one serialized isar object.
pub struct Obj<'a> {
    buf: &'a [u8],
}

impl<'a> Obj<'a> {
    pub fn new(buf: &'a [u8]) -> Obj<'a> {
        Obj { buf }
    }

    fn stored_static_size(&self) -> usize {
        if self.buf.len() < 2 {
            return 0;
        }
        let b0 = self.buf[0] as usize;
        let b1 = self.buf[1] as usize;
        b0 | (b1 << 8)
    }

    fn u24(&self, at: usize) -> Option<usize> {
        if at + 3 > self.buf.len() {
            return None;
        }
        let b0 = self.buf[at] as usize;
        let b1 = self.buf[at + 1] as usize;
        let b2 = self.buf[at + 2] as usize;
        Some(b0 | (b1 << 8) | (b2 << 16))
    }

    fn prop_offset(&self, offsets: &[u32], prop: usize) -> Option<usize> {
        if prop >= offsets.len() {
            return None;
        }
        let off = offsets[prop] as usize;
        if off < self.stored_static_size() {
            Some(off)
        } else {
            None
        }
    }

    pub fn bool(&self, offsets: &[u32], prop: usize) -> Option<bool> {
        let off = self.prop_offset(offsets, prop)?;
        match self.buf[off] {
            1 => Some(false),
            2 => Some(true),
            _ => None,
        }
    }

    pub fn byte(&self, offsets: &[u32], prop: usize) -> Option<u8> {
        let off = self.prop_offset(offsets, prop)?;
        Some(self.buf[off])
    }

    pub fn string(&self, offsets: &[u32], prop: usize) -> Option<String> {
        let off = self.prop_offset(offsets, prop)?;
        let dynamic = self.u24(off)?;
        if dynamic == 0 {
            return None;
        }
        let len = self.u24(dynamic)?;
        let start = dynamic + 3;
        let end = start + len;
        if end > self.buf.len() {
            return None;
        }
        Some(String::from_utf8_lossy(&self.buf[start..end]).to_string())
    }
}
