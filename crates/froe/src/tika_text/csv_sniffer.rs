//! `org.apache.tika.parser.csv.CSVSniffer` (tika-parsers 1.28.5) as
//! `TextAndCSVParser` runs it: for `,` then `\t`, mark the reader 20 000
//! characters ahead, read rows through a two-character `PushbackReader`
//! until the mark limit, a quoting error or the end, score the column-count
//! consistency, and reset.

use crate::java_charset::stream::BufferedReader;

/// `TextAndCSVParser.DEFAULT_MARK_LIMIT`.
const MARK_LIMIT: usize = 20_000;
/// `TextAndCSVParser.DEFAULT_DELIMITERS`.
const DELIMITERS: [u16; 2] = [b',' as u16, b'\t' as u16];
/// `minConfidence`.
const MIN_CONFIDENCE: f64 = 0.5;

const QUOTE: u16 = b'"' as u16;
const NEW_LINE: u16 = b'\n' as u16;
const CARRIAGE_RETURN: u16 = b'\r' as u16;
const SPACE: u16 = b' ' as u16;

/// What the sniffer decided.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Sniffed {
    /// `CSVResult.TEXT`.
    Text,
    /// A table with this delimiter (`text/csv` for `,`, `text/tsv` for a
    /// tab).
    Delimited(u16),
}

/// The exceptions that end a sniff.
enum Stop {
    /// `HitMarkLimitException`.
    MarkLimit,
    /// `UnsurprisingEOF`.
    Unsurprising,
    /// `EOFException`.
    Eof,
}

/// One `Snifflet`.
struct Snifflet<'reader, 'data> {
    reader: &'reader mut BufferedReader<'data>,
    pushed: Vec<u16>,
    delimiter: u16,
    row_lengths: std::collections::HashMap<usize, usize>,
    chars_read: usize,
    columns: usize,
    encapsulated: usize,
    parse_exception: bool,
}

impl<'reader, 'data> Snifflet<'reader, 'data> {
    fn new(reader: &'reader mut BufferedReader<'data>, delimiter: u16) -> Self {
        Self {
            reader,
            pushed: Vec::new(),
            delimiter,
            row_lengths: std::collections::HashMap::new(),
            chars_read: 0,
            columns: 0,
            encapsulated: 0,
            parse_exception: false,
        }
    }

    /// `read(reader)`: `Ok(None)` at the end.
    fn read(&mut self) -> Result<Option<u16>, Stop> {
        if self.chars_read >= MARK_LIMIT - 1 {
            return Err(Stop::MarkLimit);
        }
        let unit = match self.pushed.pop() {
            Some(unit) => Some(unit),
            None => self.reader.read(),
        };
        if unit.is_some() {
            self.chars_read += 1;
        }
        Ok(unit)
    }

    /// `unread(reader, c)`.
    fn unread(&mut self, unit: Option<u16>) {
        if let Some(unit) = unit {
            self.pushed.push(unit);
            self.chars_read -= 1;
        }
    }

    fn end_column(&mut self) {
        self.columns += 1;
    }

    fn end_row(&mut self) {
        *self.row_lengths.entry(self.columns).or_insert(0) += 1;
        self.columns = 0;
    }

    /// `consumeSpaceCharacters`.
    fn consume_spaces(&mut self) -> Result<(), Stop> {
        let mut unit = self.read()?;
        while unit == Some(SPACE) {
            unit = self.read()?;
        }
        if unit.is_none() {
            return Err(Stop::Unsurprising);
        }
        self.unread(unit);
        Ok(())
    }

    /// `consumeNewLines`.
    fn consume_new_lines(&mut self) -> Result<(), Stop> {
        let mut unit = self.read()?;
        while matches!(unit, Some(NEW_LINE | CARRIAGE_RETURN)) {
            unit = self.read()?;
        }
        if unit.is_none() {
            return Err(Stop::Eof);
        }
        self.unread(unit);
        Ok(())
    }

    /// `consumeQuoted`: whether the cell was correctly encapsulated.
    fn consume_quoted(&mut self) -> Result<bool, Stop> {
        while let Some(unit) = self.read()? {
            if unit != QUOTE {
                continue;
            }
            let next = self.read()?;
            match next {
                None => {
                    self.encapsulated += 1;
                    self.end_column();
                    return Err(Stop::Unsurprising);
                }
                Some(QUOTE) => {}
                Some(_) => {
                    self.encapsulated += 1;
                    self.end_column();
                    self.unread(next);
                    self.consume_spaces()?;
                    let after = self.read()?;
                    match after {
                        None => return Err(Stop::Unsurprising),
                        Some(NEW_LINE | CARRIAGE_RETURN) => {
                            self.unread(after);
                            return Ok(true);
                        }
                        Some(other) if other != self.delimiter => {
                            self.unread(after);
                            return Ok(false);
                        }
                        Some(_) => {
                            self.unread(after);
                            return Ok(true);
                        }
                    }
                }
            }
        }
        Err(Stop::Eof)
    }

    /// The loop of `sniff`, with `lastC` kept in `last` across a throw.
    fn rows(&mut self, last: &mut Option<u16>, unquoted: &mut usize) -> Result<(), Stop> {
        let mut unit = self.read()?;
        while let Some(current) = unit {
            if current == QUOTE {
                *unquoted = 0;
                let misplaced = last.is_some_and(|previous| {
                    previous != self.delimiter
                        && previous != NEW_LINE
                        && previous != CARRIAGE_RETURN
                });
                if misplaced {
                    self.parse_exception = true;
                    return Ok(());
                }
                if !self.consume_quoted()? {
                    self.parse_exception = true;
                    return Ok(());
                }
            } else if current == self.delimiter {
                *unquoted = 0;
                self.end_column();
                self.consume_spaces()?;
            } else if current == NEW_LINE || current == CARRIAGE_RETURN {
                if *unquoted > 0 {
                    self.end_column();
                }
                *unquoted = 0;
                self.end_row();
                self.consume_new_lines()?;
            } else {
                *unquoted += 1;
            }
            *last = Some(current);
            unit = self.read()?;
        }
        Ok(())
    }

    /// `sniff(reader)`: the confidence for this delimiter. The caller
    /// resets the reader.
    fn sniff(mut self) -> f64 {
        let mut last = None;
        let mut unquoted = 0;
        let (mut hit_mark_limit, mut eof) = (false, false);
        match self.rows(&mut last, &mut unquoted) {
            Ok(()) if self.parse_exception => return -1.0,
            Ok(()) | Err(Stop::Unsurprising) => {}
            Err(Stop::MarkLimit) => hit_mark_limit = true,
            Err(Stop::Eof) => eof = true,
        }
        if !hit_mark_limit && !eof && !matches!(last, Some(NEW_LINE | CARRIAGE_RETURN)) {
            self.end_column();
            self.end_row();
        }
        self.confidence()
    }

    /// `getConfidence()`.
    fn confidence(&self) -> f64 {
        if self.parse_exception {
            return -1.0;
        }
        let mut confidence = self.column_count_consistency();
        if self.encapsulated > 0 {
            confidence += 1.0 - 1.0 / java_pow(self.encapsulated, Exponent::Fifth);
        }
        confidence.min(1.0)
    }

    /// `calculateColumnCountConsistency()`.
    fn column_count_consistency(&self) -> f64 {
        let mut max = None;
        let mut total = 0;
        for (&columns, &count) in &self.row_lengths {
            if columns > 1 && max.is_none_or(|max| count > max) {
                max = Some(count);
            }
            total += count;
        }
        let Some(max) = max else {
            return 0.0;
        };
        if total < 3 {
            return 0.0;
        }
        let consistency = count_f64(max) / count_f64(total);
        (1.0 - 1.0 / java_pow(total, Exponent::ThreeTenths)) * consistency
    }
}

/// A count as Java's `(double)` of an `int`: exact, counts being bounded
/// by the 20 000-character window.
fn count_f64(count: usize) -> f64 {
    f64::from(u32::try_from(count).expect("a count within the sniffing window"))
}

/// The two exponents the confidence raises counts to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Exponent {
    /// `0.3`, for the row count.
    ThreeTenths,
    /// `0.2`, for the encapsulated-cell count.
    Fifth,
}

/// How far `HotSpot`'s `Math.pow(n, 0.3)` and `Math.pow(n, 0.2)` lie from
/// [`own_pow`], in units in the last place, for n = 1..=20 000: one signed
/// byte each, in that order (`tests/fixtures/tika_text/README.md`).
const POW_DELTAS: &[u8] = include_bytes!("data/pow-deltas.bin");

/// fdlibm's `ln2_hi` and `ln2_lo`, as the generator writes them.
const LN2_HI: f64 = f64::from_bits(0x3fe6_2e42_fee0_0000);
const LN2_LO: f64 = f64::from_bits(0x3dea_39ef_3579_3c76);
const SQRT2: f64 = std::f64::consts::SQRT_2;

/// `pow` from IEEE basic operations alone, computed exactly as the
/// generator's `ownPow` computes it: the same on every platform, unlike
/// the platform's `pow`, and never more than a few units from
/// `Math.pow`.
fn own_pow(n: usize, exponent: f64) -> f64 {
    own_exp(exponent * own_ln(n))
}

fn own_ln(n: usize) -> f64 {
    let bits = count_f64(n).to_bits();
    let mut k = ((bits >> 52) & 0x7ff) as i32 - 1023;
    let mut m = f64::from_bits((bits & 0x000f_ffff_ffff_ffff) | 0x3ff0_0000_0000_0000);
    if m > SQRT2 {
        m /= 2.0;
        k += 1;
    }
    let s = (m - 1.0) / (m + 1.0);
    let s2 = s * s;
    let mut sum = 0.0;
    for i in (0..=30).rev() {
        sum = sum * s2 + 1.0 / f64::from(2 * i + 1);
    }
    2.0 * s * sum + f64::from(k) * LN2_LO + f64::from(k) * LN2_HI
}

fn own_exp(t: f64) -> f64 {
    let k = (t / (LN2_HI + LN2_LO) + 0.5).floor() as i32;
    let r = (t - f64::from(k) * LN2_HI) - f64::from(k) * LN2_LO;
    let mut sum = 0.0;
    for i in (1..=25).rev() {
        sum = 1.0 + sum * r / f64::from(i);
    }
    sum * f64::from_bits(((i64::from(k) + 1023) as u64) << 52)
}

/// `Math.pow(n, exponent)` as the image's JVM answers it.
pub(crate) fn java_pow(n: usize, exponent: Exponent) -> f64 {
    let (value, offset) = match exponent {
        Exponent::ThreeTenths => (0.3, 0),
        Exponent::Fifth => (0.2, 1),
    };
    let own = own_pow(n, value);
    match n
        .checked_sub(1)
        .map(|index| 2 * index + offset)
        .and_then(|at| POW_DELTAS.get(at))
    {
        Some(&delta) => f64::from_bits(own.to_bits().wrapping_add_signed(i64::from(delta as i8))),
        // Beyond the window a sniff can count; never reached.
        None => own,
    }
}

/// `CSVSniffer.getBest(reader, metadata)` with the parser's defaults,
/// leaving `reader` where it was.
///
/// # Panics
///
/// If the reader's mark were invalidated, which the 20 000-character
/// read-ahead limit rules out (a `Snifflet` stops one character short).
pub(crate) fn best(reader: &mut BufferedReader<'_>) -> Sniffed {
    let mut results: Vec<(f64, u16)> = Vec::new();
    for delimiter in DELIMITERS {
        reader.mark(MARK_LIMIT);
        let confidence = Snifflet::new(reader, delimiter).sniff();
        reader.reset().expect("the sniffer stays within its mark");
        results.push((confidence, delimiter));
    }
    // `Collections.sort` by descending confidence, stable.
    results.sort_by(|a, b| b.0.total_cmp(&a.0));
    let (confidence, delimiter) = results[0];
    if confidence < MIN_CONFIDENCE {
        Sniffed::Text
    } else {
        Sniffed::Delimited(delimiter)
    }
}
