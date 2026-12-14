//! The CJK filters of Lucene 4.7.2: `CJKBigramFilter` and `CJKWidthFilter`
//! (`analysis/cjk/`) and `ChineseFilter` (`analysis/cn/`).

use super::super::arguments::Arguments;
use super::super::char_array_set::CharArraySet;
use super::super::error::{AnalysisResult, JavaException};
use super::super::factory::TokenFilterFactory;
use super::super::jdk_character::{
    LOWERCASE_LETTER, OTHER_LETTER, UPPERCASE_LETTER, char_count, code_point_at, general_category,
    push_code_point,
};
use super::super::stream::{Attributes, TokenStream, delegate_to_input};
use super::super::version::Version;

/// `CJKBigramFilter.HAN`.
pub(crate) const HAN: i32 = 1;
/// `CJKBigramFilter.HIRAGANA`.
pub(crate) const HIRAGANA: i32 = 2;
/// `CJKBigramFilter.KATAKANA`.
pub(crate) const KATAKANA: i32 = 4;
/// `CJKBigramFilter.HANGUL`.
pub(crate) const HANGUL: i32 = 8;

/// `CJKBigramFilter.DOUBLE_TYPE`.
const DOUBLE_TYPE: &str = "<DOUBLE>";
/// `CJKBigramFilter.SINGLE_TYPE`.
const SINGLE_TYPE: &str = "<SINGLE>";

/// One buffered code point and its offsets.
#[derive(Clone, Copy)]
struct Buffered {
    point: u32,
    start_offset: i32,
    end_offset: i32,
}

/// `CJKBigramFilter`.
///
/// Java compares the token type with `==` against `StandardTokenizer`'s
/// constants; every type a ported component sets is such a constant or
/// differs in content, except a `ShingleFilter` `tokenType` parameter
/// spelled like one, which Java would not match and this does.
pub(crate) struct CjkBigramFilter {
    input: Box<dyn TokenStream>,
    flags: i32,
    output_unigrams: bool,
    ngram_state: bool,
    buffer: Vec<Buffered>,
    index: usize,
    last_end_offset: i32,
    exhausted: bool,
    lone_state: Option<Attributes>,
}

impl CjkBigramFilter {
    /// `new CJKBigramFilter(input, flags, outputUnigrams)`.
    pub(crate) fn new(input: Box<dyn TokenStream>, flags: i32, output_unigrams: bool) -> Self {
        Self {
            input,
            flags,
            output_unigrams,
            ngram_state: false,
            buffer: Vec::new(),
            index: 0,
            last_end_offset: 0,
            exhausted: false,
            lone_state: None,
        }
    }

    /// Whether the token's type is one of the enabled scripts.
    fn is_bigrammed(&self, token_type: &str) -> bool {
        let flag = match token_type {
            "<IDEOGRAPHIC>" => HAN,
            "<HIRAGANA>" => HIRAGANA,
            "<KATAKANA>" => KATAKANA,
            "<HANGUL>" => HANGUL,
            _ => 0,
        };
        self.flags & flag != 0
    }

    /// `doNext()`.
    fn do_next(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        if let Some(state) = self.lone_state.take() {
            attributes.restore(state);
            return Ok(true);
        }
        if self.exhausted {
            return Ok(false);
        }
        if self.input.increment_token(attributes)? {
            return Ok(true);
        }
        self.exhausted = true;
        Ok(false)
    }

    /// `refill()`.
    fn refill(&mut self, attributes: &Attributes) {
        if self.buffer.len() > 64 {
            let last = self.buffer.len() - 1;
            self.buffer.drain(..last);
            self.index -= last;
        }
        let term = &attributes.term;
        let length = term.len();
        let mut start = attributes.start_offset;
        let end = attributes.end_offset;
        self.last_end_offset = end;
        let aligned = i64::from(end) - i64::from(start) == length as i64;
        let mut at = 0;
        while at < length {
            let point = code_point_at(term, at, length);
            let count = char_count(point);
            if aligned {
                let next = start + count as i32;
                self.buffer.push(Buffered {
                    point,
                    start_offset: start,
                    end_offset: next,
                });
                start = next;
            } else {
                self.buffer.push(Buffered {
                    point,
                    start_offset: start,
                    end_offset: end,
                });
            }
            at += count;
        }
    }

    /// `flushBigram()`.
    fn flush_bigram(&mut self, attributes: &mut Attributes) -> AnalysisResult<()> {
        attributes.clear();
        let first = self.buffer[self.index];
        let second = self.buffer[self.index + 1];
        push_code_point(&mut attributes.term, first.point);
        push_code_point(&mut attributes.term, second.point);
        attributes.set_offset(first.start_offset, second.end_offset)?;
        attributes.set_type(DOUBLE_TYPE);
        if self.output_unigrams {
            attributes.position_increment = 0;
            attributes.position_length = 2;
        }
        self.index += 1;
        Ok(())
    }

    /// `flushUnigram()`.
    fn flush_unigram(&mut self, attributes: &mut Attributes) -> AnalysisResult<()> {
        attributes.clear();
        let only = self.buffer[self.index];
        push_code_point(&mut attributes.term, only.point);
        attributes.set_offset(only.start_offset, only.end_offset)?;
        attributes.set_type(SINGLE_TYPE);
        self.index += 1;
        Ok(())
    }

    /// `hasBufferedBigram()`.
    fn has_buffered_bigram(&self) -> bool {
        self.buffer.len() - self.index > 1
    }

    /// `hasBufferedUnigram()`.
    fn has_buffered_unigram(&self) -> bool {
        if self.output_unigrams {
            self.buffer.len() - self.index == 1
        } else {
            self.buffer.len() == 1 && self.index == 0
        }
    }

    /// The buffered bigram (and unigram) output.
    fn emit_buffered(&mut self, attributes: &mut Attributes) -> AnalysisResult<()> {
        if self.output_unigrams {
            if self.ngram_state {
                self.flush_bigram(attributes)?;
            } else {
                self.flush_unigram(attributes)?;
                self.index -= 1;
            }
            self.ngram_state = !self.ngram_state;
        } else {
            self.flush_bigram(attributes)?;
        }
        Ok(())
    }

    /// Saves the current token for the next call and emits the lone
    /// buffered unigram instead.
    fn defer(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        self.lone_state = Some(attributes.clone());
        self.flush_unigram(attributes)?;
        Ok(true)
    }
}

impl TokenStream for CjkBigramFilter {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        loop {
            if self.has_buffered_bigram() {
                self.emit_buffered(attributes)?;
                return Ok(true);
            }
            if !self.do_next(attributes)? {
                if self.has_buffered_unigram() {
                    self.flush_unigram(attributes)?;
                    return Ok(true);
                }
                return Ok(false);
            }
            if !self.is_bigrammed(&attributes.token_type) {
                if self.has_buffered_unigram() {
                    return self.defer(attributes);
                }
                return Ok(true);
            }
            if attributes.start_offset != self.last_end_offset {
                if self.has_buffered_unigram() {
                    return self.defer(attributes);
                }
                self.index = 0;
                self.buffer.clear();
            }
            self.refill(attributes);
        }
    }

    fn reset(&mut self) -> AnalysisResult<()> {
        self.input.reset()?;
        self.buffer.clear();
        self.index = 0;
        self.last_end_offset = 0;
        self.lone_state = None;
        self.exhausted = false;
        self.ngram_state = false;
        Ok(())
    }

    fn end(&mut self, attributes: &mut Attributes) -> AnalysisResult<()> {
        self.input.end(attributes)
    }

    fn close(&mut self) -> AnalysisResult<()> {
        self.input.close()
    }

    fn set_reader(
        &mut self,
        reader: Box<dyn super::super::reader::CharStream>,
    ) -> AnalysisResult<()> {
        self.input.set_reader(reader)
    }
}

/// `CJKBigramFilterFactory`.
pub(crate) struct CjkBigramFilterFactory {
    flags: i32,
    output_unigrams: bool,
}

impl CjkBigramFilterFactory {
    /// `CJKBigramFilterFactory(args)`.
    pub(crate) fn construct(
        arguments: &mut Arguments,
        _version: Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        let mut flags = 0;
        for (name, flag) in [
            ("han", HAN),
            ("hiragana", HIRAGANA),
            ("katakana", KATAKANA),
            ("hangul", HANGUL),
        ] {
            if arguments.get_boolean(name, true) {
                flags |= flag;
            }
        }
        let output_unigrams = arguments.get_boolean("outputUnigrams", false);
        arguments.ensure_consumed()?;
        Ok(Box::new(Self {
            flags,
            output_unigrams,
        }))
    }
}

impl TokenFilterFactory for CjkBigramFilterFactory {
    fn create(&self, input: Box<dyn TokenStream>) -> AnalysisResult<Box<dyn TokenStream>> {
        Ok(Box::new(CjkBigramFilter::new(
            input,
            self.flags,
            self.output_unigrams,
        )))
    }
}

/// `CJKWidthFilter.KANA_NORM`: halfwidth katakana `U+FF65..=U+FF9F`.
const KANA_NORM: [u16; 59] = [
    0x30fb, 0x30f2, 0x30a1, 0x30a3, 0x30a5, 0x30a7, 0x30a9, 0x30e3, 0x30e5, 0x30e7, 0x30c3, 0x30fc,
    0x30a2, 0x30a4, 0x30a6, 0x30a8, 0x30aa, 0x30ab, 0x30ad, 0x30af, 0x30b1, 0x30b3, 0x30b5, 0x30b7,
    0x30b9, 0x30bb, 0x30bd, 0x30bf, 0x30c1, 0x30c4, 0x30c6, 0x30c8, 0x30ca, 0x30cb, 0x30cc, 0x30cd,
    0x30ce, 0x30cf, 0x30d2, 0x30d5, 0x30d8, 0x30db, 0x30de, 0x30df, 0x30e0, 0x30e1, 0x30e2, 0x30e4,
    0x30e6, 0x30e8, 0x30e9, 0x30ea, 0x30eb, 0x30ec, 0x30ed, 0x30ef, 0x30f3, 0x3099, 0x309a,
];

/// `CJKWidthFilter.KANA_COMBINE_VOICED`: `U+30A6..=U+30FD`.
const KANA_COMBINE_VOICED: [u8; 88] = [
    78, 0, 0, 0, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 0, 1,
    0, 1, 0, 1, 0, 0, 0, 0, 0, 0, 1, 0, 0, 1, 0, 0, 1, 0, 0, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 8, 8, 8, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1,
];

/// `CJKWidthFilter.KANA_COMBINE_HALF_VOICED`: `U+30A6..=U+30FD`.
const KANA_COMBINE_HALF_VOICED: [u8; 88] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 2, 0, 0, 2, 0, 0, 2, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];

/// `CJKWidthFilter.combine`: folds a halfwidth voiced mark into the kana
/// before it, when that kana has a voiced form.
fn combine(text: &mut [u16], position: usize, mark: u16) -> bool {
    let previous = text[position - 1];
    if (0x30a6..=0x30fd).contains(&previous) {
        let table = if mark == 0xff9f {
            &KANA_COMBINE_HALF_VOICED
        } else {
            &KANA_COMBINE_VOICED
        };
        text[position - 1] = previous + u16::from(table[usize::from(previous - 0x30a6)]);
        return text[position - 1] != previous;
    }
    false
}

/// `CJKWidthFilter`: fullwidth ASCII to ASCII, halfwidth katakana to
/// fullwidth, halfwidth voiced marks combined where they can be.
pub(crate) struct CjkWidthFilter {
    input: Box<dyn TokenStream>,
}

impl CjkWidthFilter {
    /// `new CJKWidthFilter(input)`.
    pub(crate) fn new(input: Box<dyn TokenStream>) -> Self {
        Self { input }
    }
}

impl TokenStream for CjkWidthFilter {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        if !self.input.increment_token(attributes)? {
            return Ok(false);
        }
        let text = &mut attributes.term;
        let len = text.len();
        let mut write = 0;
        for read in 0..len {
            let unit = text[read];
            if (0xff01..=0xff5e).contains(&unit) {
                text[write] = unit - 0xfee0;
                write += 1;
            } else if (0xff65..=0xff9f).contains(&unit) {
                if (unit == 0xff9e || unit == 0xff9f) && write > 0 && combine(text, write, unit) {
                    continue;
                }
                text[write] = KANA_NORM[usize::from(unit - 0xff65)];
                write += 1;
            } else {
                text[write] = unit;
                write += 1;
            }
        }
        text.truncate(write);
        Ok(true)
    }

    delegate_to_input!();
}

/// `CJKWidthFilterFactory`.
pub(crate) struct CjkWidthFilterFactory;

impl CjkWidthFilterFactory {
    /// `CJKWidthFilterFactory(args)`: no parameters.
    pub(crate) fn construct(
        arguments: &mut Arguments,
        _version: Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        arguments.ensure_consumed()?;
        Ok(Box::new(Self))
    }
}

impl TokenFilterFactory for CjkWidthFilterFactory {
    fn create(&self, input: Box<dyn TokenStream>) -> AnalysisResult<Box<dyn TokenStream>> {
        Ok(Box::new(CjkWidthFilter::new(input)))
    }
}

/// `ChineseFilter.STOP_WORDS`.
const CHINESE_STOP_WORDS: [&str; 31] = [
    "and", "are", "as", "at", "be", "but", "by", "for", "if", "in", "into", "is", "it", "no",
    "not", "of", "on", "or", "such", "that", "the", "their", "then", "there", "these", "they",
    "this", "to", "was", "will", "with",
];

/// `ChineseFilter`: drops its stop words, one-letter Latin-cased terms and
/// anything that does not start with a letter.
///
/// Java reads `buffer[0]` of the term even when the term is empty, which is
/// whatever an earlier token left there ([`TermBuffer`](crate::index::lucene::analysis::custom::stream::TermBuffer)).
pub(crate) struct ChineseFilter {
    input: Box<dyn TokenStream>,
    stop_words: CharArraySet,
}

impl ChineseFilter {
    /// `new ChineseFilter(input)`.
    pub(crate) fn new(input: Box<dyn TokenStream>) -> Self {
        let mut stop_words = CharArraySet::new(Version::LuceneCurrent, false);
        for word in CHINESE_STOP_WORDS {
            stop_words.add_str(word);
        }
        Self { input, stop_words }
    }
}

impl TokenStream for ChineseFilter {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        while self.input.increment_token(attributes)? {
            if self.stop_words.contains(&attributes.term) {
                continue;
            }
            match general_category(u32::from(attributes.term.buffer_first())) {
                LOWERCASE_LETTER | UPPERCASE_LETTER if attributes.term.len() > 1 => {
                    return Ok(true);
                }
                OTHER_LETTER => return Ok(true),
                _ => {}
            }
        }
        Ok(false)
    }

    delegate_to_input!();
}

/// `ChineseFilterFactory`.
pub(crate) struct ChineseFilterFactory;

impl ChineseFilterFactory {
    /// `ChineseFilterFactory(args)`: no parameters.
    pub(crate) fn construct(
        arguments: &mut Arguments,
        _version: Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        arguments.ensure_consumed()?;
        Ok(Box::new(Self))
    }
}

impl TokenFilterFactory for ChineseFilterFactory {
    fn create(&self, input: Box<dyn TokenStream>) -> AnalysisResult<Box<dyn TokenStream>> {
        Ok(Box::new(ChineseFilter::new(input)))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::CjkWidthFilter;
    use crate::index::lucene::analysis::custom::error::AnalysisResult;
    use crate::index::lucene::analysis::custom::reader::CharStream;
    use crate::index::lucene::analysis::custom::stream::{Attributes, TokenStream, default_end};

    struct SingleToken(Option<Vec<u16>>);

    impl TokenStream for SingleToken {
        fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
            let Some(units) = self.0.take() else {
                return Ok(false);
            };
            attributes.clear();
            attributes.term.extend_from_slice(&units);
            Ok(true)
        }

        fn reset(&mut self) -> AnalysisResult<()> {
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
    fn cjk_width_filter_100k_chars_completes_linearly() {
        let token: Vec<u16> = "\u{ff76}\u{ff9e}".repeat(50_000).encode_utf16().collect();
        let mut filter = CjkWidthFilter::new(Box::new(SingleToken(Some(token))));
        let mut attrs = Attributes::default();
        let started = Instant::now();
        assert!(filter.increment_token(&mut attrs).expect("token"));
        let elapsed = started.elapsed();
        assert_eq!(
            String::from_utf16_lossy(&attrs.term),
            "\u{30ac}".repeat(50_000)
        );
        assert!(elapsed.as_secs_f64() < 1.0, "took {elapsed:?}");
    }
}
