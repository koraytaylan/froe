//! `java.nio.charset` as `new InputStreamReader(stream, name)` reads with
//! it: what the hyphenation grammar reader needs for the encodings the
//! image's Xerces hands to the JDK rather than decoding itself.
//!
//! [`JavaCharsets`] is the seam; its implementation is
//! [`crate::java_charset::JdkCharsets`], froe's port of every charset of
//! the image's JDK.

use crate::java_charset::{Availability, Charset, JdkCharsets};

/// A charset's decoder as `InputStreamReader` drives it.
pub(crate) trait JavaDecoder {
    /// The characters read from the whole of `bytes` until the end of the
    /// stream: malformed and unmappable input replaced by U+FFFD.
    fn decode(&self, bytes: &[u8]) -> Vec<u16>;
}

/// What a charset name resolves to.
pub(crate) enum CharsetLookup {
    /// The charset's decoder.
    Decoder(Box<dyn JavaDecoder>),
    /// No charset of the JVM has the name: `InputStreamReader` throws
    /// `UnsupportedEncodingException`.
    Missing,
    /// The JVM has the charset, but what it decodes depends on reads the
    /// reader does not follow: the reason.
    Undecidable(String),
}

/// The JVM's charsets.
pub(crate) trait JavaCharsets {
    /// `Charset.forName(name)` as `InputStreamReader(InputStream, String)`
    /// calls it: canonical names and aliases, ASCII case ignored.
    fn lookup(&self, name: &str) -> CharsetLookup;
}

/// `x-JISAutoDetect`, the one charset of the image whose decoder answers
/// differently depending on where the stream's reads cut the input: it
/// chooses among three decoders from the bytes of the read that brings the
/// first non-ASCII byte. Every other decoder keeps its state across reads,
/// so a whole-stream decode is what any sequence of reads gives.
const CUT_DEPENDENT: &str = "x-JISAutoDetect";

impl JavaCharsets for JdkCharsets {
    fn lookup(&self, name: &str) -> CharsetLookup {
        match Charset::for_name(name) {
            None => CharsetLookup::Missing,
            Some(charset) if charset.name() == CUT_DEPENDENT => {
                CharsetLookup::Undecidable(format!(
                    "the charset {CUT_DEPENDENT}, whose choice of decoder depends on where Xerces' \
                 reads cut the stream"
                ))
            }
            Some(charset) => CharsetLookup::Decoder(Box::new(charset)),
        }
    }
}

impl JavaDecoder for Charset {
    /// `InputStreamReader` over a stream that reads in full: the cuts
    /// never change what these decoders produce.
    fn decode(&self, bytes: &[u8]) -> Vec<u16> {
        Charset::decode(*self, bytes, Availability::Remaining)
    }
}

#[cfg(test)]
mod tests {
    use super::{CharsetLookup, JavaCharsets};
    use crate::java_charset::JdkCharsets;

    fn hex_bytes(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&text[at..at + 2], 16).expect("hex"))
            .collect()
    }

    fn hex_units(text: &str) -> Vec<u16> {
        (0..text.len())
            .step_by(4)
            .map(|at| u16::from_str_radix(&text[at..at + 4], 16).expect("hex"))
            .collect()
    }

    /// `jdk-decoders.txt` (`JdkCharsets.java`: `InputStreamReader` over
    /// seeded byte strings in the image's JVM), a cross-check of
    /// `java_charset` through this seam.
    #[test]
    fn decoders_match_the_image() {
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/lucene-custom-analysis/jdk-decoders.txt");
        let vectors = std::fs::read_to_string(path).expect("jdk-decoders.txt");
        let mut failures = Vec::new();
        let mut count = 0;
        for line in vectors.lines().filter(|line| !line.starts_with('#')) {
            let fields: Vec<&str> = line.split('\t').collect();
            let [name, input, output] = fields[..] else {
                panic!("malformed vector {line}");
            };
            let CharsetLookup::Decoder(decoder) = JdkCharsets.lookup(name) else {
                panic!("{name} is not decoded");
            };
            count += 1;
            let got = decoder.decode(&hex_bytes(input));
            if got != hex_units(output) {
                failures.push(format!("{name} {input}: want {output} got {got:04x?}"));
            }
        }
        assert!(count > 1000, "{count} vectors");
        assert!(
            failures.is_empty(),
            "{} differ:\n{}",
            failures.len(),
            failures[..failures.len().min(20)].join("\n")
        );
    }

    #[test]
    fn names_resolve_as_charset_for_name() {
        let decode = |name: &str, bytes: &[u8]| match JdkCharsets.lookup(name) {
            CharsetLookup::Decoder(decoder) => decoder.decode(bytes),
            _ => panic!("{name} is not decoded"),
        };
        assert_eq!(decode("latin1", &[0xe9]), [0xe9]);
        assert_eq!(decode("UnicodeBig", &[0xfe, 0xff, 0x00, 0x41]), [0x41]);
        assert_eq!(decode("shift_jis", &[0x82, 0xa0]), [0x3042]);
        assert!(matches!(
            JdkCharsets.lookup("no-such"),
            CharsetLookup::Missing
        ));
        assert!(matches!(
            JdkCharsets.lookup("x-jisautodetect"),
            CharsetLookup::Undecidable(_)
        ));
    }
}
