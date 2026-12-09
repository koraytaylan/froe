//! The `InputStreamReader` path against the image: every vector of the
//! `xml` corpus that reads through a JDK decoder (multi-byte charsets,
//! EBCDIC through the `BufferedReader`, chunked and one-character reads),
//! decoded by `crate::java_charset`, must match the image's text.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::java_charset::JdkCharsets;
use crate::tika::{ExtractionError, Metadata, Options};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tika")
}

/// A `.expected` file: whether the parse threw, and the text.
fn expected(content: &[u8]) -> (bool, Vec<u16>) {
    let content = std::str::from_utf8(content).unwrap();
    let (status, hex) = content.split_once('\n').unwrap();
    let digits: String = hex.chars().filter(char::is_ascii_hexdigit).collect();
    let units = digits
        .as_bytes()
        .chunks(4)
        .map(|unit| u16::from_str_radix(std::str::from_utf8(unit).unwrap(), 16).unwrap())
        .collect();
    (status.starts_with("ERROR"), units)
}

/// Every vector of the `xml` corpus that reads through a JDK decoder
/// matches the image at four write limits.
#[test]
fn xml_corpus_matches_with_the_jdk_decoders() {
    let charsets = JdkCharsets;
    let archive = std::fs::read(fixtures().join("xml.zip")).unwrap();
    let mut files: BTreeMap<String, BTreeMap<String, Vec<u8>>> = BTreeMap::new();
    for (name, bytes) in crate::tika::zip::read_archive(&archive).unwrap() {
        if let Some((stem, extension)) = name.rsplit_once('.') {
            files
                .entry(stem.to_owned())
                .or_default()
                .insert(extension.to_owned(), bytes);
        }
    }
    let (mut agreed, mut refused, mut differing) = (0, Vec::new(), Vec::new());
    for (name, vector) in files.iter().filter(|(name, _)| name.starts_with('n')) {
        let (failed, units) = expected(&vector["expected"]);
        let media_type = String::from_utf8_lossy(&vector["type"]).trim().to_owned();
        for limit in [
            None,
            Some(0),
            Some(units.len() / 2),
            Some(units.len().saturating_sub(1)),
        ] {
            let mut metadata = Metadata::new();
            if let Some(encoding) = vector.get("encoding") {
                metadata.set_name("Content-Encoding", String::from_utf8_lossy(encoding).trim());
            }
            let options = Options {
                write_limit: limit,
                charsets: &charsets,
            };
            let result =
                crate::tika::dcxml::parse_xml(&vector["bin"], &media_type, &mut metadata, options);
            let oak = match limit {
                Some(limit) if units.len() > limit => Some(&units[..limit]),
                _ if failed => None,
                _ => Some(&units[..]),
            };
            match (result, oak) {
                (
                    Err(
                        ExtractionError::Unsupported { reason }
                        | ExtractionError::Undecidable { reason, .. },
                    ),
                    _,
                ) => {
                    refused.push(format!("{name}: {reason}"));
                    break;
                }
                (Err(ExtractionError::Failed { .. }), None) => agreed += 1,
                (Ok(text), Some(oak)) if text.encode_utf16().eq(oak.iter().copied()) => {
                    agreed += 1;
                }
                (found, oak) => {
                    differing.push(format!(
                        "{name} limit {limit:?}:\n froe {found:?}\n oak  {:?}",
                        oak.map(String::from_utf16_lossy)
                    ));
                    break;
                }
            }
        }
    }
    eprintln!(
        "xml n*: agreed {agreed}, refused {}, differing {}",
        refused.len(),
        differing.len()
    );
    for line in &refused {
        eprintln!("refused {line}");
    }
    assert!(differing.is_empty(), "{}", differing.join("\n"));
    // What stays refused: a write limit inside a surrogate pair, and a
    // byte only a recycled buffer holds.
    for line in &refused {
        assert!(
            line.contains("splits a surrogate pair") || line.contains("recycled buffer"),
            "unexpected refusal {line}"
        );
    }
}
