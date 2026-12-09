//! The light, minimal and algorithmic stemmers of `lucene-analyzers-common`
//! 4.7.2 — every `*StemFilterFactory` outside Snowball, Porter, `KStem` and
//! Hunspell — and the four deprecated string stemmers the language
//! analyzers still reach.
//!
//! `docs/analysis/lucene-language-stemmers.md` is the specification. Each
//! filter rewrites the term of every token that is not a keyword and
//! touches nothing else, so a stream keeps its tokens, positions, offsets
//! and stops.
//!
//! Most stemmers are Lucene's buffer stemmers: `stem(s, len)` rewrites
//! `s[..len]` in place and answers the new length. Lucene's buffers keep
//! what lies past the length, and several stemmers rely on that — the
//! Greek rules lengthen the word again over units they cut, the Latvian
//! one reads the unit it just removed — so the ports keep the contract:
//! `(s: &mut [u16], len) -> usize`, with the filter truncating the term
//! afterwards. The Portuguese and Galician RSLP filters give the stemmer
//! one more unit, as `resizeBuffer(len + 1)` does, because a replacement
//! may be longer than the suffix it replaces.
//!
//! The string stemmers — `GermanStemmer`, `FrenchStemmer`, `DutchStemmer`
//! and `BrazilianStemmer` — lower-case with `String.toLowerCase(Locale)`
//! and test units with `Character.isLetter(char)` and `isUpperCase(char)`;
//! [`jvm`] carries the image JVM's tables for both.
//!
//! # For the language analyzers
//!
//! [`stem_filter`] builds the filter for one [`Stemmer`], as the Java
//! filter's constructor would. The deprecated filters are
//! [`Stemmer::GermanString`] (`GermanStemFilter`), [`Stemmer::French`]
//! (`FrenchStemFilter`), [`Stemmer::Dutch`] (`DutchStemFilter`, with the
//! stem dictionary `DutchAnalyzer` passes — [`dutch_default_dictionary`]
//! is `DEFAULT_STEM_DICT`) and [`Stemmer::Brazilian`]
//! (`BrazilianStemFilter`, whose exclusion set is always empty in 4.7);
//! [`NorwegianVariant`] carries the Norwegian stemmers' flags.

mod arabic;
mod brazilian;
mod buffer;
mod bulgarian;
mod czech;
mod dutch_stemmer;
mod french;
mod french_stemmer;
mod german;
mod german_stemmer;
mod greek;
mod greek_tables;
mod hindi;
mod hungarian;
mod indonesian;
pub(crate) mod jvm;
mod latvian;
mod nordic;
mod romance;
mod rslp;
mod russian;
mod sorani;
mod word_breaks;

#[cfg(test)]
mod vectors;

use std::collections::HashMap;

pub(crate) use dutch_stemmer::default_dictionary as dutch_default_dictionary;
pub(crate) use nordic::NorwegianVariant;

use super::{
    BuildError, FactoryArguments, JavaException, LanguageFilter, ResourceLoader, TermStream,
};

/// The SPI names this group answers to.
pub(super) const NAMES: &[&str] = &[
    "arabicstem",
    "bulgarianstem",
    "brazilianstem",
    "czechstem",
    "germanlightstem",
    "germanminimalstem",
    "germanstem",
    "greekstem",
    "spanishlightstem",
    "finnishlightstem",
    "frenchlightstem",
    "frenchminimalstem",
    "galicianminimalstem",
    "galicianstem",
    "hindistem",
    "hungarianlightstem",
    "indonesianstem",
    "italianlightstem",
    "latvianstem",
    "norwegianlightstem",
    "norwegianminimalstem",
    "portugueselightstem",
    "portugueseminimalstem",
    "portuguesestem",
    "russianlightstem",
    "soranistem",
    "swedishlightstem",
];

/// Builds one of this group's factories. Only the Indonesian
/// (`stemDerivational`, default `true`) and Norwegian (`variant`) factories
/// take an argument; any other is refused.
pub(super) fn build(
    name: &str,
    mut arguments: FactoryArguments,
    _loader: &dyn ResourceLoader,
) -> Option<Result<Box<dyn LanguageFilter>, BuildError>> {
    let stemmer = match name {
        "indonesianstem" => Stemmer::Indonesian {
            stem_derivational: arguments.get_boolean("stemDerivational", true),
        },
        "norwegianlightstem" | "norwegianminimalstem" => {
            let variant = match NorwegianVariant::parse(arguments.get("variant").as_deref()) {
                Ok(variant) => variant,
                Err(message) => return Some(Err(BuildError::Configuration { message })),
            };
            if name == "norwegianlightstem" {
                Stemmer::NorwegianLight(variant)
            } else {
                Stemmer::NorwegianMinimal(variant)
            }
        }
        _ => Stemmer::without_arguments(name)?,
    };
    Some(arguments.finish().map(|()| stem_filter(stemmer)))
}

/// One stemmer, with whatever its filter was configured with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Stemmer {
    /// `ArabicStemFilter`.
    Arabic,
    /// `BulgarianStemFilter`.
    Bulgarian,
    /// `BrazilianStemFilter`.
    Brazilian,
    /// `CzechStemFilter`.
    Czech,
    /// `GermanLightStemFilter`.
    GermanLight,
    /// `GermanMinimalStemFilter`.
    GermanMinimal,
    /// `GermanStemFilter`, over the string stemmer `GermanStemmer`.
    GermanString,
    /// `GreekStemFilter`; it expects `GreekLowerCaseFilter`'s output.
    Greek,
    /// `SpanishLightStemFilter`.
    SpanishLight,
    /// `FinnishLightStemFilter`.
    FinnishLight,
    /// `FrenchLightStemFilter`.
    FrenchLight,
    /// `FrenchMinimalStemFilter`.
    FrenchMinimal,
    /// The deprecated `FrenchStemFilter`.
    French,
    /// The deprecated `DutchStemFilter`, with its stem dictionary if any.
    Dutch {
        /// Whole lower-cased words and the stems to give them.
        dictionary: Option<HashMap<Vec<u16>, Vec<u16>>>,
    },
    /// `GalicianMinimalStemFilter`.
    GalicianMinimal,
    /// `GalicianStemFilter`.
    Galician,
    /// `HindiStemFilter`.
    Hindi,
    /// `HungarianLightStemFilter`.
    HungarianLight,
    /// `IndonesianStemFilter`.
    Indonesian {
        /// Whether derivational prefixes and suffixes come off too.
        stem_derivational: bool,
    },
    /// `ItalianLightStemFilter`.
    ItalianLight,
    /// `LatvianStemFilter`.
    Latvian,
    /// `NorwegianLightStemFilter`.
    NorwegianLight(NorwegianVariant),
    /// `NorwegianMinimalStemFilter`.
    NorwegianMinimal(NorwegianVariant),
    /// `PortugueseLightStemFilter`.
    PortugueseLight,
    /// `PortugueseMinimalStemFilter`.
    PortugueseMinimal,
    /// `PortugueseStemFilter`.
    Portuguese,
    /// `RussianLightStemFilter`.
    RussianLight,
    /// `SoraniStemFilter`.
    Sorani,
    /// `SwedishLightStemFilter`.
    SwedishLight,
}

impl Stemmer {
    /// The stemmer of a factory that takes no arguments.
    fn without_arguments(name: &str) -> Option<Self> {
        Some(match name {
            "arabicstem" => Self::Arabic,
            "bulgarianstem" => Self::Bulgarian,
            "brazilianstem" => Self::Brazilian,
            "czechstem" => Self::Czech,
            "germanlightstem" => Self::GermanLight,
            "germanminimalstem" => Self::GermanMinimal,
            "germanstem" => Self::GermanString,
            "greekstem" => Self::Greek,
            "spanishlightstem" => Self::SpanishLight,
            "finnishlightstem" => Self::FinnishLight,
            "frenchlightstem" => Self::FrenchLight,
            "frenchminimalstem" => Self::FrenchMinimal,
            "galicianminimalstem" => Self::GalicianMinimal,
            "galicianstem" => Self::Galician,
            "hindistem" => Self::Hindi,
            "hungarianlightstem" => Self::HungarianLight,
            "italianlightstem" => Self::ItalianLight,
            "latvianstem" => Self::Latvian,
            "portugueselightstem" => Self::PortugueseLight,
            "portugueseminimalstem" => Self::PortugueseMinimal,
            "portuguesestem" => Self::Portuguese,
            "russianlightstem" => Self::RussianLight,
            "soranistem" => Self::Sorani,
            "swedishlightstem" => Self::SwedishLight,
            _ => return None,
        })
    }

    /// What stemming this term throws, if it throws: `DutchStemmer`'s
    /// `storeYandI` reads `sb.charAt(0)` of an empty term. No other stemmer
    /// of the group throws on any term.
    fn throws_on(&self, term: &[u16]) -> Option<JavaException> {
        (matches!(self, Self::Dutch { .. }) && term.is_empty()).then(|| {
            JavaException::new(
                "java.lang.StringIndexOutOfBoundsException",
                "Index 0 out of bounds for length 0",
            )
        })
    }

    /// Stems one term in place.
    fn stem(&self, term: &mut Vec<u16>) {
        match self {
            Self::Brazilian => {
                if let Some(stemmed) = brazilian::stem(term) {
                    *term = stemmed;
                }
            }
            Self::GermanString => *term = german_stemmer::stem(term),
            Self::French => *term = french_stemmer::stem(term),
            Self::Dutch { dictionary } => *term = dutch_stemmer::stem(term, dictionary.as_ref()),
            Self::Portuguese => in_place(term, 1, rslp::portuguese),
            Self::Galician => in_place(term, 1, rslp::galician),
            _ => in_place(term, 0, |s, len| self.stem_buffer(s, len)),
        }
    }

    /// The buffer stemmers, `stem(s, len)`.
    fn stem_buffer(&self, s: &mut [u16], len: usize) -> usize {
        match self {
            Self::Arabic => arabic::stem(s, len),
            Self::Bulgarian => bulgarian::stem(s, len),
            Self::Czech => czech::stem(s, len),
            Self::GermanLight => german::light(s, len),
            Self::GermanMinimal => german::minimal(s, len),
            Self::Greek => greek::stem(s, len),
            Self::SpanishLight => romance::spanish(s, len),
            Self::FinnishLight => nordic::finnish(s, len),
            Self::FrenchLight => french::light(s, len),
            Self::FrenchMinimal => french::minimal(s, len),
            Self::GalicianMinimal => rslp::galician_minimal(s, len),
            Self::Hindi => hindi::stem(s, len),
            Self::HungarianLight => hungarian::stem(s, len),
            Self::Indonesian { stem_derivational } => indonesian::stem(s, len, *stem_derivational),
            Self::ItalianLight => romance::italian(s, len),
            Self::Latvian => latvian::stem(s, len),
            Self::NorwegianLight(variant) => nordic::norwegian_light(s, len, *variant),
            Self::NorwegianMinimal(variant) => nordic::norwegian_minimal(s, len, *variant),
            Self::PortugueseLight => romance::portuguese(s, len),
            Self::PortugueseMinimal => rslp::portuguese_minimal(s, len),
            Self::RussianLight => russian::stem(s, len),
            Self::Sorani => sorani::stem(s, len),
            Self::SwedishLight => nordic::swedish(s, len),
            Self::Brazilian
            | Self::GermanString
            | Self::French
            | Self::Dutch { .. }
            | Self::Portuguese
            | Self::Galician => unreachable!("a string or RSLP stemmer"),
        }
    }
}

/// Runs a buffer stemmer over a term with `spare` more units of room, and
/// keeps the length it answers.
fn in_place(term: &mut Vec<u16>, spare: usize, stem: impl FnOnce(&mut [u16], usize) -> usize) {
    let len = term.len();
    term.resize(len + spare, 0);
    let stemmed = stem(term, len);
    term.truncate(stemmed);
}

/// The filter of one [`Stemmer`].
#[derive(Debug)]
struct StemFilter {
    stemmer: Stemmer,
}

impl LanguageFilter for StemFilter {
    fn filter(&self, mut input: TermStream) -> TermStream {
        for at in 0..input.terms.len() {
            let term = &mut input.terms[at];
            if term.keyword {
                continue;
            }
            if let Some(exception) = self.stemmer.throws_on(&term.term) {
                input.fail_at(at, exception);
                break;
            }
            self.stemmer.stem(&mut term.term);
        }
        input
    }
}

/// The filter Lucene's constructor for `stemmer` builds.
pub(crate) fn stem_filter(stemmer: Stemmer) -> Box<dyn LanguageFilter> {
    Box::new(StemFilter { stemmer })
}
