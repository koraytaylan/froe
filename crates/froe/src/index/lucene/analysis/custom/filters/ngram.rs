//! `NGramTokenFilter` and `EdgeNGramTokenFilter` (`analysis/ngram/` of
//! Lucene 4.7.2).
//!
//! From 4.4 both count code points and give every gram the token's
//! offsets; before, the n-gram filter counts units, gives each gram its
//! own offsets when the token's offsets span its text, and drops position
//! increments and lengths altogether (it reads and writes dummies, so the
//! grams keep `clearAttributes`' values), and the edge filter may take
//! grams from the back.

use super::super::arguments::Arguments;
use super::super::error::{AnalysisResult, JavaException};
use super::super::factory::TokenFilterFactory;
use super::super::jdk_character::{char_count, code_point_at, is_high_surrogate, is_low_surrogate};
use super::super::stream::{Attributes, TokenStream, delegate_to_input_except_reset};
use super::super::tokenizers::check_gram_sizes;
use super::super::version::Version;
use super::filtering::FilteringTokenFilter;
use super::miscellaneous::{CodePointCount, code_point_count};

/// `charUtils.offsetByCodePoints(buffer, 0, length, index, offset)`: plain
/// arithmetic for the Java 4 utilities, `Character.offsetByCodePoints`
/// for the Java 5 ones.
fn offset_by_code_points(units: &[u16], index: usize, offset: i64, per_unit: bool) -> usize {
    if per_unit {
        return (index as i64 + offset) as usize;
    }
    let mut at = index;
    if offset >= 0 {
        for _ in 0..offset {
            at += char_count(code_point_at(units, at, units.len()));
        }
    } else {
        for _ in 0..-offset {
            at -= 1;
            if at > 0 && is_low_surrogate(units[at]) && is_high_surrogate(units[at - 1]) {
                at -= 1;
            }
        }
    }
    at
}

/// The token a filter is cutting grams from.
struct Current {
    term: Vec<u16>,
    code_points: i64,
    start_offset: i32,
    end_offset: i32,
    position_increment: i32,
    position_length: i32,
    per_unit: bool,
}

impl Current {
    fn of(attributes: &Attributes, per_unit: bool) -> Self {
        let code_points = if per_unit {
            attributes.term.len()
        } else {
            code_point_count(&attributes.term)
        };
        Self {
            term: attributes.term.to_vec(),
            code_points: code_points as i64,
            start_offset: attributes.start_offset,
            end_offset: attributes.end_offset,
            position_increment: attributes.position_increment,
            position_length: attributes.position_length,
            per_unit,
        }
    }

    /// The gram `[start, end)` in units, over freshly cleared attributes.
    fn gram(&self, attributes: &mut Attributes, start: usize, end: usize) {
        attributes.clear();
        attributes.term.extend_from_slice(&self.term[start..end]);
    }
}

/// `NGramTokenFilter`, over a `CodepointCountFilter(minGram, MAX_VALUE)`.
pub(crate) struct NGramTokenFilter {
    input: Box<dyn TokenStream>,
    modern: bool,
    min_gram: i64,
    max_gram: i64,
    current: Option<Current>,
    gram_size: i64,
    position: i64,
    has_illegal_offsets: bool,
}

impl NGramTokenFilter {
    pub(crate) fn new(
        version: Version,
        input: Box<dyn TokenStream>,
        min_gram: i32,
        max_gram: i32,
    ) -> Result<Self, JavaException> {
        let counted = FilteringTokenFilter::new(
            input,
            CodePointCount {
                minimum: min_gram,
                maximum: i32::MAX,
            },
        );
        check_gram_sizes(min_gram, max_gram)?;
        Ok(Self {
            input: Box::new(counted),
            modern: version.on_or_after(Version::Lucene44),
            min_gram: i64::from(min_gram),
            max_gram: i64::from(max_gram),
            current: None,
            gram_size: 0,
            position: 0,
            has_illegal_offsets: false,
        })
    }

    /// The 4.4 step: the next gram of the current token, if any.
    fn modern_gram(&mut self, attributes: &mut Attributes) -> bool {
        let Some(current) = &mut self.current else {
            return false;
        };
        if self.gram_size > self.max_gram || self.position + self.gram_size > current.code_points {
            self.position += 1;
            self.gram_size = self.min_gram;
        }
        if self.position + self.gram_size > current.code_points {
            return false;
        }
        let start = offset_by_code_points(&current.term, 0, self.position, false);
        let end = offset_by_code_points(&current.term, start, self.gram_size, false);
        current.gram(attributes, start, end);
        attributes.position_increment = current.position_increment;
        current.position_increment = 0;
        attributes.position_length = current.position_length;
        attributes.start_offset = current.start_offset;
        attributes.end_offset = current.end_offset;
        self.gram_size += 1;
        true
    }

    /// The pre-4.4 step, in units.
    fn legacy_gram(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        let Some(current) = &self.current else {
            return Ok(false);
        };
        let length = current.term.len() as i64;
        while self.gram_size <= self.max_gram {
            if self.position + self.gram_size <= length {
                let start = self.position as usize;
                current.gram(attributes, start, start + self.gram_size as usize);
                if self.has_illegal_offsets {
                    attributes.set_offset(current.start_offset, current.end_offset)?;
                } else {
                    let base = current.start_offset;
                    attributes.set_offset(
                        base.wrapping_add(self.position as i32),
                        base.wrapping_add((self.position + self.gram_size) as i32),
                    )?;
                }
                self.position += 1;
                return Ok(true);
            }
            self.gram_size += 1;
            self.position = 0;
        }
        Ok(false)
    }
}

impl TokenStream for NGramTokenFilter {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        loop {
            if self.current.is_none() {
                if !self.input.increment_token(attributes)? {
                    return Ok(false);
                }
                let current = Current::of(attributes, !self.modern);
                self.has_illegal_offsets =
                    current.start_offset.wrapping_add(current.term.len() as i32)
                        != current.end_offset;
                self.current = Some(current);
                self.gram_size = self.min_gram;
                self.position = 0;
            }
            let produced = if self.modern {
                self.modern_gram(attributes)
            } else {
                self.legacy_gram(attributes)?
            };
            if produced {
                return Ok(true);
            }
            self.current = None;
        }
    }

    fn reset(&mut self) -> AnalysisResult<()> {
        self.input.reset()?;
        self.current = None;
        Ok(())
    }

    delegate_to_input_except_reset!();
}

/// `EdgeNGramTokenFilter`.
pub(crate) struct EdgeNGramTokenFilter {
    input: Box<dyn TokenStream>,
    modern: bool,
    front: bool,
    min_gram: i64,
    max_gram: i64,
    current: Option<Current>,
    gram_size: i64,
    update_offsets: bool,
    saved_position_increment: i32,
}

impl EdgeNGramTokenFilter {
    pub(crate) fn new(
        version: Version,
        input: Box<dyn TokenStream>,
        side: &str,
        min_gram: i32,
        max_gram: i32,
    ) -> Result<Self, JavaException> {
        let modern = version.on_or_after(Version::Lucene44);
        if modern && side == "back" {
            return Err(JavaException::illegal_argument(
                "Side.BACK is not supported anymore as of Lucene 4.4, use ReverseStringFilter up-front and afterward",
            ));
        }
        if side != "front" && side != "back" {
            return Err(JavaException::illegal_argument(
                "sideLabel must be either front or back",
            ));
        }
        check_gram_sizes(min_gram, max_gram)?;
        Ok(Self {
            input,
            modern,
            front: side == "front",
            min_gram: i64::from(min_gram),
            max_gram: i64::from(max_gram),
            current: None,
            gram_size: 0,
            update_offsets: false,
            saved_position_increment: 0,
        })
    }

    /// The next gram of the current token, if any.
    fn gram(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        let Some(current) = &self.current else {
            return Ok(false);
        };
        if self.gram_size > self.max_gram || self.gram_size > current.code_points {
            return Ok(false);
        }
        let length = current.term.len();
        let start = if self.front {
            0
        } else {
            offset_by_code_points(&current.term, length, -self.gram_size, current.per_unit)
        };
        let end = offset_by_code_points(&current.term, start, self.gram_size, current.per_unit);
        current.gram(attributes, start, end);
        if self.update_offsets {
            attributes.set_offset(
                current.start_offset.wrapping_add(start as i32),
                current.start_offset.wrapping_add(end as i32),
            )?;
        } else {
            attributes.set_offset(current.start_offset, current.end_offset)?;
        }
        if self.gram_size == self.min_gram {
            attributes.set_position_increment(self.saved_position_increment)?;
            self.saved_position_increment = 0;
        } else {
            attributes.position_increment = 0;
        }
        attributes.set_position_length(current.position_length)?;
        self.gram_size += 1;
        Ok(true)
    }
}

impl TokenStream for EdgeNGramTokenFilter {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        loop {
            if self.current.is_none() {
                if !self.input.increment_token(attributes)? {
                    return Ok(false);
                }
                let current = Current::of(attributes, !self.modern);
                self.update_offsets = !self.modern
                    && current.start_offset.wrapping_add(current.term.len() as i32)
                        == current.end_offset;
                self.saved_position_increment = self
                    .saved_position_increment
                    .wrapping_add(current.position_increment);
                self.gram_size = self.min_gram;
                self.current = Some(current);
            }
            if self.gram(attributes)? {
                return Ok(true);
            }
            self.current = None;
        }
    }

    fn reset(&mut self) -> AnalysisResult<()> {
        self.input.reset()?;
        self.current = None;
        self.saved_position_increment = 0;
        Ok(())
    }

    delegate_to_input_except_reset!();
}

/// `NGramFilterFactory` and `EdgeNGramFilterFactory`; `side` is only read
/// by the edge one.
pub(crate) struct NGramFilterFactory {
    version: Version,
    min_gram: i32,
    max_gram: i32,
    side: Option<String>,
}

impl NGramFilterFactory {
    /// `NGramFilterFactory(args)`.
    pub(crate) fn construct_ngram(
        arguments: &mut Arguments,
        version: Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        let min_gram = arguments.get_int("minGramSize", 1)?;
        let max_gram = arguments.get_int("maxGramSize", 2)?;
        arguments.ensure_consumed()?;
        Ok(Box::new(Self {
            version,
            min_gram,
            max_gram,
            side: None,
        }))
    }

    /// `EdgeNGramFilterFactory(args)`.
    pub(crate) fn construct_edge(
        arguments: &mut Arguments,
        version: Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        let min_gram = arguments.get_int("minGramSize", 1)?;
        let max_gram = arguments.get_int("maxGramSize", 1)?;
        let side = arguments.get_or("side", "front");
        arguments.ensure_consumed()?;
        Ok(Box::new(Self {
            version,
            min_gram,
            max_gram,
            side: Some(side),
        }))
    }
}

impl TokenFilterFactory for NGramFilterFactory {
    fn create(&self, input: Box<dyn TokenStream>) -> AnalysisResult<Box<dyn TokenStream>> {
        Ok(match &self.side {
            None => Box::new(NGramTokenFilter::new(
                self.version,
                input,
                self.min_gram,
                self.max_gram,
            )?),
            Some(side) => Box::new(EdgeNGramTokenFilter::new(
                self.version,
                input,
                side,
                self.min_gram,
                self.max_gram,
            )?),
        })
    }
}
