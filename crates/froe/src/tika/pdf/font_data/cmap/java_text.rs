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

/// `Double.toString(value)`: the crate's one implementation,
/// [`crate::java_number::double_to_string`].
pub(super) fn double_to_string(value: f64) -> String {
    crate::java_number::double_to_string(value)
}
