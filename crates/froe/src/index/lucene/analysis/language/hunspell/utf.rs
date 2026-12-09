//! The JDK's UTF-16 and UTF-32 decoders (`sun.nio.cs.UnicodeDecoder`,
//! `sun.nio.cs.UTF_32Coder.Decoder`), as the bytecode of the image's JDK
//! 21.0.10 reads, run over a whole stream the way `StreamDecoder` runs
//! them: from a reset decoder to end of input, any reported error — and
//! any bytes left over at the end — failing the read.

/// A decoder's byte order: decided by a byte-order mark (`None`), or
/// fixed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Order {
    None,
    Big,
    Little,
}

/// `UnicodeDecoder(charset, expected, default)`: `UTF-16` is
/// `(None, Big)`, `UTF-16BE` `(Big, _)`, `UTF-16LE` `(Little, _)` and
/// `x-UTF-16LE-BOM` `(None, Little)`.
///
/// Only at the start, and only while the order is `None`, is a first
/// pair read big-endian as a mark: `FE FF` chooses big-endian and
/// `FF FE` little-endian — whatever the default — and is dropped; any
/// other pair chooses the default and is decoded. A high surrogate must
/// be followed by a low one; a lone low surrogate is malformed. `U+FFFE`
/// later in the stream is an ordinary character.
pub(super) fn decode_utf16(bytes: &[u8], expected: Order, default: Order) -> Option<Vec<u16>> {
    let mut order = expected;
    let mut units = Vec::with_capacity(bytes.len() / 2);
    let mut pairs = bytes.chunks_exact(2);
    while let Some(pair) = pairs.next() {
        if order == Order::None {
            match u16::from_be_bytes([pair[0], pair[1]]) {
                0xfeff => {
                    order = Order::Big;
                    continue;
                }
                0xfffe => {
                    order = Order::Little;
                    continue;
                }
                _ => order = default,
            }
        }
        let unit = unit_of(pair, order);
        match unit {
            0xd800..=0xdbff => {
                let low = unit_of(pairs.next()?, order);
                if !(0xdc00..=0xdfff).contains(&low) {
                    return None;
                }
                units.extend([unit, low]);
            }
            0xdc00..=0xdfff => return None,
            _ => units.push(unit),
        }
    }
    pairs.remainder().is_empty().then_some(units)
}

fn unit_of(pair: &[u8], order: Order) -> u16 {
    if order == Order::Big {
        u16::from_be_bytes([pair[0], pair[1]])
    } else {
        u16::from_le_bytes([pair[0], pair[1]])
    }
}

/// `UTF_32Coder.Decoder(charset, expected)`: `UTF-32` is `None`,
/// `UTF-32BE` and `X-UTF-32BE-BOM` `Big`, `UTF-32LE` and
/// `X-UTF-32LE-BOM` `Little`.
///
/// At the start the first four bytes are read big-endian: `0000FEFF`
/// is a big-endian mark unless the decoder is little-endian, `FFFE0000`
/// a little-endian mark unless it is big-endian, and a mark is dropped;
/// otherwise the order is the expected one (big-endian for `None`). Every
/// value up to U+10FFFF decodes — a surrogate value as that lone unit —
/// and anything above is malformed.
pub(super) fn decode_utf32(bytes: &[u8], expected: Order) -> Option<Vec<u16>> {
    let mut words = bytes.chunks_exact(4);
    let mut units = Vec::with_capacity(bytes.len() / 4);
    let mut order = expected;
    if let Some(first) = bytes.get(..4) {
        let mark = u32::from_be_bytes([first[0], first[1], first[2], first[3]]);
        if mark == 0xfeff && expected != Order::Little {
            order = Order::Big;
            words.next();
        } else if mark == 0xfffe_0000 && expected != Order::Big {
            order = Order::Little;
            words.next();
        } else if expected == Order::None {
            order = Order::Big;
        }
    }
    for word in words.by_ref() {
        let bytes = [word[0], word[1], word[2], word[3]];
        let point = if order == Order::Big {
            u32::from_be_bytes(bytes)
        } else {
            u32::from_le_bytes(bytes)
        };
        match point {
            0..=0xffff => units.push(point as u16),
            0x1_0000..=0x10_ffff => {
                let offset = point - 0x1_0000;
                units.extend([
                    0xd800 + (offset >> 10) as u16,
                    0xdc00 + (offset & 0x3ff) as u16,
                ]);
            }
            _ => return None,
        }
    }
    words.remainder().is_empty().then_some(units)
}

#[cfg(test)]
mod tests {
    use super::{Order, decode_utf16, decode_utf32};

    #[test]
    fn utf16_marks_choose_the_order_only_at_the_start() {
        let both = |bytes: &[u8]| decode_utf16(bytes, Order::None, Order::Big);
        assert_eq!(both(&[0xfe, 0xff, 0, 0x41]), Some(vec![0x41]));
        assert_eq!(both(&[0xff, 0xfe, 0x41, 0]), Some(vec![0x41]));
        assert_eq!(both(&[0, 0x41, 0xff, 0xfe]), Some(vec![0x41, 0xfffe]));
        assert_eq!(both(&[0, 0x41, 0]), None);
        assert_eq!(both(&[0xdc, 0, 0, 0x41]), None);
        assert_eq!(both(&[0xd8, 0, 0xdc, 0]), Some(vec![0xd800, 0xdc00]));
        assert_eq!(both(&[0xd8, 0]), None);
        let fixed = decode_utf16(&[0xfe, 0xff], Order::Big, Order::Big);
        assert_eq!(fixed, Some(vec![0xfeff]));
        let le_bom = decode_utf16(&[0xfe, 0xff, 0, 0x41], Order::None, Order::Little);
        assert_eq!(le_bom, Some(vec![0x41]));
    }

    #[test]
    fn utf32_marks_and_ranges() {
        assert_eq!(
            decode_utf32(&[0, 0, 0xfe, 0xff, 0, 0, 0, 0x41], Order::Big),
            Some(vec![0x41])
        );
        assert_eq!(decode_utf32(&[0xff, 0xfe, 0, 0], Order::Big), None);
        assert_eq!(
            decode_utf32(&[0xff, 0xfe, 0, 0, 0x41, 0, 0, 0], Order::None),
            Some(vec![0x41])
        );
        assert_eq!(
            decode_utf32(&[0, 0, 0xd8, 0], Order::None),
            Some(vec![0xd800])
        );
        assert_eq!(decode_utf32(&[0, 0x11, 0, 0], Order::None), None);
        assert_eq!(decode_utf32(&[0, 0, 0], Order::None), None);
    }
}
