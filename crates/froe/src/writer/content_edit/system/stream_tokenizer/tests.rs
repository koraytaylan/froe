//! The tokenizer against `StreamTokenizerProbe.java`'s token streams from
//! the pinned image (spec-java-io-text.md §4.3), plus the spec's examples.
//!
//! Written clean-room; no JDK or prior-port source consulted.

use super::{StreamTokenizer, Token};
use crate::clean_room::{self, Case, Outcome, VectorFile};
use crate::content::property::double_to_text;

const DIRECTORY: &str = "wp5-stream-tokenizer";

fn hex_units(text: &str) -> String {
    let units: Vec<String> = text
        .encode_utf16()
        .map(|unit| format!("{unit:x}"))
        .collect();
    format!("[{}]", units.join(" "))
}

/// The probe's result column: every token, `;`-separated, then `EOF`.
fn stream(text: &str) -> String {
    let mut tokenizer = StreamTokenizer::new(text);
    let mut tokens = Vec::new();
    loop {
        tokens.push(match tokenizer.next_token() {
            Token::End => break,
            Token::Word(word) => format!("W{}", hex_units(&word)),
            Token::Quoted(quote, quoted) => format!("Q{quote:x}{}", hex_units(&quoted)),
            Token::Number(value) => {
                let bits = if value.is_nan() {
                    "nan".to_owned()
                } else {
                    format!("{:x}", value.to_bits())
                };
                format!("N[{bits},{}]", double_to_text(value))
            }
            Token::Ordinary(unit) => format!("O[{unit:x}]"),
        });
    }
    tokens.push("EOF".to_owned());
    tokens.join(";")
}

fn tokenize(case: &Case) -> Outcome {
    let text = case.input_text().expect("well-formed probe text");
    Outcome::returned(&stream(&text))
}

#[test]
fn hand_picked_texts_match_the_image() {
    clean_room::load(&format!("{DIRECTORY}/stream-tokenizer.tsv.gz"))
        .compare(tokenize)
        .assert_conforms();
}

#[test]
fn sweeps_match_the_image() {
    clean_room::load(&format!("{DIRECTORY}/stream-tokenizer-sweep.tsv.gz"))
        .compare(tokenize)
        .assert_conforms();
}

#[test]
fn seeded_random_texts_match_the_image() {
    clean_room::load(&format!(
        "{DIRECTORY}/stream-tokenizer-fuzz-seed-20261210.tsv.gz"
    ))
    .compare(tokenize)
    .assert_conforms();
}

/// Checks every `*.tsv.gz` in `FROE_WP5_FUZZ_DIRECTORY`: the full local
/// parity corpus (process.md §4.5), which is not committed.
#[test]
#[ignore = "runs the uncommitted 10^6-case corpus; set FROE_WP5_FUZZ_DIRECTORY"]
fn full_parity_corpus_matches_the_image() {
    let directory = std::env::var("FROE_WP5_FUZZ_DIRECTORY").expect("set FROE_WP5_FUZZ_DIRECTORY");
    let mut files: Vec<_> = std::fs::read_dir(&directory)
        .expect("read the corpus directory")
        .map(|entry| entry.expect("a directory entry").path())
        .filter(|path| path.to_string_lossy().ends_with(".tsv.gz"))
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no corpus files in {directory}");
    let mut cases = 0;
    for path in files {
        let file: VectorFile = clean_room::load(path.to_str().expect("a UTF-8 path"));
        cases += file.cases.len();
        file.compare(tokenize).assert_conforms();
    }
    eprintln!("{cases} cases conform");
}

fn tokens(text: &str) -> Vec<Token> {
    let mut tokenizer = StreamTokenizer::new(text);
    let mut tokens = Vec::new();
    loop {
        let token = tokenizer.next_token();
        if token == Token::End {
            return tokens;
        }
        tokens.push(token);
    }
}

fn word(text: &str) -> Token {
    Token::Word(text.to_owned())
}

#[test]
fn spec_examples() {
    assert_eq!(tokens("my:type1.v2"), [word("my:type1.v2")]);
    assert_eq!(
        tokens("a-b"),
        [word("a"), Token::Ordinary(u16::from(b'-')), word("b")]
    );
    assert_eq!(tokens(".5."), [Token::Number(0.5), Token::Number(0.0)]);
    assert_eq!(
        tokens("123456789012345678901234567890"),
        [Token::Number(1.234_567_890_123_456_6E29)]
    );
    assert_eq!(
        tokens("\"\\7777\""),
        [Token::Quoted(u16::from(b'"'), "?77".to_owned())]
    );
    assert_eq!(
        tokens("\"\\"),
        [Token::Quoted(u16::from(b'"'), "\u{FFFF}".to_owned())]
    );
    assert_eq!(tokens("a /* x *\r/ y */ b"), [word("a"), word("b")]);
    assert_eq!(
        tokens("a /* x \n*/ b */ c"),
        [word("a"), word("b"), Token::Ordinary(u16::from(b'*'))]
    );
    assert_eq!(tokens("a/b\nc"), [word("a"), word("c")]);
    assert_eq!(tokens("a /\nb\nc"), [word("a"), word("c")]);
}
