//! `java.text.SimpleDateFormat.parse(String, ParsePosition)` in English,
//! for the fixed patterns `PDFBox`'s and jempbox's date converters try.
//!
//! A pattern is a list of literal UTF-16 units and fields (a run of one
//! ASCII letter). Parsing walks it from the start index: literals must
//! match exactly; before a field, spaces and tabs are skipped; numbers are
//! read as `DecimalFormat` reads an integer; names case-insensitively.
//! The fields are set on a fresh calendar in the formatter's zone and the
//! instant is that calendar's, lenient or not. A failure answers the error
//! index `ParsePosition` would report.
//!
//! Letters: `y`, `M`, `d`, `E`, `a`, `H`, `h`, `m`, `s`, `z` — what the
//! patterns of spec §5.1 use. Behaviour pinned by `LegacyDateTimeProbe.java
//! parse` and `parse-fuzz` (`tests/fixtures/clean-room/wp11-legacy-datetime/`).
//!
//! Spec: `docs/clean-room/spec-java-legacy-datetime.md` §5. Public
//! references: the Java SE 21 Javadoc of `SimpleDateFormat` (pattern
//! letters; number, year, text and general time zone parsing; the
//! two-digit-year rule), `DateFormat`, `DecimalFormat` (parsing, `NaN`,
//! infinity, exponent), `DateFormatSymbols`, `String.regionMatches`.
//! Written clean-room; no JDK or prior-port source consulted.

use std::sync::OnceLock;

use super::gregorian::{Calendar, Field, fields_with_offsets};
use super::time_zone::{TimeZone, probe_rows};
use crate::java::java_decimal_digit;

/// English month names, full then abbreviated.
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
/// English weekday names from Sunday (`DAY_OF_WEEK` 1).
const WEEKDAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

/// One element of a compiled pattern.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Element {
    /// A unit the text must hold.
    Literal(u16),
    /// A field: its letter and how many times it is repeated.
    Field(u8, usize),
}

impl Element {
    /// Whether the element is read as a number.
    fn is_numeric(self) -> bool {
        match self {
            Self::Field(letter, width) => match letter {
                b'y' | b'd' | b'H' | b'h' | b'm' | b's' => true,
                b'M' => width <= 2,
                _ => false,
            },
            Self::Literal(_) => false,
        }
    }
}

/// Compiles a pattern: ASCII letters are fields, `'…'` quotes literal
/// text (`''` is a quote), anything else is literal.
pub(crate) fn compile(pattern: &str) -> Vec<Element> {
    let units: Vec<u16> = pattern.encode_utf16().collect();
    let mut elements = Vec::new();
    let mut index = 0;
    let mut quoted = false;
    while index < units.len() {
        let unit = units[index];
        if unit == u16::from(b'\'') {
            if units.get(index + 1) == Some(&unit) {
                elements.push(Element::Literal(unit));
                index += 2;
            } else {
                quoted = !quoted;
                index += 1;
            }
            continue;
        }
        let letter = u8::try_from(unit).ok().filter(u8::is_ascii_alphabetic);
        match letter {
            Some(letter) if !quoted => {
                let width = units[index..]
                    .iter()
                    .take_while(|&&next| next == unit)
                    .count();
                elements.push(Element::Field(letter, width));
                index += width;
            }
            _ => {
                elements.push(Element::Literal(unit));
                index += 1;
            }
        }
    }
    elements
}

/// The current time in milliseconds.
pub(crate) fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        })
}

/// A new formatter's two-digit-year start: `now` less 80 years in the
/// default zone (`Etc/UTC`), the day of the month kept within the month.
pub(crate) fn default_century_start(now: i64) -> i64 {
    let fields = fields_with_offsets(now, 0, 0);
    let year = super::date_of_day(now.div_euclid(86_400_000)).year - 80;
    let month = i64::from(fields.month);
    let month_length =
        super::gregorian_month_start(year, month + 1) - super::gregorian_month_start(year, month);
    let day = i64::from(fields.day_of_month).min(month_length);
    let day_number = super::gregorian_month_start(year, month) + day - 1;
    day_number * 86_400_000 + now.rem_euclid(86_400_000)
}

/// A failed parse: the error index, and the calendar's zone at the
/// failure (a zone name read before it has switched it).
#[derive(Clone, Debug)]
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the vector tests read them; callers only need the failure"
    )
)]
pub(crate) struct Failure {
    pub(crate) index: usize,
    pub(crate) zone: TimeZone,
}

/// A successful parse.
#[derive(Clone, Debug)]
pub(crate) struct Parsed {
    /// The instant.
    pub(crate) time: i64,
    /// The index after the last unit read.
    pub(crate) end: usize,
    /// The calendar's zone after parsing (a zone name switches it).
    pub(crate) zone: TimeZone,
}

/// A `SimpleDateFormat` for one pattern.
#[derive(Clone, Debug)]
pub(crate) struct DateFormat<'pattern> {
    /// The compiled pattern.
    pub(crate) elements: &'pattern [Element],
    /// `setLenient`.
    pub(crate) lenient: bool,
    /// `set2DigitYearStart`, an instant.
    pub(crate) century_start: i64,
    /// The formatter's zone (its calendar's, before parsing).
    pub(crate) zone: TimeZone,
}

/// A year read through the two-digit rule whose century is decided only
/// once the instant is known.
struct CenturyPending {
    year: i32,
}

/// Parsing state.
struct State<'text> {
    text: &'text [u16],
    position: usize,
    calendar: Calendar,
    century_pending: Option<CenturyPending>,
}

impl DateFormat<'_> {
    /// `parse(text, new ParsePosition(start))`: the instant, the end index
    /// and the zone, or the error index.
    pub(crate) fn parse(&self, text: &[u16], start: usize) -> Result<Parsed, Failure> {
        let mut state = self.state(text, start);
        match self.run(&mut state) {
            Ok(time) => Ok(Parsed {
                time,
                end: state.position,
                zone: state.calendar.zone().clone(),
            }),
            Err(index) => Err(Failure {
                index,
                zone: state.calendar.zone().clone(),
            }),
        }
    }

    fn state<'text>(&self, text: &'text [u16], start: usize) -> State<'text> {
        State {
            text,
            position: start,
            calendar: Calendar::new(self.zone.clone(), self.lenient),
            century_pending: None,
        }
    }

    /// Walks the pattern and computes the instant, or the error index.
    fn run(&self, state: &mut State<'_>) -> Result<i64, usize> {
        let text = state.text;
        for (index, &element) in self.elements.iter().enumerate() {
            match element {
                Element::Literal(unit) => {
                    if text.get(state.position) != Some(&unit) {
                        return Err(state.position);
                    }
                    state.position += 1;
                }
                Element::Field(letter, width) => {
                    let width_limited = element.is_numeric()
                        && self
                            .elements
                            .get(index + 1)
                            .is_some_and(|next| next.is_numeric());
                    self.field(state, letter, width, width_limited)?;
                }
            }
        }
        let end = state.position;
        let mut time = state.calendar.time().map_err(|_| end)?;
        if let Some(pending) = state.century_pending.take()
            && time < self.century_start
        {
            state
                .calendar
                .set(Field::Year, pending.year.wrapping_add(100));
            time = state.calendar.time().map_err(|_| end)?;
        }
        Ok(time)
    }

    /// Reads one field at the state's position.
    fn field(
        &self,
        state: &mut State<'_>,
        letter: u8,
        width: usize,
        width_limited: bool,
    ) -> Result<(), usize> {
        let text = state.text;
        let field_start = state.position;
        let mut at = field_start;
        while matches!(text.get(at), Some(0x20 | 0x09)) {
            at += 1;
        }
        // Probed: whitespace running to the end of the text fails at the
        // field's start; a field abutting a numeric one needs its whole
        // width (from its start) in the text, else it fails after the
        // whitespace.
        if at >= text.len() {
            return Err(field_start);
        }
        if width_limited && field_start + width > text.len() {
            return Err(at);
        }
        let limit = if width_limited {
            field_start + width
        } else {
            text.len()
        };
        match letter {
            b'E' => {
                let (value, length) = match_name(text, field_start, &WEEKDAYS).ok_or(at)?;
                state.calendar.set(Field::DayOfWeek, value + 1);
                state.position = field_start + length;
            }
            b'M' if width > 2 => {
                let (value, length) = match_name(text, field_start, &MONTHS).ok_or(at)?;
                state.calendar.set(Field::Month, value);
                state.position = field_start + length;
            }
            b'a' => {
                let (value, length) = match_name(text, field_start, &["AM", "PM"]).ok_or(at)?;
                state.calendar.set(Field::AmPm, value);
                state.position = field_start + length;
            }
            b'z' => {
                state.position = Self::zone_field(state, field_start, at)?;
            }
            _ => {
                let (value, end) = parse_integer(&text[..limit], at).ok_or(at)?;
                state.position = end;
                match letter {
                    b'y' => {
                        let digits = &text[at..end];
                        if width <= 2
                            && digits.len() == 2
                            && digits
                                .iter()
                                .all(|&unit| java_decimal_digit(unit).is_some())
                        {
                            self.two_digit_year(state, value);
                        } else {
                            state.calendar.set(Field::Year, value);
                        }
                    }
                    b'M' => state.calendar.set(Field::Month, value.wrapping_sub(1)),
                    b'd' => state.calendar.set(Field::DayOfMonth, value),
                    b'H' => state.calendar.set(Field::HourOfDay, value),
                    b'h' => {
                        if !self.lenient && !(1..=12).contains(&value) {
                            return Err(end);
                        }
                        state
                            .calendar
                            .set(Field::Hour, if value == 12 { 0 } else { value });
                    }
                    b'm' => state.calendar.set(Field::Minute, value),
                    b's' => state.calendar.set(Field::Second, value),
                    _ => return Err(at),
                }
            }
        }
        Ok(())
    }

    /// The two-digit-year rule: the year in the hundred years from the
    /// century start, the start year itself decided by the instant.
    fn two_digit_year(&self, state: &mut State<'_>, value: i32) {
        let start_year = fields_with_offsets(self.century_start, 0, 0).year;
        let start_year = if fields_with_offsets(self.century_start, 0, 0).era == 0 {
            1 - start_year
        } else {
            start_year
        };
        let century = start_year.div_euclid(100) * 100;
        let in_century = start_year.rem_euclid(100);
        let year = century + value;
        let year = if value < in_century { year + 100 } else { year };
        state.calendar.set(Field::Year, year);
        if value == in_century {
            state.century_pending = Some(CenturyPending { year });
        }
    }

    /// The `z` field starting at `field_start`, `at` after whitespace:
    /// `GMT[±h[h]:mm]` (probed: only right at `field_start`), `±hhmm` or a
    /// zone name. Answers the end index.
    fn zone_field(state: &mut State<'_>, field_start: usize, at: usize) -> Result<usize, usize> {
        let text = state.text;
        let Some(&first) = text.get(at) else {
            return Err(at);
        };
        if first == u16::from(b'+') || first == u16::from(b'-') {
            let (offset, end) = rfc822_offset(text, at + 1)?;
            let offset = if first == u16::from(b'-') {
                -offset
            } else {
                offset
            };
            state.calendar.set(Field::ZoneOffset, offset);
            state.calendar.set(Field::DstOffset, 0);
            return Ok(end);
        }
        if at == field_start && region_matches(text, at, "GMT") {
            let after = at + 3;
            match text.get(after) {
                Some(&sign) if sign == u16::from(b'+') || sign == u16::from(b'-') => {
                    let (offset, end) = gmt_offset(text, after + 1)?;
                    let offset = if sign == u16::from(b'-') {
                        -offset
                    } else {
                        offset
                    };
                    state.calendar.set(Field::ZoneOffset, offset);
                    state.calendar.set(Field::DstOffset, 0);
                    Ok(end)
                }
                _ => {
                    state.calendar.set(Field::ZoneOffset, 0);
                    state.calendar.set(Field::DstOffset, 0);
                    Ok(after)
                }
            }
        } else {
            Self::zone_name(state, at)
        }
    }

    /// A zone name of `zone-names.tsv`: the calendar's zone's row first,
    /// then the default zone's, then every row in order; in a row the
    /// long and short standard names, then the long and short daylight
    /// names; the first case-insensitive prefix wins.
    fn zone_name(state: &mut State<'_>, at: usize) -> Result<usize, usize> {
        let rows = zone_names();
        let current = state.calendar.zone().id().to_owned();
        let default = TimeZone::default_zone();
        let preferred = [
            rows.iter().position(|row| row.id == current),
            rows.iter().position(|row| row.id == default.id()),
        ];
        let order = preferred.into_iter().flatten().chain(0..rows.len());
        for row_index in order {
            let row = &rows[row_index];
            for (name_index, name) in row.names.iter().enumerate() {
                if name.is_empty() || !region_matches_units(state.text, at, name) {
                    continue;
                }
                let zone = TimeZone::get(&row.id);
                let daylight = name_index >= 2;
                let pair_equal =
                    equal_ignoring_case(&row.names[name_index % 2], &row.names[name_index % 2 + 2]);
                if !pair_equal {
                    if daylight {
                        if zone.dst_savings() != 0 {
                            state.calendar.set(Field::DstOffset, zone.dst_savings());
                        }
                    } else {
                        state.calendar.set(Field::DstOffset, 0);
                    }
                }
                state.calendar.set_zone(zone);
                return Ok(at + name.len());
            }
        }
        Err(at)
    }
}

/// `±hhmm` after the sign: two hour digits (≤ 23) and two minute digits
/// (≤ 59). Answers the offset (ms) and the end, or the error index.
fn rfc822_offset(text: &[u16], at: usize) -> Result<(i32, usize), usize> {
    let hours = digit_pair(text, at, 23)?;
    let minutes = digit_pair(text, at + 2, 59)?;
    Ok(((hours * 60 + minutes) * 60_000, at + 4))
}

/// `h:mm` or `hh:mm` after `GMT±`.
fn gmt_offset(text: &[u16], at: usize) -> Result<(i32, usize), usize> {
    let first = ascii_digit(text, at).ok_or(at)?;
    let mut position = at + 1;
    let mut hours = first;
    if let Some(second) = ascii_digit(text, position) {
        let combined = first * 10 + second;
        if combined <= 23 {
            hours = combined;
            position += 1;
        }
    }
    if text.get(position) != Some(&u16::from(b':')) {
        return Err(position);
    }
    position += 1;
    // Probed: a missing second digit and minutes over 59 both fail at the
    // second minute digit.
    let minutes = digit_pair(text, position, 59)?;
    Ok(((hours * 60 + minutes) * 60_000, position + 2))
}

fn ascii_digit(text: &[u16], at: usize) -> Option<i32> {
    let unit = *text.get(at)?;
    (u16::from(b'0')..=u16::from(b'9'))
        .contains(&unit)
        .then(|| i32::from(unit - u16::from(b'0')))
}

/// Two ASCII digits at `at` worth at most `max`. Probed: a missing digit
/// fails at its own position, a value over `max` at the second digit.
fn digit_pair(text: &[u16], at: usize, max: i32) -> Result<i32, usize> {
    let tens = ascii_digit(text, at).ok_or(at)?;
    let units = ascii_digit(text, at + 1).ok_or(at + 1)?;
    let value = tens * 10 + units;
    if value > max {
        return Err(at + 1);
    }
    Ok(value)
}

/// `Character.toUpperCase`/`toLowerCase` of the BMP units that map onto
/// ASCII letters (`UnicodeData` simple case mappings).
fn fold(unit: u16) -> (u16, u16) {
    match unit {
        0x0130 => (0x0130, u16::from(b'i')),
        0x0131 => (u16::from(b'I'), 0x0131),
        0x017F => (u16::from(b'S'), 0x017F),
        0x212A => (0x212A, u16::from(b'k')),
        _ => match u8::try_from(unit) {
            Ok(byte) if byte.is_ascii_alphabetic() => (
                u16::from(byte.to_ascii_uppercase()),
                u16::from(byte.to_ascii_lowercase()),
            ),
            _ => (unit, unit),
        },
    }
}

/// `String.regionMatches(true, …)` of one pair of units.
fn same_ignoring_case(left: u16, right: u16) -> bool {
    if left == right {
        return true;
    }
    let (left_upper, left_lower) = fold(left);
    let (right_upper, right_lower) = fold(right);
    left_upper == right_upper || left_lower == right_lower
}

fn region_matches_units(text: &[u16], at: usize, name: &[u16]) -> bool {
    text.get(at..at + name.len()).is_some_and(|region| {
        region
            .iter()
            .zip(name)
            .all(|(&left, &right)| same_ignoring_case(left, right))
    })
}

fn region_matches(text: &[u16], at: usize, name: &str) -> bool {
    let name: Vec<u16> = name.encode_utf16().collect();
    region_matches_units(text, at, &name)
}

fn equal_ignoring_case(left: &[u16], right: &[u16]) -> bool {
    left.len() == right.len() && region_matches_units(left, 0, right)
}

/// The longest full name matching at `at`, else the longest
/// three-letter abbreviation: its index and the length matched.
fn match_name(text: &[u16], at: usize, names: &[&str]) -> Option<(i32, usize)> {
    let longest = |abbreviated: bool| {
        names
            .iter()
            .enumerate()
            .filter_map(|(index, name)| {
                let name = if abbreviated && name.len() > 3 {
                    &name[..3]
                } else {
                    name
                };
                region_matches(text, at, name).then_some((index, name.len()))
            })
            .max_by_key(|&(_, length)| length)
    };
    let (index, length) = longest(false).or_else(|| longest(true))?;
    Some((i32::try_from(index).ok()?, length))
}

/// One row of `zone-names.tsv`: the ID and its long and short standard
/// and daylight names.
struct ZoneNames {
    id: String,
    names: [Vec<u16>; 4],
}

fn zone_names() -> &'static [ZoneNames] {
    static NAMES: OnceLock<Vec<ZoneNames>> = OnceLock::new();
    NAMES.get_or_init(|| {
        probe_rows(include_str!("zone-names.tsv"))
            .map(|(_, row)| {
                let columns: Vec<&str> = row.split('\t').collect();
                let name = |index: usize| -> Vec<u16> {
                    columns
                        .get(index)
                        .map(|name| name.encode_utf16().collect())
                        .unwrap_or_default()
                };
                ZoneNames {
                    id: columns[0].to_owned(),
                    names: [name(1), name(2), name(3), name(4)],
                }
            })
            .collect()
    })
}

/// A number `DecimalFormat` parsed: a `long` when integral and in range,
/// else a `double`.
enum Number {
    Long(i64),
    Double(f64),
}

impl Number {
    /// `Number.intValue()`.
    fn int_value(&self) -> i32 {
        match *self {
            #[allow(
                clippy::cast_possible_truncation,
                reason = "Long.intValue keeps the low 32 bits"
            )]
            Self::Long(value) => value as i32,
            #[allow(
                clippy::cast_possible_truncation,
                reason = "Double.intValue saturates, NaN to 0, as `as` does"
            )]
            Self::Double(value) => value as i32,
        }
    }
}

/// `DecimalFormat` integer parsing at `at` (no grouping, integer only):
/// `-`, `NaN`, `∞`, Unicode decimal digits, an `E` exponent. Answers
/// `intValue()` and the end index.
pub(super) fn parse_integer(text: &[u16], at: usize) -> Option<(i32, usize)> {
    if region_exact(text, at, "NaN") {
        return Some((0, at + 3));
    }
    let negative = text.get(at) == Some(&u16::from(b'-'));
    let mut position = at + usize::from(negative);
    if text.get(position) == Some(&0x221E) {
        let value = if negative { i32::MIN } else { i32::MAX };
        return Some((value, position + 1));
    }
    let digits_start = position;
    let mut digits: Vec<u8> = Vec::new();
    while let Some(digit) = text.get(position).copied().and_then(java_decimal_digit) {
        digits.push(u8::try_from(digit).ok()?);
        position += 1;
    }
    if position == digits_start {
        return None;
    }
    // Probed: the exponent is read as a `long` (one that overflows is not
    // read at all) and then counts only in its low 32 bits.
    let mut exponent: i32 = 0;
    if text.get(position) == Some(&u16::from(b'E')) {
        let mut after = position + 1;
        let exponent_negative = text.get(after) == Some(&u16::from(b'-'));
        after += usize::from(exponent_negative);
        let exponent_start = after;
        let mut value: Option<i64> = Some(0);
        while let Some(digit) = text.get(after).copied().and_then(java_decimal_digit) {
            // Accumulated with its sign, so that `long`'s minimum reads.
            let digit = if exponent_negative {
                -i64::from(digit)
            } else {
                i64::from(digit)
            };
            value = value
                .and_then(|value| value.checked_mul(10))
                .and_then(|value| value.checked_add(digit));
            after += 1;
        }
        if let (true, Some(value)) = (after > exponent_start, value) {
            #[allow(
                clippy::cast_possible_truncation,
                reason = "probed: only the low 32 bits of the exponent count"
            )]
            {
                exponent = value as i32;
            }
            position = after;
        }
    }
    let number = to_number(&digits, exponent, negative);
    Some((number.int_value(), position))
}

fn region_exact(text: &[u16], at: usize, word: &str) -> bool {
    let word: Vec<u16> = word.encode_utf16().collect();
    text.get(at..at + word.len()) == Some(&word[..])
}

/// The value of `0.SIGNIFICANT × 10^(n + exponent)`, `n` the number of
/// significant digits and the sum in 32 bits (probed), with a sign, as
/// `DecimalFormat` returns it: a `Long` when integral and in range.
fn to_number(digits: &[u8], exponent: i32, negative: bool) -> Number {
    let significant: Vec<u8> = digits
        .iter()
        .copied()
        .skip_while(|&digit| digit == 0)
        .collect();
    if significant.is_empty() {
        return if negative {
            Number::Double(-0.0)
        } else {
            Number::Long(0)
        };
    }
    let point_position = i32::try_from(significant.len())
        .unwrap_or(i32::MAX)
        .wrapping_add(exponent);
    let trailing_zeros = significant
        .iter()
        .rev()
        .take_while(|&&digit| digit == 0)
        .count();
    let kept = &significant[..significant.len() - trailing_zeros];
    if let Ok(scale) =
        usize::try_from(i64::from(point_position) - i64::try_from(kept.len()).unwrap_or(i64::MAX))
    {
        let mut value: i128 = 0;
        let mut fits = true;
        for &digit in kept.iter().chain(std::iter::repeat_n(&0, scale.min(20))) {
            value = value * 10 + i128::from(digit);
            if value > i128::from(i64::MAX) + 1 {
                fits = false;
                break;
            }
        }
        if fits && scale <= 20 {
            let signed = if negative { -value } else { value };
            if let Ok(long) = i64::try_from(signed) {
                return Number::Long(long);
            }
        }
    }
    let text: String = significant
        .iter()
        .map(|&digit| char::from(b'0' + digit))
        .collect();
    let magnitude: f64 = format!("0.{text}e{point_position}")
        .parse()
        .unwrap_or(f64::INFINITY);
    Number::Double(if negative { -magnitude } else { magnitude })
}
