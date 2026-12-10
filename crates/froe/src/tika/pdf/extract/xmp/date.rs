//! jempbox 1.8.17's `DateConverter.toCalendar(String)`, formatted as
//! Tika's `DateUtils.formatDate(Calendar)` writes it.
//!
//! `toCalendar` strips `D:`, removes every `-`, `:` and `T`, and reads
//! fixed positions (UTF-16 units) with `Integer.parseInt` (any BMP decimal
//! digit) into a lenient `GregorianCalendar` with the zone it reads.
//! `formatDate` then switches the calendar to UTC before its fields are
//! ever computed, so the fields are read as UTC — in the hybrid calendar,
//! Julian before the 1582 cutover — and the zone only matters by whether
//! it parses. Where `parseInt` throws, the stripped text goes to
//! `SimpleDateFormat` with each of jempbox's `POTENTIAL_FORMATS`, lenient,
//! in the image's default locale (`en_US`) and zone (`Etc/UTC`).

use std::sync::OnceLock;

use crate::java::parse_java_i32;
use crate::tika::javatime::calendar::{
    DAY_OF_MONTH, Fields, HOUR_OF_DAY, MINUTE, MONTH, SECOND, YEAR,
};
use crate::tika::javatime::format_iso;
use crate::tika::javatime::simple_date::{self, Element, Parser};
use crate::tika::javatime::zone::{self, Zone};

/// Why there is no date.
#[derive(Debug)]
pub(super) enum Failure {
    /// `toCalendar` threw an `IOException`.
    Io,
}

/// jempbox's `POTENTIAL_FORMATS`.
const POTENTIAL_FORMATS: [&str; 10] = [
    "EEEE, dd MMM yyyy hh:mm:ss a",
    "EEEE, MMM dd, yyyy hh:mm:ss a",
    "yyyy-MM-dd'T'HH:mm:ss'Z'",
    "yyyy-MM-dd'T'HH:mm:ssz",
    "MM/dd/yyyy hh:mm:ss",
    "MM/dd/yyyy",
    "EEEE, MMM dd, yyyy",
    "EEEE MMM dd, yyyy HH:mm:ss",
    "EEEE MMM dd HH:mm:ss z yyyy",
    "EEEE, MMM dd, yyyy 'at' hh:mma",
];

/// The compiled formats.
fn formats() -> &'static [Vec<Element>] {
    static FORMATS: OnceLock<Vec<Vec<Element>>> = OnceLock::new();
    FORMATS.get_or_init(|| {
        POTENTIAL_FORMATS
            .iter()
            .map(|p| simple_date::compile(p))
            .collect()
    })
}

/// The image's default zone.
fn default_zone() -> Zone {
    zone::zone_info("Etc/UTC").unwrap_or_else(|| Zone::Fixed("Etc/UTC".to_owned(), 0))
}

/// `toCalendar(text)` then `DateUtils.formatDate`: `Ok(None)` for no
/// text or blank text.
pub(super) fn to_calendar(text: Option<&str>) -> Result<Option<String>, Failure> {
    let Some(text) = text else {
        return Ok(None);
    };
    if super::super::strings::java_trim(text).is_empty() {
        return Ok(None);
    }
    let units: Vec<u16> = text.encode_utf16().collect();
    let stripped = units
        .strip_prefix(&[u16::from(b'D'), u16::from(b':')][..])
        .unwrap_or(&units);
    let date: Vec<u16> = stripped
        .iter()
        .copied()
        .filter(|&unit| !matches!(unit, 0x2D | 0x3A | 0x54))
        .collect();
    if date.len() < 4 {
        return Err(Failure::Io);
    }
    if let Some(fields) = fields(&date) {
        let mut calendar = Fields::new();
        for (field, value) in [YEAR, MONTH, DAY_OF_MONTH, HOUR_OF_DAY, MINUTE, SECOND]
            .into_iter()
            .zip(fields)
        {
            calendar.set(field, value);
        }
        let utc = Zone::Fixed("UTC".to_owned(), 0);
        let time = calendar.compute_time(&utc, true).ok_or(Failure::Io)?;
        return Ok(Some(format_iso(time)));
    }
    // The `NumberFormatException` path. Its `:` check never holds: the
    // text has no `:` left.
    for elements in formats() {
        let parser = Parser {
            elements,
            lenient: true,
            century: simple_date::century_start(simple_date::now()),
            default_zone: "Etc/UTC",
        };
        if let Some(parsed) = parser.parse(&date, 0, default_zone()) {
            return Ok(Some(format_iso(parsed.time)));
        }
    }
    Err(Failure::Io)
}

/// The calendar fields `[year, month - 1, day, hour, minute, second]`, or
/// `None` where a `parseInt` — of a field or of the zone — throws.
fn fields(date: &[u16]) -> Option<[i32; 6]> {
    let length = date.len();
    let field = |start: usize, default: i32| -> Option<i32> {
        if length >= start + 2 {
            parse_java_i32(&date[start..start + 2])
        } else {
            Some(default)
        }
    };
    let year = parse_java_i32(&date[0..4])?;
    let month = field(4, 1)?;
    let day = field(6, 1)?;
    let hour = field(8, 0)?;
    let minute = field(10, 0)?;
    let second = field(12, 0)?;
    if length >= 15 {
        let sign = date[14];
        if sign != u16::from(b'Z') {
            let plus = sign == u16::from(b'+');
            if length >= 17 {
                if plus {
                    parse_java_i32(&date[15..17])?;
                } else {
                    parse_java_i32(&date[14..16])?;
                }
            }
            if plus {
                if length >= 19 {
                    parse_java_i32(&date[17..19])?;
                }
            } else if length >= 18 {
                parse_java_i32(&date[16..18])?;
            }
        }
    }
    Some([year, month.wrapping_sub(1), day, hour, minute, second])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The image's `toCalendar` over crafted strings, written as
    /// `XmpDates.java` and `PdfDates.java` write them (`BC` marks an era
    /// `formatDate` does not show).
    #[test]
    fn dates_follow_the_images_jempbox() {
        let mut checked = 0;
        for (directory, name) in [("pdf-xmp", "dates.txt"), ("pdf-gaps", "jempbox-dates.txt")] {
            let table = crate::tika::test_fixtures::text(directory, name);
            for line in table.lines() {
                let (key, expected) = line.split_once('\t').unwrap();
                let units: Vec<u16> = if key == "-" {
                    Vec::new()
                } else {
                    (0..key.len())
                        .step_by(4)
                        .map(|index| u16::from_str_radix(&key[index..index + 4], 16).unwrap())
                        .collect()
                };
                let input = String::from_utf16(&units).unwrap();
                let found = match to_calendar(Some(&input)) {
                    Ok(Some(date)) => date,
                    Ok(None) => "NULL".to_owned(),
                    Err(Failure::Io) => "IO".to_owned(),
                };
                assert_eq!(found, expected.trim_start_matches("BC "), "{input:?}");
                checked += 1;
            }
        }
        assert!(checked > 120, "{checked}");
    }
}
