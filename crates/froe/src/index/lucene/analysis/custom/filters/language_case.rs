//! The language-specific case and apostrophe filters of Lucene 4.7.2:
//! `el/GreekLowerCaseFilter`, `ga/IrishLowerCaseFilter`,
//! `tr/TurkishLowerCaseFilter`, `en/EnglishPossessiveFilter` and
//! `util/ElisionFilter`.

use std::sync::Arc;

use super::super::arguments::Arguments;
use super::super::char_array_set::{CharArraySet, lower_case_in_place};
use super::super::error::{AnalysisResult, JavaException};
use super::super::factory::TokenFilterFactory;
use super::super::jdk_character::{
    NON_SPACING_MARK, char_count, code_point_at, general_category, to_lower_case, write_code_point,
};
use super::super::resources::ResourceLoader;
use super::super::stream::{Attributes, TokenStream, delegate_to_input};
use super::super::version::Version;
use super::super::word_lists::{get_word_set, set_of};

/// Which filter a [`CaseFilter`] is.
#[derive(Clone, Copy)]
enum Kind {
    Greek { per_unit: bool },
    Irish,
    Turkish,
    EnglishPossessive { since_36: bool },
}

/// One of the four filters that rewrite the term in place.
pub(crate) struct CaseFilter {
    input: Box<dyn TokenStream>,
    kind: Kind,
}

/// `GreekLowerCaseFilter.lowerCase`.
fn greek_lower_case(point: u32) -> u32 {
    match point {
        0x03C2 => 0x03C3,
        0x0386 | 0x03AC => 0x03B1,
        0x0388 | 0x03AD => 0x03B5,
        0x0389 | 0x03AE => 0x03B7,
        0x038A | 0x03AA | 0x03AF | 0x03CA | 0x0390 => 0x03B9,
        0x038E | 0x03AB | 0x03CD | 0x03CB | 0x03B0 => 0x03C5,
        0x038C | 0x03CC => 0x03BF,
        0x038F | 0x03CE => 0x03C9,
        0x03A2 => 0x03C2,
        _ => to_lower_case(point),
    }
}

/// The Greek filter's loop: per unit before 3.1.
fn greek(term: &mut [u16], per_unit: bool) {
    let length = term.len();
    let mut at = 0;
    while at < length {
        let point = if per_unit {
            u32::from(term[at])
        } else {
            code_point_at(term, at, length)
        };
        at += write_code_point(term, at, greek_lower_case(point));
    }
}

/// `IrishLowerCaseFilter.isUpperVowel`.
fn is_upper_vowel(unit: u16) -> bool {
    matches!(
        unit,
        0x41 | 0x45 | 0x49 | 0x4F | 0x55 | 0xC1 | 0xC9 | 0xCD | 0xD3 | 0xDA
    )
}

/// The Irish filter: `nA…`/`tA…` gain a hyphen, then every unit is lower
/// cased on its own.
fn irish(term: &mut Vec<u16>) {
    let mut start = 0;
    if term.len() > 1
        && (term[0] == u16::from(b'n') || term[0] == u16::from(b't'))
        && is_upper_vowel(term[1])
    {
        term.insert(1, u16::from(b'-'));
        start = 2;
    }
    lower_case_in_place(&mut term[start..], true);
}

const LATIN_CAPITAL_LETTER_I: u32 = 0x49;
const LATIN_SMALL_LETTER_I: u16 = 0x69;
const LATIN_SMALL_LETTER_DOTLESS_I: u16 = 0x131;
const COMBINING_DOT_ABOVE: u32 = 0x307;

/// `TurkishLowerCaseFilter.isBeforeDot`.
fn is_before_dot(term: &[u16], from: usize) -> bool {
    let mut at = from;
    while at < term.len() {
        let point = code_point_at(term, at, term.len());
        if general_category(point) != NON_SPACING_MARK {
            return false;
        }
        if point == COMBINING_DOT_ABOVE {
            return true;
        }
        at += char_count(point);
    }
    false
}

/// The Turkish filter's loop.
fn turkish(term: &mut Vec<u16>) {
    let mut i_or_after = false;
    let len = term.len();
    let mut read = 0;
    let mut write = 0;
    while read < len {
        let point = code_point_at(term, read, len);
        let count = char_count(point);
        i_or_after = point == LATIN_CAPITAL_LETTER_I
            || (i_or_after && general_category(point) == NON_SPACING_MARK);
        if i_or_after && point == COMBINING_DOT_ABOVE {
            read += count;
            continue;
        }
        if i_or_after && point == LATIN_CAPITAL_LETTER_I {
            if is_before_dot(term, read + 1) {
                term[write] = LATIN_SMALL_LETTER_I;
            } else {
                term[write] = LATIN_SMALL_LETTER_DOTLESS_I;
                i_or_after = false;
            }
            write += 1;
            read += 1;
            continue;
        }
        write += write_code_point(term, write, to_lower_case(point));
        read += count;
    }
    term.truncate(write);
}

/// The possessive filter: drops a trailing `'s` (from 3.6 also `’s` and
/// `＇s`).
fn english_possessive(term: &mut Vec<u16>, since_36: bool) {
    let length = term.len();
    if length < 2 {
        return;
    }
    let apostrophe = term[length - 2];
    let is_apostrophe = apostrophe == u16::from(b'\'')
        || (since_36 && (apostrophe == 0x2019 || apostrophe == 0xFF07));
    let last = term[length - 1];
    if is_apostrophe && (last == u16::from(b's') || last == u16::from(b'S')) {
        term.truncate(length - 2);
    }
}

impl TokenStream for CaseFilter {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        if !self.input.increment_token(attributes)? {
            return Ok(false);
        }
        let term = &mut attributes.term;
        match self.kind {
            Kind::Greek { per_unit } => greek(term, per_unit),
            Kind::Irish => irish(term),
            Kind::Turkish => turkish(term),
            Kind::EnglishPossessive { since_36 } => english_possessive(term, since_36),
        }
        Ok(true)
    }

    delegate_to_input!();
}

/// The factories of the four filters, none of which takes an argument.
pub(crate) struct CaseFilterFactory {
    kind: Kind,
}

impl CaseFilterFactory {
    fn construct(
        arguments: &mut Arguments,
        kind: Kind,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        arguments.ensure_consumed()?;
        Ok(Box::new(Self { kind }))
    }

    /// `GreekLowerCaseFilterFactory(args)`.
    pub(crate) fn construct_greek(
        arguments: &mut Arguments,
        version: Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        let per_unit = !version.on_or_after(Version::Lucene31);
        Self::construct(arguments, Kind::Greek { per_unit })
    }

    /// `IrishLowerCaseFilterFactory(args)`.
    pub(crate) fn construct_irish(
        arguments: &mut Arguments,
        _version: Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        Self::construct(arguments, Kind::Irish)
    }

    /// `TurkishLowerCaseFilterFactory(args)`.
    pub(crate) fn construct_turkish(
        arguments: &mut Arguments,
        _version: Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        Self::construct(arguments, Kind::Turkish)
    }

    /// `EnglishPossessiveFilterFactory(args)`.
    pub(crate) fn construct_english_possessive(
        arguments: &mut Arguments,
        version: Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        let since_36 = version.on_or_after(Version::Lucene36);
        Self::construct(arguments, Kind::EnglishPossessive { since_36 })
    }
}

impl TokenFilterFactory for CaseFilterFactory {
    fn create(&self, input: Box<dyn TokenStream>) -> AnalysisResult<Box<dyn TokenStream>> {
        Ok(Box::new(CaseFilter {
            input,
            kind: self.kind,
        }))
    }
}

/// `FrenchAnalyzer.DEFAULT_ARTICLES`.
pub(crate) fn default_articles() -> CharArraySet {
    set_of(
        Version::LuceneCurrent,
        &[
            "l", "m", "t", "qu", "n", "s", "j", "d", "c", "jusqu", "quoiqu", "lorsqu", "puisqu",
        ],
        true,
    )
}

/// `ElisionFilter`: drops what precedes the first `'` or `’` when it is
/// an article. A `null` article set — `articles` naming no file — throws
/// on the first token with an apostrophe.
pub(crate) struct ElisionFilter {
    input: Box<dyn TokenStream>,
    articles: Option<Arc<CharArraySet>>,
}

impl ElisionFilter {
    pub(crate) fn new(input: Box<dyn TokenStream>, articles: Option<Arc<CharArraySet>>) -> Self {
        Self { input, articles }
    }
}

impl TokenStream for ElisionFilter {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        if !self.input.increment_token(attributes)? {
            return Ok(false);
        }
        let term = &attributes.term;
        let Some(index) = term
            .iter()
            .position(|&unit| unit == u16::from(b'\'') || unit == 0x2019)
        else {
            return Ok(true);
        };
        let Some(articles) = &self.articles else {
            return Err(JavaException::null_pointer().into());
        };
        if articles.contains(&term[..index]) {
            attributes.term.drain(..=index);
        }
        Ok(true)
    }

    delegate_to_input!();
}

/// `ElisionFilterFactory`.
pub(crate) struct ElisionFilterFactory {
    version: Version,
    file: Option<String>,
    ignore_case: bool,
    articles: Option<Arc<CharArraySet>>,
}

impl ElisionFilterFactory {
    pub(crate) fn construct(
        arguments: &mut Arguments,
        version: Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        let file = arguments.get("articles");
        let ignore_case = arguments.get_boolean("ignoreCase", false);
        arguments.ensure_consumed()?;
        Ok(Box::new(Self {
            version,
            file,
            ignore_case,
            articles: None,
        }))
    }
}

impl TokenFilterFactory for ElisionFilterFactory {
    fn create(&self, input: Box<dyn TokenStream>) -> AnalysisResult<Box<dyn TokenStream>> {
        Ok(Box::new(ElisionFilter::new(input, self.articles.clone())))
    }

    fn inform(&mut self, loader: &ResourceLoader<'_>) -> AnalysisResult<()> {
        self.articles = match &self.file {
            None => Some(default_articles()),
            Some(file) => get_word_set(loader, self.version, file, self.ignore_case)?,
        }
        .map(Arc::new);
        Ok(())
    }

    fn is_resource_loader_aware(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::turkish;

    #[test]
    fn turkish_100k_combining_marks_completes_linearly() {
        let mut dots: Vec<u16> = format!("I{}", "\u{0307}".repeat(100_000))
            .encode_utf16()
            .collect();
        let started = Instant::now();
        turkish(&mut dots);
        let elapsed = started.elapsed();
        assert_eq!(String::from_utf16_lossy(&dots), "i");
        assert!(elapsed.as_secs_f64() < 1.0, "dots took {elapsed:?}");

        let mut alternating: Vec<u16> = "I\u{0300}".repeat(50_000).encode_utf16().collect();
        let started = Instant::now();
        turkish(&mut alternating);
        let elapsed = started.elapsed();
        assert_eq!(
            String::from_utf16_lossy(&alternating),
            "\u{0131}\u{0300}".repeat(50_000)
        );
        assert!(elapsed.as_secs_f64() < 1.0, "alternating took {elapsed:?}");
    }
}
