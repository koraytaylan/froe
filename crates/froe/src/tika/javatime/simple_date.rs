//! `java.text.SimpleDateFormat.parse(String, ParsePosition)` in English
//! (`Locale.ENGLISH` and `en_US` name the same months, weekdays and
//! AM/PM markers), for the pattern letters date converters use: `E`, `M`,
//! `d`, `y`, `H`, `h`, `m`, `s`, `a` and `z`, with literals between.
//!
//! Each field first skips spaces and tabs. Numbers are `DecimalFormat`'s
//! integer instance (`NumberFormat.getIntegerInstance`, no grouping):
//! any Unicode decimal digit, a leading `-`, an `E` exponent, `NaN` and
//! `∞`, the value then `Number.intValue()`. A number followed directly by
//! another numeric field reads at most its pattern width. Names match
//! case-insensitively, the longest at the field's start (before the
//! skipped spaces). The fields go through
//! [`super::calendar::Fields::compute_time`].

use super::calendar::{
    AM_PM, DAY_OF_MONTH, DAY_OF_WEEK, DST_OFFSET, Fields, HOUR, HOUR_OF_DAY, MINUTE, MONTH, SECOND,
    YEAR, ZONE_OFFSET,
};
use super::zone::{self, Zone};
use crate::index::lucene::analysis::custom::jdk_character::{to_lower_case, to_upper_case};
use crate::java::java_decimal_digit;
use std::sync::OnceLock;

/// The full weekday names, Sunday first.
const WEEKDAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];
/// The short weekday names.
const SHORT_WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
/// The full month names.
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
/// The short month names.
const SHORT_MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
/// The AM/PM markers.
const AM_PM_MARKERS: [&str; 2] = ["AM", "PM"];

/// One element of a compiled pattern.
#[derive(Clone, Debug)]
pub(crate) enum Element {
    /// A pattern letter and its count.
    Field(char, usize),
    /// Literal text.
    Literal(Vec<u16>),
}

/// `compile(pattern)`: letters as fields, quoted text and other
/// characters as literals.
pub(crate) fn compile(pattern: &str) -> Vec<Element> {
    let mut elements = Vec::new();
    let mut literal: Vec<u16> = Vec::new();
    let characters: Vec<char> = pattern.chars().collect();
    let mut index = 0;
    while index < characters.len() {
        let character = characters[index];
        if character == '\'' {
            index += 1;
            while index < characters.len() && characters[index] != '\'' {
                let mut buffer = [0; 2];
                literal.extend_from_slice(characters[index].encode_utf16(&mut buffer));
                index += 1;
            }
            index += 1;
        } else if character.is_ascii_alphabetic() {
            if !literal.is_empty() {
                elements.push(Element::Literal(std::mem::take(&mut literal)));
            }
            let mut count = 1;
            while characters.get(index + count) == Some(&character) {
                count += 1;
            }
            elements.push(Element::Field(character, count));
            index += count;
        } else {
            let mut buffer = [0; 2];
            literal.extend_from_slice(character.encode_utf16(&mut buffer));
            index += 1;
        }
    }
    if !literal.is_empty() {
        elements.push(Element::Literal(literal));
    }
    elements
}

/// `shouldObeyCount`: whether a field reads at most its width when this
/// element follows it.
fn obeys_count(next: Option<&Element>) -> bool {
    match next {
        Some(Element::Field('M', count)) => *count <= 2,
        Some(Element::Field(letter, _)) => "ydkHmsSDFwWhKYu".contains(*letter),
        _ => false,
    }
}

/// `String.regionMatches(true, start, name, 0, name.length())`.
pub(crate) fn region_matches_ignore_case(text: &[u16], start: usize, name: &[u16]) -> bool {
    let Some(region) = text.get(start..start + name.len()) else {
        return false;
    };
    region.iter().zip(name).all(|(&first, &second)| {
        if first == second {
            return true;
        }
        let (upper_first, upper_second) = (
            to_upper_case(u32::from(first)),
            to_upper_case(u32::from(second)),
        );
        upper_first == upper_second || to_lower_case(upper_first) == to_lower_case(upper_second)
    })
}

/// `matchString`: the index and end of the longest of `names` at `start`.
fn match_names(text: &[u16], start: usize, names: &[&str]) -> Option<(usize, usize)> {
    let mut best: Option<(usize, usize)> = None;
    for (index, name) in names.iter().enumerate() {
        let units: Vec<u16> = name.encode_utf16().collect();
        if best.is_none_or(|(_, length)| units.len() > length)
            && region_matches_ignore_case(text, start, &units)
        {
            best = Some((index, units.len()));
        }
    }
    best.map(|(index, length)| (index, start + length))
}

/// `DecimalFormat.parse` of the integer instance: `Number.intValue()` of
/// the result and where it ended, or `None`.
pub(crate) fn parse_number(text: &[u16], start: usize) -> Option<(i32, usize)> {
    let nan: Vec<u16> = "NaN".encode_utf16().collect();
    if text.get(start..start + 3) == Some(&nan[..]) {
        return Some((0, start + 3));
    }
    let (negative, position) = if text.get(start) == Some(&u16::from(b'-')) {
        (true, start + 1)
    } else {
        (false, start)
    };
    let number = subparse_number(text, position, false)?;
    if number.end == start {
        return None;
    }
    let value = if number.infinite {
        if negative { i32::MIN } else { i32::MAX }
    } else {
        number.digits.int_value(!negative)
    };
    Some((value, number.end))
}

/// `DigitList`: digits without leading zeros and the decimal point's
/// place.
#[derive(Default)]
struct DigitList {
    /// The digits.
    digits: Vec<u8>,
    /// `decimalAt`.
    decimal_at: i32,
}

/// `Long.MIN_VALUE`'s digits.
const LONG_MIN_DIGITS: &[u8] = b"9223372036854775808";

impl DigitList {
    /// `fitsIntoLong(isPositive, ignoreNegativeZero)`, trimming trailing
    /// zeros as it does.
    fn fits_into_long(&mut self, positive: bool, ignore_negative_zero: bool) -> bool {
        while self.digits.last() == Some(&b'0') {
            self.digits.pop();
        }
        let count = i32::try_from(self.digits.len()).unwrap_or(i32::MAX);
        if count == 0 {
            return positive || ignore_negative_zero;
        }
        if self.decimal_at < count || self.decimal_at > 19 {
            return false;
        }
        if self.decimal_at < 19 {
            return true;
        }
        for (index, &digit) in self.digits.iter().enumerate() {
            let max = LONG_MIN_DIGITS[index];
            if digit > max {
                return false;
            }
            if digit < max {
                return true;
            }
        }
        if count < self.decimal_at {
            return true;
        }
        !positive
    }

    /// `getLong()`.
    fn long(&self) -> i64 {
        if self.digits.is_empty() {
            return 0;
        }
        let mut text: String = self.digits.iter().map(|&digit| char::from(digit)).collect();
        while i32::try_from(text.len()).unwrap_or(i32::MAX) < self.decimal_at {
            text.push('0');
        }
        if text == "9223372036854775808" {
            return i64::MIN;
        }
        text.parse().unwrap_or_default()
    }

    /// `getDouble()`.
    fn double(&self) -> f64 {
        if self.digits.is_empty() {
            return 0.0;
        }
        let digits: String = self.digits.iter().map(|&digit| char::from(digit)).collect();
        format!("0.{digits}E{}", self.decimal_at)
            .parse()
            .unwrap_or_default()
    }

    /// `DecimalFormat.parse`'s value for an integer instance, then
    /// `intValue()`.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "Long.intValue truncates, Double.intValue saturates"
    )]
    fn int_value(mut self, positive: bool) -> i32 {
        if self.fits_into_long(positive, true) {
            let long = self.long();
            let value = if positive || long == i64::MIN {
                long
            } else {
                long.wrapping_neg()
            };
            value as i32
        } else {
            let double = self.double();
            (if positive { double } else { -double }) as i32
        }
    }
}

/// `subparseNumber`'s result.
struct Number {
    /// The digits.
    digits: DigitList,
    /// Whether it read `∞`.
    infinite: bool,
    /// Where it ended.
    end: usize,
}

/// `subparseNumber(text, position, digits, true, isExponent, status)` of
/// the integer instance; `None` where no digit was read.
fn subparse_number(text: &[u16], mut position: usize, exponent_part: bool) -> Option<Number> {
    if !exponent_part && text.get(position) == Some(&0x221E) {
        return Some(Number {
            digits: DigitList::default(),
            infinite: true,
            end: position + 1,
        });
    }
    let mut digits = DigitList::default();
    let (mut saw_digit, mut digit_count, mut exponent) = (false, 0_i32, 0_i32);
    while let Some(&unit) = text.get(position) {
        if let Some(digit) = java_decimal_digit(unit) {
            saw_digit = true;
            if digit == 0 && digits.digits.is_empty() {
                position += 1;
                continue;
            }
            digit_count = digit_count.wrapping_add(1);
            digits.digits.push(b'0' + u8::try_from(digit).unwrap_or(0));
        } else if !exponent_part && unit == u16::from(b'E') {
            let mut exponent_start = position + 1;
            let negative = text.get(exponent_start) == Some(&u16::from(b'-'));
            if negative {
                exponent_start += 1;
            }
            if let Some(mut found) = subparse_number(text, exponent_start, true)
                && found.end != position + 1
                && found.digits.fits_into_long(!negative, true)
            {
                position = found.end;
                #[expect(clippy::cast_possible_truncation, reason = "(int) of a long")]
                let value = found.digits.long() as i32;
                exponent = if negative {
                    value.wrapping_neg()
                } else {
                    value
                };
            }
            break;
        } else {
            break;
        }
        position += 1;
    }
    digits.decimal_at = digit_count.wrapping_add(exponent);
    if !saw_digit && digit_count == 0 {
        return None;
    }
    Some(Number {
        digits,
        infinite: false,
        end: position,
    })
}

/// A zone name row: the ID, then the long and short standard names and
/// the long and short daylight names.
type ZoneNames = [String; 5];

/// `DateFormatSymbols.getInstance(Locale.ENGLISH).getZoneStrings()`, as
/// `matchZoneString` fills it (`zone_names.txt`, from
/// `tests/fixtures/tika/generator/ZoneNames.java`).
fn zone_names() -> &'static [ZoneNames] {
    static NAMES: OnceLock<Vec<ZoneNames>> = OnceLock::new();
    NAMES.get_or_init(|| {
        include_str!("zone_names.txt")
            .lines()
            .filter_map(|line| {
                let fields: Vec<String> = line.split('\t').map(unescape).collect();
                <[String; 5]>::try_from(fields).ok()
            })
            .collect()
    })
}

/// Expands the `\uXXXX` escapes of `zone_names.txt`.
fn unescape(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(index) = rest.find("\\u") {
        out.push_str(&rest[..index]);
        let code = u32::from_str_radix(&rest[index + 2..index + 6], 16).unwrap_or(0xFFFD);
        out.push(char::from_u32(code).unwrap_or('\u{FFFD}'));
        rest = &rest[index + 6..];
    }
    out.push_str(rest);
    out
}

/// A parser: `new SimpleDateFormat(pattern, locale)` with a calendar.
pub(crate) struct Parser<'a> {
    /// The compiled pattern.
    pub(crate) elements: &'a [Element],
    /// `isLenient()`.
    pub(crate) lenient: bool,
    /// `defaultCenturyStartYear` and `defaultCenturyStart` (milliseconds).
    pub(crate) century: (i32, i64),
    /// The ID `TimeZone.getDefault()` gives.
    pub(crate) default_zone: &'a str,
}

/// What `parse` left: the time, where the text ended, and the calendar's
/// zone (a zone name in the text sets it).
pub(crate) struct Parsed {
    /// The time in milliseconds.
    pub(crate) time: i64,
    /// `pos.index`.
    pub(crate) end: usize,
    /// The calendar's zone afterwards.
    pub(crate) zone: Zone,
}

impl Parser<'_> {
    /// `parse(text, pos)` with the calendar in `zone`; `None` for `null`.
    pub(crate) fn parse(&self, text: &[u16], start: usize, zone: Zone) -> Option<Parsed> {
        let mut fields = Fields::new();
        let mut zone = zone;
        let mut position = start;
        let mut ambiguous = false;
        for (index, element) in self.elements.iter().enumerate() {
            match element {
                Element::Literal(literal) => {
                    for &unit in literal {
                        if text.get(position) != Some(&unit) {
                            return None;
                        }
                        position += 1;
                    }
                }
                Element::Field(letter, count) => {
                    let obey = obeys_count(self.elements.get(index + 1));
                    position = self.sub_parse(
                        text,
                        position,
                        (*letter, *count),
                        obey,
                        &mut fields,
                        &mut zone,
                        &mut ambiguous,
                    )?;
                }
            }
        }
        let mut time = fields.compute_time(&zone, self.lenient)?;
        if ambiguous && time < self.century.1 {
            let year = fields.get(YEAR).unwrap_or(0).wrapping_add(100);
            fields.replace(YEAR, year);
            time = fields.compute_time(&zone, self.lenient)?;
        }
        Some(Parsed {
            time,
            end: position,
            zone,
        })
    }

    /// `subParse`: where the field ended, or `None`.
    #[expect(clippy::too_many_arguments, reason = "subParse's state")]
    fn sub_parse(
        &self,
        text: &[u16],
        start: usize,
        (letter, count): (char, usize),
        obey: bool,
        fields: &mut Fields,
        zone: &mut Zone,
        ambiguous: &mut bool,
    ) -> Option<usize> {
        let mut position = start;
        loop {
            let &unit = text.get(position)?;
            if unit != u16::from(b' ') && unit != u16::from(b'\t') {
                break;
            }
            position += 1;
        }
        let actual_start = position;
        let number = |text: &[u16]| -> Option<(i32, usize)> {
            if obey {
                let limited = text.get(..start + count)?;
                parse_number(limited, position)
            } else {
                parse_number(text, position)
            }
        };
        match letter {
            'y' => {
                let (mut value, end) = number(text)?;
                let two_digits = count <= 2
                    && end - actual_start == 2
                    && java_decimal_digit(text[actual_start]).is_some()
                    && java_decimal_digit(text[actual_start + 1]).is_some();
                if two_digits {
                    let (century_year, _) = self.century;
                    let ambiguous_year = century_year % 100;
                    *ambiguous = value == ambiguous_year;
                    value +=
                        (century_year / 100) * 100 + if value < ambiguous_year { 100 } else { 0 };
                }
                fields.set(YEAR, value);
                Some(end)
            }
            'M' if count <= 2 => {
                let (value, end) = number(text)?;
                fields.set(MONTH, value.wrapping_sub(1));
                Some(end)
            }
            'M' => {
                let mut names: Vec<&str> = SHORT_MONTHS.to_vec();
                names.extend(MONTHS);
                let (index, end) = match_names(text, start, &names)?;
                fields.set(MONTH, i32::try_from(index % 12).unwrap_or(0));
                Some(end)
            }
            'h' => {
                let (mut value, end) = number(text)?;
                if !self.lenient && !(1..=12).contains(&value) {
                    return None;
                }
                if value == 12 {
                    value = 0;
                }
                fields.set(HOUR, value);
                Some(end)
            }
            'E' => {
                let (index, end) = match_names(text, start, &WEEKDAYS)
                    .or_else(|| match_names(text, start, &SHORT_WEEKDAYS))?;
                fields.set(DAY_OF_WEEK, i32::try_from(index).unwrap_or(0) + 1);
                Some(end)
            }
            'a' => {
                let (index, end) = match_names(text, start, &AM_PM_MARKERS)?;
                fields.set(AM_PM, i32::try_from(index).unwrap_or(0));
                Some(end)
            }
            'z' => self.zone_field(text, start, position, fields, zone),
            _ => {
                let field = match letter {
                    'd' => DAY_OF_MONTH,
                    'H' => HOUR_OF_DAY,
                    'm' => MINUTE,
                    's' => SECOND,
                    _ => return None,
                };
                let (value, end) = number(text)?;
                fields.set(field, value);
                Some(end)
            }
        }
    }

    /// The `z` case of `subParse`.
    fn zone_field(
        &self,
        text: &[u16],
        start: usize,
        position: usize,
        fields: &mut Fields,
        zone: &mut Zone,
    ) -> Option<usize> {
        let &first = text.get(position)?;
        let sign = match first {
            0x2B => 1,
            0x2D => -1,
            _ => 0,
        };
        if sign != 0 {
            return numeric_zone(text, position + 1, sign, false, fields);
        }
        let gmt: Vec<u16> = "GMT".encode_utf16().collect();
        if (first == u16::from(b'G') || first == u16::from(b'g'))
            && text.len() - start >= 3
            && region_matches_ignore_case(text, start, &gmt)
        {
            let after = start + 3;
            let sign = match text.get(after) {
                Some(0x2B) => 1,
                Some(0x2D) => -1,
                _ => 0,
            };
            if sign == 0 {
                fields.set(ZONE_OFFSET, 0);
                fields.set(DST_OFFSET, 0);
                return Some(after);
            }
            return numeric_zone(text, after + 1, sign, true, fields);
        }
        self.zone_string(text, position, fields, zone)
    }

    /// `subParseZoneString`.
    fn zone_string(
        &self,
        text: &[u16],
        start: usize,
        fields: &mut Fields,
        zone: &mut Zone,
    ) -> Option<usize> {
        let names = zone_names();
        let row_of = |id: &str| names.iter().position(|row| row[0] == id);
        let mut found = None;
        for id in [zone.id().to_owned(), self.default_zone.to_owned()] {
            if let Some(row) = row_of(&id)
                && let Some(index) = match_zone_string(text, start, &names[row])
            {
                found = Some((row, index));
                break;
            }
        }
        if found.is_none() {
            found = names.iter().enumerate().find_map(|(row, entry)| {
                match_zone_string(text, start, entry).map(|index| (row, index))
            });
        }
        let (row, index) = found?;
        let entry = &names[row];
        let same_name = index <= 2 && java_equals_ignore_case(&entry[index], &entry[index + 2]);
        let matched = zone::time_zone(&entry[0]);
        let savings = if index >= 3 { matched.dst_savings() } else { 0 };
        *zone = matched;
        if !(same_name || (index >= 3 && savings == 0)) {
            fields.clear(ZONE_OFFSET);
            fields.set(DST_OFFSET, savings);
        }
        Some(start + entry[index].encode_utf16().count())
    }
}

/// `String.equalsIgnoreCase`.
fn java_equals_ignore_case(left: &str, right: &str) -> bool {
    let right: Vec<u16> = right.encode_utf16().collect();
    let left: Vec<u16> = left.encode_utf16().collect();
    left.len() == right.len() && region_matches_ignore_case(&left, 0, &right)
}

/// `matchZoneString`: the first of the four names found at `start`.
fn match_zone_string(text: &[u16], start: usize, entry: &ZoneNames) -> Option<usize> {
    (1..=4).find(|&index| {
        let name: Vec<u16> = entry[index].encode_utf16().collect();
        region_matches_ignore_case(text, start, &name)
    })
}

/// `subParseNumericZone(text, start, sign, 0, colon, calb)`.
fn numeric_zone(
    text: &[u16],
    start: usize,
    sign: i32,
    colon: bool,
    fields: &mut Fields,
) -> Option<usize> {
    let digit = |unit: Option<&u16>| -> Option<i32> {
        unit.filter(|&&unit| (0x30..=0x39).contains(&unit))
            .map(|&unit| i32::from(unit - 0x30))
    };
    let mut index = start;
    let mut hours = digit(text.get(index))?;
    index += 1;
    match digit(text.get(index)) {
        Some(second) => {
            hours = hours * 10 + second;
            index += 1;
        }
        None if colon && text.get(index).is_some() => {}
        None => return None,
    }
    if hours > 23 {
        return None;
    }
    if colon {
        if text.get(index) != Some(&u16::from(b':')) {
            return None;
        }
        index += 1;
    }
    let first = digit(text.get(index))?;
    let second = digit(text.get(index + 1))?;
    let minutes = first * 10 + second;
    if minutes > 59 {
        return None;
    }
    index += 2;
    fields.set(ZONE_OFFSET, (minutes + hours * 60) * 60_000 * sign);
    fields.set(DST_OFFSET, 0);
    Some(index)
}

/// `initializeDefaultCentury`: the year and time 80 years before `now`
/// in UTC (`add(YEAR, -80)` keeps the day, pinned to the month's end).
pub(crate) fn century_start(now: i64) -> (i32, i64) {
    let utc = Zone::Fixed("UTC".to_owned(), 0);
    let computed = super::calendar::compute_fields(now, &utc, None, None).values;
    let year = computed[YEAR] - 80;
    let month = computed[MONTH];
    let length = super::gregorian_month_start(i64::from(year), i64::from(month) + 1)
        - super::gregorian_month_start(i64::from(year), i64::from(month));
    let day = i64::from(computed[DAY_OF_MONTH]).min(length);
    let of_day = now.rem_euclid(86_400_000);
    let days = super::gregorian_month_start(i64::from(year), i64::from(month)) + day - 1;
    (year, days * 86_400_000 + of_day)
}

/// The current time in milliseconds (`System.currentTimeMillis()`).
pub(crate) fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| i64::try_from(elapsed.as_millis()).unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    #[test]
    fn decimal_format_integers() {
        assert_eq!(parse_number(&units("123x"), 0), Some((123, 3)));
        assert_eq!(parse_number(&units("-0012"), 0), Some((-12, 5)));
        assert_eq!(parse_number(&units("NaN"), 0), Some((0, 3)));
        assert_eq!(parse_number(&units("\u{221E}"), 0), Some((i32::MAX, 1)));
        assert_eq!(parse_number(&units("2E3"), 0), Some((2000, 3)));
        assert_eq!(parse_number(&units("1E"), 0), Some((1, 1)));
        assert_eq!(parse_number(&units("1E-1"), 0), Some((0, 4)));
        assert_eq!(parse_number(&units("12.5"), 0), Some((12, 2)));
        assert_eq!(
            parse_number(&units("99999999999999999999"), 0),
            Some((i32::MAX, 20))
        );
        assert_eq!(parse_number(&units("4294967297"), 0), Some((1, 10)));
        assert_eq!(parse_number(&units("\u{0662}\u{0660}"), 0), Some((20, 2)));
        assert_eq!(parse_number(&units("x"), 0), None);
        assert_eq!(parse_number(&units("-"), 0), None);
    }
}
