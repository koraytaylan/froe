//! froe against the image's Tika when one `Metadata` serves several
//! parses, as Oak 1.90.0 parses every value of a multi-valued binary
//! property (`FulltextBinaryTextExtractor.newBinary`): `Content-Type` (and
//! `Content-Encoding`) set once, then each value parsed in turn with what
//! the previous parses left in the metadata.
//!
//! Each directory under `tests/fixtures/tika/reuse/` (packed in
//! `reuse.pack.zip`) is one property:
//! `group.type` the `jcr:mimeType`, an optional `group.encoding` the
//! `jcr:encoding`, and the values `NN.bin` in name order, whose `.expected`
//! texts `extract.jsp` (`reuse=1`) wrote inside the running apache/sling:14
//! image. froe must agree on every value it does not refuse; after a
//! refusal the rest of that group is not judged, since the metadata froe
//! would hand on is unknown.

mod tika_vectors;

use froe::java_charset::JdkCharsets;
use froe::tika::Metadata;
use tika_vectors::{Corpus, Verdict, judge_with};

/// The groups (the directories holding a `group.type`), in name order.
fn groups(corpus: &Corpus) -> Vec<&str> {
    corpus
        .inputs("type")
        .into_iter()
        .filter_map(|name| name.strip_suffix("/group.type"))
        .collect()
}

/// A group's values, in name order.
fn values<'a>(corpus: &'a Corpus, group: &str) -> Vec<&'a str> {
    let prefix = format!("{group}/");
    corpus
        .inputs("bin")
        .into_iter()
        .filter(|name| name.starts_with(&prefix))
        .collect()
}

#[test]
fn reused_metadata_matches_the_images_tika() {
    let charsets = JdkCharsets;
    let corpus = Corpus::load("reuse");
    let mut agreed = 0;
    let mut refused = Vec::new();
    let mut differing = Vec::new();
    let groups = groups(&corpus);
    assert!(
        !groups.is_empty(),
        "no groups under tests/fixtures/tika/reuse"
    );
    for group in groups {
        let media_type = corpus
            .sibling_text(&format!("{group}/group.type"), "type")
            .expect("a group.type");
        let mut metadata = Metadata::new();
        if let Some(encoding) = corpus.sibling_text(&format!("{group}/group.type"), "encoding") {
            metadata.set_name("Content-Encoding", &encoding);
        }
        for value in values(&corpus, group) {
            let expected = corpus.expected(value);
            match judge_with(
                corpus.file(value).expect("the value"),
                &media_type,
                &expected,
                None,
                &charsets,
                &mut metadata,
            ) {
                Verdict::Agrees => agreed += 1,
                Verdict::Refused(reason) => {
                    refused.push(format!("reuse/{value}: {reason}"));
                    break;
                }
                Verdict::Differs(detail) => {
                    differing.push(format!("reuse/{value}:\n {detail}"));
                    break;
                }
            }
        }
    }
    eprintln!("agreed {agreed}, refused {}", refused.len());
    for line in refused.iter().take(3) {
        eprintln!("refused {line}");
    }
    assert!(
        differing.is_empty(),
        "{} values differ:\n{}",
        differing.len(),
        differing
            .iter()
            .take(10)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}
