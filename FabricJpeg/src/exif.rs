//! The orientation tag of EXIF data (an APP1 segment): how a camera says the picture should be turned.

/// Whether the body of an APP1 segment is EXIF.
pub fn is_exif(app1: &[u8]) -> bool {
    app1.starts_with(b"Exif\0\0")
}

/// The orientation (1 to 8) in the body of an APP1 segment, if it's EXIF and has a valid one.
pub fn orientation(app1: &[u8]) -> Option<u8> {
    let tiff = app1.strip_prefix(b"Exif\0\0")?;
    // Some writers (Pillow, for years) put the header in twice, which Pillow reads past
    let tiff = tiff.strip_prefix(b"Exif\0\0").unwrap_or(tiff);
    let little = match tiff.get(..4)? {
        b"II*\0" => true,
        b"MM\0*" => false,
        _ => return None,
    };
    let u16_at = |at: usize| -> Option<u16> {
        let b = tiff.get(at..at.checked_add(2)?)?;
        Some(if little { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) })
    };
    let u32_at = |at: usize| -> Option<u32> {
        let b = tiff.get(at..at.checked_add(4)?)?;
        let b = [b[0], b[1], b[2], b[3]];
        Some(if little { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) })
    };
    // The first directory (IFD0) holds the picture's own tags
    let ifd = u32_at(4)? as usize;
    let count = u16_at(ifd)? as usize;
    for i in 0..count {
        let entry = ifd.checked_add(2 + i * 12)?;
        // Tag 0x0112, one SHORT: with any other count the value isn't in the entry, and Pillow and browsers take
        // none
        if u16_at(entry)? == 0x0112 && u16_at(entry + 2)? == 3 {
            if u32_at(entry + 4)? != 1 {
                return None;
            }
            let value = u16_at(entry + 8)?;
            return (1..=8).contains(&value).then_some(value as u8);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exif(little: bool, value: u16) -> Vec<u8> {
        let mut d = b"Exif\0\0".to_vec();
        let w16 = |v: u16| {
            if little { v.to_le_bytes() } else { v.to_be_bytes() }
        };
        let w32 = |v: u32| {
            if little { v.to_le_bytes() } else { v.to_be_bytes() }
        };
        d.extend_from_slice(if little { b"II*\0" } else { b"MM\0*" });
        d.extend_from_slice(&w32(8));
        d.extend_from_slice(&w16(2));
        // Another tag first, then the orientation
        for (tag, kind, v) in [(0x010F, 2, 0), (0x0112, 3, value)] {
            d.extend_from_slice(&w16(tag));
            d.extend_from_slice(&w16(kind));
            d.extend_from_slice(&w32(1));
            d.extend_from_slice(&w16(v));
            d.extend_from_slice(&[0, 0]);
        }
        d
    }

    #[test]
    fn orientation_is_read_in_either_byte_order() {
        assert_eq!(orientation(&exif(true, 6)), Some(6));
        assert_eq!(orientation(&exif(false, 8)), Some(8));
    }

    #[test]
    fn a_header_written_twice_is_read_past() {
        // As Pillow wrote it for years, and reads it
        let mut twice = b"Exif\0\0".to_vec();
        twice.extend(exif(false, 6));
        assert_eq!(orientation(&twice), Some(6));
        assert!(is_exif(&twice) && is_exif(&exif(true, 1)) && !is_exif(b"Exif\0"));
    }

    #[test]
    fn an_orientation_of_more_than_one_value_is_none() {
        // A count other than 1 (here 0x49000001, from a damaged file): Pillow skips the tag, as its data would be
        // elsewhere, and browsers take only one value
        for count in [0x4900_0001u32, 2, 0] {
            let mut d = exif(false, 6);
            let at = 6 + 8 + 2 + 12 + 4;
            d[at..at + 4].copy_from_slice(&count.to_be_bytes());
            assert_eq!(orientation(&d), None, "{count:#x}");
        }
    }

    #[test]
    fn invalid_or_cut_short_exif_has_none() {
        assert_eq!(orientation(&exif(true, 9)), None);
        let full = exif(false, 3);
        for len in 0..full.len() - 2 {
            assert_eq!(orientation(&full[..len]), None, "{len}");
        }
        assert_eq!(orientation(b"http://ns.adobe.com/xap/1.0/\0"), None);
    }
}
