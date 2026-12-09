//! `CompoundWordTokenFilterBase` and its two decompositions: by
//! dictionary, and by hyphenation points checked against an optional
//! dictionary.

use std::collections::VecDeque;
use std::sync::Arc;

use super::super::super::char_array_set::CharArraySet;
use super::super::super::error::{AnalysisResult, JavaException};
use super::super::super::stream::{Attributes, TokenStream, delegate_to_input_except_reset};
use super::super::super::version::Version;
use super::hyphenation::HyphenationTree;

/// `CompoundWordTokenFilterBase.CompoundToken`.
struct CompoundToken {
    text: Vec<u16>,
    start_offset: i32,
    end_offset: i32,
}

/// The sizes and options every compound filter shares.
#[derive(Clone, Copy)]
pub(super) struct Sizes {
    /// `minWordSize`.
    pub(super) min_word_size: i32,
    /// `minSubwordSize`.
    pub(super) min_subword_size: i32,
    /// `maxSubwordSize`.
    pub(super) max_subword_size: i32,
    /// `onlyLongestMatch`.
    pub(super) only_longest_match: bool,
}

impl Sizes {
    /// The constructor's checks, in its order.
    fn check(self) -> Result<Self, JavaException> {
        if self.min_word_size < 0 {
            return Err(JavaException::illegal_argument(
                "minWordSize cannot be negative",
            ));
        }
        if self.min_subword_size < 0 {
            return Err(JavaException::illegal_argument(
                "minSubwordSize cannot be negative",
            ));
        }
        if self.max_subword_size < 0 {
            return Err(JavaException::illegal_argument(
                "maxSubwordSize cannot be negative",
            ));
        }
        Ok(self)
    }
}

/// How a term is split.
pub(super) enum Decomposition {
    /// `DictionaryCompoundWordTokenFilter`.
    Dictionary(Arc<CharArraySet>),
    /// `HyphenationCompoundWordTokenFilter`.
    Hyphenation(Arc<HyphenationTree>, Option<Arc<CharArraySet>>),
}

/// `CompoundWordTokenFilterBase` with its decomposition.
pub(super) struct CompoundWordTokenFilter {
    input: Box<dyn TokenStream>,
    version: Version,
    sizes: Sizes,
    decomposition: Decomposition,
    tokens: VecDeque<CompoundToken>,
    current: Option<Attributes>,
}

/// `CharArraySet.contains(text, offset, length)`: a negative length finds
/// nothing.
fn contains(set: &CharArraySet, term: &[u16], start: usize, length: i32) -> bool {
    usize::try_from(length)
        .ok()
        .and_then(|length| term.get(start..start + length))
        .is_some_and(|word| set.contains(word))
}

impl CompoundWordTokenFilter {
    /// The filter; the size checks throw as the constructor does.
    pub(super) fn new(
        input: Box<dyn TokenStream>,
        version: Version,
        sizes: Sizes,
        decomposition: Decomposition,
    ) -> Result<Self, JavaException> {
        Ok(Self {
            input,
            version,
            sizes: sizes.check()?,
            decomposition,
            tokens: VecDeque::new(),
            current: None,
        })
    }

    /// `new CompoundToken(offset, length)` from the current term: its
    /// offsets the term's, before 4.4 narrowed to the part when the term's
    /// offsets span exactly its length.
    fn token(
        &self,
        attributes: &Attributes,
        offset: usize,
        length: usize,
    ) -> Result<CompoundToken, JavaException> {
        let text = attributes
            .term
            .get(offset..offset + length)
            .ok_or_else(|| {
                JavaException::string_index_out_of_bounds(format!(
                    "begin {offset}, end {}, length {}",
                    offset + length,
                    attributes.term.len()
                ))
            })?
            .to_vec();
        let (start, end) = (attributes.start_offset, attributes.end_offset);
        let term_length = i64::try_from(attributes.term.len()).unwrap_or(i64::MAX);
        if self.version.on_or_after(Version::Lucene44)
            || i64::from(end) - i64::from(start) != term_length
        {
            return Ok(CompoundToken {
                text,
                start_offset: start,
                end_offset: end,
            });
        }
        let start = start + i32::try_from(offset).unwrap_or(i32::MAX);
        Ok(CompoundToken {
            text,
            start_offset: start,
            end_offset: start + i32::try_from(length).unwrap_or(i32::MAX),
        })
    }

    /// Adds a part, or with `onlyLongestMatch` keeps the longest so far.
    fn offer(
        &mut self,
        longest: &mut Option<CompoundToken>,
        attributes: &Attributes,
        offset: usize,
        length: usize,
    ) -> Result<(), JavaException> {
        if !self.sizes.only_longest_match {
            let token = self.token(attributes, offset, length)?;
            self.tokens.push_back(token);
        } else if longest
            .as_ref()
            .is_none_or(|token| token.text.len() < length)
        {
            *longest = Some(self.token(attributes, offset, length)?);
        }
        Ok(())
    }

    /// `DictionaryCompoundWordTokenFilter.decompose()`.
    fn decompose_by_dictionary(
        &mut self,
        attributes: &Attributes,
        dictionary: &CharArraySet,
    ) -> Result<(), JavaException> {
        let length = i64::try_from(attributes.term.len()).unwrap_or(i64::MAX);
        let (min, max) = (
            i64::from(self.sizes.min_subword_size),
            i64::from(self.sizes.max_subword_size),
        );
        let mut start = 0;
        while start <= length - min {
            let mut longest = None;
            let mut size = min;
            while size <= max && start + size <= length {
                let (offset, part) = (
                    usize::try_from(start).unwrap_or_default(),
                    usize::try_from(size).unwrap_or_default(),
                );
                if dictionary.contains(&attributes.term[offset..offset + part]) {
                    self.offer(&mut longest, attributes, offset, part)?;
                }
                size += 1;
            }
            if let Some(token) = longest.filter(|_| self.sizes.only_longest_match) {
                self.tokens.push_back(token);
            }
            start += 1;
        }
        Ok(())
    }

    /// `HyphenationCompoundWordTokenFilter.decompose()`: parts between
    /// hyphenation points, or one shorter when only that is a word.
    fn decompose_by_hyphenation(
        &mut self,
        attributes: &Attributes,
        hyphenator: &HyphenationTree,
        dictionary: Option<&CharArraySet>,
    ) -> Result<(), JavaException> {
        let Some(points) = hyphenator.hyphenate(&attributes.term, 1, 1)? else {
            return Ok(());
        };
        for (index, &start) in points.iter().enumerate() {
            let mut longest = None;
            let offset = usize::try_from(start).unwrap_or_default();
            for &end in &points[index + 1..] {
                let part = end - start;
                if part > self.sizes.max_subword_size {
                    break;
                }
                if part < self.sizes.min_subword_size {
                    continue;
                }
                let length = usize::try_from(part).unwrap_or_default();
                match dictionary {
                    None => self.offer(&mut longest, attributes, offset, length)?,
                    Some(words) if contains(words, &attributes.term, offset, part) => {
                        self.offer(&mut longest, attributes, offset, length)?;
                    }
                    Some(words) if contains(words, &attributes.term, offset, part - 1) => {
                        self.offer(&mut longest, attributes, offset, length - 1)?;
                    }
                    Some(_) => {}
                }
            }
            if let Some(token) = longest.filter(|_| self.sizes.only_longest_match) {
                self.tokens.push_back(token);
            }
        }
        Ok(())
    }

    fn decompose(&mut self, attributes: &Attributes) -> Result<(), JavaException> {
        match &self.decomposition {
            Decomposition::Dictionary(dictionary) => {
                let dictionary = Arc::clone(dictionary);
                self.decompose_by_dictionary(attributes, &dictionary)
            }
            Decomposition::Hyphenation(hyphenator, dictionary) => {
                let (hyphenator, dictionary) = (Arc::clone(hyphenator), dictionary.clone());
                self.decompose_by_hyphenation(attributes, &hyphenator, dictionary.as_deref())
            }
        }
    }
}

impl TokenStream for CompoundWordTokenFilter {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        if let Some(token) = self.tokens.pop_front() {
            if let Some(current) = &self.current {
                attributes.restore(current.clone());
            }
            *attributes.term = token.text;
            attributes.set_offset(token.start_offset, token.end_offset)?;
            attributes.set_position_increment(0)?;
            return Ok(true);
        }
        self.current = None;
        if !self.input.increment_token(attributes)? {
            return Ok(false);
        }
        let length = i64::try_from(attributes.term.len()).unwrap_or(i64::MAX);
        if length >= i64::from(self.sizes.min_word_size) {
            self.decompose(attributes)?;
            if !self.tokens.is_empty() {
                self.current = Some(attributes.clone());
            }
        }
        Ok(true)
    }

    fn reset(&mut self) -> AnalysisResult<()> {
        self.input.reset()?;
        self.tokens.clear();
        self.current = None;
        Ok(())
    }

    delegate_to_input_except_reset!();
}
