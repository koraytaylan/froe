//! The language analyzers Oak builds by class, against the image.
//!
//! `fixtures/lucene-language/analyzers/` holds, per class, its output at
//! `LUCENE_47` (Oak's default), at `LUCENE_CURRENT`, and with a
//! definition `stopwords` blob; the classes Oak cannot construct; and a
//! stop blob with malformed UTF-8. The older versions' vectors are
//! replayed by the module's own unit tests, because their tokenizers are
//! not this module's.

use froe::index::lucene::analysis::language::analyzers::{AnalyzerError, analyzer};
use froe::index::lucene::analysis::language::{MatchVersion, ResourceLoader};

use super::support::{FixtureLoader, Job, load, outcome_of, unescape};

/// The classes with vectors, by the short name their files carry.
const CLASSES: [&str; 32] = [
    "ArabicAnalyzer",
    "ArmenianAnalyzer",
    "BasqueAnalyzer",
    "BrazilianAnalyzer",
    "BulgarianAnalyzer",
    "CJKAnalyzer",
    "CatalanAnalyzer",
    "CzechAnalyzer",
    "DanishAnalyzer",
    "DutchAnalyzer",
    "EnglishAnalyzer",
    "FinnishAnalyzer",
    "FrenchAnalyzer",
    "GalicianAnalyzer",
    "GermanAnalyzer",
    "GreekAnalyzer",
    "HindiAnalyzer",
    "HungarianAnalyzer",
    "IndonesianAnalyzer",
    "IrishAnalyzer",
    "ItalianAnalyzer",
    "LatvianAnalyzer",
    "NorwegianAnalyzer",
    "PersianAnalyzer",
    "PortugueseAnalyzer",
    "RomanianAnalyzer",
    "RussianAnalyzer",
    "SoraniAnalyzer",
    "SpanishAnalyzer",
    "SwedishAnalyzer",
    "ThaiAnalyzer",
    "TurkishAnalyzer",
];

fn parameter<'a>(job: &'a Job, name: &str) -> Option<&'a str> {
    job.params
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

/// Replays one analyzer job: the same refusal, or the same stream for
/// every case.
fn replay(file: &str) {
    let job = load(file);
    let version = MatchVersion::parse_leniently(parameter(&job, "version").unwrap_or("LUCENE_47"))
        .expect("a version");
    let stopwords = parameter(&job, "stopwords").map(|name| {
        FixtureLoader
            .open(name)
            .unwrap_or_else(|| panic!("resource {name}"))
    });
    let built = analyzer(&job.target, version, stopwords.as_deref());
    let analyzer = match (built, &job.creation_error) {
        (Ok(analyzer), None) => analyzer,
        (Err(_), Some(_)) => return,
        (Ok(_), Some(error)) => panic!("{file}: Lucene refused ({error:?}), froe built it"),
        (Err(error), None) => panic!("{file}: froe refused ({error}), Lucene built it"),
    };
    let mut failures = Vec::new();
    for case in &job.cases {
        let text = String::from_utf16(&unescape(&case.input)).expect("analyzer inputs are text");
        let produced = outcome_of(&analyzer.tokens(&text).expect("the 4.7 grammar"));
        if produced != case.outcome {
            failures.push(format!(
                "input {:?}\n  lucene {:?}\n  froe   {:?}",
                case.input, case.outcome, produced
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{file}: {} of {} cases differ; first:\n{}",
        failures.len(),
        job.cases.len(),
        failures[..failures.len().min(3)].join("\n")
    );
}

#[test]
fn every_class_matches_lucene_at_oaks_default_version() {
    for class in CLASSES {
        replay(&format!("analyzers/{class}.tsv"));
    }
}

#[test]
fn lucene_current_behaves_as_the_latest_version() {
    for class in CLASSES {
        replay(&format!("analyzers/{class}-current.tsv"));
    }
}

#[test]
fn a_definition_stop_set_replaces_the_default_where_oak_passes_it() {
    for class in CLASSES {
        replay(&format!("analyzers/{class}-stopwords.tsv"));
    }
}

#[test]
fn a_malformed_stop_blob_is_read_with_replacement() {
    replay("analyzers/GermanAnalyzer-malformed-stopwords.tsv");
}

#[test]
fn classes_without_a_version_constructor_are_refused() {
    for class in ["ChineseAnalyzer", "SnowballAnalyzer"] {
        let job = load(&format!("analyzers/{class}.tsv"));
        assert!(job.creation_error.is_some(), "Lucene refused {class}");
        assert!(matches!(
            analyzer(&job.target, MatchVersion::Lucene47, None),
            Err(AnalyzerError::NoVersionConstructor { .. })
        ));
    }
}

#[test]
fn an_unknown_class_is_not_ours() {
    assert!(matches!(
        analyzer(
            "org.apache.lucene.analysis.core.NoSuchAnalyzer",
            MatchVersion::Lucene47,
            None
        ),
        Err(AnalyzerError::UnknownClass { .. })
    ));
}
