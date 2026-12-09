//! Reading the judge's vectors, and replaying them through froe.
//!
//! The format is `tests/fixtures/lucene-language/README.md`'s: a `job`
//! line, then per case an `in` line, its `token` lines and an `end` line —
//! or an `error` line where Lucene threw.

use super::inflate::{fixture_bytes, fixture_text};
use std::collections::BTreeMap;

use froe::index::lucene::analysis::language::{
    BuildError, FactoryArguments, LanguageFilter, ResourceLoader, StreamEnd, Term, TermStream,
    build, resources,
};

/// One expected token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Expected {
    pub(crate) term: Vec<u16>,
    pub(crate) position_increment: u32,
    pub(crate) position_length: u32,
    pub(crate) start_offset: u32,
    pub(crate) end_offset: u32,
    pub(crate) token_type: String,
    pub(crate) keyword: bool,
}

/// What one case produced.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Stream {
        tokens: Vec<Expected>,
        end: StreamEnd,
    },
    /// Lucene threw: the tokens consumed before it, then the exception.
    Error {
        tokens: Vec<Expected>,
        class: String,
        message: String,
    },
}

/// One input and what Lucene made of it.
#[derive(Clone, Debug)]
pub(crate) struct Case {
    pub(crate) input: String,
    pub(crate) outcome: Outcome,
}

/// One job of the judge.
#[derive(Clone, Debug)]
pub(crate) struct Job {
    pub(crate) kind: String,
    pub(crate) target: String,
    pub(crate) params: Vec<(String, String)>,
    /// Set when building the factory or analyzer itself threw.
    pub(crate) creation_error: Option<(String, String)>,
    pub(crate) cases: Vec<Case>,
}

/// Reads a vector file from `tests/fixtures/lucene-language/`.
pub(crate) fn load(name: &str) -> Job {
    parse(&fixture_text(name))
}

fn parse(text: &str) -> Job {
    let mut lines = text.lines().filter(|line| !line.starts_with('#'));
    let header: Vec<&str> = lines.next().expect("a job line").split('\t').collect();
    assert_eq!(header[0], "job");
    let mut job = Job {
        kind: header[1].to_owned(),
        target: header[2].to_owned(),
        params: parse_params(header.get(3).copied().unwrap_or("")),
        creation_error: None,
        cases: Vec::new(),
    };
    let mut tokens = Vec::new();
    for line in lines {
        let fields: Vec<&str> = line.split('\t').collect();
        match fields[0] {
            "in" => job.cases.push(Case {
                input: fields[1..].join("\t"),
                outcome: Outcome::Stream {
                    tokens: Vec::new(),
                    end: StreamEnd::default(),
                },
            }),
            "token" => tokens.push(Expected {
                term: unhex(fields[1]),
                position_increment: fields[2].parse().expect("increment"),
                position_length: fields[3].parse().expect("length"),
                start_offset: fields[4].parse().expect("start"),
                end_offset: fields[5].parse().expect("end"),
                token_type: fields[6].to_owned(),
                keyword: fields[7] == "1",
            }),
            "end" => {
                let case = job.cases.last_mut().expect("a case");
                case.outcome = Outcome::Stream {
                    tokens: std::mem::take(&mut tokens),
                    end: StreamEnd {
                        position_increment: fields[1].parse().expect("increment"),
                        offset: fields[2].parse().expect("offset"),
                    },
                };
            }
            "error" => {
                let error = (fields[1].to_owned(), fields[2..].join("\t"));
                match job.cases.last_mut() {
                    Some(case) => {
                        case.outcome = Outcome::Error {
                            tokens: std::mem::take(&mut tokens),
                            class: error.0,
                            message: error.1,
                        };
                    }
                    None => job.creation_error = Some(error),
                }
            }
            other => panic!("unknown vector line {other:?}"),
        }
    }
    job
}

fn parse_params(text: &str) -> Vec<(String, String)> {
    if text.is_empty() {
        return Vec::new();
    }
    text.split('|')
        .map(|pair| {
            let (name, value) = pair.split_once('=').expect("name=value");
            (unpercent(name), unpercent(value))
        })
        .collect()
}

fn unpercent(text: &str) -> String {
    text.replace("%7C", "|")
        .replace("%3D", "=")
        .replace("%25", "%")
}

/// Hexadecimal UTF-16, four digits a unit.
pub(crate) fn unhex(text: &str) -> Vec<u16> {
    (0..text.len() / 4)
        .map(|at| u16::from_str_radix(&text[at * 4..at * 4 + 4], 16).expect("hex"))
        .collect()
}

/// The judge's escapes: a backslash before `\`, `t`, `n`, `r`, or `u` and
/// four hex digits for one UTF-16 unit.
pub(crate) fn unescape(text: &str) -> Vec<u16> {
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut built = Vec::with_capacity(units.len());
    let mut at = 0;
    while at < units.len() {
        if units[at] != u16::from(b'\\') {
            built.push(units[at]);
            at += 1;
            continue;
        }
        let escaped = units[at + 1];
        at += 2;
        match u8::try_from(escaped).expect("an ASCII escape") {
            b't' => built.push(u16::from(b'\t')),
            b'n' => built.push(u16::from(b'\n')),
            b'r' => built.push(u16::from(b'\r')),
            b'\\' => built.push(u16::from(b'\\')),
            b'u' => {
                let digits = String::from_utf16(&units[at..at + 4]).expect("hex digits");
                built.push(u16::from_str_radix(&digits, 16).expect("hex"));
                at += 4;
            }
            other => panic!("unknown escape {other}"),
        }
    }
    built
}

/// The stream the judge's preset tokenizer replays for one input line:
/// tokens one space apart, increment 1, type `word` unless `@@type` says
/// otherwise, a keyword when prefixed with `!`.
pub(crate) fn preset_stream(line: &str) -> TermStream {
    let mut terms = Vec::new();
    let mut offset = 0u32;
    if !line.is_empty() {
        for raw in line.split('\t') {
            let (keyword, raw) = raw
                .strip_prefix('!')
                .map_or((false, raw), |rest| (true, rest));
            let (text, token_type) = raw.split_once("@@").unwrap_or((raw, "word"));
            let units = unescape(text);
            let length = units.len() as u32;
            let mut term = Term::new("", offset, offset + length);
            term.term = units;
            token_type.clone_into(&mut term.token_type);
            term.keyword = keyword;
            terms.push(term);
            offset += length + 1;
        }
    }
    TermStream {
        terms,
        end: StreamEnd {
            position_increment: 0,
            offset: offset.saturating_sub(1),
        },
        failure: None,
    }
}

/// The definition-node half of the judge's loader: files of
/// `tests/fixtures/lucene-language/resources/`, then the class path.
pub(crate) struct FixtureLoader;

impl ResourceLoader for FixtureLoader {
    fn open(&self, name: &str) -> Option<Vec<u8>> {
        if !name.is_empty()
            && let Some(bytes) = fixture_bytes(&format!("resources/{name}"))
        {
            return Some(bytes);
        }
        resources::classpath(name).map(<[u8]>::to_vec)
    }
}

/// The factory a filter job names — or the chain of them, joined by `>`,
/// whose params carry their index (`0.articles=…`) — built as the judge
/// built it.
pub(crate) fn build_job_filter(job: &Job) -> Result<Box<dyn LanguageFilter>, BuildError> {
    let names: Vec<&str> = job.target.split('>').collect();
    if names.len() == 1 {
        return build_one(&job.target, job.params.iter().cloned().collect());
    }
    let mut filters = Vec::new();
    for (index, name) in names.iter().enumerate() {
        let prefix = format!("{index}.");
        let arguments = job
            .params
            .iter()
            .filter_map(|(key, value)| {
                key.strip_prefix(&prefix)
                    .map(|key| (key.to_owned(), value.clone()))
            })
            .collect();
        filters.push(build_one(name, arguments)?);
    }
    Ok(Box::new(Chain(filters)))
}

/// Filters applied in turn, as the judge stacks a chain's factories.
#[derive(Debug)]
struct Chain(Vec<Box<dyn LanguageFilter>>);

impl LanguageFilter for Chain {
    fn filter(&self, input: TermStream) -> TermStream {
        self.0
            .iter()
            .fold(input, |stream, filter| filter.filter(stream))
    }
}

/// One factory, with the judge's default match version.
fn build_one(
    name: &str,
    mut arguments: BTreeMap<String, String>,
) -> Result<Box<dyn LanguageFilter>, BuildError> {
    match arguments.get("luceneMatchVersion").map(String::as_str) {
        None => {
            arguments.insert("luceneMatchVersion".into(), "LUCENE_47".into());
        }
        Some("<absent>") => {
            arguments.remove("luceneMatchVersion");
        }
        Some(_) => {}
    }
    build(name, FactoryArguments::new(arguments)?, &FixtureLoader)
}

/// What froe produced, in the vectors' terms.
pub(crate) fn outcome_of(stream: &TermStream) -> Outcome {
    let tokens = stream
        .terms
        .iter()
        .map(|term| Expected {
            term: term.term.clone(),
            position_increment: term.position_increment,
            position_length: term.position_length,
            start_offset: term.start_offset,
            end_offset: term.end_offset,
            token_type: term.token_type.clone(),
            keyword: term.keyword,
        })
        .collect();
    match &stream.failure {
        Some(exception) => Outcome::Error {
            tokens,
            class: exception.class.clone(),
            message: exception.message.clone(),
        },
        None => Outcome::Stream {
            tokens,
            end: stream.end,
        },
    }
}

/// Replays every case of a filter job and asserts froe agrees with each:
/// on the tokens and end state, and on whether the factory refuses.
pub(crate) fn replay_filter(name: &str) {
    let job = load(name);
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
        failures
            .iter()
            .take(5)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}
