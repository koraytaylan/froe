//! jempbox's `SimpleDateFormat` fallback: `new SimpleDateFormat(pattern)
//! .parse(date)` for each of its `POTENTIAL_FORMATS`, in the image's
//! default locale (`en_US`) and time zone (`GMT`), over the text
//! `toCalendar` has already stripped of every `-`, `:` and `T`.
//!
//! Eight of the ten patterns hold a `:` or `-` literal, which the stripped
//! text can never match, so only `MM/dd/yyyy` and `EEEE, MMM dd, yyyy` can
//! parse. `parse(String)` needs the whole pattern but not the whole text.
//! A numeric field skips spaces and tabs and reads digits as
//! `DecimalFormat` does (an `E` exponent included); a text field matches
//! the longest full or short name, ignoring case, at its exact position;
//! literals match exactly. The lenient calendar takes the day of the month
//! over the day of the week.

use crate::tika::pdf::cos::{PdfError, PdfResult};

/// `DateFormatSymbols.getWeekdays()` for `en_US`, without the empty first.
const WEEKDAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];
/// `getShortWeekdays()`.
const SHORT_WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
/// `getMonths()`.
const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
/// `getShortMonths()`.
const SHORT_MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// One element of a compiled pattern.
#[derive(Clone, Copy)]
enum Element {
    /// A numeric field: month (`MM`), day (`dd`) or year (`yyyy`).
    Number(Field),
    /// `EEEE`: the day of the week, parsed and then outweighed.
    Weekday,
    /// `MMM`: the month by name.
    MonthName,
    /// Literal text.
    Literal(&'static str),
}

/// The calendar field a number sets.
#[derive(Clone, Copy)]
enum Field {
    /// `MONTH`, from 1 as written.
    Month,
    /// `DAY_OF_MONTH`.
    Day,
    /// `YEAR`.
    Year,
}

/// `MM/dd/yyyy`.
const NUMERIC: [Element; 5] = [
    Element::Number(Field::Month),
    Element::Literal("/"),
    Element::Number(Field::Day),
    Element::Literal("/"),
    Element::Number(Field::Year),
];
/// `EEEE, MMM dd, yyyy`.
const NAMED: [Element; 7] = [
    Element::Weekday,
    Element::Literal(", "),
    Element::MonthName,
    Element::Literal(" "),
    Element::Number(Field::Day),
    Element::Literal(", "),
    Element::Number(Field::Year),
];

/// The fallback: the fields `[year, month, day, 0, 0, 0]` of the first
/// pattern that parses, `Ok(None)` when none does (`toCalendar`'s
/// `IOException`).
pub(super) fn parse(date: &str) -> PdfResult<Option<[i64; 6]>> {
    for pattern in [&NUMERIC[..], &NAMED[..]] {
        if let Some(fields) = parse_pattern(date.as_bytes(), pattern)? {
            return Ok(Some(fields));
        }
    }
    Ok(None)
}

/// `SimpleDateFormat.parse` of `text` with one pattern.
fn parse_pattern(text: &[u8], pattern: &[Element]) -> PdfResult<Option<[i64; 6]>> {
    let mut position = 0;
    // `CalendarBuilder` after `clear()`: 1970-01-01.
    let (mut year, mut month, mut day) = (1970, 1, 1);
    for element in pattern {
        let next = match *element {
            Element::Literal(literal) => text[position..]
                .starts_with(literal.as_bytes())
                .then_some(position + literal.len()),
            Element::Weekday => {
                match_names(text, position, &WEEKDAYS, &SHORT_WEEKDAYS).map(|(_, end)| end)
            }
            Element::MonthName => {
                match_names(text, position, &MONTHS, &SHORT_MONTHS).map(|(index, end)| {
                    month = i64::try_from(index).unwrap_or_default() + 1;
                    end
                })
            }
            Element::Number(field) => number(text, position)?.map(|(value, end)| {
                match field {
                    Field::Month => month = value,
                    Field::Day => day = value,
                    Field::Year => year = value,
                }
                end
            }),
        };
        let Some(next) = next else {
            return Ok(None);
        };
        position = next;
    }
    Ok(Some([year, month, day, 0, 0, 0]))
}

/// `matchString` over the full names, then the short ones: the index and
/// end of the longest name found at `start` (no spaces skipped), ignoring
/// case.
fn match_names(
    text: &[u8],
    start: usize,
    names: &[&str],
    short_names: &[&str],
) -> Option<(usize, usize)> {
    [names, short_names].into_iter().find_map(|list| {
        list.iter()
            .enumerate()
            .filter(|(_, name)| {
                text.get(start..start + name.len())
                    .is_some_and(|found| found.eq_ignore_ascii_case(name.as_bytes()))
            })
            .max_by_key(|(_, name)| name.len())
            .map(|(index, name)| (index, start + name.len()))
    })
}

/// A numeric field: spaces and tabs skipped, then `DecimalFormat.parse`
/// (integers only, no grouping) of digits with an optional exponent.
fn number(text: &[u8], start: usize) -> PdfResult<Option<(i64, usize)>> {
    let mut position = start;
    while matches!(text.get(position), Some(b' ' | b'\t')) {
        position += 1;
    }
    let digits_end = position
        + text[position..]
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count();
    let refuse = |reason: &str| Err(PdfError::Unsupported(reason.to_owned()));
    if digits_end == position {
        if text.get(position) == Some(&b'N') {
            return refuse("DecimalFormat's NaN in a jempbox fallback date");
        }
        return Ok(None);
    }
    if digits_end - position > 18 {
        return refuse("a jempbox fallback date field over eighteen digits");
    }
    let mut value: i64 = std::str::from_utf8(&text[position..digits_end])
        .ok()
        .and_then(|digits| digits.parse().ok())
        .unwrap_or_default();
    let mut end = digits_end;
    if text.get(end) == Some(&b'E') {
        let exponent_end = end
            + 1
            + text[end + 1..]
                .iter()
                .take_while(|byte| byte.is_ascii_digit())
                .count();
        if exponent_end == end + 1 || exponent_end - end > 3 {
            return refuse("DecimalFormat's exponent in a jempbox fallback date");
        }
        let exponent: u32 = std::str::from_utf8(&text[end + 1..exponent_end])
            .ok()
            .and_then(|digits| digits.parse().ok())
            .unwrap_or_default();
        value = match 10_i64
            .checked_pow(exponent)
            .and_then(|power| value.checked_mul(power))
        {
            Some(value) => value,
            None => return refuse("DecimalFormat's exponent in a jempbox fallback date"),
        };
        end = exponent_end;
    }
    // `Number.intValue()` of the `Long` `DecimalFormat` returns.
    #[expect(clippy::cast_possible_truncation, reason = "Long.intValue truncates")]
    let value = i64::from(value as i32);
    Ok(Some((value, end)))
}
