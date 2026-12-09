//! Filters that throw mid-stream, replayed against
//! `tests/fixtures/lucene-language/failures/`: the tokens consumed before
//! the exception, then its class and message — alone and under the
//! filters downstream, which lose whatever they had buffered.

use super::support::replay_filter;

#[test]
fn elision_over_a_null_set_throws_at_the_first_apostrophe() {
    replay_filter("failures/elision-null-set.tsv");
    replay_filter("failures/elision-null-set-ignore-case.tsv");
}

#[test]
fn cjk_bigrams_lose_their_buffer_when_the_source_throws() {
    replay_filter("failures/elision-then-cjk-bigram.tsv");
    replay_filter("failures/elision-then-cjk-unigrams.tsv");
}

#[test]
fn thai_words_stop_where_the_source_throws() {
    replay_filter("failures/elision-then-thai.tsv");
    replay_filter("failures/thai-then-elision.tsv");
}
