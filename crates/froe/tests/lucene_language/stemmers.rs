//! The light, minimal and algorithmic stemming factories, replayed against
//! the image: a sample of Lucene's own test data for each, its stop words,
//! words built from the stemmer's own literals, fuzzed streams, and the
//! factories' arguments. `tests/fixtures/lucene-language/stemmers/`.
//!
//! The deprecated French and Dutch filters, locale lower-casing and the
//! RSLP rules are replayed by the module's unit tests.

use super::support::replay_filter;

/// One test per vector file, so a failure names its filter.
macro_rules! vectors {
    ($($test:ident => $file:literal,)*) => {
        $(
            #[test]
            fn $test() {
                replay_filter(concat!("stemmers/", $file, ".tsv"));
            }
        )*
    };
}

vectors! {
    arabic_matches_lucene => "arabicstem",
    bulgarian_matches_lucene => "bulgarianstem",
    brazilian_matches_lucene => "brazilianstem",
    czech_matches_lucene => "czechstem",
    german_light_matches_lucene => "germanlightstem",
    german_minimal_matches_lucene => "germanminimalstem",
    german_matches_lucene => "germanstem",
    greek_matches_lucene => "greekstem",
    spanish_light_matches_lucene => "spanishlightstem",
    finnish_light_matches_lucene => "finnishlightstem",
    french_light_matches_lucene => "frenchlightstem",
    french_minimal_matches_lucene => "frenchminimalstem",
    galician_minimal_matches_lucene => "galicianminimalstem",
    galician_matches_lucene => "galicianstem",
    hindi_matches_lucene => "hindistem",
    hungarian_light_matches_lucene => "hungarianlightstem",
    indonesian_matches_lucene => "indonesianstem",
    indonesian_without_derivation_matches_lucene => "indonesianstem-nonderivational",
    italian_light_matches_lucene => "italianlightstem",
    latvian_matches_lucene => "latvianstem",
    norwegian_light_matches_lucene => "norwegianlightstem",
    norwegian_light_bokmaal_matches_lucene => "norwegianlightstem-nb",
    norwegian_light_nynorsk_matches_lucene => "norwegianlightstem-nn",
    norwegian_light_both_matches_lucene => "norwegianlightstem-no",
    norwegian_minimal_matches_lucene => "norwegianminimalstem",
    norwegian_minimal_bokmaal_matches_lucene => "norwegianminimalstem-nb",
    norwegian_minimal_nynorsk_matches_lucene => "norwegianminimalstem-nn",
    norwegian_minimal_both_matches_lucene => "norwegianminimalstem-no",
    portuguese_light_matches_lucene => "portugueselightstem",
    portuguese_minimal_matches_lucene => "portugueseminimalstem",
    portuguese_matches_lucene => "portuguesestem",
    russian_light_matches_lucene => "russianlightstem",
    sorani_matches_lucene => "soranistem",
    swedish_light_matches_lucene => "swedishlightstem",
}

vectors! {
    norwegian_light_refuses_an_invalid_variant => "config-norwegianlight-invalid",
    norwegian_light_variant_is_case_sensitive => "config-norwegianlight-upper",
    norwegian_light_refuses_an_empty_variant => "config-norwegianlight-empty",
    norwegian_light_checks_the_variant_first => "config-norwegianlight-invalid-and-unknown",
    norwegian_minimal_refuses_an_invalid_variant => "config-norwegianminimal-invalid",
    indonesian_reads_false_in_any_case => "config-indonesian-false-upper",
    indonesian_reads_anything_else_as_false => "config-indonesian-yes",
    indonesian_reads_true => "config-indonesian-true",
    stemming_needs_no_match_version => "config-without-version",
    malformed_match_version_is_refused => "config-bad-version",
}

/// Every factory refuses an argument it does not take.
#[test]
fn every_factory_refuses_unknown_arguments() {
    for name in [
        "arabicstem",
        "brazilianstem",
        "bulgarianstem",
        "czechstem",
        "finnishlightstem",
        "frenchlightstem",
        "frenchminimalstem",
        "galicianminimalstem",
        "galicianstem",
        "germanlightstem",
        "germanminimalstem",
        "germanstem",
        "greekstem",
        "hindistem",
        "hungarianlightstem",
        "indonesianstem",
        "italianlightstem",
        "latvianstem",
        "norwegianlightstem",
        "norwegianminimalstem",
        "portugueselightstem",
        "portugueseminimalstem",
        "portuguesestem",
        "russianlightstem",
        "soranistem",
        "spanishlightstem",
        "swedishlightstem",
    ] {
        replay_filter(&format!("stemmers/config-unknown-{name}.tsv"));
    }
}
