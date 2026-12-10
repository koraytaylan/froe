//! `PDFBox` 2.0.35's `DateConverter.toCalendar(String)`, and how Tika
//! writes the calendar: `DateUtils.formatDate` (UTC) for the document
//! information, `SimpleDateFormat("yyyy-MM-dd'T'HH:mm:ssZ")` in the
//! calendar's own zone for a signature.
//!
//! `toCalendar` skips spaces and `D:`, then keeps the longer of two
//! parses that reach the end of the text or a zone: `parseBigEndianDate`
//! (`yyyy[MM[dd[HH[mm[ss[.fff]]]]]]` with optional separators, into a
//! calendar that is not lenient) and the first of `SimpleDateFormat`'s
//! digit-start or alpha-start patterns (`Locale.ENGLISH`, not lenient).
//! `parseTZoffset` then reads `Z`, `GMT`, `UTC`, `±hh['][mm][']`
//! (restrained to ±14 hours), or the rest of the text as a
//! `TimeZone.getTimeZone` ID, and moves the calendar into that zone
//! keeping its wall time (`adjustTimeZoneNicely`). Two-digit years resolve
//! against the current time less 80 years, as the image's do.

use crate::java::java_decimal_digit;
use crate::tika::javatime::calendar::{
    DAY_OF_MONTH, DST_OFFSET, Fields, HOUR_OF_DAY, MILLISECOND, MINUTE, MONTH, SECOND, YEAR,
    ZONE_OFFSET, compute_fields,
};
use crate::tika::javatime::format_iso;
use crate::tika::javatime::simple_date::{self, Element, Parser};
use crate::tika::javatime::zone::{self, Zone};
use std::sync::OnceLock;

/// Milliseconds in an hour.
const HOUR_MILLIS: i64 = 3_600_000;
/// Half a day in milliseconds.
const HALF_DAY: i64 = 12 * HOUR_MILLIS;
/// A day in milliseconds.
const DAY: i64 = 2 * HALF_DAY;

/// `ALPHA_START_FORMATS`.
const ALPHA_START_FORMATS: [&str; 7] = [
    "EEEE, dd MMM yy hh:mm:ss a",
    "EEEE, MMM dd, yy hh:mm:ss a",
    "EEEE, MMM dd, yy 'at' hh:mma",
    "EEEE, MMM dd, yy",
    "EEEE MMM dd, yy HH:mm:ss",
    "EEEE MMM dd HH:mm:ss z yy",
    "EEEE MMM dd HH:mm:ss yy",
];
/// `DIGIT_START_FORMATS`.
const DIGIT_START_FORMATS: [&str; 8] = [
    "dd MMM yy HH:mm:ss",
    "dd MMM yy HH:mm",
    "yyyy MMM d",
    "yyyymmddhh:mm:ss",
    "H:m M/d/yy",
    "M/d/yy HH:mm:ss",
    "M/d/yy HH:mm",
    "M/d/yy",
];

/// Compiled patterns.
type Patterns = Vec<Vec<Element>>;

/// The compiled patterns, alpha-start then digit-start.
fn compiled() -> &'static (Patterns, Patterns) {
    static PATTERNS: OnceLock<(Patterns, Patterns)> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        (
            ALPHA_START_FORMATS
                .iter()
                .map(|p| simple_date::compile(p))
                .collect(),
            DIGIT_START_FORMATS
                .iter()
                .map(|p| simple_date::compile(p))
                .collect(),
        )
    })
}

/// A parsed calendar: its time and zone.
struct Calendar {
    /// The time in milliseconds.
    time: i64,
    /// `getTimeZone()`.
    zone: Zone,
}

/// `newGreg()`'s zone, `SimpleTimeZone(0, "UTC")`.
fn utc() -> Zone {
    Zone::Fixed("UTC".to_owned(), 0)
}

/// `DateConverter.toCalendar(text)` formatted as `DateUtils.formatDate`
/// writes it (`yyyy-MM-ddTHH:mm:ssZ` in UTC); `None` where `PDFBox`
/// answers `null`.
pub(super) fn parse_date(text: &str) -> Option<String> {
    to_calendar(text).map(|calendar| format_iso(calendar.time))
}

/// `PDSignature.getSignDate()` formatted by Tika's
/// `SimpleDateFormat("yyyy-MM-dd'T'HH:mm:ssZ", Locale.ROOT)` in the
/// calendar's own time zone.
pub(super) fn signature_date(text: &str) -> Option<String> {
    to_calendar(text).map(|calendar| {
        let fields = compute_fields(calendar.time, &calendar.zone, None, None).values;
        let offset = (fields[ZONE_OFFSET] + fields[DST_OFFSET]) / 60_000;
        let sign = if offset < 0 { '-' } else { '+' };
        let offset = offset.abs();
        format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}{sign}{:04}",
            fields[YEAR],
            fields[MONTH] + 1,
            fields[DAY_OF_MONTH],
            fields[HOUR_OF_DAY],
            fields[MINUTE],
            fields[SECOND],
            (offset / 60) * 100 + offset % 60
        )
    })
}

/// `String.trim()`'s emptiness.
fn blank(text: &[u16]) -> bool {
    text.iter().all(|&unit| unit <= 0x20)
}

/// `toCalendar(String)`.
fn to_calendar(text: &str) -> Option<Calendar> {
    let text: Vec<u16> = text.encode_utf16().collect();
    if blank(&text) {
        return None;
    }
    let mut position = 0;
    skip_optionals(&text, &mut position, " ");
    skip_string(&text, "D:", &mut position);
    let (calendar, end) = parse_from(&text, position)?;
    (end == text.len()).then_some(calendar)
}

/// `skipOptionals`: skips characters of `optionals`, answering the last
/// one that is not a space (or a space).
fn skip_optionals(text: &[u16], position: &mut usize, optionals: &str) -> u16 {
    let mut last = u16::from(b' ');
    while let Some(&unit) = text.get(*position) {
        if !optionals.encode_utf16().any(|optional| optional == unit) {
            break;
        }
        if unit != u16::from(b' ') {
            last = unit;
        }
        *position += 1;
    }
    last
}

/// `skipString`.
fn skip_string(text: &[u16], victim: &str, position: &mut usize) -> bool {
    let victim: Vec<u16> = victim.encode_utf16().collect();
    if text.get(*position..*position + victim.len()) == Some(&victim[..]) {
        *position += victim.len();
        return true;
    }
    false
}

/// `parseTimeField`: up to `length` ASCII digits, or `remedy` when there
/// are none.
fn parse_time_field(text: &[u16], position: &mut usize, length: usize, remedy: i32) -> i32 {
    let start = *position;
    let limit = start + length.min(text.len().saturating_sub(start));
    let mut value: i32 = 0;
    let mut index = start;
    while index < limit {
        let digit = i32::from(text[index]) - i32::from(b'0');
        if !(0..=9).contains(&digit) {
            break;
        }
        value = value.wrapping_mul(10).wrapping_add(digit);
        index += 1;
    }
    if index == start {
        return remedy;
    }
    *position = index;
    value
}

/// `parseDate(text, where)`: the calendar and where it ended.
fn parse_from(text: &[u16], start: usize) -> Option<(Calendar, usize)> {
    let trimmed: Vec<u16> = {
        let first = text.iter().position(|&unit| unit > 0x20)?;
        let last = text.iter().rposition(|&unit| unit > 0x20)?;
        text[first..=last].to_vec()
    };
    if trimmed == [u16::from(b'D'), u16::from(b':')] {
        return None;
    }
    let mut longest: Option<(Calendar, usize)> = None;
    let mut position = start;
    skip_optionals(text, &mut position, " ");
    let start_position = position;
    if let Some(mut calendar) = parse_big_endian_date(text, &mut position)
        && (position == text.len() || parse_tz_offset(text, &mut calendar, &mut position))
    {
        if position == text.len() {
            return Some((calendar, position));
        }
        longest = Some((calendar, position));
    }
    position = start_position;
    let (alpha, digit) = compiled();
    let formats = if text
        .get(start_position)
        .copied()
        .and_then(java_decimal_digit)
        .is_some()
    {
        digit
    } else {
        alpha
    };
    if let Some(mut calendar) = parse_simple_date(text, formats, &mut position)
        && (position == text.len() || parse_tz_offset(text, &mut calendar, &mut position))
    {
        if position == text.len() {
            return Some((calendar, position));
        }
        if longest
            .as_ref()
            .is_none_or(|(_, length)| position > *length)
        {
            longest = Some((calendar, position));
        }
    }
    // Without a longest date `parseDate` leaves the position where it was,
    // which `toCalendar` then finds short of the end.
    longest
}

/// `parseBigEndianDate`.
fn parse_big_endian_date(text: &[u16], position: &mut usize) -> Option<Calendar> {
    let start = *position;
    let mut at = start;
    let year = parse_time_field(text, &mut at, 4, 0);
    if at != start + 4 {
        return None;
    }
    skip_optionals(text, &mut at, "/- ");
    let month = parse_time_field(text, &mut at, 2, 1) - 1;
    skip_optionals(text, &mut at, "/- ");
    let day = parse_time_field(text, &mut at, 2, 1);
    skip_optionals(text, &mut at, " T");
    let hour = parse_time_field(text, &mut at, 2, 0);
    skip_optionals(text, &mut at, ": ");
    let minute = parse_time_field(text, &mut at, 2, 0);
    skip_optionals(text, &mut at, ": ");
    let second = parse_time_field(text, &mut at, 2, 0);
    if skip_optionals(text, &mut at, ".") == u16::from(b'.') {
        parse_time_field(text, &mut at, 19, 0);
    }
    let mut fields = Fields::new();
    fields.set(MILLISECOND, 0);
    for (field, value) in [
        (YEAR, year),
        (MONTH, month),
        (DAY_OF_MONTH, day),
        (HOUR_OF_DAY, hour),
        (MINUTE, minute),
        (SECOND, second),
    ] {
        fields.set(field, value);
    }
    let zone = utc();
    let time = fields.compute_time(&zone, false)?;
    *position = at;
    skip_optionals(text, position, " ");
    Some(Calendar { time, zone })
}

/// `parseSimpleDate`: the first pattern that parses, each in a fresh
/// calendar.
fn parse_simple_date(
    text: &[u16],
    formats: &[Vec<Element>],
    position: &mut usize,
) -> Option<Calendar> {
    let century = simple_date::century_start(simple_date::now());
    for elements in formats {
        let parser = Parser {
            elements,
            lenient: false,
            century,
            default_zone: "Etc/UTC",
        };
        if let Some(parsed) = parser.parse(text, *position, utc()) {
            *position = parsed.end;
            skip_optionals(text, position, " ");
            return Some(Calendar {
                time: parsed.time,
                zone: parsed.zone,
            });
        }
    }
    None
}

/// `restrainTZoffset`.
fn restrain_offset(proposed: i64) -> i64 {
    if (-14 * HOUR_MILLIS..=14 * HOUR_MILLIS).contains(&proposed) {
        return proposed;
    }
    let proposed = ((proposed + HALF_DAY) % DAY + DAY) % DAY;
    if proposed == 0 {
        return HALF_DAY;
    }
    (proposed - HALF_DAY) % HALF_DAY
}

/// `parseTZoffset`: whether a zone was read; the calendar moves into it.
fn parse_tz_offset(text: &[u16], calendar: &mut Calendar, position: &mut usize) -> bool {
    let initial = *position;
    let mut at = initial;
    let mut sign = skip_optionals(text, &mut at, "Z+- ");
    let had_gmt = sign == u16::from(b'Z')
        || skip_string(text, "GMT", &mut at)
        || skip_string(text, "UTC", &mut at);
    if had_gmt {
        sign = skip_optionals(text, &mut at, "+- ");
    }
    let hours = parse_time_field(text, &mut at, 2, -999);
    skip_optionals(text, &mut at, "': ");
    let minutes = parse_time_field(text, &mut at, 2, 0);
    skip_optionals(text, &mut at, "' ");
    let zone = if hours != -999 {
        let hour_sign = if sign == u16::from(b'-') { -1 } else { 1 };
        let offset = restrain_offset(
            hour_sign * (i64::from(hours) * HOUR_MILLIS + i64::from(minutes) * 60_000),
        );
        Zone::Fixed("offset".to_owned(), i32::try_from(offset).unwrap_or(0))
    } else if !had_gmt {
        let rest = &text[initial..];
        let first = rest.iter().position(|&unit| unit > 0x20);
        let id = match first {
            Some(first) => {
                let last = rest.iter().rposition(|&unit| unit > 0x20).unwrap_or(first);
                String::from_utf16_lossy(&rest[first..=last])
            }
            None => String::new(),
        };
        let zone = zone::time_zone(&id);
        if zone.id() == "GMT" {
            return false;
        }
        at = text.len();
        zone
    } else {
        Zone::Fixed("GMT".to_owned(), 0)
    };
    // `adjustTimeZoneNicely`: the offset in whole minutes, subtracted.
    let fields = compute_fields(calendar.time, &zone, None, None).values;
    let offset = (fields[ZONE_OFFSET] + fields[DST_OFFSET]) / 60_000;
    calendar.time -= i64::from(offset) * 60_000;
    calendar.zone = zone;
    *position = at;
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `pdf-gaps/pdfbox-dates.txt`: the image's `toCalendar` over crafted
    /// strings, as `formatDate` and as a signature date.
    #[test]
    fn dates_follow_the_images_pdfbox() {
        let table = crate::tika::test_fixtures::text("pdf-gaps", "pdfbox-dates.txt");
        let mut checked = 0;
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
            let found = match (parse_date(&input), signature_date(&input)) {
                (Some(date), Some(signed)) => format!("{date}\t{signed}"),
                _ => "NULL".to_owned(),
            };
            assert_eq!(found, expected, "{input:?}");
            checked += 1;
        }
        assert!(checked > 400, "{checked}");
    }
}
