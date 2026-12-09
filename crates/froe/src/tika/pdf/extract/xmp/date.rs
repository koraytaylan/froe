//! jempbox 1.8.17's `DateConverter.toCalendar(String)`, formatted as
//! Tika's `DateUtils.formatDate(Calendar)` writes it.
//!
//! `toCalendar` strips `D:`, removes every `-`, `:` and `T`, and reads
//! fixed positions with `Integer.parseInt` into a lenient
//! `GregorianCalendar` with the zone it reads. `formatDate` then switches
//! the calendar to UTC before its fields are ever computed, so the fields
//! are read as UTC and the zone only matters by whether it parses. Where
//! `parseInt` throws, the stripped text goes to `SimpleDateFormat`
//! ([`super::simple_date`]).

use super::simple_date;
use crate::tika::pdf::cos::PdfError;

/// Why there is no date.
#[derive(Debug)]
pub(super) enum Failure {
    /// `toCalendar` threw an `IOException`.
    Io,
    /// A path the port does not follow.
    Unsupported(PdfError),
}

/// `Integer.parseInt(text)` over ASCII text: an optional sign, then at
/// least one digit, within `int`.
fn parse_int(text: &str) -> Option<i64> {
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let value: i64 = text.strip_prefix('+').unwrap_or(text).parse().ok()?;
    i32::try_from(value).ok().map(i64::from)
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
    if !text.is_ascii() {
        return Err(Failure::Unsupported(PdfError::Unsupported(
            "jempbox DateConverter of a non-ASCII date".to_owned(),
        )));
    }
    let stripped = text.strip_prefix("D:").unwrap_or(text);
    let date: String = stripped
        .chars()
        .filter(|character| !matches!(character, '-' | ':' | 'T'))
        .collect();
    if date.len() < 4 {
        return Err(Failure::Io);
    }
    let fields = match fields(&date) {
        Some(fields) => fields,
        // The `NumberFormatException` path: `SimpleDateFormat` patterns,
        // then "Error converting date".
        None => simple_date::parse(&date)
            .map_err(Failure::Unsupported)?
            .ok_or(Failure::Io)?,
    };
    format(fields).map(Some)
}

/// The calendar fields `[year, month, day, hour, minute, second]` (the
/// month from 1), or `None` where a `parseInt` — of a field or of the
/// zone — throws.
fn fields(date: &str) -> Option<[i64; 6]> {
    let length = date.len();
    let field = |start: usize, default: i64| -> Option<i64> {
        if length >= start + 2 {
            parse_int(&date[start..start + 2])
        } else {
            Some(default)
        }
    };
    let year = parse_int(&date[0..4])?;
    let month = field(4, 1)?;
    let day = field(6, 1)?;
    let hour = field(8, 0)?;
    let minute = field(10, 0)?;
    let second = field(12, 0)?;
    if length >= 15 {
        let sign = date.as_bytes()[14];
        if sign != b'Z' {
            if length >= 17 {
                if sign == b'+' {
                    parse_int(&date[15..17])?;
                } else {
                    parse_int(&date[14..16])?;
                }
            }
            if sign == b'+' {
                if length >= 19 {
                    parse_int(&date[17..19])?;
                }
            } else if length >= 18 {
                parse_int(&date[16..18])?;
            }
        }
    }
    Some([year, month, day, hour, minute, second])
}

/// A lenient calendar's fields, read in UTC, as `yyyy-MM-ddTHH:mm:ssZ`.
pub(super) fn format(fields: [i64; 6]) -> Result<String, Failure> {
    let [year, month, day, hour, minute, second] = fields;
    // `set(year, month - 1, …)`: a lenient month carries into the year.
    let zero_based = month - 1;
    let year = year + zero_based.div_euclid(12);
    let month = zero_based.rem_euclid(12) + 1;
    let days = days_from_civil(year, month, 1) + day - 1;
    let seconds = days * 86_400 + hour * 3600 + minute * 60 + second;
    let (days, seconds) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    let (year, month, day) = civil_from_days(days);
    // Before the Gregorian cutover the calendar is Julian; the port keeps
    // to dates that stay in the Gregorian years.
    if !(1583..=9999).contains(&year) {
        return Err(Failure::Unsupported(PdfError::Unsupported(
            "a jempbox date outside the Gregorian years 1583 to 9999".to_owned(),
        )));
    }
    Ok(format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    ))
}

/// Days from 1970-01-01 to a proleptic Gregorian date.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month_index = (month + 9) % 12;
    let day_of_year = (153 * month_index + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// The proleptic Gregorian date `days` after 1970-01-01.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `pdf-xmp/dates.txt`: the image's `toCalendar` over crafted strings.
    #[test]
    fn dates_follow_the_images_jempbox() {
        let table = crate::tika::test_fixtures::text("pdf-xmp", "dates.txt");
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
            let found = match to_calendar(Some(&input)) {
                Ok(Some(date)) => date,
                Ok(None) => "NULL".to_owned(),
                Err(Failure::Io) => "IO".to_owned(),
                Err(Failure::Unsupported(_)) => {
                    // Only dates outside the Gregorian years are refused.
                    let year: i64 = expected
                        .trim_start_matches("BC ")
                        .get(..4)
                        .and_then(|year| year.parse().ok())
                        .unwrap_or_else(|| panic!("{input:?}: refused, image {expected}"));
                    assert!(
                        expected.starts_with("BC") || !(1583..=9999).contains(&year),
                        "{input:?}: refused, image {expected}"
                    );
                    continue;
                }
            };
            assert_eq!(found, expected, "{input:?}");
            checked += 1;
        }
        assert!(checked > 50, "{checked}");
    }
}
