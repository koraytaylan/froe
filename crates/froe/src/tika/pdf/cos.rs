//! `PDFBox`'s COS object model (`org.apache.pdfbox.cos`), as the PDF port
//! shares it between the parser, the font code and the text engine.
//!
//! Objects are held as the parser produced them, references unresolved;
//! [`Objects::resolve`] follows a reference the way `COSObject.getObject`
//! does, so a dangling reference is `null`. A stream's bytes are the
//! encoded (filtered) bytes, already decrypted.

use std::collections::HashMap;
use std::rc::Rc;

use crate::java_hash::JavaKey;
use crate::tika::sink::Halt;

/// `COSObjectKey`: object number and generation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct ObjectKey {
    /// The object number.
    pub(crate) number: u64,
    /// The generation number.
    pub(crate) generation: u32,
}

/// The generation of a bare `R`'s key: `-1`, which only an array's
/// `n -1 R` also gives.
const BARE_GENERATION: u32 = u32::MAX;
/// The high bits of a bare `R`'s key number: a negative object number no
/// file is expected to spell (`n -1 R` with `n` in this band would read as
/// a bare `R`).
const BARE_NUMBER: u64 = 0xB0B0_0000_0000_0000;
/// The bits below [`BARE_NUMBER`] that number the bare `R`s.
const BARE_INDEX: u64 = (1 << 48) - 1;

impl ObjectKey {
    /// A key of its own for a bare `R` parsed as a value
    /// (`new COSObject(null)`): no parsed object has it, so it resolves to
    /// `null` unless the parser gives it an object (`parseDictObjects`
    /// sets one on the `COSObject` it reaches).
    pub(crate) fn bare() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let index = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Self {
            number: BARE_NUMBER | (index & BARE_INDEX),
            generation: BARE_GENERATION,
        }
    }

    /// Whether this is a bare `R`'s key.
    pub(crate) fn is_bare(self) -> bool {
        self.generation == BARE_GENERATION && self.number & !BARE_INDEX == BARE_NUMBER
    }

    /// `new COSObjectKey(cosObject)`: the object number and generation
    /// the `COSObject` reports, `0 0` for a bare `R`.
    pub(crate) fn java_key(self) -> Self {
        if self.is_bare() {
            Self {
                number: 0,
                generation: 0,
            }
        } else {
            self
        }
    }
}

/// `COSObjectKey.hashCode`: `Long.hashCode` of the number shifted left by
/// four plus the generation; `compareTo`: by number, then generation.
/// Both are Java's signed `long` and `int`.
impl JavaKey for ObjectKey {
    fn hash_code(&self) -> i32 {
        let combined = (self.number as i64)
            .wrapping_shl(4)
            .wrapping_add(i64::from(self.generation as i32));
        combined.hash_code()
    }

    fn compare_to(&self, other: &Self) -> std::cmp::Ordering {
        (self.number as i64)
            .cmp(&(other.number as i64))
            .then((self.generation as i32).cmp(&(other.generation as i32)))
    }
}

impl crate::java_hash::StoredKey for ObjectKey {
    type View = Self;
}

/// A COS object.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Object {
    /// `COSNull`.
    Null,
    /// `COSBoolean`.
    Boolean(bool),
    /// `COSInteger` (a Java `long`).
    Integer(i64),
    /// `COSFloat`: its `BigDecimal`'s values.
    Real(Real),
    /// `COSName`: the name as `PDFBox` decodes its bytes.
    Name(Rc<str>),
    /// `COSString`: its bytes.
    String(Rc<[u8]>),
    /// `COSArray`.
    Array(Rc<Vec<Object>>),
    /// `COSDictionary`.
    Dictionary(Rc<Dictionary>),
    /// `COSStream`.
    Stream(Rc<Stream>),
    /// An indirect reference, `n g R` (a `COSObject`; a bare `R` has a
    /// key of its own, see [`ObjectKey::bare`]).
    Reference(ObjectKey),
}

impl Object {
    /// `COSNumber.floatValue`, for an integer or a real.
    pub(crate) fn as_f32(&self) -> Option<f32> {
        match self {
            #[expect(
                clippy::cast_precision_loss,
                reason = "COSInteger.floatValue is Java's (float) long"
            )]
            Self::Integer(value) => Some(*value as f32),
            Self::Real(real) => Some(real.value),
            _ => None,
        }
    }

    /// `COSNumber.intValue`: `(int) longValue` for an integer,
    /// `BigDecimal.intValue` (the low 32 bits of the truncated value) for a
    /// real.
    pub(crate) fn as_i32(&self) -> Option<i32> {
        self.as_i64().map(|value| value as i32)
    }

    /// `COSNumber.longValue`: an integer's value, a real's
    /// `BigDecimal.longValue`.
    pub(crate) fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Integer(value) => Some(*value),
            Self::Real(real) => Some(real.long),
            _ => None,
        }
    }

    /// The name, if this is one.
    pub(crate) fn as_name(&self) -> Option<&str> {
        match self {
            Self::Name(name) => Some(name),
            _ => None,
        }
    }

    /// The dictionary, if this is one — a stream's included.
    pub(crate) fn as_dictionary(&self) -> Option<&Dictionary> {
        match self {
            Self::Dictionary(dictionary) => Some(dictionary),
            Self::Stream(stream) => Some(&stream.dictionary),
            _ => None,
        }
    }
}

/// A `COSFloat`'s `BigDecimal`, as the values `PDFBox` reads from it.
#[derive(Clone, Debug)]
pub(crate) struct Real {
    /// `floatValue()`, after `checkMinMaxValues`.
    pub(crate) value: f32,
    /// `doubleValue()`.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "COSFloat.doubleValue: kept with the BigDecimal's other values; no ported path reads it yet"
        )
    )]
    pub(crate) double: f64,
    /// `longValue()`: the low 64 bits of the truncated value (`intValue()`
    /// is its low 32 bits).
    pub(crate) long: i64,
    /// `valueAsString`, which `toString` writes: the parsed text (after
    /// its repairs), or the plain digits of a replaced or `float` value.
    pub(crate) text: Rc<str>,
}

impl PartialEq for Real {
    /// `COSFloat.equals`: the `floatToIntBits` of the float values.
    fn eq(&self, other: &Self) -> bool {
        self.value.to_bits() == other.value.to_bits()
    }
}

/// The unscaled digits of `Float.MAX_VALUE` as `BigDecimal.valueOf(double)`
/// holds it after `checkMinMaxValues` (`3.4028234663852886E38`).
const MAXIMUM_DIGITS: &str = "34028234663852886";

impl Real {
    /// `new BigDecimal(text)` then `checkMinMaxValues`, `None` where the
    /// constructor throws `NumberFormatException`: an optional sign, digits
    /// with at most one `.`, an optional `e`/`E` exponent of at most ten
    /// significant digits, and a scale within `int`.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let decimal = Decimal::parse(text)?;
        if decimal.is_zero() {
            return Some(Self {
                value: 0.0,
                double: 0.0,
                long: 0,
                text: Rc::from(text),
            });
        }
        let parsed: f32 = text.parse().ok()?;
        let double: f64 = text.parse().ok()?;
        if parsed.is_infinite() && double.abs() > f64::from(f32::MAX) {
            let maximum = Decimal {
                negative: parsed < 0.0,
                digits: MAXIMUM_DIGITS.as_bytes().to_vec(),
                exponent: 22,
            };
            let sign = if parsed < 0.0 { -1.0 } else { 1.0 };
            return Some(Self {
                value: sign * f32::MAX,
                double: f64::from(sign * f32::MAX),
                long: maximum.truncated_low_bits(),
                text: Rc::from(remove_null_digits(maximum.plain_string())),
            });
        }
        if parsed == 0.0 && double != 0.0 && double.abs() < f64::from(f32::MIN_POSITIVE) {
            // `BigDecimal.valueOf(0.0f)`.
            return Some(Self {
                value: 0.0,
                double: 0.0,
                long: 0,
                text: Rc::from("0.0"),
            });
        }
        Some(Self {
            value: parsed,
            double,
            long: decimal.truncated_low_bits(),
            text: Rc::from(text),
        })
    }

    /// `new COSFloat(float)`: the `BigDecimal` of `String.valueOf(value)`
    /// (the shortest decimal that reads back as the float), whose plain
    /// digits are its text. A non-finite float (where `PDFBox` throws
    /// `NumberFormatException`) keeps the float and a zero `long`.
    pub(crate) fn from_f32(value: f32) -> Self {
        let java = java_float_string(value);
        match (Decimal::parse(&java), Self::parse(&java)) {
            (Some(decimal), Some(real)) => Self {
                text: Rc::from(remove_null_digits(decimal.plain_string())),
                ..real
            },
            _ => Self {
                value,
                double: f64::from(value),
                long: 0,
                text: Rc::from(java),
            },
        }
    }
}

/// `COSFloat.removeNullDigits`: trailing fraction zeros dropped, but never
/// the one of a `.0` ending.
fn remove_null_digits(mut plain: String) -> String {
    if plain.contains('.') && !plain.ends_with(".0") {
        while plain.ends_with('0') && !plain.ends_with(".0") {
            plain.pop();
        }
    }
    plain
}

/// Java's `Float.toString`: the crate's one implementation,
/// [`crate::java_number::float_to_string`].
pub(crate) fn java_float_string(value: f32) -> String {
    crate::java_number::float_to_string(value)
}

/// A decimal as `BigDecimal` holds it: `digits × 10^exponent`.
struct Decimal {
    /// The sign.
    negative: bool,
    /// The unscaled value's ASCII digits.
    digits: Vec<u8>,
    /// The negated scale.
    exponent: i64,
}

impl Decimal {
    /// `BigDecimal(String)`'s grammar and its `int` scale.
    fn parse(text: &str) -> Option<Self> {
        let bytes = text.as_bytes();
        let negative = bytes.first() == Some(&b'-');
        let mut index = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
        let (mut digits, mut fraction, mut dot) = (Vec::new(), 0_i64, false);
        while let Some(&byte) = bytes.get(index) {
            if byte.is_ascii_digit() {
                digits.push(byte);
                fraction += i64::from(dot);
            } else if byte == b'.' && !dot {
                dot = true;
            } else {
                break;
            }
            index += 1;
        }
        if digits.is_empty() {
            return None;
        }
        let exponent = match bytes.get(index) {
            None => 0,
            Some(b'e' | b'E') => Self::parse_exponent(&text[index + 1..])?,
            Some(_) => return None,
        };
        let scale = fraction - exponent;
        i32::try_from(scale).ok()?;
        Some(Self {
            negative,
            digits,
            exponent: -scale,
        })
    }

    /// The exponent `new BigDecimal(String)` accepts (observed, as
    /// `crate::java_number`'s probes pin it): a sign, then at most ten
    /// digits once leading zeros beyond that are skipped.
    fn parse_exponent(text: &str) -> Option<i64> {
        let negative = text.starts_with('-');
        let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
        if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        let zeros = digits.len() - digits.trim_start_matches('0').len();
        let significant = &digits[zeros.min(digits.len().saturating_sub(10))..];
        if significant.len() > 10 {
            return None;
        }
        let value: i64 = significant.parse().ok()?;
        Some(if negative { -value } else { value })
    }

    /// `toPlainString()`.
    fn plain_string(&self) -> String {
        let trimmed = std::str::from_utf8(&self.digits)
            .unwrap_or_default()
            .trim_start_matches('0');
        let unscaled = if trimmed.is_empty() { "0" } else { trimmed };
        let sign = if self.negative && !self.is_zero() {
            "-"
        } else {
            ""
        };
        if self.exponent >= 0 {
            if self.is_zero() && self.exponent > 0 {
                return "0".to_owned();
            }
            let zeros = usize::try_from(self.exponent).unwrap_or_default();
            return format!("{sign}{unscaled}{}", "0".repeat(zeros));
        }
        let scale = usize::try_from(-self.exponent).unwrap_or_default();
        if unscaled.len() > scale {
            let (whole, fraction) = unscaled.split_at(unscaled.len() - scale);
            format!("{sign}{whole}.{fraction}")
        } else {
            format!("{sign}0.{}{unscaled}", "0".repeat(scale - unscaled.len()))
        }
    }

    /// Whether the unscaled value is zero (`BigDecimal` has no `-0`).
    fn is_zero(&self) -> bool {
        self.digits.iter().all(|&digit| digit == b'0')
    }

    /// `toBigInteger().longValue()`: the value truncated toward zero, its
    /// low 64 bits. Past 64 trailing zeros the low bits are all zero
    /// (`10^64` is a multiple of `2^64`).
    fn truncated_low_bits(&self) -> i64 {
        let kept = if self.exponent < 0 {
            let dropped = usize::try_from(-self.exponent).unwrap_or(usize::MAX);
            &self.digits[..self.digits.len().saturating_sub(dropped)]
        } else {
            &self.digits[..]
        };
        let mut value = kept.iter().fold(0_u64, |value, &digit| {
            value.wrapping_mul(10).wrapping_add(u64::from(digit - b'0'))
        });
        for _ in 0..self.exponent.clamp(0, 64) {
            value = value.wrapping_mul(10);
        }
        let value = value as i64;
        if self.negative {
            value.wrapping_neg()
        } else {
            value
        }
    }
}

/// Entry count above which [`Dictionary`] maintains a hash index.
const DICTIONARY_INDEX_THRESHOLD: usize = 32;

/// `COSDictionary`: entries in insertion order, as `SmallMap` and
/// `LinkedHashMap` keep them; setting an existing key keeps its place.
#[derive(Clone, Debug, Default)]
pub(crate) struct Dictionary {
    entries: Vec<(Rc<str>, Object)>,
    #[expect(
        clippy::box_collection,
        reason = "keeps Dictionary stack frame to one pointer for small and recursive dictionaries"
    )]
    index: Option<Box<HashMap<Rc<str>, usize>>>,
}

impl PartialEq for Dictionary {
    fn eq(&self, other: &Self) -> bool {
        self.entries == other.entries
    }
}

impl Dictionary {
    /// An empty dictionary.
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Locates `key` in `entries` using the hash index when active.
    fn find_index(&self, key: &str) -> Option<usize> {
        if let Some(index) = &self.index {
            index.get(key).copied()
        } else {
            self.entries.iter().position(|(name, _)| &**name == key)
        }
    }

    /// Rebuilds or clears the hash index to match `entries`.
    fn rebuild_index(&mut self) {
        if self.entries.len() > DICTIONARY_INDEX_THRESHOLD {
            let mut index = HashMap::with_capacity(self.entries.len());
            for (pos, (name, _)) in self.entries.iter().enumerate() {
                index.insert(Rc::clone(name), pos);
            }
            self.index = Some(Box::new(index));
        } else {
            self.index = None;
        }
    }

    /// `setItem`: replaces in place or appends. `PDFBox` drops a key set to
    /// `null` (`setItem(key, null)` removes), but a parsed `/Key null`
    /// entry is kept as `COSNull`; callers pass [`Object::Null`] for that.
    pub(crate) fn set(&mut self, key: &str, value: Object) {
        if let Some(pos) = self.find_index(key) {
            self.entries[pos].1 = value;
        } else {
            let key: Rc<str> = Rc::from(key);
            let pos = self.entries.len();
            self.entries.push((Rc::clone(&key), value));
            if let Some(index) = &mut self.index {
                index.insert(key, pos);
            } else if self.entries.len() > DICTIONARY_INDEX_THRESHOLD {
                self.rebuild_index();
            }
        }
    }

    /// `getItem`: the value as stored, references unresolved.
    pub(crate) fn get(&self, key: &str) -> Option<&Object> {
        self.find_index(key).map(|pos| &self.entries[pos].1)
    }

    /// The value as stored, to change in place.
    pub(crate) fn get_mut(&mut self, key: &str) -> Option<&mut Object> {
        self.find_index(key).map(|pos| &mut self.entries[pos].1)
    }

    /// `containsKey`.
    pub(crate) fn contains(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    /// Removes `key` if present, preserving the order of remaining entries.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "COSDictionary mutation helper; index stays synchronized"
        )
    )]
    pub(crate) fn remove(&mut self, key: &str) -> Option<Object> {
        let pos = self.find_index(key)?;
        let (_, removed) = self.entries.remove(pos);
        if let Some(index) = &mut self.index {
            if self.entries.len() <= DICTIONARY_INDEX_THRESHOLD {
                self.index = None;
            } else {
                index.remove(key);
                for (name, _) in &self.entries[pos..] {
                    if let Some(slot) = index.get_mut(name) {
                        *slot -= 1;
                    }
                }
            }
        }
        Some(removed)
    }

    /// Removes all entries from the dictionary.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "COSDictionary mutation helper; index stays synchronized"
        )
    )]
    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.index = None;
    }

    /// Retains only the entries specified by the predicate, preserving order.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "COSDictionary mutation helper; index stays synchronized"
        )
    )]
    pub(crate) fn retain(&mut self, mut keep: impl FnMut(&str, &Object) -> bool) {
        self.entries.retain(|(name, value)| keep(name, value));
        self.rebuild_index();
    }

    /// Drains all entries in order, clearing the dictionary and its index.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "COSDictionary mutation helper; index stays synchronized"
        )
    )]
    pub(crate) fn drain(&mut self) -> std::vec::Drain<'_, (Rc<str>, Object)> {
        self.index = None;
        self.entries.drain(..)
    }

    /// The entries in order.
    pub(crate) fn entries(&self) -> impl Iterator<Item = (&str, &Object)> {
        self.entries.iter().map(|(name, value)| (&**name, value))
    }

    /// Whether there are no entries.
    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// `COSStream`: its dictionary and its encoded bytes.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Stream {
    /// The stream dictionary.
    pub(crate) dictionary: Dictionary,
    /// The bytes between `stream` and `endstream`, decrypted, still
    /// filtered.
    pub(crate) data: Rc<[u8]>,
}

/// Why `PDFBox` stops: an exception the port reproduces, or a path the
/// port does not have.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PdfError {
    /// An `IOException` (or subclass) with its message, as `PDFBox`
    /// throws it.
    Io(String),
    /// Anything else `PDFBox` would throw that is not an `IOException`
    /// (`RuntimeException`s, `Error`s): Tika wraps it, Oak fails.
    Runtime(String),
    /// A path whose outcome in the image depends on the cause (the JVM's
    /// stack or heap, a loop that never ends): a decided refusal.
    Undecidable(crate::tika::Undecidable, String),
    /// The content handler threw (`SAXException`): the write limit, or a
    /// `SecureContentHandler` or `SafeContentHandler` verdict. `PDFBox` and
    /// Tika wrap and sometimes defer it, but Oak's verdict follows the
    /// [`Halt`] itself.
    Handler(Halt),
}

impl From<Halt> for PdfError {
    fn from(halt: Halt) -> Self {
        Self::Handler(halt)
    }
}

/// The result type of the PDF port.
pub(crate) type PdfResult<T> = Result<T, PdfError>;

/// The document's objects: every object the parser has loaded, by key.
/// An entry is an error when `PDFBox` would throw on dereferencing it.
#[derive(Debug, Default)]
pub(crate) struct Objects {
    /// The objects, by key.
    pub(crate) table: HashMap<ObjectKey, PdfResult<Object>>,
}

impl Objects {
    /// `COSObject.getObject`: a reference's target (`null` when absent),
    /// any other object itself.
    pub(crate) fn resolve(&self, object: &Object) -> PdfResult<Object> {
        match object {
            Object::Reference(key) => match self.table.get(key) {
                Some(Ok(target)) => Ok(target.clone()),
                Some(Err(error)) => Err(error.clone()),
                None => Ok(Object::Null),
            },
            other => Ok(other.clone()),
        }
    }

    /// `COSDictionary.getDictionaryObject(key)`: the resolved value, with
    /// `COSNull` answered as absent.
    pub(crate) fn lookup(&self, dictionary: &Dictionary, key: &str) -> PdfResult<Option<Object>> {
        let Some(value) = dictionary.get(key) else {
            return Ok(None);
        };
        Ok(match self.resolve(value)? {
            Object::Null => None,
            resolved => Some(resolved),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dictionary_index_activates_lazily_and_tracks_mutations() {
        let mut dict = Dictionary::new();
        for i in 0..DICTIONARY_INDEX_THRESHOLD {
            dict.set(&format!("k{i}"), Object::Integer(i as i64));
        }
        assert!(dict.index.is_none());

        dict.set("k32", Object::Integer(32));
        assert!(dict.index.is_some());
        assert_eq!(dict.get("k0"), Some(&Object::Integer(0)));
        assert_eq!(dict.get("k32"), Some(&Object::Integer(32)));

        assert_eq!(dict.remove("k0"), Some(Object::Integer(0)));
        assert!(dict.index.is_none());
        assert_eq!(dict.get("k0"), None);
        assert_eq!(dict.get("k32"), Some(&Object::Integer(32)));

        dict.set("k33", Object::Integer(33));
        assert!(dict.index.is_some());

        dict.retain(|key, _| key == "k1" || key == "k33");
        assert!(dict.index.is_none());
        let keys: Vec<&str> = dict.entries().map(|(k, _)| k).collect();
        assert_eq!(keys, vec!["k1", "k33"]);

        let drained: Vec<(Rc<str>, Object)> = dict.drain().collect();
        assert_eq!(drained.len(), 2);
        assert!(dict.is_empty());
        assert!(dict.index.is_none());

        dict.set("a", Object::Integer(1));
        dict.clear();
        assert!(dict.is_empty());
        assert!(dict.index.is_none());
    }

    #[test]
    fn dictionary_50k_keys_preserves_order_and_handles_updates_removals_and_eq() {
        const COUNT: usize = 50_000;
        let mut dict = Dictionary::new();
        for i in 0..COUNT {
            dict.set(&format!("key_{i}"), Object::Integer(i as i64));
        }
        assert!(dict.index.is_some());

        // Update existing keys via `set` and `get_mut`; insertion order must hold.
        dict.set("key_0", Object::Integer(1_000_000));
        dict.set("key_25000", Object::Integer(2_000_000));
        *dict.get_mut("key_49999").expect("last key exists") = Object::Integer(3_000_000);

        assert_eq!(dict.get("key_0"), Some(&Object::Integer(1_000_000)));
        assert_eq!(dict.get("key_25000"), Some(&Object::Integer(2_000_000)));
        assert_eq!(dict.get("key_49999"), Some(&Object::Integer(3_000_000)));
        assert_eq!(dict.entries[0].0.as_ref(), "key_0");
        assert_eq!(dict.entries[25_000].0.as_ref(), "key_25000");
        assert_eq!(dict.entries[49_999].0.as_ref(), "key_49999");

        // Remove entries and check shifted index accuracy.
        assert_eq!(dict.remove("key_10"), Some(Object::Integer(10)));
        assert!(!dict.contains("key_10"));
        assert_eq!(dict.get("key_11"), Some(&Object::Integer(11)));
        assert_eq!(dict.get("key_25000"), Some(&Object::Integer(2_000_000)));
        assert_eq!(dict.entries.len(), COUNT - 1);

        // PartialEq ignores `index` and compares ordered entries.
        let mut without_index = dict.clone();
        without_index.index = None;
        assert_eq!(dict, without_index);

        let mut other = dict.clone();
        other.set("key_11", Object::Integer(999));
        assert_ne!(dict, other);
    }

    #[test]
    fn dictionary_retain_above_threshold_rebuilds_index() {
        let mut dict = Dictionary::new();
        for i in 0..200 {
            dict.set(&format!("key_{i}"), Object::Integer(i));
        }
        dict.retain(|key, _| {
            key.strip_prefix("key_")
                .and_then(|suffix| suffix.parse::<i64>().ok())
                .is_some_and(|n| n < 100 && n != 10)
        });
        assert_eq!(dict.entries.len(), 99);
        assert!(dict.index.is_some());
        assert_eq!(dict.get("key_0"), Some(&Object::Integer(0)));
        assert_eq!(dict.get("key_10"), None);
        assert_eq!(dict.get("key_99"), Some(&Object::Integer(99)));
    }
}
