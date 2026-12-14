//! `SlowSynonymMap`, `SlowSynonymFilter` and the rule parsing of
//! `SlowSynonymFilterFactory`: the pre-3.4 synonym implementation, which
//! `SynonymFilterFactory` still selects for a `luceneMatchVersion` below
//! `LUCENE_34`.
//!
//! The map is a tree of `CharArrayMap`s keyed by word; a node with
//! synonyms ends a rule. The filter matches greedily (the longest rule
//! wins, backtracking through a push-back buffer) and replaces the matched
//! tokens with the rule's tokens. The factory's parser never sets
//! `includeOrig`, so the original tokens of a match are never re-emitted.

use std::collections::{HashMap, VecDeque};

use super::super::super::char_array_set::lower_case_in_place;
use super::super::super::error::{AnalysisResult, JavaException};
use super::super::super::factory::TokenizerFactory;
use super::super::super::jdk_character::is_whitespace;
use super::super::super::reader::StringReader;
use super::super::super::stream::{Attributes, TokenStream, delegate_to_input_except_reset};

/// A replacement token: what `SlowSynonymFilter` reads of a `Token`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SlowToken {
    term: Vec<u16>,
    position_increment: i32,
}

/// One node of a `SlowSynonymMap`.
#[derive(Debug, Default)]
struct SlowNode {
    submap: Option<HashMap<Vec<u16>, usize>>,
    synonyms: Option<Vec<SlowToken>>,
}

/// `SlowSynonymMap`: the root is node 0.
#[derive(Debug)]
pub(crate) struct SlowSynonymMap {
    ignore_case: bool,
    nodes: Vec<SlowNode>,
}

impl SlowSynonymMap {
    /// The Java constructor.
    pub(crate) fn new(ignore_case: bool) -> Self {
        Self {
            ignore_case,
            nodes: vec![SlowNode::default()],
        }
    }

    /// The `CharArrayMap` key of `word`: lower-cased by code point when
    /// the map ignores case (it is built at `LUCENE_CURRENT`).
    fn key(&self, word: &[u16]) -> Vec<u16> {
        let mut key = word.to_vec();
        if self.ignore_case {
            lower_case_in_place(&mut key, false);
        }
        key
    }

    /// `submap.get(word)` of node `node`.
    fn child(&self, node: usize, word: &[u16]) -> Option<usize> {
        let submap = self.nodes[node].submap.as_ref()?;
        submap.get(&self.key(word)).copied()
    }

    /// `add(singleMatch, replacement, false, true)`: merged into whatever
    /// the path already maps to.
    fn add(&mut self, single_match: &[Vec<u16>], replacement: Vec<SlowToken>) {
        let mut current = 0;
        for word in single_match {
            let key = self.key(word);
            let fresh = self.nodes.len();
            let next = *self.nodes[current]
                .submap
                .get_or_insert_with(HashMap::new)
                .entry(key)
                .or_insert(fresh);
            if next == fresh {
                self.nodes.push(SlowNode::default());
            }
            current = next;
        }
        let node = &mut self.nodes[current];
        node.synonyms = Some(match node.synonyms.take() {
            None => replacement,
            Some(existing) => merge_tokens(&existing, &replacement),
        });
    }
}

/// `makeTokens`: each word a token at increment 1.
fn make_tokens(words: &[Vec<u16>]) -> Vec<SlowToken> {
    words
        .iter()
        .map(|word| SlowToken {
            term: word.clone(),
            position_increment: 1,
        })
        .collect()
}

/// `mergeTokens(lst1, lst2)`: both lists interleaved by position, the
/// first list's token first at a shared position.
fn merge_tokens(first: &[SlowToken], second: &[SlowToken]) -> Vec<SlowToken> {
    let mut result = Vec::new();
    let mut position = 0;
    let (mut index1, mut index2) = (0, 0);
    let mut position1 = first.first().map_or(0, |token| token.position_increment);
    let mut position2 = second.first().map_or(0, |token| token.position_increment);
    while index1 < first.len() || index2 < second.len() {
        while index1 < first.len() && (position1 <= position2 || index2 >= second.len()) {
            result.push(SlowToken {
                term: first[index1].term.clone(),
                position_increment: position1 - position,
            });
            position = position1;
            index1 += 1;
            position1 += first
                .get(index1)
                .map_or(0, |token| token.position_increment);
        }
        while index2 < second.len() && (position2 <= position1 || index1 >= first.len()) {
            result.push(SlowToken {
                term: second[index2].term.clone(),
                position_increment: position2 - position,
            });
            position = position2;
            index2 += 1;
            position2 += second
                .get(index2)
                .map_or(0, |token| token.position_increment);
        }
    }
    result
}

/// `SlowSynonymFilterFactory.parseRules`, rule by rule.
pub(crate) fn parse_rules(
    rules: &[Vec<u16>],
    map: &mut SlowSynonymMap,
    expand: bool,
    tokenizer: Option<&dyn TokenizerFactory>,
) -> AnalysisResult<()> {
    for rule in rules {
        let mapping = split_smart(rule, &[u16::from(b'='), u16::from(b'>')], false);
        if mapping.len() > 2 {
            return Err(JavaException::illegal_argument(format!(
                "Invalid Synonym Rule:{}",
                String::from_utf16_lossy(rule)
            ))
            .into());
        }
        let Some(left) = mapping.first() else {
            return Err(index_out_of_bounds(0, 0).into());
        };
        let source = synonym_list(left, tokenizer)?;
        let target = if let Some(right) = mapping.get(1) {
            synonym_list(right, tokenizer)?
        } else if expand {
            source.clone()
        } else {
            let Some(first) = source.first() else {
                return Err(index_out_of_bounds(0, 0).into());
            };
            vec![first.clone()]
        };
        for from in &source {
            for to in &target {
                map.add(from, make_tokens(to));
            }
        }
    }
    Ok(())
}

/// `ArrayList.get`'s exception.
fn index_out_of_bounds(index: usize, length: usize) -> JavaException {
    JavaException::new(
        "java.lang.IndexOutOfBoundsException",
        format!("Index {index} out of bounds for length {length}"),
    )
}

/// `getSynList`: the comma-separated synonyms, each split into words.
fn synonym_list(
    text: &[u16],
    tokenizer: Option<&dyn TokenizerFactory>,
) -> AnalysisResult<Vec<Vec<Vec<u16>>>> {
    let mut list = Vec::new();
    for item in split_smart(text, &[u16::from(b',')], false) {
        list.push(match tokenizer {
            None => split_whitespace(&item),
            Some(factory) => split_by_tokenizer(&item, factory)?,
        });
    }
    Ok(list)
}

/// `splitByTokenizer`: a new tokenizer over the text, its non-empty terms.
/// Neither `end()` nor `close()` is called on it.
fn split_by_tokenizer(
    text: &[u16],
    factory: &dyn TokenizerFactory,
) -> AnalysisResult<Vec<Vec<u16>>> {
    let mut tokenizer = factory.create()?;
    tokenizer.set_reader(Box::new(StringReader::new(text.to_vec())))?;
    let mut attributes = Attributes::default();
    tokenizer.reset()?;
    let mut words = Vec::new();
    while tokenizer.increment_token(&mut attributes)? {
        if !attributes.term.is_empty() {
            words.push(attributes.term.to_vec());
        }
    }
    Ok(words)
}

/// `splitSmart(s, separator, decode)` without decoding: pieces between
/// separators, empty ones dropped, a backslash kept with the unit after it.
fn split_smart(text: &[u16], separator: &[u16], decode: bool) -> Vec<Vec<u16>> {
    split_escaped(text, decode, |rest| {
        rest.starts_with(separator).then_some(separator.len())
    })
}

/// `splitWS(s, true)`: pieces between `Character.isWhitespace` units, with
/// backslash escapes decoded.
fn split_whitespace(text: &[u16]) -> Vec<Vec<u16>> {
    split_escaped(text, true, |rest| {
        rest.first()
            .filter(|&&unit| is_whitespace(u32::from(unit)))
            .map(|_| 1)
    })
}

/// The loop `splitSmart` and `splitWS` share; `separator_at` gives the
/// length of a separator at the start of the rest, if there is one.
fn split_escaped(
    text: &[u16],
    decode: bool,
    separator_at: impl Fn(&[u16]) -> Option<usize>,
) -> Vec<Vec<u16>> {
    let backslash = u16::from(b'\\');
    let mut pieces = Vec::new();
    let mut current = Vec::new();
    let mut at = 0;
    while at < text.len() {
        if let Some(length) = separator_at(&text[at..]) {
            if !current.is_empty() {
                pieces.push(std::mem::take(&mut current));
            }
            at += length;
            continue;
        }
        let mut unit = text[at];
        at += 1;
        if unit == backslash {
            if !decode {
                current.push(unit);
            }
            if at >= text.len() {
                break;
            }
            unit = text[at];
            at += 1;
            if decode {
                unit = decode_escape(unit);
            }
        }
        current.push(unit);
    }
    if !current.is_empty() {
        pieces.push(current);
    }
    pieces
}

/// The escapes `\n`, `\t`, `\r`, `\b` and `\f`; any other unit stands for
/// itself.
fn decode_escape(unit: u16) -> u16 {
    match u8::try_from(unit) {
        Ok(b'n') => 0x0a,
        Ok(b't') => 0x09,
        Ok(b'r') => 0x0d,
        Ok(b'b') => 0x08,
        Ok(b'f') => 0x0c,
        _ => unit,
    }
}

/// `SlowSynonymFilter`.
pub(crate) struct SlowSynonymFilter {
    input: Box<dyn TokenStream>,
    map: std::sync::Arc<SlowSynonymMap>,
    replacement: VecDeque<Attributes>,
    buffer: VecDeque<Attributes>,
    exhausted: bool,
}

impl SlowSynonymFilter {
    /// The Java constructor.
    pub(crate) fn new(input: Box<dyn TokenStream>, map: std::sync::Arc<SlowSynonymMap>) -> Self {
        Self {
            input,
            map,
            replacement: VecDeque::new(),
            buffer: VecDeque::new(),
            exhausted: false,
        }
    }

    /// `nextTok()`: a pushed-back token, or the next input token (a copy of
    /// the live attributes, which the caller restores when it emits it).
    fn next_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<Option<Attributes>> {
        if let Some(token) = self.buffer.pop_front() {
            return Ok(Some(token));
        }
        if !self.exhausted && self.input.increment_token(attributes)? {
            return Ok(Some(attributes.clone()));
        }
        self.exhausted = true;
        Ok(None)
    }

    /// `match(map)`: the deepest node with synonyms along the following
    /// tokens, the tokens it consumed prepended to `matched`.
    fn match_from(
        &mut self,
        start_node: usize,
        attributes: &mut Attributes,
        matched: &mut VecDeque<Attributes>,
    ) -> AnalysisResult<Option<usize>> {
        let map = std::sync::Arc::clone(&self.map);
        let mut node = start_node;
        let mut consumed: Vec<Attributes> = Vec::new();
        let mut last_match: Option<(usize, usize)> = None;
        loop {
            if map.nodes[node].synonyms.is_some() {
                last_match = Some((node, consumed.len()));
            }
            if map.nodes[node].submap.is_none() {
                break;
            }
            let Some(token) = self.next_token(attributes)? else {
                break;
            };
            if let Some(child) = map.child(node, &token.term) {
                consumed.push(token);
                node = child;
            } else {
                self.buffer.push_front(token);
                break;
            }
        }
        let Some((matched_node, keep_len)) = last_match else {
            for token in consumed.into_iter().rev() {
                self.buffer.push_front(token);
            }
            return Ok(None);
        };
        for token in consumed.drain(keep_len..).rev() {
            self.buffer.push_front(token);
        }
        for token in consumed.into_iter().rev() {
            matched.push_front(token);
        }
        Ok(Some(matched_node))
    }

    /// The replacement tokens of a match: copies of the first token with
    /// the rule's terms, ending where the last matched token ends.
    fn generate(
        &mut self,
        node: usize,
        first: &Attributes,
        last_end_offset: i32,
    ) -> AnalysisResult<()> {
        let map = std::sync::Arc::clone(&self.map);
        let synonyms = map.nodes[node].synonyms.as_deref().unwrap_or_default();
        let original_position = first.position_increment;
        let mut replacement_position = 0;
        let mut position = 0;
        for (index, token) in synonyms.iter().enumerate() {
            let mut generated = first.clone();
            generated.set_offset(generated.start_offset, last_end_offset)?;
            (*generated.term).clone_from(&token.term);
            replacement_position += token.position_increment;
            if index == 0 {
                replacement_position = original_position;
            }
            generated.set_position_increment(replacement_position - position)?;
            position += generated.position_increment;
            self.replacement.push_back(generated);
        }
        Ok(())
    }
}

impl TokenStream for SlowSynonymFilter {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        loop {
            if let Some(token) = self.replacement.pop_front() {
                attributes.restore(token);
                return Ok(true);
            }
            let Some(first) = self.next_token(attributes)? else {
                return Ok(false);
            };
            let Some(child) = self.map.child(0, &first.term) else {
                attributes.restore(first);
                return Ok(true);
            };
            let mut matched = VecDeque::new();
            let Some(node) = self.match_from(child, attributes, &mut matched)? else {
                attributes.restore(first);
                return Ok(true);
            };
            let last_end_offset = matched.back().unwrap_or(&first).end_offset;
            self.generate(node, &first, last_end_offset)?;
        }
    }

    /// `reset()`.
    fn reset(&mut self) -> AnalysisResult<()> {
        // The push-back buffer survives, as in Java.
        self.input.reset()?;
        self.replacement.clear();
        self.exhausted = false;
        Ok(())
    }

    delegate_to_input_except_reset!();
}

#[cfg(test)]
mod tests {
    use super::super::super::super::reader::CharStream;
    use super::super::super::super::stream::default_end;
    use super::*;
    use std::sync::Arc;

    struct VecTokenStream {
        tokens: Vec<Vec<u16>>,
        index: usize,
    }

    impl TokenStream for VecTokenStream {
        fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
            attributes.clear();
            let Some(term) = self.tokens.get(self.index) else {
                return Ok(false);
            };
            self.index += 1;
            (*attributes.term).clone_from(term);
            attributes.position_increment = 1;
            attributes.set_offset(0, i32::try_from(term.len()).expect("short term"))?;
            Ok(true)
        }

        fn reset(&mut self) -> AnalysisResult<()> {
            self.index = 0;
            Ok(())
        }

        fn end(&mut self, attributes: &mut Attributes) -> AnalysisResult<()> {
            default_end(attributes);
            Ok(())
        }

        fn close(&mut self) -> AnalysisResult<()> {
            Ok(())
        }

        fn set_reader(&mut self, _reader: Box<dyn CharStream>) -> AnalysisResult<()> {
            Ok(())
        }
    }

    #[test]
    fn deep_synonym_chain_matches_iteratively_without_stack_overflow() {
        let chain: Vec<Vec<u16>> = (0..5000)
            .map(|i| format!("w{i}").encode_utf16().collect())
            .collect();
        let mut map = SlowSynonymMap::new(false);
        map.add(&chain, make_tokens(&["merged".encode_utf16().collect()]));

        let mut filter = SlowSynonymFilter::new(
            Box::new(VecTokenStream {
                tokens: chain,
                index: 0,
            }),
            Arc::new(map),
        );
        filter.reset().expect("reset");
        let mut attrs = Attributes::default();
        assert!(filter.increment_token(&mut attrs).expect("matched"));
        assert_eq!(String::from_utf16_lossy(&attrs.term), "merged");
        assert!(!filter.increment_token(&mut attrs).expect("end"));
    }
}
