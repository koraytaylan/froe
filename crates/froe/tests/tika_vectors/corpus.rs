//! Judging a whole corpus directory of Tika vectors, for the tests that
//! walk one (each includes this file beside [`tika_vectors`](crate::tika_vectors)).

use froe::tika::{JavaCharsets, Metadata};

use crate::tika_vectors::{Corpus, Expected, Verdict, judge_with};

/// Parses the corpus file `input` as `media_type` with `write_limit` (and
/// the `Content-Encoding` its `.encoding` sibling names, if any) and
/// compares with what Oak indexes given `expected`.
pub(crate) fn judge(
    corpus: &Corpus,
    input: &str,
    media_type: &str,
    expected: &Expected,
    write_limit: Option<usize>,
    charsets: &dyn JavaCharsets,
) -> Verdict {
    let mut metadata = Metadata::new();
    if let Some(name) = corpus.sibling_text(input, "encoding") {
        metadata.set_name("Content-Encoding", &name);
    }
    judge_with(
        corpus.file(input).expect("the input"),
        media_type,
        expected,
        write_limit,
        charsets,
        &mut metadata,
    )
}
