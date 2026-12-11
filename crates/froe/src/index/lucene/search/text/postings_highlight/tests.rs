//! The sentence iterator and the highlighter against the image:
//! `tests/fixtures/jdk-sentence-vectors.tsv`, which
//! `crates/froe-cli/tests/interop/judge/SentenceVectors.java` printed from
//! the pinned image's JDK and `oak-lucene` bundle (its header documents
//! the lines).

use std::collections::BTreeMap;
use std::collections::HashMap;
use std::io::Write;

use super::break_iterator::{Class, SentenceBreakIterator, class_of};
use super::{PostingsHighlightError, highlight_fields};
use crate::external_sort::{RunLocation, SortBudget};
use crate::index::lucene::codec::postings::IndexOptions;
use crate::index::lucene::codec::segment_info::SegmentDirectory;
use crate::index::lucene::search::api::{Occur, Query, Term};
use crate::index::lucene::search::reader::segment::MemoryDirectory;
use crate::index::lucene::search::reader::view::IndexReaderView;
use crate::index::lucene::writer::{
    Document, Field, LuceneIndexWriter, SegmentCodec, StoredValue, Token,
};

/// The vectors, one `Vec` of tab-separated columns per line.
fn vectors() -> Vec<Vec<String>> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/jdk-sentence-vectors.tsv");
    let text = std::fs::read_to_string(&path).expect("the sentence vectors");
    text.lines()
        .filter(|line| !line.starts_with('#'))
        .map(|line| line.split('\t').map(str::to_owned).collect())
        .collect()
}

/// The UTF-16 units of an escaped column.
fn unescape(text: &str) -> Vec<u16> {
    let mut units = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find('\\') {
        units.extend(rest[..at].encode_utf16());
        let hex = &rest[at + 2..at + 6];
        units.push(u16::from_str_radix(hex, 16).expect("a \\u escape"));
        rest = &rest[at + 6..];
    }
    units.extend(rest.encode_utf16());
    units
}

/// A comma-terminated list of integers.
fn integers(list: &str) -> Vec<i32> {
    list.split(',')
        .filter(|item| !item.is_empty())
        .map(|item| item.parse().expect("an integer"))
        .collect()
}

/// Every boundary `next()` answers from the start.
fn boundaries(text: &[u16]) -> Vec<i32> {
    let mut iterator = SentenceBreakIterator::new(text);
    std::iter::from_fn(|| Some(iterator.next()))
        .take_while(|&next| next != SentenceBreakIterator::DONE)
        .collect()
}

/// The generator's signature contexts (`X` stands for the code point).
const CONTEXTS: [(&str, &str); 55] = [
    ("", ""),
    ("", "X"),
    ("A", "b"),
    ("A", "B"),
    ("A", " B"),
    ("A", " b"),
    ("A.", "B"),
    ("A.", "b"),
    ("A.", " B"),
    ("A.", " b"),
    ("A?", "b"),
    ("A?", " b"),
    ("A. ", "b"),
    ("A. ", ""),
    ("A. ", "B"),
    ("A? ", "b"),
    ("A.", ""),
    ("A?", ""),
    ("", ". B"),
    ("", "? b"),
    ("", " B"),
    ("A.)", "b"),
    ("A. ", " b"),
    ("A. ", "Xb"),
    ("1.", "2"),
    ("A..", "b"),
    ("A", "X B"),
    ("A", ") B"),
    ("A", "\" B"),
    ("A ", " b"),
    ("", " b"),
    (" ", "b"),
    ("A.", " b"),
    ("A. ", "1"),
    ("A.", "1"),
    ("A", "X b"),
    ("A.", "X b"),
    ("A. ", "X B"),
    ("A.", ". B"),
    ("A.", "? B"),
    ("A", "? b"),
    ("A", ". b"),
    ("A", ".b"),
    ("A.\u{301}", "b"),
    ("A. \u{301}", "b"),
    ("A.\u{ad}", " b"),
    ("A. ", ". b"),
    ("A. ", "( b"),
    ("a.", "a"),
    ("a. ", "a"),
    ("#.", "#"),
    ("#.\"", "#"),
    ("A. \"", "#b"),
    ("A.", "X#"),
    ("A", ".X"),
];

/// The model's signature of a code point's units, as the generator prints
/// it.
fn signature(point: &[u16]) -> String {
    let mut out = String::new();
    for (before, after) in CONTEXTS {
        let mut text = Vec::new();
        for (part, with_point) in [(before, false), ("", true), (after, false)] {
            if with_point {
                text.extend_from_slice(point);
                continue;
            }
            for unit in part.encode_utf16() {
                if unit == u16::from(b'X') {
                    text.extend_from_slice(point);
                } else {
                    text.push(unit);
                }
            }
        }
        for boundary in boundaries(&text) {
            out.push_str(&boundary.to_string());
            out.push(',');
        }
        out.push('|');
    }
    out
}

/// The units of a code point as the generator writes it: a surrogate code
/// point alone.
fn point_units(point: u32) -> Vec<u16> {
    if (0xD800..0xE000).contains(&point) {
        return vec![u16::try_from(point).expect("a surrogate")];
    }
    let mut units = [0; 2];
    char::from_u32(point)
        .expect("a scalar value")
        .encode_utf16(&mut units)
        .to_vec()
}

/// Every code point segments in every signature context as the image's
/// sentence iterator segments it.
#[test]
fn every_code_point_signature_reproduces() {
    let lines = vectors();
    let signatures: HashMap<&str, &str> = lines
        .iter()
        .filter(|line| line[0] == "s")
        .map(|line| (line[1].as_str(), line[2].as_str()))
        .collect();
    let runs: Vec<(u32, &str)> = lines
        .iter()
        .filter(|line| line[0] == "r")
        .map(|line| {
            (
                u32::from_str_radix(&line[1], 16).expect("a code point"),
                line[2].as_str(),
            )
        })
        .collect();
    assert_eq!(runs.first().map(|run| run.0), Some(0));
    let mut model: HashMap<(Class, usize), String> = HashMap::new();
    let mut failures = Vec::new();
    for (at, &(first, id)) in runs.iter().enumerate() {
        let end = runs.get(at + 1).map_or(0x11_0000, |run| run.0);
        let expected = signatures[id];
        for point in first..end {
            let units = point_units(point);
            let class = if (0xD800..0xE000).contains(&point) {
                Class::Other
            } else {
                class_of(point)
            };
            let ours = model
                .entry((class, units.len()))
                .or_insert_with(|| signature(&units));
            if ours != expected && failures.len() < 20 {
                failures.push(format!("U+{point:04X} {class:?}: {ours} != {expected}"));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// The `p` queries the model still answers differently from the image
/// (text, then `@` and the offset): see [`super::break_iterator`]'s
/// open question.
const KNOWN_PRECEDING: [&str; 12] = [
    r"\uD803\uDEAD\uD800\uD835\uDC1A\uD83C\uDFFB\uD83C\uDFFB.\u00A0\uD800\uDC0C.'(\uD800\uDD00\u02B0\u3002\u3002\u0903\uD800\uDC00\uD801\uDC00\uD801\uDC28@16",
    r#"\u000B\uD800\uDD07\u0964(\uFF0E\uD823\uDCD6".\uFEFF(\uDC00+$#\uFF1F!@12"#,
    r#"\uDC00\uFF1F\u0903\u0903\u3000\uFF0E('\uD801\uDCA0\uFF1F#"\uD800\uDC0C\uD800\uDF76\uDB80\uDC00\uD835\uDC1A\uD800\uDC00@7"#,
    r#"\uDC00\uFF1F\u0903\u0903\u3000\uFF0E('\uD801\uDCA0\uFF1F#"\uD800\uDC0C\uD800\uDF76\uDB80\uDC00\uD835\uDC1A\uD800\uDC00@8"#,
    r#"\uDC00\uFF1F\u0903\u0903\u3000\uFF0E('\uD801\uDCA0\uFF1F#"\uD800\uDC0C\uD800\uDF76\uDB80\uDC00\uD835\uDC1A\uD800\uDC00@9"#,
    r#"\uDC00\uFF1F\u0903\u0903\u3000\uFF0E('\uD801\uDCA0\uFF1F#"\uD800\uDC0C\uD800\uDF76\uDB80\uDC00\uD835\uDC1A\uD800\uDC00@10"#,
    r#"\uDC00\uFF1F\u0903\u0903\u3000\uFF0E('\uD801\uDCA0\uFF1F#"\uD800\uDC0C\uD800\uDF76\uDB80\uDC00\uD835\uDC1A\uD800\uDC00@11"#,
    r###"2b\u0301.."##A@7"###,
    r#".."\u0964\u0301\uD800\uDC0C# "?@4"#,
    r#".."\u0964\u0301\uD800\uDC0C# "?@5"#,
    r##")  \u2029).)"#b@9"##,
    r##"\u2029 ."#bb"@5"##,
];

/// The `o` texts the model still answers differently from the image.
const KNOWN_DRIVEN: [&str; 7] = [
    r"\uD803\uDEAD\uD800\uDD40\uD800\u000C\u0965^\u0488(\uFFFF\u3002\u0085\u000B.\u000B\uD800\uDD40\uD835\uDEC1\u2029\u0009\uD801\uDCA0",
    r#""A#"\u0301A?\uD800\uDC0CA""2\uFFFF\u0301b\u2029 .?2.\uD800\uDC0C\u2029"\u0964#"#,
    r#"\uD804\uDC00\u16EE\u000A\uD835\uDEC1\u000BA\uFFFF\uD801\uDCA0\u0000\u000A"\uD804\uDCBD!\uD835\uDC1A\u02B0,\uFF0E-\uD804\uDCBD\u000D\uD800\uDD00\u3002?"#,
    r#" \u0301\uD800\uDC0C"\u0301\u0964\u2029A\u09642\u2029? \uFFFF\u2029.?bA?.\u0964)\uFFFF\uFFFF\u2029\u0301b"#,
    r"\u0085\u00A6\uD800\uDD07\uD801\uDF80\uFFFF+\uD804\uDC00\uD800\uDF76\u16EE\uD800\uDC00\u00A6!\u0965\u00ADA\uD80D\uDC30\uD807\uDFDD\uD807\uDFDD\u3002\u0378.\u0903\u3000\uFEFF\u01C5_-\u000B\u0085",
    r"##? \uFFFF\u03012??2..#) )\u2029#\u0301",
    r"\uD800\uDD37\u00AD\u0000\u000B \uDC00\u0378\u0965\uD823\uDCD6_(._\u00B2b\u00AB\u0301\u00AB2\u00A0\uD804\uDCBD\uD800\uDD00\u0378\u000C\uFEFF?\uD801\uDF80\u0964\uDB80\uDC00\uE000",
];

/// The highlight cases those divergences reach.
const KNOWN_HIGHLIGHTS: [&str; 1] = ["odd_sentences"];

/// `next()` from the start reproduces every boundary of every text.
#[test]
fn every_forward_boundary_reproduces() {
    let mut failures = Vec::new();
    let mut count = 0;
    for line in vectors().iter().filter(|line| line[0] == "f") {
        count += 1;
        let text = unescape(&line[1]);
        let ours = boundaries(&text);
        if ours != integers(&line[2]) {
            failures.push(format!("{}: {ours:?} != {}", line[1], line[2]));
        }
    }
    assert!(count > 3000, "{count} texts");
    assert!(
        failures.is_empty(),
        "{} failures: {failures:#?}",
        failures.len()
    );
}

/// `preceding(o)` and the `next()` after it, on a fresh iterator, for
/// every offset of every text.
#[test]
fn every_preceding_reproduces() {
    let mut failures = Vec::new();
    for line in vectors().iter().filter(|line| line[0] == "p") {
        let text = unescape(&line[1]);
        for query in line[2].split(',').filter(|query| !query.is_empty()) {
            let parts = integers(&query.replace(':', ","));
            let mut iterator = SentenceBreakIterator::new(&text);
            let ours = [iterator.preceding(parts[0]), iterator.next()];
            if ours != parts[1..] {
                failures.push(format!("{}@{}", line[1], parts[0]));
            }
        }
    }
    assert_eq!(failures, KNOWN_PRECEDING, "the divergences from the image");
}

/// The iterator driven as `highlightDoc` drives it, over ascending match
/// starts, one text after another, answers as the image's shared one did.
#[test]
fn the_highlighter_s_call_pattern_reproduces() {
    let mut failures = Vec::new();
    for line in vectors().iter().filter(|line| line[0] == "o") {
        let text = unescape(&line[1]);
        let length = i32::try_from(text.len()).expect("a short text");
        let mut iterator = SentenceBreakIterator::new(&text);
        let mut answers = Vec::new();
        let mut end = -1;
        for start in integers(&line[2]) {
            if start >= end {
                let preceding = iterator.preceding(start + 1);
                let next = iterator.next();
                end = next.min(length);
                answers.extend([preceding, next]);
            }
        }
        let expected = integers(&line[3].replace(':', ","));
        if answers != expected {
            failures.push(line[1].clone());
        }
    }
    assert_eq!(failures, KNOWN_DRIVEN, "the divergences from the image");
}

// ---------------------------------------------------------------------------
// The highlighter.

/// A directory that keeps what the writer gives it.
#[derive(Default)]
struct Collected(BTreeMap<String, Vec<u8>>);

impl SegmentDirectory for Collected {
    fn write_file(
        &mut self,
        name: &str,
        write: &mut dyn FnMut(&mut dyn Write) -> crate::error::Result<()>,
    ) -> crate::error::Result<()> {
        let mut bytes = Vec::new();
        write(&mut bytes)?;
        self.0.insert(name.to_owned(), bytes);
        Ok(())
    }
}

/// `WhitespaceAnalyzer`'s tokens of a value the generator only separates
/// with spaces: offsets in UTF-16 units.
fn whitespace_tokens(value: &[u16]) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut start = None;
    for at in 0..=value.len() {
        let space = value.get(at).is_none_or(|&unit| unit == u16::from(b' '));
        match (space, start) {
            (false, None) => start = Some(at),
            (true, Some(from)) => {
                let word = String::from_utf16(&value[from..at]).expect("whole code points");
                let offset = |at: usize| i32::try_from(at).expect("a short value");
                tokens.push(Token::new(word.into_bytes(), 1, offset(from), offset(at)));
                start = None;
            }
            _ => {}
        }
    }
    tokens
}

/// One `hd` line: document, field name, how it is indexed, value.
type CaseField = (usize, String, String, Vec<u16>);

/// The documents of one case, written by froe's writer into one segment.
fn index(fields: &[CaseField]) -> MemoryDirectory {
    let documents = fields.iter().map(|field| field.0 + 1).max().unwrap_or(0);
    let runs = std::env::temp_dir().join(format!(
        "froe-postings-highlight-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    std::fs::create_dir_all(&runs).expect("the run directory");
    let mut writer = LuceneIndexWriter::new(
        Collected::default(),
        RunLocation::new(&runs, "highlight"),
        SortBudget::of_bytes(1 << 26),
    )
    .with_codec(SegmentCodec::Oak);
    for doc in 0..documents {
        let mut document = Document::new();
        for (_, name, how, value) in fields.iter().filter(|field| field.0 == doc) {
            let text = String::from_utf16(value).expect("whole code points");
            let mut field = match how.as_str() {
                "o" | "p" => {
                    let options = if how == "o" {
                        IndexOptions::DocumentsAndFrequenciesAndPositionsAndOffsets
                    } else {
                        IndexOptions::DocumentsAndFrequenciesAndPositions
                    };
                    let mut field = Field::indexed(name.clone(), options, whitespace_tokens(value));
                    field.final_offset = i32::try_from(value.len()).expect("a short value");
                    field
                }
                "s" => Field::stored(name.clone(), StoredValue::Text(text.clone())),
                other => panic!("field kind {other}"),
            };
            field.stored = Some(StoredValue::Text(text));
            document = document.with(field);
        }
        writer.add_document(&document).expect("add");
    }
    let (directory, _) = writer.finish().expect("finish");
    let _ = std::fs::remove_dir_all(&runs);
    MemoryDirectory { files: directory.0 }
}

fn term(field: &str, text: &str) -> Term {
    Term {
        field: field.to_owned(),
        bytes: String::from_utf16(&unescape(text))
            .expect("whole code points")
            .into_bytes(),
    }
}

/// The query of an `hq` line.
fn query(parts: &[String]) -> Query {
    match parts[0].as_str() {
        "T" => Query::Term {
            term: term(&parts[1], &parts[2]),
            boost: 1.0,
        },
        "P" => Query::Phrase {
            terms: parts[2..]
                .iter()
                .map(|word| term(&parts[1], word))
                .collect(),
            positions: (0..).take(parts.len() - 2).collect(),
            slop: 0,
            boost: 1.0,
        },
        "X" => Query::Prefix {
            prefix: term(&parts[1], &parts[2]),
            boost: 1.0,
        },
        "F" => Query::Fuzzy {
            term: term(&parts[1], &parts[2]),
            max_edits: 2,
            prefix_length: 0,
            max_expansions: 50,
            transpositions: true,
            boost: 1.0,
        },
        "A" => Query::MatchAll { boost: 1.0 },
        "B" => Query::Boolean {
            clauses: parts[1..]
                .chunks(3)
                .map(|clause| {
                    let occur = match clause[0].as_str() {
                        "+" => Occur::Must,
                        "-" => Occur::MustNot,
                        _ => Occur::Should,
                    };
                    (
                        Query::Term {
                            term: term(&clause[1], &clause[2]),
                            boost: 1.0,
                        },
                        occur,
                    )
                })
                .collect(),
            disable_coord: false,
            minimum_should_match: 0,
            boost: 1.0,
        },
        other => panic!("query kind {other}"),
    }
}

/// `Arrays.toString(String[])`.
fn arrays_to_string(snippets: &[Option<Vec<u16>>]) -> Vec<u16> {
    let mut out: Vec<u16> = "[".encode_utf16().collect();
    for (at, snippet) in snippets.iter().enumerate() {
        if at > 0 {
            out.extend(", ".encode_utf16());
        }
        match snippet {
            Some(units) => out.extend_from_slice(units),
            None => out.extend("null".encode_utf16()),
        }
    }
    out.push(u16::from(b']'));
    out
}

/// The answer the generator prints, as UTF-16 columns.
fn answer(
    result: Result<super::JavaHashMap<super::Snippets>, PostingsHighlightError>,
) -> Vec<Vec<u16>> {
    match result {
        Ok(map) => map
            .iter()
            .flat_map(|(key, value)| [key.encode_utf16().collect(), arrays_to_string(value)])
            .collect(),
        Err(PostingsHighlightError::IllegalArgument(message)) => vec![
            "!".encode_utf16().collect(),
            format!("java.lang.IllegalArgumentException: {message}")
                .encode_utf16()
                .collect(),
        ],
        Err(other) => vec![
            "!".encode_utf16().collect(),
            format!("{other}").encode_utf16().collect(),
        ],
    }
}

/// Every `highlightFields` call of the generator answers what Lucene's
/// answered, the QI §8.5 E3 excerpt among them.
#[test]
fn every_highlight_reproduces() {
    let lines = vectors();
    let mut fields: BTreeMap<&str, Vec<CaseField>> = BTreeMap::new();
    let mut queries = HashMap::new();
    let mut asks = HashMap::new();
    let mut expected = Vec::new();
    for line in &lines {
        match line[0].as_str() {
            "hd" => fields.entry(line[1].as_str()).or_default().push((
                line[2].parse().expect("a document"),
                String::from_utf16(&unescape(&line[3])).expect("a field name"),
                line[4].clone(),
                unescape(&line[5]),
            )),
            "hq" => {
                queries.insert(line[1].as_str(), query(&line[2..]));
            }
            "hf" => {
                asks.insert(line[1].as_str(), &line[2..]);
            }
            "h" => expected.push((line[1].as_str(), &line[2..])),
            _ => {}
        }
    }
    assert!(expected.iter().any(|(name, _)| *name == "e3"));
    let mut failures = Vec::new();
    let mut unexpected = Vec::new();
    for (name, answer_columns) in expected {
        let directory = index(&fields[name]);
        let reader = IndexReaderView::open(&directory)
            .expect("the reader opens")
            .expect("a commit");
        let ask = asks[name];
        let doc: i32 = ask[0].parse().expect("a document");
        let passages: i32 = ask[1].parse().expect("a passage count");
        let names: Vec<String> = ask[2..]
            .iter()
            .map(|name| String::from_utf16(&unescape(name)).expect("a name"))
            .collect();
        let max_passages = vec![passages; names.len()];
        let ours = answer(highlight_fields(
            &names,
            &queries[name],
            &reader,
            &[doc],
            &max_passages,
        ));
        let theirs: Vec<Vec<u16>> = answer_columns
            .iter()
            .map(|column| unescape(column))
            .collect();
        if ours != theirs {
            let show = |columns: &[Vec<u16>]| -> Vec<String> {
                columns
                    .iter()
                    .map(|column| String::from_utf16_lossy(column))
                    .collect()
            };
            failures.push(format!("{name}: {:?} != {:?}", show(&ours), show(&theirs)));
            if !KNOWN_HIGHLIGHTS.contains(&name) {
                unexpected.push(name);
            }
        }
    }
    assert!(unexpected.is_empty(), "{failures:#?}");
    assert_eq!(failures.len(), KNOWN_HIGHLIGHTS.len(), "{failures:#?}");
}
