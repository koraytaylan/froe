//! The character-folding filters of `analysis/miscellaneous/` (Lucene
//! 4.7.2): `ASCIIFoldingFilter`, `ScandinavianFoldingFilter` and
//! `CapitalizationFilter`.

use std::collections::HashSet;
use std::sync::Arc;

use super::super::arguments::Arguments;
use super::super::char_array_set::CharArraySet;
use super::super::error::{AnalysisResult, JavaException};
use super::super::factory::TokenFilterFactory;
use super::super::jdk_character::{to_lower_case, to_upper_case};
use super::super::stream::{
    Attributes, TokenStream, delegate_to_input, delegate_to_input_except_reset,
};
use super::super::version::Version;

/// What `foldToASCII` writes for each unit it folds, by unit.
static FOLDINGS: &[(u16, &str)] = &include!("../data/ascii_folding.rs");

/// `ASCIIFoldingFilter.foldToASCII(input, 0, output, 0, length)`.
pub(crate) fn fold_to_ascii(term: &[u16]) -> Vec<u16> {
    let mut output = Vec::with_capacity(term.len());
    for &unit in term {
        if unit < 0x80 {
            output.push(unit);
            continue;
        }
        match FOLDINGS.binary_search_by_key(&unit, |&(key, _)| key) {
            Ok(found) => output.extend(FOLDINGS[found].1.bytes().map(u16::from)),
            Err(_) => output.push(unit),
        }
    }
    output
}

/// `ASCIIFoldingFilter`: with `preserveOriginal` the folded term comes
/// first and the original follows at the same position.
pub(crate) struct AsciiFoldingFilter {
    input: Box<dyn TokenStream>,
    preserve_original: bool,
    state: Option<Attributes>,
}

impl AsciiFoldingFilter {
    pub(crate) fn new(input: Box<dyn TokenStream>, preserve_original: bool) -> Self {
        Self {
            input,
            preserve_original,
            state: None,
        }
    }
}

impl TokenStream for AsciiFoldingFilter {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        if let Some(state) = self.state.take() {
            attributes.restore(state);
            attributes.position_increment = 0;
            return Ok(true);
        }
        if !self.input.increment_token(attributes)? {
            return Ok(false);
        }
        if attributes.term.iter().any(|&unit| unit >= 0x80) {
            if self.preserve_original {
                self.state = Some(attributes.clone());
            }
            *attributes.term = fold_to_ascii(&attributes.term);
        }
        Ok(true)
    }

    fn reset(&mut self) -> AnalysisResult<()> {
        self.input.reset()?;
        self.state = None;
        Ok(())
    }

    delegate_to_input_except_reset!();
}

/// `ASCIIFoldingFilterFactory`.
pub(crate) struct AsciiFoldingFilterFactory {
    preserve_original: bool,
}

impl AsciiFoldingFilterFactory {
    pub(crate) fn construct(
        arguments: &mut Arguments,
        _version: Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        let preserve_original = arguments.get_boolean("preserveOriginal", false);
        arguments.ensure_consumed()?;
        Ok(Box::new(Self { preserve_original }))
    }
}

impl TokenFilterFactory for AsciiFoldingFilterFactory {
    fn create(&self, input: Box<dyn TokenStream>) -> AnalysisResult<Box<dyn TokenStream>> {
        Ok(Box::new(AsciiFoldingFilter::new(
            input,
            self.preserve_original,
        )))
    }
}

/// `ScandinavianFoldingFilter`'s pass over a term.
fn scandinavian_fold(term: &mut Vec<u16>) {
    let is = |unit: u16, letters: &[u8]| letters.iter().any(|&letter| unit == u16::from(letter));
    let len = term.len();
    let mut write = 0;
    let mut read = 0;
    while read < len {
        let unit = term[read];
        let mapped = match unit {
            0xE4..=0xE6 => u16::from(b'a'),
            0xC4..=0xC6 => u16::from(b'A'),
            0xF8 | 0xF6 => u16::from(b'o'),
            0xD8 | 0xD6 => u16::from(b'O'),
            _ => {
                term[write] = unit;
                write += 1;
                if read + 1 < len {
                    let next = term[read + 1];
                    if (is(unit, b"aA") && is(next, b"aAeEoO"))
                        || (is(unit, b"oO") && is(next, b"eEoO"))
                    {
                        read += 2;
                        continue;
                    }
                }
                read += 1;
                continue;
            }
        };
        term[write] = mapped;
        write += 1;
        read += 1;
    }
    term.truncate(write);
}

/// `ScandinavianFoldingFilter`.
pub(crate) struct ScandinavianFoldingFilter {
    input: Box<dyn TokenStream>,
}

impl TokenStream for ScandinavianFoldingFilter {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        if !self.input.increment_token(attributes)? {
            return Ok(false);
        }
        scandinavian_fold(&mut attributes.term);
        Ok(true)
    }

    delegate_to_input!();
}

/// `ScandinavianFoldingFilterFactory`.
pub(crate) struct ScandinavianFoldingFilterFactory;

impl ScandinavianFoldingFilterFactory {
    pub(crate) fn construct(
        arguments: &mut Arguments,
        _version: Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        arguments.ensure_consumed()?;
        Ok(Box::new(Self))
    }
}

impl TokenFilterFactory for ScandinavianFoldingFilterFactory {
    fn create(&self, input: Box<dyn TokenStream>) -> AnalysisResult<Box<dyn TokenStream>> {
        Ok(Box::new(ScandinavianFoldingFilter { input }))
    }
}

/// `CapitalizationFilter`'s settings.
#[derive(Clone)]
pub(crate) struct Capitalization {
    only_first_word: bool,
    keep: Option<Arc<CharArraySet>>,
    force_first_letter: bool,
    ok_prefixes: Vec<Vec<u16>>,
    min_word_length: i32,
    max_word_count: i32,
    max_token_length: i32,
}

/// `Character.toUpperCase(char)`.
fn upper_unit(unit: u16) -> u16 {
    to_upper_case(u32::from(unit)) as u16
}

/// `Character.toLowerCase(char)`.
fn lower_unit(unit: u16) -> u16 {
    to_lower_case(u32::from(unit)) as u16
}

impl Capitalization {
    /// `processWord(buffer, offset, length, wordCount)`.
    fn process_word(&self, word: &mut [u16], word_count: i32) {
        if word.is_empty() {
            return;
        }
        if self.only_first_word && word_count > 0 {
            for unit in word.iter_mut() {
                *unit = lower_unit(*unit);
            }
            return;
        }
        if self.keep.as_ref().is_some_and(|keep| keep.contains(word)) {
            if word_count == 0 && self.force_first_letter {
                word[0] = upper_unit(word[0]);
            }
            return;
        }
        if (word.len() as i64) < i64::from(self.min_word_length) {
            return;
        }
        if self
            .ok_prefixes
            .iter()
            .any(|prefix| word.starts_with(prefix))
        {
            return;
        }
        word[0] = upper_unit(word[0]);
        word[1..]
            .iter_mut()
            .for_each(|unit| *unit = lower_unit(*unit));
    }

    /// The filter's pass over a term. A delimiter right after a word is
    /// skipped together with the next unit, and a delimiter after an empty
    /// word stays in the next word — both as Java does.
    fn capitalize(&self, term: &mut [u16]) {
        let length = term.len();
        if (length as i64) >= i64::from(self.max_token_length) {
            return;
        }
        let backup = (self.max_word_count < i32::MAX).then(|| term.to_vec());
        let mut word_count = 0i32;
        let mut last_word_start = 0;
        let mut at = 0;
        while at < length {
            let unit = term[at];
            if (unit <= u16::from(b' ') || unit == u16::from(b'.')) && at > last_word_start {
                self.process_word(&mut term[last_word_start..at], word_count);
                word_count += 1;
                last_word_start = at + 1;
                at += 1;
            }
            at += 1;
        }
        if last_word_start < length {
            self.process_word(&mut term[last_word_start..], word_count);
            word_count += 1;
        }
        if let Some(backup) = backup.filter(|_| word_count > self.max_word_count) {
            term.copy_from_slice(&backup);
        }
    }
}

/// `CapitalizationFilter`.
pub(crate) struct CapitalizationFilter {
    input: Box<dyn TokenStream>,
    settings: Capitalization,
}

impl TokenStream for CapitalizationFilter {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        if !self.input.increment_token(attributes)? {
            return Ok(false);
        }
        self.settings.capitalize(&mut attributes.term);
        Ok(true)
    }

    delegate_to_input!();
}

/// `CapitalizationFilterFactory`.
pub(crate) struct CapitalizationFilterFactory {
    settings: Capitalization,
}

/// The words of a `getSet` argument, in no particular order.
fn units_of(words: &HashSet<String>) -> Vec<Vec<u16>> {
    words
        .iter()
        .map(|word| word.encode_utf16().collect())
        .collect()
}

impl CapitalizationFilterFactory {
    pub(crate) fn construct(
        arguments: &mut Arguments,
        version: Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        let ignore_case = arguments.get_boolean("keepIgnoreCase", false);
        let keep = arguments.get_set("keep").map(|words| {
            let mut set = CharArraySet::new(version, ignore_case);
            for word in units_of(&words) {
                set.add(&word);
            }
            Arc::new(set)
        });
        let ok_prefixes = arguments
            .get_set("okPrefix")
            .map_or_else(Vec::new, |words| units_of(&words));
        let settings = Capitalization {
            min_word_length: arguments.get_int("minWordLength", 0)?,
            max_word_count: arguments.get_int("maxWordCount", i32::MAX)?,
            max_token_length: arguments.get_int("maxTokenLength", i32::MAX)?,
            only_first_word: arguments.get_boolean("onlyFirstWord", true),
            force_first_letter: arguments.get_boolean("forceFirstLetter", true),
            keep,
            ok_prefixes,
        };
        arguments.ensure_consumed()?;
        Ok(Box::new(Self { settings }))
    }
}

impl TokenFilterFactory for CapitalizationFilterFactory {
    fn create(&self, input: Box<dyn TokenStream>) -> AnalysisResult<Box<dyn TokenStream>> {
        Ok(Box::new(CapitalizationFilter {
            input,
            settings: self.settings.clone(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::scandinavian_fold;

    #[test]
    fn scandinavian_fold_100k_chars_completes_linearly() {
        let mut term: Vec<u16> = "aa".repeat(50_000).encode_utf16().collect();
        let started = Instant::now();
        scandinavian_fold(&mut term);
        let elapsed = started.elapsed();
        assert_eq!(term.len(), 50_000);
        assert!(term.iter().all(|&u| u == u16::from(b'a')));
        assert!(elapsed.as_secs_f64() < 1.0, "took {elapsed:?}");
    }
}
