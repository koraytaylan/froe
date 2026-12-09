//! `thaiword` against the image: the factory over the judge's preset
//! streams at four match versions, its refusals, and streams with explicit
//! offsets and increments from `thai/ThaiJudge.java`.

use froe::index::lucene::analysis::language::{
    FactoryArguments, StreamEnd, Term, TermStream, build,
};

use super::support::{self, Outcome, load, outcome_of, unescape};

#[test]
fn thai_word_at_lucene_47() {
    support::replay_filter("thai/thaiword-LUCENE_47.tsv");
}

#[test]
fn thai_word_at_lucene_current() {
    support::replay_filter("thai/thaiword-LUCENE_CURRENT.tsv");
}

/// The first version whose filter leaves case alone and sets increments.
#[test]
fn thai_word_at_lucene_31() {
    support::replay_filter("thai/thaiword-LUCENE_31.tsv");
}

/// Before 3.1 the filter lower-cases per `char` and copies increments.
#[test]
fn thai_word_at_lucene_30() {
    support::replay_filter("thai/thaiword-LUCENE_30.tsv");
}

#[test]
fn thai_word_without_a_match_version_is_refused() {
    support::replay_filter("thai/thaiword-no-version.tsv");
}

#[test]
fn thai_word_with_an_unknown_parameter_is_refused() {
    support::replay_filter("thai/thaiword-unknown-parameter.tsv");
}

#[test]
fn thai_word_is_found_case_insensitively() {
    support::replay_filter("thai/thaiword-mixed-case.tsv");
}

/// Offsets that do not span the term ("a synonym") are kept whole on
/// every segment; increments of 0 and above 1 survive on the first.
#[test]
fn explicit_offsets_at_lucene_47() {
    replay_explicit("thai/explicit-LUCENE_47.tsv", "LUCENE_47");
}

#[test]
fn explicit_offsets_at_lucene_30() {
    replay_explicit("thai/explicit-LUCENE_30.tsv", "LUCENE_30");
}

fn replay_explicit(name: &str, version: &str) {
    let job = load(name);
    let arguments =
        FactoryArguments::from_pairs(&[("luceneMatchVersion", version)]).expect("arguments");
    let filter = build("thaiword", arguments, &support::FixtureLoader).expect("the filter");
    let mut failures = Vec::new();
    for case in &job.cases {
        let produced = outcome_of(&filter.filter(explicit_stream(&case.input)));
        if produced != case.outcome {
            failures.push(format!(
                "{:?}\n  lucene {:?}\n  froe   {produced:?}",
                case.input, case.outcome
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{name}: {} of {} differ:\n{}",
        failures.len(),
        job.cases.len(),
        failures[..failures.len().min(3)].join("\n")
    );
    assert!(
        job.cases
            .iter()
            .all(|case| matches!(case.outcome, Outcome::Stream { .. }))
    );
}

/// `ThaiJudge.Explicit`: `text~start~end~increment~type~keyword` tokens and
/// a final `end=<offset>`.
fn explicit_stream(line: &str) -> TermStream {
    let fields: Vec<&str> = line.split('\t').collect();
    let (tokens, last) = fields.split_at(fields.len() - 1);
    let offset: u32 = last[0]
        .strip_prefix("end=")
        .and_then(|value| value.parse().ok())
        .expect("a final offset");
    let terms = tokens
        .iter()
        .map(|token| {
            let parts: Vec<&str> = token.split('~').collect();
            let mut term = Term::new(
                "",
                parts[1].parse().expect("start"),
                parts[2].parse().expect("end"),
            );
            term.term = unescape(parts[0]);
            term.position_increment = parts[3].parse().expect("increment");
            parts[4].clone_into(&mut term.token_type);
            term.keyword = parts[5] == "1";
            term
        })
        .collect();
    TermStream {
        terms,
        end: StreamEnd {
            position_increment: 0,
            offset,
        },
        failure: None,
    }
}
