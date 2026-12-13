//! Every chain keeps a term's exact UTF-16 units beside its UTF-8 text.
//!
//! Java's terms are UTF-16 strings, so a term may hold an unpaired
//! surrogate. [`Token::term_utf16`] is that string; [`Token::term`] is its
//! UTF-8 with each unpaired surrogate become U+FFFD, which is what Lucene
//! writes to the index.

use super::custom::{AnalyzerNode, PropertyValue, create_instance};
use super::{
    Analyzer, AnalyzerSettings, BuiltToken, EndState, Staged, StagedToken, Token, field_names,
    lower_case, path_hierarchy, shingle, standard_tokenizer, suggest_tokenizer, word_delimiter,
};

const HIGH: u16 = 0xd800;
const LOW: u16 = 0xdc00;

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// The units with `unit` spliced in at `at`.
fn with(text: &str, at: usize, unit: u16) -> Vec<u16> {
    let mut units = units(text);
    units.insert(at, unit);
    units
}

fn staged(terms: &[Vec<u16>]) -> Staged {
    let mut offset = 0u32;
    let tokens = terms
        .iter()
        .map(|term| {
            let start = offset;
            offset += term.len() as u32 + 1;
            StagedToken {
                token: BuiltToken {
                    term: term.clone(),
                    position_increment: 1,
                    start_offset: start,
                    end_offset: start + term.len() as u32,
                    token_type: "word".to_owned(),
                },
                stop: EndState::default(),
            }
        })
        .collect();
    Staged {
        tokens,
        end: EndState::default(),
    }
}

fn terms(stream: &Staged) -> Vec<Vec<u16>> {
    stream
        .tokens
        .iter()
        .map(|staged| staged.token.term.clone())
        .collect()
}

/// Every public token's text is its units' lossy UTF-8.
fn assert_consistent(tokens: &[Token]) {
    for token in tokens {
        assert_eq!(token.term, String::from_utf16_lossy(&token.term_utf16));
    }
}

#[test]
fn the_standard_tokenizer_keeps_each_token_s_exact_units() {
    // An astral letter is one code point of two units; an unpaired
    // surrogate is a code point of its own with no word-break property, so
    // it separates tokens and never lands inside one.
    let input = with("𝐀b c", 4, HIGH);
    let produced = standard_tokenizer::tokenize(&input);
    let expected: Vec<Vec<u16>> = produced
        .tokens
        .iter()
        .map(|staged| {
            input[staged.token.start_offset as usize..staged.token.end_offset as usize].to_vec()
        })
        .collect();
    assert_eq!(terms(&produced), expected);
    assert_eq!(expected, vec![units("𝐀b"), units("c")]);
}

#[test]
fn the_path_hierarchy_tokenizer_keeps_an_unpaired_surrogate() {
    let input = with("/a/b", 2, HIGH);
    let produced = path_hierarchy::tokenize(&input);
    assert_eq!(
        terms(&produced),
        vec![with("/a", 2, HIGH), with("/a/b", 2, HIGH)]
    );
}

#[test]
fn the_suggest_tokenizer_keeps_an_unpaired_surrogate() {
    let input = with("xy\nz", 1, LOW);
    let produced = suggest_tokenizer::tokenize(&input);
    assert_eq!(terms(&produced), vec![with("xy", 1, LOW), units("z")]);
}

#[test]
fn the_lower_case_filter_leaves_an_unpaired_surrogate_alone() {
    let produced = lower_case::filter(staged(&[with("AB", 1, HIGH), with("𝐀C", 2, LOW)]));
    assert_eq!(
        terms(&produced),
        vec![with("ab", 1, HIGH), with("𝐀c", 2, LOW)]
    );
}

#[test]
fn the_word_delimiter_filter_keeps_an_unpaired_surrogate_in_its_part() {
    // A surrogate classifies as `ALPHA|DIGIT`, so it stays with its word.
    let produced = word_delimiter::filter(staged(&[with("a-b", 1, HIGH)]), true);
    assert_eq!(
        terms(&produced),
        vec![with("a-b", 1, HIGH), with("a", 1, HIGH), units("b")]
    );
}

#[test]
fn the_shingle_filter_joins_exact_units() {
    let produced = shingle::filter(staged(&[with("x", 1, LOW), units("y")]), 3);
    assert_eq!(
        terms(&produced),
        vec![with("x", 1, LOW), with("x y", 1, LOW), units("y")]
    );
}

#[test]
fn the_similarity_chain_keeps_its_hash_units() {
    let analyzer =
        Analyzer::new(AnalyzerSettings::default()).with_similarity_fields(vec!["sim:v".to_owned()]);
    let text = (0..64)
        .map(|n| format!("w{n}"))
        .collect::<Vec<_>>()
        .join(" ");
    let produced = analyzer.tokens("sim:v", &text);
    assert_ne!(produced.tokens, Vec::new());
    assert_consistent(&produced.tokens);
    for token in &produced.tokens {
        assert_eq!(token.term_utf16.len(), 8);
    }
    // Some hash unit falls among the surrogates, and its U+FFFD in the
    // text is not what the units hold.
    assert!(produced.tokens.iter().any(|token| {
        token
            .term_utf16
            .iter()
            .any(|unit| (0xd800..0xe000).contains(unit))
    }));
}

#[test]
fn oak_s_chains_carry_the_units_to_the_public_token() {
    let analyzer = Analyzer::new(AnalyzerSettings {
        evaluate_path_restrictions: true,
        ..AnalyzerSettings::default()
    });
    let ancestors = analyzer.tokens_units(field_names::ANCESTORS, &with("/a", 2, HIGH));
    assert_eq!(ancestors.tokens[0].term_utf16, with("/a", 2, HIGH));
    assert_eq!(ancestors.tokens[0].term, "/a\u{fffd}");
    let suggest = analyzer.tokens_units(field_names::SUGGEST, &with("Ab", 1, LOW));
    assert_eq!(suggest.tokens[0].term_utf16, with("Ab", 1, LOW));
    assert_eq!(suggest.tokens[0].term, "A\u{fffd}b");
    let default = analyzer.tokens_units("text", &units("Foo-𝐀"));
    assert_consistent(&default.tokens);
    assert_eq!(default.tokens[0].term_utf16, units("foo"));
}

#[test]
fn a_custom_default_analyzer_s_tokens_keep_their_units() {
    let node = AnalyzerNode {
        properties: Vec::new(),
        children: vec![(
            "tokenizer".to_owned(),
            AnalyzerNode {
                properties: vec![(
                    "name".to_owned(),
                    PropertyValue::String("Keyword".to_owned()),
                )],
                children: Vec::new(),
            },
        )],
    };
    let custom = create_instance(&node).expect("a keyword analyzer");
    let analyzer = Analyzer::new(AnalyzerSettings::default()).with_custom_default(custom);
    let input = with("ab", 1, HIGH);
    let produced = analyzer.tokens_units("text", &input);
    assert_eq!(produced.tokens.len(), 1);
    assert_eq!(produced.tokens[0].term_utf16, input);
    assert_eq!(produced.tokens[0].term, "a\u{fffd}b");
}

/// Lucene 4.7.2's `UnicodeUtil.UTF16toUTF8`: a high surrogate followed by
/// a low one is a four-byte sequence; any other surrogate — a high one not
/// followed by a low, or a low one on its own — is replaced by U+FFFD
/// (`EF BF BD`), and the unit after an unpaired high surrogate is encoded
/// on its own. The writer encodes [`Token::term`], so these must agree.
#[test]
fn the_term_bytes_of_an_unpaired_surrogate_are_lucene_s() {
    let analyzer = Analyzer::new(AnalyzerSettings::default());
    let cases: [(Vec<u16>, &[u8]); 4] = [
        (vec![0x61, HIGH, 0x62], b"a\xef\xbf\xbdb"),
        (vec![0x61, LOW, 0x62], b"a\xef\xbf\xbdb"),
        (vec![HIGH, HIGH, LOW], b"\xef\xbf\xbd\xf0\x90\x80\x80"),
        (vec![LOW, HIGH], b"\xef\xbf\xbd\xef\xbf\xbd"),
    ];
    for (input, bytes) in cases {
        let produced = analyzer.tokens_units(field_names::SUGGEST, &input);
        assert_eq!(produced.tokens.len(), 1);
        assert_eq!(produced.tokens[0].term_utf16, input);
        assert_eq!(produced.tokens[0].term.as_bytes(), bytes);
    }
    // And through Oak's default chain, where the standard tokenizer drops
    // the surrogate, the bytes are unchanged from before.
    let default = analyzer.tokens_units("text", &with("ab", 1, HIGH));
    assert_eq!(
        default
            .tokens
            .iter()
            .map(|token| token.term.as_bytes().to_vec())
            .collect::<Vec<_>>(),
        vec![b"a".to_vec(), b"b".to_vec()]
    );
}
