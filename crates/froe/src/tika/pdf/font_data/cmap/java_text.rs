//! The Java string conversions `CMapParser` relies on.

/// `new String(bytes, UTF_16BE)` under the JDK's `REPLACE` action
/// (`crate::java_charset`). Every unpaired surrogate is replaced, so the
/// text holds exactly its units.
pub(super) fn utf16_be(bytes: &[u8]) -> String {
    let units = crate::java_charset::Charset::for_name("UTF-16BE")
        .expect("the image's JDK has UTF-16BE")
        .decode_complete(bytes);
    String::from_utf16_lossy(&units)
}

/// `(char) b` for each byte: ISO-8859-1.
pub(super) fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| char::from(*byte)).collect()
}

/// `Double.toString(value)` (JDK 19+, shortest digits that round-trip):
/// plain notation for magnitudes in [10⁻³, 10⁷), else `d.dddE±n`, always
/// with a digit after the point.
pub(super) fn double_to_string(value: f64) -> String {
    if value.is_nan() {
        return "NaN".to_owned();
    }
    if value.is_infinite() {
        return if value > 0.0 { "Infinity" } else { "-Infinity" }.to_owned();
    }
    if value == 0.0 {
        return if value.is_sign_negative() {
            "-0.0"
        } else {
            "0.0"
        }
        .to_owned();
    }
    let sign = if value < 0.0 { "-" } else { "" };
    // `{:e}` gives the shortest round-trip digits: `d[.ddd]e[-]n`.
    let scientific = format!("{:e}", value.abs());
    let (mantissa, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    if (-3..7).contains(&exponent) {
        let point = exponent + 1;
        let (integer, fraction) = if point <= 0 {
            let zeros = "0".repeat(point.unsigned_abs() as usize);
            ("0".to_owned(), format!("{zeros}{digits}"))
        } else if point as usize >= digits.len() {
            let zeros = "0".repeat(point as usize - digits.len());
            (format!("{digits}{zeros}"), "0".to_owned())
        } else {
            let (integer, fraction) = digits.split_at(point as usize);
            (integer.to_owned(), fraction.to_owned())
        };
        format!("{sign}{integer}.{fraction}")
    } else {
        let (first, rest) = digits.split_at(1);
        let rest = if rest.is_empty() { "0" } else { rest };
        format!("{sign}{first}.{rest}E{exponent}")
    }
}
