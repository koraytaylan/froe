//! Java's number ⇄ text conversions, as the pinned JDK (Temurin 21) performs
//! them: `Double.toString`/`Float.toString`, `Double.parseDouble`/
//! `Float.parseFloat`, `Integer.parseInt`/`Long.parseLong` with their
//! `NumberFormatException` messages, and the part of `java.math.BigDecimal`
//! froe uses (`new BigDecimal(String)`, `toString`, `longValue`, `intValue`,
//! `compareTo`, `valueOf(double)`).
//!
//! Oak writes every `DOUBLE` property as `Double.toString` text, so the
//! segment store depends on [`double_to_string`] byte for byte; the Tika
//! ports print numbers the same way, and the writer and the index-definition
//! readers parse and refuse numbers as Java does. One implementation of each
//! conversion serves all of them.
//!
//! Spec: `docs/clean-room/spec-java-number-text.md`. Public references: the
//! Java SE 21 Javadoc of `Double#toString(double)`, `Double#valueOf(String)`,
//! `Float#toString(float)`, `Float#parseFloat`, `Integer#parseInt(String,int)`,
//! `Long#parseLong(String,int)`, `Character#digit(char,int)`, `String#trim()`
//! and `java.math.BigDecimal`; JLS 21 §3.10.2; IEEE 754-2019 §4.3; Unicode
//! 15.0 `UnicodeData.txt` (category `Nd`). Probe corpus:
//! `crates/froe/tests/fixtures/clean-room/wp2-number-text/`.
//!
//! Written clean-room; no JDK or prior-port source consulted.

mod big_decimal;
mod digits;
mod error;
mod integer;
mod parse;
mod to_string;

pub use big_decimal::BigDecimal;
pub use digits::decimal_digit;
pub use error::NumberFormatError;
pub use integer::{parse_int, parse_int_str, parse_long, parse_long_str};
pub use parse::{parse_double, parse_double_utf16, parse_float};
pub use to_string::{double_to_string, float_to_string};
