//! The normalizers group — language normalizers, lower-casers, elision,
//! CJK width and bigrams, the Chinese filter — replayed against the
//! vectors under `tests/fixtures/lucene-language/normalizers/`.
//!
//! Those were written by `NormalizersJudge.java`, whose preset tokenizer
//! also takes explicit offsets and increments (`text##start,end,inc`) so
//! that the bigram filter sees adjacent tokens as a real tokenizer emits
//! them; [`preset_stream`] mirrors it.

use froe::index::lucene::analysis::language::{StreamEnd, Term, TermStream};

use super::support::{self, build_job_filter, outcome_of};

/// The judge's preset stream, with explicit placements honoured.
fn preset_stream(line: &str) -> TermStream {
    let mut stream = TermStream::default();
    let mut offset = 0u32;
    if line.is_empty() {
        return stream;
    }
    for raw in line.split('\t') {
        let (keyword, raw) = raw
            .strip_prefix('!')
            .map_or((false, raw), |rest| (true, rest));
        let (raw, token_type) = raw.split_once("@@").unwrap_or((raw, "word"));
        let (text, placed) = raw.split_once("##").map_or((raw, None), |(text, placed)| {
            let numbers: Vec<u32> = placed
                .split(',')
                .map(|number| number.parse().expect("a placement number"))
                .collect();
            (text, Some((numbers[0], numbers[1], numbers[2])))
        });
        let units = support::unescape(text);
        let length = units.len() as u32;
        let mut term = Term::new("", 0, 0);
        term.term = units;
        let (start, end, increment) = placed.unwrap_or((offset, offset + length, 1));
        term.start_offset = start;
        term.end_offset = end;
        term.position_increment = increment;
        term.stop.offset = end;
        token_type.clone_into(&mut term.token_type);
        term.keyword = keyword;
        offset = end + 1;
        stream.terms.push(term);
    }
    stream.end = StreamEnd {
        position_increment: 0,
        offset: offset.saturating_sub(1),
    };
    stream
}

/// Replays one vector file of this group: froe must build the factory
/// exactly when Lucene did, and then agree on every case.
fn replay(name: &str) {
    let job = support::load(&format!("normalizers/{name}.tsv"));
    assert_eq!(job.kind, "filter", "{name} is a filter job");
    let filter = match (build_job_filter(&job), &job.creation_error) {
        (Ok(filter), None) => filter,
        (Err(_), Some(_)) => return,
        (Ok(_), Some(error)) => panic!("{name}: Lucene refused ({error:?}) but froe built it"),
        (Err(error), None) => panic!("{name}: froe refused ({error}) but Lucene built it"),
    };
    let mut failures = Vec::new();
    for case in &job.cases {
        let produced = outcome_of(&filter.filter(preset_stream(&case.input)));
        if produced != case.outcome {
            failures.push(format!(
                "input {:?}\n  lucene {:?}\n  froe   {:?}",
                case.input, case.outcome, produced
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{name}: {} of {} cases differ; first:\n{}",
        failures.len(),
        job.cases.len(),
        failures[..failures.len().min(3)].join("\n")
    );
}

/// One test per vector file.
macro_rules! replays {
    ($($test:ident => $file:literal,)*) => {
        $(
            #[test]
            fn $test() {
                replay($file);
            }
        )*
    };
}

replays! {
    arabic_normalization_matches_lucene => "arabic",
    persian_normalization_matches_lucene => "persian",
    sorani_normalization_matches_lucene => "sorani",
    hindi_normalization_matches_lucene => "hindi",
    indic_normalization_matches_lucene => "indic",
    german_normalization_matches_lucene => "german",
    scandinavian_folding_matches_lucene => "scandinavian-folding",
    scandinavian_normalization_matches_lucene => "scandinavian-normalization",
    greek_lower_case_matches_lucene => "greek",
    greek_lower_case_before_lucene_31_works_per_unit => "greek-lucene30",
    irish_lower_case_matches_lucene => "irish",
    turkish_lower_case_matches_lucene => "turkish",
    cjk_width_matches_lucene => "cjk-width",
    elision_with_default_articles_matches_lucene => "elision-default",
    elision_with_default_articles_needs_no_version => "elision-default-no-version",
    elision_with_an_articles_file_matches_lucene => "elision-file",
    elision_with_two_files_ignoring_case_matches_lucene => "elision-file-ignore-case",
    elision_reads_class_path_articles => "elision-classpath-file",
    chinese_filter_matches_lucene => "chinese",
    cjk_bigram_with_no_script_passes_everything => "cjk-bigram-00",
    cjk_bigram_with_no_script_and_unigrams => "cjk-bigram-00-unigrams",
    cjk_bigram_han_only => "cjk-bigram-01",
    cjk_bigram_han_only_with_unigrams => "cjk-bigram-01-unigrams",
    cjk_bigram_hiragana_only => "cjk-bigram-02",
    cjk_bigram_hiragana_only_with_unigrams => "cjk-bigram-02-unigrams",
    cjk_bigram_flags_03 => "cjk-bigram-03",
    cjk_bigram_flags_03_with_unigrams => "cjk-bigram-03-unigrams",
    cjk_bigram_katakana_only => "cjk-bigram-04",
    cjk_bigram_katakana_only_with_unigrams => "cjk-bigram-04-unigrams",
    cjk_bigram_flags_05 => "cjk-bigram-05",
    cjk_bigram_flags_05_with_unigrams => "cjk-bigram-05-unigrams",
    cjk_bigram_flags_06 => "cjk-bigram-06",
    cjk_bigram_flags_06_with_unigrams => "cjk-bigram-06-unigrams",
    cjk_bigram_flags_07 => "cjk-bigram-07",
    cjk_bigram_flags_07_with_unigrams => "cjk-bigram-07-unigrams",
    cjk_bigram_hangul_only => "cjk-bigram-08",
    cjk_bigram_hangul_only_with_unigrams => "cjk-bigram-08-unigrams",
    cjk_bigram_flags_09 => "cjk-bigram-09",
    cjk_bigram_flags_09_with_unigrams => "cjk-bigram-09-unigrams",
    cjk_bigram_flags_10 => "cjk-bigram-10",
    cjk_bigram_flags_10_with_unigrams => "cjk-bigram-10-unigrams",
    cjk_bigram_flags_11 => "cjk-bigram-11",
    cjk_bigram_flags_11_with_unigrams => "cjk-bigram-11-unigrams",
    cjk_bigram_flags_12 => "cjk-bigram-12",
    cjk_bigram_flags_12_with_unigrams => "cjk-bigram-12-unigrams",
    cjk_bigram_flags_13 => "cjk-bigram-13",
    cjk_bigram_flags_13_with_unigrams => "cjk-bigram-13-unigrams",
    cjk_bigram_flags_14 => "cjk-bigram-14",
    cjk_bigram_flags_14_with_unigrams => "cjk-bigram-14-unigrams",
    cjk_bigram_all_scripts => "cjk-bigram-15",
    cjk_bigram_all_scripts_with_unigrams => "cjk-bigram-15-unigrams",
    cjk_bigram_reads_booleans_as_parse_boolean => "cjk-bigram-odd-booleans",
    factory_names_compare_case_insensitively => "name-case-insensitive",
    factory_names_lower_case_the_kelvin_sign => "name-kelvin-sign",
    unknown_arabic_parameter_is_refused => "refuse-arabic-unknown",
    unparsable_match_version_is_refused => "refuse-bad-version",
    unknown_chinese_parameter_is_refused => "refuse-chinese-unknown",
    miscased_cjk_parameter_is_refused => "refuse-cjk-unknown",
    malformed_articles_file_is_refused => "refuse-elision-malformed-file",
    missing_articles_file_is_refused => "refuse-elision-missing-file",
    articles_file_without_version_is_refused => "refuse-elision-no-version",
    greek_without_version_is_refused => "refuse-greek-no-version",
    unknown_greek_parameter_is_refused => "refuse-greek-unknown",
}
