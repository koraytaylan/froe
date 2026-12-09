//! `PDFBox`'s `DateConverter.toCalendar(String)` for the canonical PDF date
//! form, and Tika's `DateUtils.formatDate` of the result.
//!
//! `toCalendar` tries a big-endian parse, then a list of `SimpleDateFormat`
//! patterns, and accepts whatever consumes the whole text. The port takes
//! the strings whose big-endian parse is certain to succeed —
//! `D:YYYYMMDDHHmmSS` with valid fields, then nothing, `Z`, or a `+HH'mm'`
//! offset Java keeps as it is — answers `None` for blank text, and refuses
//! every other string: whether those parse depends on paths not ported.

use crate::tika::pdf::cos::{PdfError, PdfResult};

/// `DateConverter.toCalendar(text)` formatted as `DateUtils.formatDate`
/// writes it (`yyyy-MM-ddTHH:mm:ssZ` in UTC); `None` where `PDFBox`
/// answers `null`.
pub(super) fn parse_date(text: &str) -> PdfResult<Option<String>> {
    if super::strings::java_trim(text).is_empty() {
        return Ok(None);
    }
    canonical(text).map(Some).ok_or_else(|| {
        PdfError::Unsupported(format!(
            "DateConverter.toCalendar of a non-canonical date {text:?}"
        ))
    })
}

/// `PDSignature.getSignDate()` formatted by Tika's
/// `SimpleDateFormat("yyyy-MM-dd'T'HH:mm:ssZ")` in the calendar's own time
/// zone: the fields as written and the offset as `+HHmm`.
pub(super) fn signature_date(text: &str) -> PdfResult<Option<String>> {
    if super::strings::java_trim(text).is_empty() {
        return Ok(None);
    }
    let Some(([year, month, day, hour, minute, second], offset_minutes)) = parts(text) else {
        return Err(PdfError::Unsupported(format!(
            "DateConverter.toCalendar of a non-canonical date {text:?}"
        )));
    };
    let sign = if offset_minutes < 0 { '-' } else { '+' };
    let magnitude = offset_minutes.abs();
    Ok(Some(format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}{sign}{:02}{:02}",
        magnitude / 60,
        magnitude % 60
    )))
}

/// A canonical date's fields as written (`[year, month, day, hour, minute,
/// second]`) and its offset in minutes east of UTC; `None` when `text` is
/// not one.
fn parts(text: &str) -> Option<([i64; 6], i64)> {
    let body = text.strip_prefix("D:")?;
    let bytes = body.as_bytes();
    if bytes.len() < 14 || !bytes[..14].iter().all(u8::is_ascii_digit) {
        return None;
    }
    let field =
        |start: usize, length: usize| -> i64 { body[start..start + length].parse().unwrap_or(-1) };
    let (year, month, day) = (field(0, 4), field(4, 2), field(6, 2));
    let (hour, minute, second) = (field(8, 2), field(10, 2), field(12, 2));
    let valid = (1600..=9999).contains(&year)
        && (1..=12).contains(&month)
        && (1..=days_in_month(year, month)).contains(&day)
        && hour < 24
        && minute < 60
        && second < 60;
    if !valid {
        return None;
    }
    let offset_minutes = offset(&body[14..])?;
    Some(([year, month, day, hour, minute, second], offset_minutes))
}

/// The UTC rendering of a canonical date, or `None` when `text` is not one.
fn canonical(text: &str) -> Option<String> {
    let ([year, month, day, hour, minute, second], offset_minutes) = parts(text)?;
    let local = days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second;
    let utc = local - offset_minutes * 60;
    let (days, seconds) = (utc.div_euclid(86_400), utc.rem_euclid(86_400));
    let (year, month, day) = civil_from_days(days);
    Some(format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    ))
}

/// The offset after the time, in minutes east of UTC: nothing and `Z` are
/// UTC, `+HH'mm'` (the closing quote optional) within −12:00 and +14:00,
/// which `restrainTZoffset` keeps unchanged.
fn offset(text: &str) -> Option<i64> {
    if text.is_empty() || text == "Z" {
        return Some(0);
    }
    let (sign, rest) = match text.as_bytes().first()? {
        b'+' => (1, &text[1..]),
        b'-' => (-1, &text[1..]),
        _ => return None,
    };
    let rest = rest.strip_suffix('\'').unwrap_or(rest);
    let (hours, minutes) = rest.split_once('\'')?;
    if hours.len() != 2 || minutes.len() != 2 {
        return None;
    }
    if !hours
        .bytes()
        .chain(minutes.bytes())
        .all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let (hours, minutes): (i64, i64) = (hours.parse().ok()?, minutes.parse().ok()?);
    let total = sign * (hours * 60 + minutes);
    (minutes < 60 && (-12 * 60..=14 * 60).contains(&total)).then_some(total)
}

/// The days of `month` in the proleptic Gregorian `year`.
fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days since 1970-01-01 of a Gregorian date.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month_index = (month + 9) % 12;
    let day_of_year = (153 * month_index + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// The Gregorian date of a day count since 1970-01-01.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted - era * 146_097;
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

    #[test]
    fn canonical_dates_format_in_utc() {
        assert_eq!(
            parse_date("D:20010920125919+00'00'").unwrap().as_deref(),
            Some("2001-09-20T12:59:19Z")
        );
        assert_eq!(
            parse_date("D:20010101003000+01'00'").unwrap().as_deref(),
            Some("2000-12-31T23:30:00Z")
        );
        assert_eq!(
            parse_date("D:20000228233000-01'00").unwrap().as_deref(),
            Some("2000-02-29T00:30:00Z")
        );
        assert_eq!(
            parse_date("D:20011231235959Z").unwrap().as_deref(),
            Some("2001-12-31T23:59:59Z")
        );
        assert_eq!(parse_date(" ").unwrap(), None);
        assert!(parse_date("2001").is_err());
        assert!(parse_date("D:20010230000000").is_err());
    }

    #[test]
    fn signature_dates_keep_their_zone() {
        assert_eq!(
            signature_date("D:20010101003000-05'30'")
                .unwrap()
                .as_deref(),
            Some("2001-01-01T00:30:00-0530")
        );
        assert_eq!(
            signature_date("D:20011231235959Z").unwrap().as_deref(),
            Some("2001-12-31T23:59:59+0000")
        );
        assert_eq!(signature_date("").unwrap(), None);
    }
}
