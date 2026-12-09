//! Jackrabbit's `ISO8601`, which Oak parses every date through.
//!
//! `docs/analysis/lucene-oak-analysis.md` §0.4 pins the artifact and §8.4
//! states the rules, all six of which are here. Two callers share it: the
//! Lucene document maker, whose `DATE` fields are the epoch millisecond of
//! the parse, and the version-storage planner, which ages a version
//! history by the `jcr:created` of its newest version.
//!
//! It is not the ISO 8601 a reasonable reader would write, and the ways it
//! differs are the point of reproducing it rather than parsing dates some
//! other way: the fraction is mandatory and exactly three digits, the
//! time-zone designator is whatever Java's `TimeZone.getTimeZone` accepts
//! *and answers to by the same name*, the fields go through
//! `Integer.parseInt` and so take every BMP decimal digit, and the
//! calendar is the historical one, with ten days missing in October 1582.

use super::parse_java_i32;

/// Days from the epoch to 1582-10-15, `GregorianCalendar`'s default
/// cutover: -12,219,292,800,000 milliseconds.
const CUTOVER_DAYS: i64 = -141_427;

/// Milliseconds since the Unix epoch of a date in the one form Jackrabbit
/// accepts: `±YYYY-MM-DDThh:mm:ss.SSSTZD`. `None` for anything else,
/// which is `ISO8601.parse` returning `null`.
pub(crate) fn parse_epoch_milliseconds(text: &str) -> Option<i64> {
    parse_with_offset(text).map(|(milliseconds, _)| milliseconds)
}

/// [`parse_epoch_milliseconds`], also returning the designator's offset
/// from UTC in minutes — the zone of the `Calendar` `ISO8601.parse`
/// returns, which `ISO8601.format` of that calendar writes back.
pub(crate) fn parse_with_offset(text: &str) -> Option<(i64, i32)> {
    // Java indexes a `String` by UTF-16 code unit, and an astral character
    // would shift every field that follows it by one.
    let units: Vec<u16> = text.encode_utf16().collect();
    let (negative_era, mut at) = match units.first().copied() {
        Some(unit) if unit == u16::from(b'-') => (true, 1),
        Some(unit) if unit == u16::from(b'+') => (false, 1),
        _ => (false, 0),
    };
    let year = field(&units, at, 4)?;
    at += 4;
    at = delimiter(&units, at, b'-')?;
    let month = field(&units, at, 2)?;
    at += 2;
    at = delimiter(&units, at, b'-')?;
    let day = field(&units, at, 2)?;
    at += 2;
    at = delimiter(&units, at, b'T')?;
    let hour = field(&units, at, 2)?;
    at += 2;
    at = delimiter(&units, at, b':')?;
    let minute = field(&units, at, 2)?;
    at += 2;
    at = delimiter(&units, at, b':')?;
    let second = field(&units, at, 2)?;
    at += 2;
    at = delimiter(&units, at, b'.')?;
    let millisecond = field(&units, at, 3)?;
    at += 3;
    let offset_minutes = zone_offset_minutes(units.get(at..)?)?;

    // The era comes from the leading sign, and from a year of `0000`:
    // either sets the era to BC with the year one higher, so the
    // astronomical year is the negation of the digits.
    let (calendar_year, astronomical_year) = if negative_era || year == 0 {
        (year + 1, -year)
    } else {
        (year, year)
    };
    if calendar_year < 1 || !(-9999..=9999).contains(&astronomical_year) {
        return None;
    }
    if !(1..=12).contains(&month)
        || day < 1
        || !(0..=23).contains(&hour)
        || !(0..=59).contains(&minute)
        || !(0..=59).contains(&second)
        || !(0..=999).contains(&millisecond)
    {
        return None;
    }
    let days = days_since_epoch(
        i64::from(astronomical_year),
        i64::from(month),
        i64::from(day),
    )?;
    let seconds =
        days * 86_400 + i64::from(hour) * 3_600 + i64::from(minute) * 60 + i64::from(second)
            - i64::from(offset_minutes) * 60;
    Some((seconds * 1_000 + i64::from(millisecond), offset_minutes))
}

/// `ISO8601.format(calendar)` of a `GregorianCalendar` set to `milliseconds`
/// in a zone `offset_minutes` east of UTC: `YYYY-MM-DDThh:mm:ss.SSS` from
/// the calendar's fields (the year astronomical, so BC years are zero or
/// negative and printed with a `-`), then `Z` or `±hh:mm`. `None` where
/// Jackrabbit throws: a year outside ±9999.
pub(crate) fn format_iso8601(milliseconds: i64, offset_minutes: i32) -> Option<String> {
    use std::fmt::Write as _;
    let local = milliseconds.checked_add(i64::from(offset_minutes) * 60_000)?;
    let days = local.div_euclid(86_400_000);
    let within_day = local.rem_euclid(86_400_000);
    let (year, month, day) = civil_date(days);
    if !(-9999..=9999).contains(&year) {
        return None;
    }
    let mut text = String::with_capacity(29);
    if year < 0 {
        text.push('-');
    }
    let hour = within_day / 3_600_000;
    let minute = within_day / 60_000 % 60;
    let second = within_day / 1_000 % 60;
    let millisecond = within_day % 1_000;
    let _ = write!(
        text,
        "{:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millisecond:03}",
        year.abs()
    );
    if offset_minutes == 0 {
        text.push('Z');
    } else {
        let magnitude = offset_minutes.unsigned_abs();
        text.push(if offset_minutes < 0 { '-' } else { '+' });
        let _ = write!(text, "{:02}:{:02}", magnitude / 60, magnitude % 60);
    }
    Some(text)
}

/// The astronomical year, month and day of a day number, in the calendar
/// `GregorianCalendar` uses for it: Gregorian from the cutover, Julian
/// before.
fn civil_date(days: i64) -> (i64, i64, i64) {
    let gregorian = days >= CUTOVER_DAYS;
    // Shift into positive Julian day numbers by whole Julian four-year
    // cycles, which move the year by exactly four each.
    let cycles = if gregorian { 0 } else { 10_000 };
    let julian_day = days + 2_440_588 + cycles * 1_461;
    let mut f = julian_day + 1_401;
    if gregorian {
        f += (4 * julian_day + 274_277) / 146_097 * 3 / 4 - 38;
    }
    let e = 4 * f + 3;
    let g = e % 1_461 / 4;
    let h = 5 * g + 2;
    let day = h % 153 / 5 + 1;
    let month = (h / 153 + 2) % 12 + 1;
    let year = e / 1_461 - 4_716 + (14 - month) / 12 - cycles * 4;
    (year, month, day)
}

/// One fixed-width field, through `Integer.parseInt`: every BMP decimal
/// digit, and an out-of-bounds slice is the `IndexOutOfBoundsException`
/// the parser catches.
fn field(units: &[u16], at: usize, width: usize) -> Option<i32> {
    parse_java_i32(units.get(at..at + width)?)
}

/// One literal delimiter, and where it leaves the cursor.
fn delimiter(units: &[u16], at: usize, expected: u8) -> Option<usize> {
    (*units.get(at)? == u16::from(expected)).then_some(at + 1)
}

/// The time-zone designator, which is the whole of the rest of the string.
///
/// `Z`, `+00:00` and `-00:00` come from the parser's own map; everything
/// else is `TimeZone.getTimeZone("GMT" + designator)` and is accepted only
/// if the zone answers to that same name. An **empty** designator is
/// therefore UTC, because `getTimeZone("GMT")` answers to `GMT`, and so is
/// `0`, `GMT0` being a zone of its own in the database — while `+0`, `+00`
/// and `+0100` are all refused, Java normalizing each to something else.
fn zone_offset_minutes(designator: &[u16]) -> Option<i32> {
    let text = String::from_utf16(designator).ok()?;
    if matches!(text.as_str(), "" | "Z" | "0") {
        return Some(0);
    }
    // A custom zone is `GMT±hh:mm` and nothing else: Java's own parser
    // takes ASCII digits alone, and a one-digit hour or a missing colon
    // comes back normalized under a different name.
    let bytes = text.as_bytes();
    if bytes.len() != 6 || bytes[3] != b':' {
        return None;
    }
    let sign = match bytes[0] {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let digit = |at: usize| -> Option<i32> {
        bytes[at]
            .is_ascii_digit()
            .then(|| i32::from(bytes[at] - b'0'))
    };
    let hours = digit(1)? * 10 + digit(2)?;
    let minutes = digit(4)? * 10 + digit(5)?;
    if hours > 23 || minutes > 59 {
        return None;
    }
    Some(sign * (hours * 60 + minutes))
}

/// Days since the epoch, in the calendar `GregorianCalendar` would have
/// used, or `None` for a date that does not exist in it.
///
/// Three ways a date fails: a day past the end of its month, in whichever
/// calendar applies; one of the ten days the cutover swallowed; or a month
/// outside 1 to 12, which the caller has already refused.
fn days_since_epoch(year: i64, month: i64, day: i64) -> Option<i64> {
    let gregorian = day_number(year, month, day, true);
    if gregorian >= CUTOVER_DAYS {
        return (day <= days_in_month(year, month, true)).then_some(gregorian);
    }
    let julian = day_number(year, month, day, false);
    if julian >= CUTOVER_DAYS {
        // 1582-10-05 through 1582-10-14 read back as a different day, which
        // is what the non-lenient calendar throws on.
        return None;
    }
    (day <= days_in_month(year, month, false)).then_some(julian)
}

/// The day number of a civil date, from the Julian day number, in either
/// calendar.
fn day_number(year: i64, month: i64, day: i64, gregorian: bool) -> i64 {
    let leap_shift = (14 - month).div_euclid(12);
    let shifted_year = year + 4800 - leap_shift;
    let shifted_month = month + 12 * leap_shift - 3;
    let base = day
        + (153 * shifted_month + 2).div_euclid(5)
        + 365 * shifted_year
        + shifted_year.div_euclid(4);
    let julian_day = if gregorian {
        base - shifted_year.div_euclid(100) + shifted_year.div_euclid(400) - 32_045
    } else {
        base - 32_083
    };
    // The Julian day number of 1970-01-01.
    julian_day - 2_440_588
}

/// How many days a month has, under either calendar's leap rule.
fn days_in_month(year: i64, month: i64, gregorian: bool) -> i64 {
    const LENGTHS: [i64; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    if month == 2 && is_leap_year(year, gregorian) {
        return 29;
    }
    LENGTHS[(month - 1) as usize]
}

/// The Julian rule is every fourth year, including the negative ones; the
/// Gregorian rule drops three of every four centuries.
fn is_leap_year(year: i64, gregorian: bool) -> bool {
    if year.rem_euclid(4) != 0 {
        return false;
    }
    !gregorian || year.rem_euclid(100) != 0 || year.rem_euclid(400) == 0
}

#[cfg(test)]
mod tests {
    use super::{format_iso8601, parse_with_offset};

    #[test]
    fn format_writes_the_calendar_fields_and_the_zone_designator() {
        assert_eq!(
            format_iso8601(0, 0).as_deref(),
            Some("1970-01-01T00:00:00.000Z")
        );
        assert_eq!(
            format_iso8601(1_700_000_000_123, 180).as_deref(),
            Some("2023-11-15T01:13:20.123+03:00")
        );
        assert_eq!(
            format_iso8601(1_700_000_000_123, -330).as_deref(),
            Some("2023-11-14T16:43:20.123-05:30")
        );
        // The last Julian millisecond before the cutover.
        assert_eq!(
            format_iso8601(-12_219_292_800_001, 0).as_deref(),
            Some("1582-10-04T23:59:59.999Z")
        );
        assert_eq!(format_iso8601(i64::MAX / 2, 0), None);
    }

    #[test]
    fn format_is_the_inverse_of_parse_across_both_calendars_and_eras() {
        for text in [
            "2024-02-29T23:59:59.999Z",
            "1582-10-15T00:00:00.000Z",
            "1582-10-04T12:00:00.000+01:00",
            "0001-01-01T00:00:00.000Z",
            "0000-12-31T23:59:59.999Z",
            "-0001-03-01T00:00:00.000Z",
            "-9999-01-01T00:00:00.000-12:00",
            "9999-12-31T23:59:59.999+14:00",
            "1900-02-28T08:30:00.250-08:00",
        ] {
            let (milliseconds, offset) = parse_with_offset(text).unwrap();
            assert_eq!(
                format_iso8601(milliseconds, offset).as_deref(),
                Some(text),
                "{text}"
            );
        }
        for milliseconds in
            (-300_000_000_000_000_i64..250_000_000_000_000).step_by(7_777_777_777_777)
        {
            let text = format_iso8601(milliseconds, 0).unwrap();
            assert_eq!(parse_with_offset(&text), Some((milliseconds, 0)), "{text}");
        }
    }
}
