//! The deprecated stemmers `FrenchAnalyzer` and `DutchAnalyzer` build
//! before 3.1 (Lucene 4.7.2 `analysis/fr/FrenchStemFilter.java`,
//! `analysis/nl/DutchStemFilter.java`). No factory exposes them; only the
//! analyzers' `createComponents` does.
//!
//! Both filters stem every token not marked as a keyword and replace the
//! term when the stem differs. Both stemmers lower-case the term with
//! `String.toLowerCase` ([`lower_case`]); the French one keeps terms with
//! anything but letters, or an upper-case letter after the first, as they
//! are, the Dutch one returns those lower-cased, and returns the default
//! stem dictionary's entry for a term it holds.

mod dutch;
mod french;
mod lower_case;

use super::super::error::AnalysisResult;
use super::super::stream::{Attributes, TokenStream, delegate_to_input};
use dutch::DutchStemmer;
use french::FrenchStemmer;

/// The stemmer a [`LegacyStemFilter`] runs.
enum LegacyStemmer {
    /// `FrenchStemmer`.
    French(FrenchStemmer),
    /// `DutchStemmer` with `DutchAnalyzer.DEFAULT_STEM_DICT`.
    Dutch(DutchStemmer),
}

/// `FrenchStemFilter` or `DutchStemFilter`.
pub(crate) struct LegacyStemFilter {
    input: Box<dyn TokenStream>,
    stemmer: LegacyStemmer,
}

impl LegacyStemFilter {
    /// `new FrenchStemFilter(input)`.
    pub(crate) fn french(input: Box<dyn TokenStream>) -> Self {
        Self {
            input,
            stemmer: LegacyStemmer::French(FrenchStemmer::default()),
        }
    }

    /// `new DutchStemFilter(input, DEFAULT_STEM_DICT)`, as the `(Version)`
    /// constructor builds it.
    pub(crate) fn dutch(input: Box<dyn TokenStream>) -> Self {
        Self {
            input,
            stemmer: LegacyStemmer::Dutch(DutchStemmer::default()),
        }
    }
}

impl TokenStream for LegacyStemFilter {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        if !self.input.increment_token(attributes)? {
            return Ok(false);
        }
        if !attributes.keyword {
            let stem = match &mut self.stemmer {
                LegacyStemmer::French(stemmer) => stemmer.stem(&attributes.term)?,
                LegacyStemmer::Dutch(stemmer) => stemmer.stem(&attributes.term)?,
            };
            if stem != *attributes.term {
                *attributes.term = stem;
            }
        }
        Ok(true)
    }

    delegate_to_input!();
}
