//! Every regular file the image ships and every resource of its module
//! image a `jrt:` URL reads (each module's `module-info.class` standing for
//! its class files, which all read alike), read as an external entity in
//! each context one can be read in (the external subset, a parameter
//! entity, a general entity; XML 1.0 and 1.1), against what the pinned
//! image threw: `hyphenation-xml-image-files.expected.txt` in
//! `tests/fixtures/lucene-custom-analysis/`, written by
//! `HyphenationXmlImageFiles.java` (each outcome's FNV-1a 64-bit hash).
//!
//! Those parses are every parse of the image's resources a grammar can
//! make: no grammar steers one ([`external_dtd_text_meets_no_reference`],
//! [`partly_carried_resources_hold_no_markup_before_their_stop`]). So
//! what the port proves impossible (`super::subset::EXTERNAL_TEXT`, a read
//! past the bytes the image's data carries) is shown here never to happen.

use super::super::super::super::super::error::AnalysisError;
use super::super::super::super::super::image::{self, Opened};
use super::decode::{self, Reader};
use super::subset::EXTERNAL_MARKUP;
use super::{jrt, setup};
use crate::java_charset::JdkCharsets;
use std::fmt::Write as _;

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
        Err(AnalysisError::Unsupported(what) | AnalysisError::Undecidable(_, what)) => {
            format!("unsupported: {what}")
        }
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

/// A URL's path escaped as a system identifier keeps it.
fn escaped(path: &str) -> String {
    let mut out = String::new();
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"/._-~$+".contains(&byte) {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

/// Every resource of the image read as external DTD text — the files and
/// module image resources above, every directory's listing and the bundled
/// `hyphenation.dtd`, as the external subset and as a parameter entity, in
/// XML 1.0 and 1.1 — meets no parameter entity reference, conditional
/// section or entity reference outside the internal subset before its parse
/// stops, and none ends inside markup (the port would panic). Text no
/// reference reaches into is text no grammar steers: these parses are the
/// only ones such text gets.
#[test]
fn external_dtd_text_meets_no_reference() {
    let mut urls: Vec<String> = EXPECTED
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .map(|(url, _)| url.to_owned())
        .collect();
    let mut directories: Vec<&str> = image::listed_paths()
        .filter(|path| matches!(image::open_url_file(path), Ok(Opened::Directory(_))))
        .collect();
    directories.sort_unstable();
    urls.extend(
        directories
            .iter()
            .map(|path| format!("file://{}", escaped(path))),
    );
    urls.push("hyphenation.dtd".to_owned());
    assert!(directories.len() > 100, "{} directories", directories.len());
    let mut reached = Vec::new();
    for url in &urls {
        for (index, grammar) in grammars(url).iter().enumerate() {
            if index % 3 == 2 {
                continue;
            }
            EXTERNAL_MARKUP.with(|seen| seen.set(false));
            let actual = outcome(grammar);
            if EXTERNAL_MARKUP.with(std::cell::Cell::get) {
                reached.push(format!("{} {url}: {actual}", CONTEXTS[index]));
            }
        }
    }
    assert!(reached.is_empty(), "{}", reached.join("\n"));
}

/// Whether a UTF-16 unit is a character XML 1.0 allows (a surrogate pair's
/// halves counted as allowed: `UTF8Reader` makes no lone one).
fn allowed(unit: u16) -> bool {
    matches!(unit, 0x09 | 0x0A | 0x0D | 0x20..=0xFFFD) && !matches!(unit, 0xFFFE | 0xFFFF)
}

/// Every file and module image resource the image's data carries only in
/// part is read with `UTF8Reader` (the reader its first bytes select) and
/// holds no markup — no `<`, no `&` — up to and including its first
/// malformed sequence or character XML forbids, where any parse of it
/// stops. So none begins with a text declaration, and no grammar steers
/// its parse: as a general entity it is character data up to there.
#[test]
fn partly_carried_resources_hold_no_markup_before_their_stop() {
    let mut partial: Vec<(String, &[u8])> = image::listed_paths()
        .filter_map(|path| match image::open_url_file(path) {
            Ok(Opened::File {
                bytes,
                complete: false,
                ..
            }) => Some((path.to_owned(), bytes)),
            _ => None,
        })
        .collect();
    partial.extend(
        jrt::all()
            .filter(|(_, resource)| resource.bytes.len() < resource.size)
            .map(|(name, resource)| (format!("jrt:/{name}"), resource.bytes)),
    );
    assert!(partial.len() > 28_000, "{} partly carried", partial.len());
    let mut failures = Vec::new();
    for (name, bytes) in &partial {
        let Ok(setup) = setup::setup(bytes, None, &JdkCharsets) else {
            failures.push(format!("{name}: no reader"));
            continue;
        };
        if !matches!(setup.reader, Reader::Utf8) {
            failures.push(format!("{name}: another reader"));
            continue;
        }
        let rest = &bytes[setup.skip.min(bytes.len())..];
        let decoded = decode::decode(rest, &Reader::Utf8);
        let forbidden = decoded
            .units
            .iter()
            .position(|&unit| !allowed(unit))
            .map(|at| decoded.starts[at]);
        let malformed = decoded.error.as_ref().map(|error| error.byte);
        let stop = forbidden
            .into_iter()
            .chain(malformed)
            .min()
            .unwrap_or(rest.len());
        let upto = rest.get(..=stop).unwrap_or(rest);
        if upto.iter().any(|byte| matches!(byte, b'<' | b'&')) {
            failures.push(format!("{name}: markup before its stop at {stop}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
