//! The port against vectors the image's own classes produced.

mod compound;
mod expected;
pub(crate) mod harness;
mod image_files;

/// Runs one family and fails with every mismatch listed.
pub(crate) fn assert_family(family: &str) {
    let (count, failures) = harness::check_family(family);
    assert!(count > 0, "{family}: no cases");
    assert!(
        failures.is_empty(),
        "{family}: {} of {count} cases differ from the image:\n{}",
        failures.len(),
        failures
            .iter()
            .take(20)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

#[test]
fn construction_matches_the_image() {
    assert_family("construction");
}

#[test]
fn char_tokenizers_match_the_image() {
    assert_family("char-tokenizers");
}

#[test]
fn core_filters_match_the_image() {
    assert_family("core-filters");
}

#[test]
fn path_and_ngram_tokenizers_match_the_image() {
    assert_family("path-ngram");
}

#[test]
fn miscellaneous_filters_match_the_image() {
    assert_family("misc-filters");
}

#[test]
fn pattern_components_match_the_image() {
    assert_family("pattern-components");
}

#[test]
fn grapheme_bounds_past_the_end_fail_as_in_the_image() {
    assert_family("pattern-bounds");
}

#[test]
fn case_and_folding_filters_match_the_image() {
    assert_family("case-folding");
}

#[test]
fn standard_tokenizers_match_the_image() {
    assert_family("standard-tokenizers");
}

#[test]
fn classic_tokenizers_and_filters_match_the_image() {
    assert_family("classic-tokenizers");
}

#[test]
fn url_email_tokenizers_match_the_image() {
    assert_family("url-email-tokenizers");
}

#[test]
fn wikipedia_tokenizer_matches_the_image() {
    assert_family("wikipedia-tokenizer");
}

#[test]
fn html_strip_matches_the_image() {
    assert_family("html-strip");
}

#[test]
fn synonym_filters_match_the_image() {
    assert_family("synonym-filters");
}

#[test]
fn shingle_filters_match_the_image() {
    assert_family("shingle-filters");
}

#[test]
fn common_grams_filters_match_the_image() {
    assert_family("common-grams-filters");
}

#[test]
fn cjk_tokenizers_match_the_image() {
    assert_family("cjk-tokenizers");
}

#[test]
fn cjk_filters_match_the_image() {
    assert_family("cjk-filters");
}

#[test]
fn cjk_bigrams_over_standard_tokens_match_the_image() {
    assert_family("cjk-bigram-standard");
}

#[test]
fn payload_filters_match_the_image() {
    assert_family("payload-filters");
}

#[test]
fn position_and_reverse_filters_match_the_image() {
    assert_family("position-reverse");
}

#[test]
fn mapping_and_persian_char_filters_match_the_image() {
    assert_family("mapping-filters");
}

#[test]
fn collation_matches_the_image() {
    assert_family("collation");
}

#[test]
fn collation_locales_match_the_image() {
    assert_family("collation-locales");
}

#[test]
fn analyzer_classes_match_the_image() {
    assert_family("analyzers-core");
}

#[test]
fn legacy_analyzers_match_the_image() {
    assert_family("analyzers-legacy");
}

// Enabled after the merge, once every component the language analyzers
// build is ported.
#[test]
#[ignore = "enabled after the analysis ports merge"]
fn analyzers_language_match_the_image() {
    assert_family("analyzers-language");
}

#[test]
fn classpath_resolution_matches_the_image() {
    assert_family("classpath-resolution");
}

#[test]
fn residual_cases_match_the_image() {
    assert_family("residual-cases");
}

#[test]
fn term_buffer_matches_the_image() {
    assert_family("term-buffer");
}

#[test]
fn mapping_names_on_the_image_file_system_match_the_image() {
    assert_family("mapping-image-files");
}
