//! Whether `new java.net.URI(text)` accepts a string: a port of the JDK 21
//! `java.net.URI.Parser` (`parse(false)`), which Oak's value factory runs on
//! every `URI` value it creates from text (`oak-store-spi`
//! `PartialValueFactory.createValue(String, int)`, `case PropertyType.URI`).
//!
//! Only acceptance matters to Oak: a `URISyntaxException` and a
//! `NumberFormatException` (an over-long IPv4 byte inside an IPv6 literal
//! escapes the parser) both become `ValueFormatException`, and the parsed
//! components are discarded — the stored value is the text as given. The
//! parser works on UTF-16 code units, as Java's `charAt` does, so a
//! supplementary character is two "other" units, each accepted where
//! escaped octets are.

/// The parse failed (`URISyntaxException` or `NumberFormatException`).
struct Invalid;

type Scanned = Result<isize, Invalid>;

// The character-class masks of `java.net.URI`, copied from the JDK.
const L_DIGIT: u64 = 0x03FF_0000_0000_0000;
const H_DIGIT: u64 = 0;
const H_UPALPHA: u64 = 0x07FF_FFFE;
const H_LOWALPHA: u64 = 0x07FF_FFFE_0000_0000;
const L_ALPHA: u64 = 0;
const H_ALPHA: u64 = H_LOWALPHA | H_UPALPHA;
const L_ALPHANUM: u64 = L_DIGIT | L_ALPHA;
const H_ALPHANUM: u64 = H_DIGIT | H_ALPHA;
const L_HEX: u64 = L_DIGIT;
const H_HEX: u64 = 0x7E_0000_007E;
const L_MARK: u64 = 0x6782_0000_0000;
const H_MARK: u64 = 0x4000_0000_8000_0000;
const L_UNRESERVED: u64 = L_ALPHANUM | L_MARK;
const H_UNRESERVED: u64 = H_ALPHANUM | H_MARK;
const L_RESERVED: u64 = 0xAC00_9850_0000_0000;
const H_RESERVED: u64 = 0x2800_0001;
const L_ESCAPED: u64 = 1;
const H_ESCAPED: u64 = 0;
const L_URIC: u64 = L_RESERVED | L_UNRESERVED | L_ESCAPED;
const H_URIC: u64 = H_RESERVED | H_UNRESERVED | H_ESCAPED;
const L_PCHAR: u64 = L_UNRESERVED | L_ESCAPED | 0x2400_1850_0000_0000;
const H_PCHAR: u64 = H_UNRESERVED | H_ESCAPED | 0x1;
const L_PATH: u64 = L_PCHAR | 0x0800_8000_0000_0000;
const H_PATH: u64 = H_PCHAR;
const L_DASH: u64 = 0x2000_0000_0000;
const H_DASH: u64 = 0;
const L_DOT: u64 = 0x4000_0000_0000;
const H_DOT: u64 = 0;
const L_USERINFO: u64 = L_UNRESERVED | L_ESCAPED | 0x2C00_1850_0000_0000;
const H_USERINFO: u64 = H_UNRESERVED | H_ESCAPED;
const L_REG_NAME: u64 = L_UNRESERVED | L_ESCAPED | 0x2C00_1850_0000_0000;
const H_REG_NAME: u64 = H_UNRESERVED | H_ESCAPED | 0x1;
const L_SERVER: u64 = L_USERINFO | L_ALPHANUM | L_DASH | 0x0400_4000_0000_0000;
const H_SERVER: u64 = H_USERINFO | H_ALPHANUM | H_DASH | 0x2800_0001;
const L_SERVER_PERCENT: u64 = L_SERVER | 0x20_0000_0000;
const H_SERVER_PERCENT: u64 = H_SERVER;
const L_SCHEME: u64 = L_ALPHA | L_DIGIT | 0x6800_0000_0000;
const H_SCHEME: u64 = H_ALPHA | H_DIGIT;
const L_SCOPE_ID: u64 = L_ALPHANUM | 0x4000_0000_0000;
const H_SCOPE_ID: u64 = H_ALPHANUM | 0x8000_0000;

/// Whether `new java.net.URI(text)` returns rather than throws.
pub(crate) fn is_valid_java_uri(text: &str) -> bool {
    let units: Vec<u16> = text.encode_utf16().collect();
    is_valid_java_uri_units(&units)
}

/// [`is_valid_java_uri`] over UTF-16 code units, lone surrogates included.
fn is_valid_java_uri_units(units: &[u16]) -> bool {
    let Ok(length) = isize::try_from(units.len()) else {
        return false;
    };
    Parser { input: units }.parse(length).is_ok()
}

/// `URI.match(char, lowMask, highMask)`.
fn matches_mask(unit: u16, low_mask: u64, high_mask: u64) -> bool {
    // `c == 0` never matches; nor does anything past ASCII.
    match unit {
        1..64 => (1u64 << unit) & low_mask != 0,
        64..128 => (1u64 << (unit - 64)) & high_mask != 0,
        _ => false,
    }
}

/// `Character.isSpaceChar` for a UTF-16 unit: the `Zs`, `Zl` and `Zp`
/// characters of the BMP.
fn is_space_char(unit: u16) -> bool {
    matches!(
        unit,
        0x0020 | 0x00A0 | 0x1680 | 0x2000..=0x200A | 0x2028 | 0x2029 | 0x202F | 0x205F | 0x3000
    )
}

/// `Character.isISOControl`.
fn is_iso_control(unit: u16) -> bool {
    unit <= 0x1F || (0x7F..=0x9F).contains(&unit)
}

struct Parser<'input> {
    input: &'input [u16],
}

impl Parser<'_> {
    fn char_at(&self, position: isize) -> u16 {
        usize::try_from(position)
            .ok()
            .and_then(|index| self.input.get(index))
            .copied()
            .unwrap_or(0)
    }

    fn at(&self, start: isize, end: isize, unit: u8) -> bool {
        start < end && start >= 0 && self.char_at(start) == u16::from(unit)
    }

    fn at_two(&self, start: isize, end: isize, first: u8, second: u8) -> bool {
        self.at(start, end, first) && self.at(start + 1, end, second)
    }

    fn scan_unit(&self, start: isize, end: isize, unit: u8) -> isize {
        if self.at(start, end, unit) {
            start + 1
        } else {
            start
        }
    }

    /// `scan(start, end, err, stop)`: `-1` on a character of `error`.
    fn scan_until(&self, start: isize, end: isize, error: &[u8], stop: &[u8]) -> isize {
        let mut position = start;
        while position < end {
            let unit = self.char_at(position);
            let is = |set: &[u8]| set.iter().any(|&member| u16::from(member) == unit);
            if is(error) {
                return -1;
            }
            if is(stop) {
                break;
            }
            position += 1;
        }
        position
    }

    fn scan_to(&self, start: isize, end: isize, stop: &[u8]) -> isize {
        self.scan_until(start, end, &[], stop)
    }

    fn scan_escape(&self, position: isize, end: isize, first: u16) -> Scanned {
        if first == u16::from(b'%') {
            if position + 3 <= end
                && matches_mask(self.char_at(position + 1), L_HEX, H_HEX)
                && matches_mask(self.char_at(position + 2), L_HEX, H_HEX)
            {
                return Ok(position + 3);
            }
            return Err(Invalid);
        }
        if first > 128 && !is_space_char(first) && !is_iso_control(first) {
            return Ok(position + 1);
        }
        Ok(position)
    }

    fn scan(&self, start: isize, end: isize, low_mask: u64, high_mask: u64) -> Scanned {
        let mut position = start;
        while position < end {
            let unit = self.char_at(position);
            if matches_mask(unit, low_mask, high_mask) {
                position += 1;
                continue;
            }
            if low_mask & L_ESCAPED != 0 {
                let next = self.scan_escape(position, end, unit)?;
                if next > position {
                    position = next;
                    continue;
                }
            }
            break;
        }
        Ok(position)
    }

    fn check_chars(&self, start: isize, end: isize, low_mask: u64, high_mask: u64) -> Scanned {
        if self.scan(start, end, low_mask, high_mask)? < end {
            return Err(Invalid);
        }
        Ok(end)
    }

    fn parse(&self, length: isize) -> Result<(), Invalid> {
        let mut position = self.scan_until(0, length, b"/?#", b":");
        if position >= 0 && self.at(position, length, b':') {
            if position == 0 {
                return Err(Invalid);
            }
            self.check_chars(0, 1, L_ALPHA, H_ALPHA)?;
            self.check_chars(1, position, L_SCHEME, H_SCHEME)?;
            position += 1;
            if self.at(position, length, b'/') {
                position = self.parse_hierarchical(position, length)?;
            } else {
                let end = self.scan_to(position, length, b"#");
                if end <= position {
                    return Err(Invalid);
                }
                self.check_chars(position, end, L_URIC, H_URIC)?;
                position = end;
            }
        } else {
            position = self.parse_hierarchical(0, length)?;
        }
        if self.at(position, length, b'#') {
            self.check_chars(position + 1, length, L_URIC, H_URIC)?;
            position = length;
        }
        if position < length {
            return Err(Invalid);
        }
        Ok(())
    }

    fn parse_hierarchical(&self, start: isize, length: isize) -> Scanned {
        let mut position = start;
        if self.at_two(position, length, b'/', b'/') {
            position += 2;
            let end = self.scan_to(position, length, b"/?#");
            if end > position {
                position = self.parse_authority(position, end)?;
            } else if end >= length {
                return Err(Invalid);
            }
        }
        let end = self.scan_to(position, length, b"?#");
        self.check_chars(position, end, L_PATH, H_PATH)?;
        position = end;
        if self.at(position, length, b'?') {
            position += 1;
            let end = self.scan_to(position, length, b"#");
            self.check_chars(position, end, L_URIC, H_URIC)?;
            position = end;
        }
        Ok(position)
    }

    /// `parseAuthority` with `requireServerAuthority = false`. An authority
    /// made only of registry-name characters is accepted whatever the server
    /// parse makes of it (Java keeps it as a registry authority); any other
    /// must parse as a server to its end. The `skipParseException` paths only
    /// arise for a registry-shaped authority, so they never decide here.
    fn parse_authority(&self, start: isize, end: isize) -> Scanned {
        if self.scan(start, end, L_REG_NAME, H_REG_NAME)? == end {
            return Ok(end);
        }
        let server_chars = if self.scan_to(start, end, b"]") > start {
            self.scan(start, end, L_SERVER_PERCENT, H_SERVER_PERCENT)? == end
        } else {
            self.scan(start, end, L_SERVER, H_SERVER)? == end
        };
        if !server_chars || self.parse_server(start, end)? < end {
            return Err(Invalid);
        }
        Ok(end)
    }

    fn parse_server(&self, start: isize, end: isize) -> Scanned {
        let mut position = start;
        let at_sign = self.scan_until(position, end, b"/?#", b"@");
        if at_sign >= position && self.at(at_sign, end, b'@') {
            self.check_chars(position, at_sign, L_USERINFO, H_USERINFO)?;
            position = at_sign + 1;
        }
        if self.at(position, end, b'[') {
            position += 1;
            let close = self.scan_until(position, end, b"/?#", b"]");
            if close > position && self.at(close, end, b']') {
                let percent = self.scan_to(position, close, b"%");
                if percent > position {
                    self.parse_ipv6_reference(position, percent)?;
                    if percent + 1 == close {
                        return Err(Invalid);
                    }
                    self.check_chars(percent + 1, close, L_SCOPE_ID, H_SCOPE_ID)?;
                } else {
                    self.parse_ipv6_reference(position, close)?;
                }
                position = close + 1;
            } else {
                return Err(Invalid);
            }
        } else {
            let mut next = self.parse_ipv4_address(position, end);
            if next <= position {
                next = self.parse_hostname(position, end)?;
            }
            position = next;
        }
        if self.at(position, end, b':') {
            position += 1;
            let port_end = self.scan_to(position, end, b"/");
            if port_end > position {
                self.check_chars(position, port_end, L_DIGIT, H_DIGIT)?;
                self.parse_int(position, port_end)?;
                position = port_end;
            }
        }
        if position < end {
            return Err(Invalid);
        }
        Ok(position)
    }

    /// `Integer.parseInt(input, start, end, 10)` over ASCII digits.
    fn parse_int(&self, start: isize, end: isize) -> Result<i32, Invalid> {
        let mut value: i32 = 0;
        for position in start..end {
            let digit = i32::from(self.char_at(position)) - i32::from(b'0');
            value = value
                .checked_mul(10)
                .and_then(|value| value.checked_add(digit))
                .ok_or(Invalid)?;
        }
        Ok(value)
    }

    fn scan_byte(&self, start: isize, end: isize) -> Scanned {
        let digits_end = self.scan(start, end, L_DIGIT, H_DIGIT)?;
        if digits_end <= start {
            return Ok(digits_end);
        }
        if self.parse_int(start, digits_end)? > 255 {
            return Ok(start);
        }
        Ok(digits_end)
    }

    fn scan_ipv4_address(&self, start: isize, end: isize, strict: bool) -> Scanned {
        let mut position = start;
        let limit = self.scan(position, end, L_DIGIT | L_DOT, H_DIGIT | H_DOT)?;
        if limit <= position || (strict && limit != end) {
            return Ok(-1);
        }
        for step in 0..7 {
            let next = if step % 2 == 0 {
                self.scan_byte(position, limit)?
            } else {
                self.scan_unit(position, limit, b'.')
            };
            if next <= position {
                return Err(Invalid);
            }
            position = next;
        }
        if position < limit {
            return Err(Invalid);
        }
        Ok(position)
    }

    fn take_ipv4_address(&self, start: isize, end: isize) -> Scanned {
        let position = self.scan_ipv4_address(start, end, true)?;
        if position <= start {
            return Err(Invalid);
        }
        Ok(position)
    }

    fn parse_ipv4_address(&self, start: isize, end: isize) -> isize {
        let Ok(mut position) = self.scan_ipv4_address(start, end, false) else {
            return -1;
        };
        if position > start && position < end && self.char_at(position) != u16::from(b':') {
            position = -1;
        }
        position
    }

    fn parse_hostname(&self, start: isize, end: isize) -> Scanned {
        let mut position = start;
        let mut last_label: isize = -1;
        loop {
            let label_end = self.scan(position, end, L_ALPHANUM, H_ALPHANUM)?;
            if label_end <= position {
                break;
            }
            last_label = position;
            position = label_end;
            let dashed_end = self.scan(position, end, L_ALPHANUM | L_DASH, H_ALPHANUM | H_DASH)?;
            if dashed_end > position {
                if self.char_at(dashed_end - 1) == u16::from(b'-') {
                    return Err(Invalid);
                }
                position = dashed_end;
            }
            let dot_end = self.scan_unit(position, end, b'.');
            if dot_end <= position {
                break;
            }
            position = dot_end;
            if position >= end {
                break;
            }
        }
        if position < end && !self.at(position, end, b':') {
            return Err(Invalid);
        }
        if last_label < 0 {
            return Err(Invalid);
        }
        if last_label > start && !matches_mask(self.char_at(last_label), L_ALPHA, H_ALPHA) {
            return Err(Invalid);
        }
        Ok(position)
    }

    fn parse_ipv6_reference(&self, start: isize, end: isize) -> Scanned {
        let mut byte_count = 0;
        let mut position = start;
        let mut compressed_zeros = false;
        let sequence_end = self.scan_hex_sequence(position, end, &mut byte_count)?;
        if sequence_end > position {
            position = sequence_end;
            if self.at_two(position, end, b':', b':') {
                compressed_zeros = true;
                position = self.scan_hex_post(position + 2, end, &mut byte_count)?;
            } else if self.at(position, end, b':') {
                position = self.take_ipv4_address(position + 1, end)?;
                byte_count += 4;
            }
        } else if self.at_two(position, end, b':', b':') {
            compressed_zeros = true;
            position = self.scan_hex_post(position + 2, end, &mut byte_count)?;
        }
        if position < end
            || byte_count > 16
            || (!compressed_zeros && byte_count < 16)
            || (compressed_zeros && byte_count == 16)
        {
            return Err(Invalid);
        }
        Ok(position)
    }

    fn scan_hex_post(&self, start: isize, end: isize, byte_count: &mut u32) -> Scanned {
        if start == end {
            return Ok(start);
        }
        let mut position = start;
        let sequence_end = self.scan_hex_sequence(position, end, byte_count)?;
        if sequence_end > position {
            position = sequence_end;
            if self.at(position, end, b':') {
                position = self.take_ipv4_address(position + 1, end)?;
                *byte_count += 4;
            }
        } else {
            position = self.take_ipv4_address(position, end)?;
            *byte_count += 4;
        }
        Ok(position)
    }

    fn scan_hex_sequence(&self, start: isize, end: isize, byte_count: &mut u32) -> Scanned {
        let mut position = start;
        let mut digits_end = self.scan(position, end, L_HEX, H_HEX)?;
        if digits_end <= position || self.at(digits_end, end, b'.') {
            return Ok(-1);
        }
        if digits_end > position + 4 {
            return Err(Invalid);
        }
        *byte_count += 2;
        position = digits_end;
        while position < end {
            if !self.at(position, end, b':') || self.at(position + 1, end, b':') {
                break;
            }
            position += 1;
            digits_end = self.scan(position, end, L_HEX, H_HEX)?;
            if digits_end <= position {
                return Err(Invalid);
            }
            if self.at(digits_end, end, b'.') {
                position -= 1;
                break;
            }
            if digits_end > position + 4 {
                return Err(Invalid);
            }
            *byte_count += 2;
            position = digits_end;
        }
        Ok(position)
    }
}

#[cfg(test)]
mod tests {
    use super::{is_valid_java_uri, is_valid_java_uri_units};

    /// Verdicts of `new java.net.URI(s)` from a JDK 21; the file's header
    /// records the program and corpus.
    const VERDICTS: &str = include_str!("../../tests/fixtures/java-uri-verdicts.tsv");

    #[test]
    fn acceptance_matches_java_net_uri() {
        let mut checked = 0;
        for line in VERDICTS.lines().filter(|line| !line.starts_with('#')) {
            let (verdict, units) = line.split_once('\t').expect("two columns");
            let units = if units == "-" { "" } else { units };
            let units: Vec<u16> = units
                .split_whitespace()
                .map(|unit| u16::from_str_radix(unit, 16).expect("hexadecimal"))
                .collect();
            assert_eq!(
                is_valid_java_uri_units(&units),
                verdict == "true",
                "{:?}",
                String::from_utf16_lossy(&units)
            );
            checked += 1;
        }
        assert!(checked > 1000, "the corpus is present");
    }

    #[test]
    fn registry_authorities_survive_where_servers_do_not() {
        assert!(is_valid_java_uri("http://example.com:8080/a?b#c"));
        assert!(
            is_valid_java_uri("http://a_b/"),
            "a registry-name authority"
        );
        assert!(!is_valid_java_uri("http://a b/"));
        assert!(!is_valid_java_uri("http://[::1/"));
        assert!(is_valid_java_uri("urn:isbn:0451450523"));
        assert!(!is_valid_java_uri(":no-scheme"));
    }
}
