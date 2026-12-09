//! `SnowballPorterFilterFactory` over every language, replayed against the
//! image: a sample of each official Snowball vocabulary, words built from
//! each program's own suffix tables, fuzzed streams, and the factory's
//! arguments and resources. `tests/fixtures/lucene-language/snowball/`.

use super::support::replay_filter;

/// One test per stemmer, so a failure names its language.
macro_rules! languages {
    ($($test:ident => $language:literal,)*) => {
        $(
            #[test]
            fn $test() {
                replay_filter(concat!("snowball/", $language, ".tsv"));
            }
        )*
    };
}

languages! {
    armenian_matches_lucene => "Armenian",
    basque_matches_lucene => "Basque",
    catalan_matches_lucene => "Catalan",
    danish_matches_lucene => "Danish",
    dutch_matches_lucene => "Dutch",
    english_matches_lucene => "English",
    finnish_matches_lucene => "Finnish",
    french_matches_lucene => "French",
    german2_matches_lucene => "German2",
    german_matches_lucene => "German",
    hungarian_matches_lucene => "Hungarian",
    irish_matches_lucene => "Irish",
    italian_matches_lucene => "Italian",
    kraaij_pohlmann_matches_lucene => "Kp",
    lovins_matches_lucene => "Lovins",
    norwegian_matches_lucene => "Norwegian",
    porter_matches_lucene => "Porter",
    portuguese_matches_lucene => "Portuguese",
    romanian_matches_lucene => "Romanian",
    russian_matches_lucene => "Russian",
    spanish_matches_lucene => "Spanish",
    swedish_matches_lucene => "Swedish",
    turkish_matches_lucene => "Turkish",
}

/// The factory's arguments and resources: each built, or refused, as
/// Lucene builds or refuses it.
macro_rules! configurations {
    ($($test:ident => $name:literal,)*) => {
        $(
            #[test]
            fn $test() {
                replay_filter(concat!("snowball/config-", $name, ".tsv"));
            }
        )*
    };
}

configurations! {
    language_defaults_to_english => "default-language",
    unknown_language_is_refused => "unknown-language",
    language_is_case_sensitive => "miscased-language",
    empty_language_is_refused => "empty-language",
    unknown_parameter_is_refused => "unknown-parameter",
    protected_words_become_keywords => "protected",
    protected_files_are_comma_separated => "protected-two-files",
    missing_protected_file_is_refused => "protected-missing",
    protected_words_need_a_match_version => "protected-without-version",
    stemming_alone_needs_no_match_version => "without-version",
    malformed_match_version_is_refused => "bad-version",
    protected_words_resolve_on_the_class_path => "classpath-protected",
}
