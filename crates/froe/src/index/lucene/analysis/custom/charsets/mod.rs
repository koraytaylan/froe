//! `java.nio.charset` as `new InputStreamReader(stream, name)` reads with
//! it: what the hyphenation grammar reader needs for the encodings the
//! image's Xerces hands to the JDK rather than decoding itself.
//!
//! [`JavaCharsets`] is the seam: a future `froe::java_charset` implements
//! it for every charset; [`Jdk21Charsets`] is the implementation carried
//! here, built from the image's JVM (`data/jdk/charsets.txt`,
//! `data/jdk/single-byte-charsets.bin`): the Unicode decoders and every
//! stateless single-byte charset, the multi-byte non-Unicode ones known by
//! name but not decoded.

mod unicode;

use std::collections::HashMap;
use std::sync::OnceLock;

pub(crate) use unicode::{ByteOrder, UnicodeDecoder};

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
    /// The JVM has the charset, the implementation does not decode it.
    NotDecoded(String),
}

/// The JVM's charsets.
pub(crate) trait JavaCharsets {
    /// `Charset.forName(name)` as `InputStreamReader(InputStream, String)`
    /// calls it: canonical names and aliases, ASCII case ignored.
    fn lookup(&self, name: &str) -> CharsetLookup;
}

/// The charsets of the image's JDK 21.
pub(crate) struct Jdk21Charsets;

/// How the port decodes one charset.
#[derive(Clone, Debug)]
enum Kind {
    /// The n-th single-byte table.
    SingleByte(usize),
    /// A Unicode decoder.
    Unicode(UnicodeDecoder),
    /// A multi-byte non-Unicode charset, not decoded.
    MultiByte,
}

/// One charset: canonical name and decoding.
#[derive(Debug)]
struct Charset {
    name: String,
    kind: Kind,
}

/// The parsed registry: charsets and their names, lower-cased.
struct Registry {
    charsets: Vec<Charset>,
    names: HashMap<String, usize>,
    tables: Vec<[u16; 256]>,
}

const CHARSETS: &str = include_str!("../data/jdk/charsets.txt");
const SINGLE_BYTE: &[u8] = include_bytes!("../data/jdk/single-byte-charsets.bin");

fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let tables = SINGLE_BYTE
            .chunks_exact(512)
            .map(|chunk| {
                let mut table = [0_u16; 256];
                for (slot, pair) in table.iter_mut().zip(chunk.chunks_exact(2)) {
                    *slot = u16::from_le_bytes([pair[0], pair[1]]);
                }
                table
            })
            .collect();
        let mut charsets = Vec::new();
        let mut names = HashMap::new();
        for line in CHARSETS.lines().filter(|line| !line.starts_with('#')) {
            let mut fields = line.split('\t');
            let (Some(name), Some(aliases), Some(kind)) =
                (fields.next(), fields.next(), fields.next())
            else {
                continue;
            };
            let kind = match kind.strip_prefix("single:") {
                Some(index) => Kind::SingleByte(index.parse().unwrap_or_default()),
                None => UnicodeDecoder::named(kind).map_or(Kind::MultiByte, Kind::Unicode),
            };
            let index = charsets.len();
            names.insert(name.to_ascii_lowercase(), index);
            for alias in aliases.split(',').filter(|alias| !alias.is_empty()) {
                names.entry(alias.to_ascii_lowercase()).or_insert(index);
            }
            charsets.push(Charset {
                name: name.to_owned(),
                kind,
            });
        }
        Registry {
            charsets,
            names,
            tables,
        }
    })
}

/// A stateless single-byte decoder.
struct SingleByteDecoder(&'static [u16; 256]);

impl JavaDecoder for SingleByteDecoder {
    fn decode(&self, bytes: &[u8]) -> Vec<u16> {
        bytes
            .iter()
            .map(|&byte| self.0[usize::from(byte)])
            .collect()
    }
}

impl JavaCharsets for Jdk21Charsets {
    fn lookup(&self, name: &str) -> CharsetLookup {
        let registry = registry();
        let Some(&index) = registry.names.get(&name.to_ascii_lowercase()) else {
            return CharsetLookup::Missing;
        };
        let charset = &registry.charsets[index];
        match &charset.kind {
            Kind::SingleByte(table) => match registry.tables.get(*table) {
                Some(table) => CharsetLookup::Decoder(Box::new(SingleByteDecoder(table))),
                None => CharsetLookup::NotDecoded(charset.name.clone()),
            },
            Kind::Unicode(decoder) => CharsetLookup::Decoder(Box::new(*decoder)),
            Kind::MultiByte => CharsetLookup::NotDecoded(charset.name.clone()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{CharsetLookup, JavaCharsets, Jdk21Charsets, registry};

    /// The canonical name of the charset `name` resolves to.
    fn canonical_name(name: &str) -> Option<&'static str> {
        let registry = registry();
        let index = *registry.names.get(&name.to_ascii_lowercase())?;
        Some(registry.charsets[index].name.as_str())
    }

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
            let CharsetLookup::Decoder(decoder) = Jdk21Charsets.lookup(name) else {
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
        assert_eq!(canonical_name("latin1"), Some("ISO-8859-1"));
        assert_eq!(canonical_name("UnicodeBig"), Some("UTF-16"));
        assert!(matches!(
            Jdk21Charsets.lookup("no-such"),
            CharsetLookup::Missing
        ));
        assert!(matches!(
            Jdk21Charsets.lookup("shift_jis"),
            CharsetLookup::NotDecoded(_)
        ));
    }
}
