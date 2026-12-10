//! froe's PDF extraction against the image's Tika `PDFParser`.
//!
//! The corpora (`tests/fixtures/tika/pdf/`, `GenPdf.java`'s output, and
//! `pdf-xmp/`, `GenPdfXmp.java`'s crafted XMP packets, each packed in
//! `<corpus>.pack.zip`) hold inputs whose
//! `.expected` is the text Tika 1.28.5 wrote inside the running
//! apache/sling:14 image and whose `.meta` holds the metadata names and
//! value counts it left (and `.values`, for `pdf-xmp/`, the values
//! themselves). froe must agree on every vector it does not refuse, at
//! the unlimited write limit and at limits that cut the text short, and
//! leave the same number of values under every recorded name (the same
//! values, where they are recorded); refusals are counted by reason.

#[path = "tika_vectors/corpus.rs"]
mod tika_corpus;
mod tika_vectors;

use std::collections::BTreeMap;

use froe::java_charset::JdkCharsets;
use froe::tika::{Metadata, Options, parse};
use tika_corpus::judge;
use tika_vectors::{Corpus, Verdict};

/// The `.meta` file's names and value counts.
fn read_meta(content: Option<&[u8]>) -> BTreeMap<String, usize> {
    String::from_utf8_lossy(content.unwrap_or_default())
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .map(|(name, count)| (name.to_owned(), count.trim().parse().unwrap()))
        .collect()
}

/// The names whose counts differ between froe's metadata and the image's.
fn metadata_differences(corpus: &Corpus, input: &str) -> Vec<String> {
    let content = corpus.file(input).expect("the input");
    let mut metadata = Metadata::new();
    let options = Options {
        write_limit: None,
        charsets: &JdkCharsets,
    };
    if parse(content, "application/pdf", &mut metadata, options).is_err() {
        return Vec::new();
    }
    let mut differences: Vec<String> = read_meta(corpus.sibling(input, "meta"))
        .into_iter()
        .filter(|(name, count)| metadata.values(name).len() != *count)
        .map(|(name, count)| {
            format!(
                "{name}: froe {} image {count}",
                metadata.values(&name).len()
            )
        })
        .collect();
    // Exceptions hold Java stack traces: only their counts compare.
    for (name, values) in read_values(corpus.sibling(input, "values"))
        .into_iter()
        .filter(|(name, _)| !name.starts_with("X-TIKA:EXCEPTION:"))
    {
        let found: Vec<String> = metadata.values(&name).to_vec();
        if found != values {
            differences.push(format!("{name}: froe {found:?} image {values:?}"));
        }
    }
    differences
}

/// The `.values` file, where there is one: each name's values in order,
/// written as hexadecimal UTF-16 units.
fn read_values(content: Option<&[u8]>) -> BTreeMap<String, Vec<String>> {
    let mut values: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for line in String::from_utf8_lossy(content.unwrap_or_default()).lines() {
        let (name, hexadecimal) = line.split_once('\t').unwrap();
        let units: Vec<u16> = (0..hexadecimal.len())
            .step_by(4)
            .map(|index| u16::from_str_radix(&hexadecimal[index..index + 4], 16).unwrap())
            .collect();
        values
            .entry(name.to_owned())
            .or_default()
            .push(String::from_utf16(&units).unwrap());
    }
    values
}

#[test]
fn pdf_text_matches_the_images_tika() {
    check_corpus("pdf");
}

#[test]
fn xmp_packets_match_the_images_tika() {
    check_corpus("pdf-xmp");
}

#[test]
fn extraction_paths_match_the_images_tika() {
    check_corpus("pdf-gaps");
}

/// Compares every vector of `corpus` at four write limits, and its
/// metadata counts, printing refusals by reason.
fn check_corpus(directory: &str) {
    let charsets = JdkCharsets;
    let corpus = Corpus::load(directory);
    let mut refusals: BTreeMap<String, usize> = BTreeMap::new();
    let mut differing = Vec::new();
    let (mut agreed, mut vectors_agreed, mut total) = (0, 0, 0);
    for name in corpus.inputs("pdf") {
        total += 1;
        let input = format!("{directory}/{name}");
        let expected = corpus.expected(name);
        let length = expected.units.len();
        let limits = [
            None,
            Some(0),
            Some(length / 2),
            Some(length.saturating_sub(1)),
        ];
        let mut all_agree = true;
        for limit in limits {
            match judge(
                &corpus,
                name,
                "application/pdf",
                &expected,
                limit,
                &charsets,
            ) {
                Verdict::Agrees => agreed += 1,
                Verdict::Refused(reason) => {
                    *refusals.entry(reason).or_default() += 1;
                    all_agree = false;
                    break;
                }
                Verdict::Differs(detail) => {
                    differing.push(format!("{input} limit {limit:?}:\n {detail}"));
                    all_agree = false;
                    break;
                }
            }
        }
        if all_agree {
            let differences = metadata_differences(&corpus, name);
            if differences.is_empty() {
                vectors_agreed += 1;
            } else {
                differing.push(format!("{input} metadata: {differences:?}"));
            }
        }
    }
    eprintln!(
        "{directory}: {vectors_agreed} of {total} vectors agree ({agreed} parses), {} refused",
        refusals.values().sum::<usize>()
    );
    for (reason, count) in &refusals {
        eprintln!("refused {count}: {reason}");
    }
    assert!(
        differing.is_empty(),
        "{} vectors differ:\n{}",
        differing.len(),
        differing
            .iter()
            .take(10)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
    assert!(total > 0, "no vectors for {directory}");
}
