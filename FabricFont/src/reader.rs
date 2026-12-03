//! Reading big-endian values from font data, without panicking on short data.

#[cfg(test)]
thread_local! {
    static READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The values this thread has read from font data: tests compare the work done reading a font
/// with the work charged for it, whatever path the font sends it down.
#[cfg(test)]
pub(crate) fn reads() -> usize {
    READS.with(|r| r.get())
}

#[inline]
fn count_read() {
    #[cfg(test)]
    READS.with(|r| r.set(r.get() + 1));
}

#[derive(Clone, Copy)]
pub(crate) struct Reader<'a> {
    pub data: &'a [u8],
    pub at: usize,
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Reader<'a> {
        Reader { data, at: 0 }
    }
    pub fn at(data: &'a [u8], at: usize) -> Reader<'a> {
        Reader { data, at }
    }
    pub fn skip(&mut self, n: usize) {
        self.at = self.at.saturating_add(n);
    }
    pub fn bytes(&mut self, n: usize) -> Option<&'a [u8]> {
        count_read();
        let b = self.data.get(self.at..self.at.checked_add(n)?)?;
        self.at += n;
        Some(b)
    }
    pub fn u8(&mut self) -> Option<u8> {
        count_read();
        let v = *self.data.get(self.at)?;
        self.at += 1;
        Some(v)
    }
    pub fn i8(&mut self) -> Option<i8> {
        self.u8().map(|v| v as i8)
    }
    pub fn u16(&mut self) -> Option<u16> {
        let b = self.bytes(2)?;
        Some(u16::from_be_bytes([b[0], b[1]]))
    }
    pub fn i16(&mut self) -> Option<i16> {
        self.u16().map(|v| v as i16)
    }
    pub fn u32(&mut self) -> Option<u32> {
        let b = self.bytes(4)?;
        Some(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }
    pub fn i32(&mut self) -> Option<i32> {
        self.u32().map(|v| v as i32)
    }
}

/// `len` bytes of `data` from `start`, if they're all there (and None rather than overflowing
/// for a start and length a font gives that add up past what an address can hold).
pub(crate) fn slice(data: &[u8], start: usize, len: usize) -> Option<&[u8]> {
    data.get(start..start.checked_add(len)?)
}

pub(crate) fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    Reader::at(data, at).u16()
}
pub(crate) fn i16_at(data: &[u8], at: usize) -> Option<i16> {
    Reader::at(data, at).i16()
}
pub(crate) fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Reader::at(data, at).u32()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_read_big_endian_and_advance() {
        let data = [0x12, 0x34, 0xff, 0xfe, 0x00, 0x00, 0x01, 0x00, 0x80];
        let mut r = Reader::new(&data);
        assert_eq!((r.u16(), r.i16(), r.u32()), (Some(0x1234), Some(-2), Some(0x100)));
        assert_eq!((r.i8(), r.at), (Some(-128), 9));
        assert_eq!((u16_at(&data, 2), i16_at(&data, 2), u32_at(&data, 4)), (Some(0xfffe), Some(-2), Some(0x100)));
    }

    #[test]
    fn reading_past_the_end_gives_none_and_never_panics() {
        let data = [1, 2, 3];
        let mut r = Reader::new(&data);
        assert_eq!(r.u32(), None);
        assert_eq!(r.at, 0, "a failed read doesn't move");
        r.skip(2);
        assert_eq!((r.u16(), r.u8(), r.u8()), (None, Some(3), None));
        assert_eq!((u16_at(&data, usize::MAX), Reader::at(&data, usize::MAX).bytes(4)), (None, None));
    }

    #[test]
    fn a_slice_past_what_an_address_holds_is_none() {
        // As a 32-bit table record's offset 0xFFFFFFF0 and length 0x20 are
        let data = [1, 2, 3, 4];
        assert_eq!((slice(&data, usize::MAX - 0x0f, 0x20), slice(&data, 1, 2)), (None, Some(&data[1..3])));
        let mut r = Reader::at(&data, usize::MAX - 1);
        r.skip(8);
        assert_eq!(r.u8(), None);
    }
}
