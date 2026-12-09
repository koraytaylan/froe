//! The language normalizers, lower-casers and script filters of
//! `lucene-analyzers-common` 4.7.2.
//!
//! `docs/analysis/lucene-language-normalizers.md` is the specification.
//! Most of these rewrite each term in place and touch no other attribute
//! — [`TermRewriter`] — so a stream keeps its tokens, positions, offsets
//! and stops. Two do not: the CJK bigram filter ([`cjk::CjkBigramFilter`])
//! buffers and re-emits, and the Chinese filter ([`chinese::ChineseFilter`])
//! drops tokens without adjusting any increment.
//!
//! Only the Hindi normalizer reads the keyword attribute; every other
//! filter here rewrites keywords too, exactly as its Java does.
//!
//! # For the language analyzers
//!
//! The `pub(crate)` constructors below build each filter as the Java
//! constructor would: [`arabic_normalization`], [`persian_normalization`],
//! [`sorani_normalization`], [`hindi_normalization`],
//! [`indic_normalization`], [`german_normalization`],
//! [`scandinavian_folding`], [`scandinavian_normalization`],
//! [`greek_lower_case`] (with the analyzer's match version),
//! [`irish_lower_case`], [`turkish_lower_case`], [`elision`] (with an
//! article set — [`french_default_articles`] is `FrenchAnalyzer`'s),
//! [`cjk_width`], [`cjk_bigram`] (with flags and `outputUnigrams`) and
//! [`chinese()`]. [`arabic::persian_char_filter`] is the `PersianCharFilter`
//! the Persian analyzer puts before its tokenizer.

pub(crate) mod arabic;
mod categories;
pub(crate) mod chinese;
pub(crate) mod cjk;
mod european;
mod indic;

use std::fmt;

use super::words::{WordSetFormat, load_word_set};
use super::{
    BuildError, FactoryArguments, JavaException, LanguageFilter, MatchVersion, ResourceLoader,
    TermSet, TermStream,
};

/// The SPI names this group answers to.
pub(super) const NAMES: &[&str] = &[
    "arabicnormalization",
    "persiannormalization",
    "soraninormalization",
    "hindinormalization",
    "indicnormalization",
    "germannormalization",
    "scandinavianfolding",
    "scandinaviannormalization",
    "greeklowercase",
    "irishlowercase",
    "turkishlowercase",
    "elision",
    "cjkwidth",
    "cjkbigram",
    "chinese",
];

/// Builds one of this group's factories, consuming its arguments as the
/// factory's constructor and `inform` do.
pub(super) fn build(
    name: &str,
    arguments: FactoryArguments,
    loader: &dyn ResourceLoader,
) -> Option<Result<Box<dyn LanguageFilter>, BuildError>> {
    let built = match name {
        "greeklowercase" => greek_factory(arguments),
        "elision" => elision_factory(arguments, loader),
        "cjkbigram" => cjk_bigram_factory(arguments),
        _ => {
            let filter = plain(name)?;
            arguments.finish().map(|()| filter)
        }
    };
    Some(built)
}

/// The factories that take no argument at all.
fn plain(name: &str) -> Option<Box<dyn LanguageFilter>> {
    Some(match name {
        "arabicnormalization" => arabic_normalization(),
        "persiannormalization" => persian_normalization(),
        "soraninormalization" => sorani_normalization(),
        "hindinormalization" => hindi_normalization(),
        "indicnormalization" => indic_normalization(),
        "germannormalization" => german_normalization(),
        "scandinavianfolding" => scandinavian_folding(),
        "scandinaviannormalization" => scandinavian_normalization(),
        "irishlowercase" => irish_lower_case(),
        "turkishlowercase" => turkish_lower_case(),
        "cjkwidth" => cjk_width(),
        "chinese" => chinese(),
        _ => return None,
    })
}

/// `GreekLowerCaseFilterFactory`: needs a match version, takes nothing
/// else.
fn greek_factory(arguments: FactoryArguments) -> Result<Box<dyn LanguageFilter>, BuildError> {
    let version = arguments
        .assure_match_version("org.apache.lucene.analysis.el.GreekLowerCaseFilterFactory")?;
    arguments.finish()?;
    Ok(greek_lower_case(version))
}

/// `ElisionFilterFactory`: `articles` (a word file) and `ignoreCase`; with
/// no file, `FrenchAnalyzer.DEFAULT_ARTICLES` whatever `ignoreCase` says.
fn elision_factory(
    mut arguments: FactoryArguments,
    loader: &dyn ResourceLoader,
) -> Result<Box<dyn LanguageFilter>, BuildError> {
    let file = arguments.get("articles");
    let ignore_case = arguments.get_boolean("ignoreCase", false);
    let match_version = arguments.match_version();
    arguments.finish()?;
    let Some(file) = file else {
        return Ok(elision(Some(french_default_articles())));
    };
    let version = match_version.ok_or_else(|| BuildError::Configuration {
        message: String::from(
            "Configuration Error: Factory 'org.apache.lucene.analysis.util.ElisionFilterFactory' \
             needs a 'luceneMatchVersion' parameter",
        ),
    })?;
    // A list naming no file leaves the factory's set null: the filter is
    // built, and throws on the first term with an apostrophe.
    let articles = load_word_set(loader, &file, WordSetFormat::Lines, version, ignore_case)?;
    Ok(elision(articles))
}

/// `CJKBigramFilterFactory`: four script flags, all on by default, and
/// `outputUnigrams`, off.
fn cjk_bigram_factory(
    mut arguments: FactoryArguments,
) -> Result<Box<dyn LanguageFilter>, BuildError> {
    let mut scripts = cjk::Scripts::NONE;
    for (name, script) in [
        ("han", cjk::Scripts::HAN),
        ("hiragana", cjk::Scripts::HIRAGANA),
        ("katakana", cjk::Scripts::KATAKANA),
        ("hangul", cjk::Scripts::HANGUL),
    ] {
        if arguments.get_boolean(name, true) {
            scripts = scripts.with(script);
        }
    }
    let unigrams = if arguments.get_boolean("outputUnigrams", false) {
        cjk::Unigrams::Always
    } else {
        cjk::Unigrams::LoneOnly
    };
    arguments.finish()?;
    Ok(cjk_bigram(scripts, unigrams))
}

/// Whether a rewriter leaves keyword-marked terms alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Keywords {
    /// The Java filter reads `KeywordAttribute` and skips keywords.
    Respected,
    /// The Java filter never looks at it.
    Ignored,
}

/// A filter that rewrites each term's text in place and touches nothing
/// else: no position, offset, type or stop changes.
pub(crate) struct TermRewriter {
    name: &'static str,
    keywords: Keywords,
    rewrite: Rewrite,
}

/// The in-place rewrite of one term's units.
type Rewrite = Box<dyn Fn(&mut Vec<u16>) + Send + Sync>;

impl TermRewriter {
    fn boxed(
        name: &'static str,
        keywords: Keywords,
        rewrite: impl Fn(&mut Vec<u16>) + Send + Sync + 'static,
    ) -> Box<dyn LanguageFilter> {
        Box::new(Self {
            name,
            keywords,
            rewrite: Box::new(rewrite),
        })
    }
}

impl fmt::Debug for TermRewriter {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TermRewriter")
            .field("name", &self.name)
            .field("keywords", &self.keywords)
            .finish_non_exhaustive()
    }
}

impl LanguageFilter for TermRewriter {
    fn filter(&self, mut input: TermStream) -> TermStream {
        for term in &mut input.terms {
            if self.keywords == Keywords::Ignored || !term.keyword {
                (self.rewrite)(&mut term.term);
            }
        }
        input
    }
}

/// `ArabicNormalizationFilter`.
pub(crate) fn arabic_normalization() -> Box<dyn LanguageFilter> {
    TermRewriter::boxed("arabic", Keywords::Ignored, arabic::normalize_arabic)
}

/// `PersianNormalizationFilter`.
pub(crate) fn persian_normalization() -> Box<dyn LanguageFilter> {
    TermRewriter::boxed("persian", Keywords::Ignored, arabic::normalize_persian)
}

/// `SoraniNormalizationFilter`.
pub(crate) fn sorani_normalization() -> Box<dyn LanguageFilter> {
    TermRewriter::boxed("sorani", Keywords::Ignored, arabic::normalize_sorani)
}

/// `HindiNormalizationFilter` — the one filter here that skips keywords.
pub(crate) fn hindi_normalization() -> Box<dyn LanguageFilter> {
    TermRewriter::boxed("hindi", Keywords::Respected, indic::normalize_hindi)
}

/// `IndicNormalizationFilter`.
pub(crate) fn indic_normalization() -> Box<dyn LanguageFilter> {
    TermRewriter::boxed("indic", Keywords::Ignored, indic::normalize_indic)
}

/// `GermanNormalizationFilter`.
pub(crate) fn german_normalization() -> Box<dyn LanguageFilter> {
    TermRewriter::boxed("german", Keywords::Ignored, european::normalize_german)
}

/// `ScandinavianFoldingFilter`.
pub(crate) fn scandinavian_folding() -> Box<dyn LanguageFilter> {
    TermRewriter::boxed(
        "scandinavian folding",
        Keywords::Ignored,
        european::fold_scandinavian,
    )
}

/// `ScandinavianNormalizationFilter`.
pub(crate) fn scandinavian_normalization() -> Box<dyn LanguageFilter> {
    TermRewriter::boxed(
        "scandinavian normalization",
        Keywords::Ignored,
        european::normalize_scandinavian,
    )
}

/// `GreekLowerCaseFilter(matchVersion, …)`: per code point from
/// `LUCENE_31`, per `char` before it.
pub(crate) fn greek_lower_case(match_version: MatchVersion) -> Box<dyn LanguageFilter> {
    let code_points = match_version.on_or_after(MatchVersion::Lucene31);
    TermRewriter::boxed("greek", Keywords::Ignored, move |term| {
        european::lower_case_greek(term, code_points);
    })
}

/// `IrishLowerCaseFilter`.
pub(crate) fn irish_lower_case() -> Box<dyn LanguageFilter> {
    TermRewriter::boxed("irish", Keywords::Ignored, european::lower_case_irish)
}

/// `TurkishLowerCaseFilter`.
pub(crate) fn turkish_lower_case() -> Box<dyn LanguageFilter> {
    TermRewriter::boxed("turkish", Keywords::Ignored, european::lower_case_turkish)
}

/// `ElisionFilter(input, articles)`.
pub(crate) fn elision(articles: Option<TermSet>) -> Box<dyn LanguageFilter> {
    Box::new(ElisionFilter { articles })
}

/// `ElisionFilter`, whose set the factory leaves null when `articles`
/// names no file.
#[derive(Debug)]
struct ElisionFilter {
    articles: Option<TermSet>,
}

impl LanguageFilter for ElisionFilter {
    fn filter(&self, mut input: TermStream) -> TermStream {
        let Some(articles) = &self.articles else {
            // `articles.contains` on the null set, at the first apostrophe.
            let at = input
                .terms
                .iter()
                .position(|term| term.term.iter().any(|&unit| unit == 0x27 || unit == 0x2019));
            if let Some(at) = at {
                input.fail_at(
                    at,
                    JavaException::new(
                        "java.lang.NullPointerException",
                        "Cannot invoke \"org.apache.lucene.analysis.util.CharArraySet.contains\
                         (char[], int, int)\" because \"this.articles\" is null",
                    ),
                );
            }
            return input;
        };
        for term in &mut input.terms {
            european::elide(&mut term.term, articles);
        }
        input
    }
}

/// `FrenchAnalyzer.DEFAULT_ARTICLES`: case-insensitive, built at
/// `LUCENE_CURRENT`.
pub(crate) fn french_default_articles() -> TermSet {
    TermSet::of(
        MatchVersion::Current,
        true,
        [
            "l", "m", "t", "qu", "n", "s", "j", "d", "c", "jusqu", "quoiqu", "lorsqu", "puisqu",
        ],
    )
}

/// `CJKWidthFilter`.
pub(crate) fn cjk_width() -> Box<dyn LanguageFilter> {
    TermRewriter::boxed("cjk width", Keywords::Ignored, cjk::fold_width)
}

/// `CJKBigramFilter(input, flags, outputUnigrams)`.
pub(crate) fn cjk_bigram(
    scripts: cjk::Scripts,
    unigrams: cjk::Unigrams,
) -> Box<dyn LanguageFilter> {
    Box::new(cjk::CjkBigramFilter::new(scripts, unigrams))
}

/// `ChineseFilter`.
pub(crate) fn chinese() -> Box<dyn LanguageFilter> {
    Box::new(chinese::ChineseFilter::default())
}

/// `StemmerUtil.delete`: removes the unit at `at`.
fn delete(term: &mut Vec<u16>, at: usize) {
    term.remove(at);
}
