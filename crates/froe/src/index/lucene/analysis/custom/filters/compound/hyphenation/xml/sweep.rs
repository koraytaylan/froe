//! Every regular file the image ships and every resource of its module
//! image a `jrt:` URL reads (each module's `module-info.class` standing for
//! its class files, which all read alike), read as an external entity in
//! each context one can be read in (the external subset, a parameter
//! entity, a general entity; XML 1.0 and 1.1), against what the pinned
//! image threw: `hyphenation-xml-image-files.expected.txt` in
//! `tests/fixtures/lucene-custom-analysis/`, written by
//! `HyphenationXmlImageFiles.java` (each outcome's FNV-1a 64-bit hash).
//!
//! It also shows that no parse reads past the bytes the image data carries
//! of a file: such a read is refused, and no outcome here is.

use super::super::super::super::super::error::AnalysisError;

const EXPECTED: &str = include_str!(
    "../../../../../../../../../tests/fixtures/lucene-custom-analysis/hyphenation-xml-image-files.expected.txt"
);

const CONTEXTS: [&str; 6] = ["subset10", "pe10", "ge10", "subset11", "pe11", "ge11"];

fn grammars(url: &str) -> Vec<String> {
    let mut out = Vec::new();
    for declaration in ["", "<?xml version=\"1.1\"?>"] {
        out.push(format!(
            "{declaration}<!DOCTYPE hyphenation-info SYSTEM \"{url}\"><hyphenation-info/>"
        ));
        out.push(format!(
            "{declaration}<!DOCTYPE hyphenation-info [<!ENTITY % e SYSTEM \"{url}\">%e;]><hyphenation-info/>"
        ));
        out.push(format!(
            "{declaration}<!DOCTYPE hyphenation-info [<!ENTITY e SYSTEM \"{url}\">]><hyphenation-info><classes>&e;</classes></hyphenation-info>"
        ));
    }
    out
}

fn fnv(text: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// `OK`, or the exception's class and message, the message cut to 300
/// UTF-16 units.
fn outcome(grammar: &str) -> String {
    match super::super::load(grammar.as_bytes(), None, "hyph.xml") {
        Ok(_) => "OK".to_owned(),
        Err(AnalysisError::Java(exception)) => {
            let message = exception.message.unwrap_or_else(|| "null".to_owned());
            let units: Vec<u16> = message.encode_utf16().take(300).collect();
            format!(
                "{}: {}",
                exception.class_name,
                String::from_utf16_lossy(&units)
            )
        }
        Err(AnalysisError::Unsupported(what)) => format!("unsupported: {what}"),
    }
}

#[test]
fn image_files_load_as_in_the_image() {
    let mut failures = Vec::new();
    let mut count = 0;
    for line in EXPECTED.lines() {
        let (url, hashes) = line.split_once('\t').expect("a URL and its hashes");
        let hashes: Vec<&str> = hashes.split(' ').collect();
        for ((context, grammar), wanted) in CONTEXTS.iter().zip(grammars(url)).zip(hashes) {
            let actual = outcome(&grammar);
            if fnv(&actual) != wanted {
                failures.push(format!("{context} {url}: {actual}"));
            }
            count += 1;
        }
    }
    assert_eq!(count, 7128);
    assert!(
        failures.is_empty(),
        "{} of {count} differ:\n{}",
        failures.len(),
        failures.join("\n")
    );
}
