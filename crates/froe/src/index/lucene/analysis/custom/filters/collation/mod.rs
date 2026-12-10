//! `org.apache.lucene.collation`: `CollationKeyFilterFactory` and
//! `CollationKeyFilter`, over a port of the JDK 21 `java.text.RuleBasedCollator`
//! the filter calls (`docs/analysis/lucene-collation.md`).
//!
//! The filter replaces each term with `IndexableBinaryStringTools`'s encoding
//! of `collator.getCollationKey(term).toByteArray()`.

mod collator;
mod decomposition;
mod elements;
mod locales;
mod pattern;
mod quotation;
mod tables;

#[cfg(test)]
mod tests;

use super::super::arguments::{Arguments, equals_ignore_case};
use super::super::error::{AnalysisResult, JavaException};
use super::super::factory::TokenFilterFactory;
use super::super::resources::{MalformedInput, ResourceLoader, decode_utf8};
use super::super::stream::{Attributes, TokenStream, delegate_to_input};
use super::super::version::Version;
use collator::Collator;
use decomposition::Decomposition;
use pattern::{IDENTICAL, PRIMARY, SECONDARY, TERTIARY};

/// `Collator.getInstance().getCollationKey(text).toByteArray()` in the
/// image's default locale, `en_US`: what `FileURLConnection` sorts a
/// directory's listing by.
pub(crate) fn default_locale_key(text: &[u16]) -> Result<Vec<u8>, JavaException> {
    locales::collator_for("en", "US", "")?.key_bytes(text)
}

/// `CollationKeyFilter`.
pub(crate) struct CollationKeyFilter {
    /// The stream filtered.
    input: Box<dyn TokenStream>,
    /// The factory's collator, cloned.
    collator: Collator,
}

impl TokenStream for CollationKeyFilter {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        if !self.input.increment_token(attributes)? {
            return Ok(false);
        }
        let key = self.collator.key_bytes(&attributes.term)?;
        *attributes.term = encode(&key);
        Ok(true)
    }

    delegate_to_input!();
}

/// `IndexableBinaryStringTools.CodingCase`: `(numBytes, initialShift,
/// middleShift, finalShift, advanceBytes)`; `finalMask` is `0xff >>>
/// finalShift`.
const CODING_CASES: [(usize, u32, u32, u32, usize); 8] = [
    (2, 7, 0, 1, 1),
    (3, 14, 6, 2, 2),
    (3, 13, 5, 3, 2),
    (3, 12, 4, 4, 2),
    (3, 11, 3, 5, 2),
    (3, 10, 2, 6, 2),
    (3, 9, 1, 7, 2),
    (2, 8, 0, 0, 2),
];

/// `IndexableBinaryStringTools.encode`: 15 bits per char, then a final char
/// holding the count of full bytes in the last one.
pub(crate) fn encode(input: &[u8]) -> Vec<u16> {
    let length = input.len();
    let mut output = Vec::with_capacity((8 * length).div_ceil(15) + 1);
    if length == 0 {
        return output;
    }
    let byte = |at: usize| u32::from(input[at]);
    let mut at = 0;
    let mut case = 0;
    while at + CODING_CASES[case].0 <= length {
        let (bytes, initial, middle, last, advance) = CODING_CASES[case];
        let mask = 0xff >> last;
        let mut value = byte(at) << initial;
        if bytes == 3 {
            value += byte(at + 1) << middle;
            value += (byte(at + 2) >> last) & mask;
        } else {
            value += (byte(at + 1) >> last) & mask;
        }
        output.push((value & 0x7fff) as u16);
        at += advance;
        case = (case + 1) % CODING_CASES.len();
    }
    let (_, initial, middle, _, _) = CODING_CASES[case];
    if at + 1 < length {
        output.push((((byte(at) << initial) + (byte(at + 1) << middle)) & 0x7fff) as u16);
        output.push(1);
    } else if at < length {
        output.push(((byte(at) << initial) & 0x7fff) as u16);
        output.push(u16::from(case == 0));
    } else {
        output.push(1);
    }
    output
}

/// `CollationKeyFilterFactory`.
pub(crate) struct CollationKeyFilterFactory {
    /// `custom`: the rules file.
    custom: Option<String>,
    /// `language`.
    language: Option<String>,
    /// `country`.
    country: Option<String>,
    /// `variant`.
    variant: Option<String>,
    /// `strength`.
    strength: Option<String>,
    /// `decomposition`.
    decomposition: Option<String>,
    /// The collator `inform` built.
    collator: Option<Collator>,
}

impl CollationKeyFilterFactory {
    /// `new CollationKeyFilterFactory(args)`.
    pub(crate) fn construct(
        arguments: &mut Arguments,
        _version: Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        let custom = arguments.remove("custom");
        let language = arguments.remove("language");
        let country = arguments.remove("country");
        let variant = arguments.remove("variant");
        let strength = arguments.remove("strength");
        let decomposition = arguments.remove("decomposition");
        if custom.is_none() && language.is_none() {
            return Err(JavaException::illegal_argument(
                "Either custom or language is required.",
            ));
        }
        if custom.is_some() && (language.is_some() || country.is_some() || variant.is_some()) {
            return Err(JavaException::illegal_argument(
                "Cannot specify both language and custom. To tailor rules for a built-in language, see the javadocs for RuleBasedCollator. Then save the entire customized ruleset to a file, and use with the custom parameter",
            ));
        }
        arguments.ensure_consumed()?;
        Ok(Box::new(Self {
            custom,
            language,
            country,
            variant,
            strength,
            decomposition,
            collator: None,
        }))
    }

    /// `createFromLocale(language, country, variant)`.
    fn locale_collator(&self, language: &str) -> Result<Collator, JavaException> {
        if self.country.is_none() && self.variant.is_some() {
            return Err(JavaException::illegal_argument(
                "To specify variant, country is required",
            ));
        }
        locales::collator_for(
            language,
            self.country.as_deref().unwrap_or_default(),
            self.variant.as_deref().unwrap_or_default(),
        )
    }

    /// `createFromRules(fileName, loader)`.
    fn from_rules(file_name: &str, loader: &ResourceLoader<'_>) -> AnalysisResult<Collator> {
        let bytes = loader.open_resource(file_name)?;
        let rules = decode_utf8(&bytes, MalformedInput::Report)?;
        Collator::from_rules(&rules).map_err(|error| {
            if error.class_name == "java.text.ParseException" {
                JavaException::io("ParseException thrown while parsing rules")
                    .caused_by(error)
                    .into()
            } else {
                error.into()
            }
        })
    }
}

/// `strength.equalsIgnoreCase(...)` to `Collator`'s constant.
fn strength_of(name: &str) -> Option<i32> {
    [
        ("primary", PRIMARY),
        ("secondary", SECONDARY),
        ("tertiary", TERTIARY),
        ("identical", IDENTICAL),
    ]
    .into_iter()
    .find(|(candidate, _)| equals_ignore_case(name, candidate))
    .map(|(_, strength)| strength)
}

/// `decomposition.equalsIgnoreCase(...)` to the mode.
fn decomposition_of(name: &str) -> Option<Decomposition> {
    [
        ("no", Decomposition::None),
        ("canonical", Decomposition::Canonical),
        ("full", Decomposition::Full),
    ]
    .into_iter()
    .find(|(candidate, _)| equals_ignore_case(name, candidate))
    .map(|(_, mode)| mode)
}

impl TokenFilterFactory for CollationKeyFilterFactory {
    fn create(&self, input: Box<dyn TokenStream>) -> AnalysisResult<Box<dyn TokenStream>> {
        let Some(collator) = self.collator.clone() else {
            return Err(JavaException::null_pointer().into());
        };
        Ok(Box::new(CollationKeyFilter { input, collator }))
    }

    fn inform(&mut self, loader: &ResourceLoader<'_>) -> AnalysisResult<()> {
        let mut collator = match (&self.language, &self.custom) {
            (Some(language), _) => self.locale_collator(language)?,
            (None, custom) => Self::from_rules(custom.as_deref().unwrap_or_default(), loader)?,
        };
        if let Some(strength) = &self.strength {
            collator.strength = strength_of(strength).ok_or_else(|| {
                JavaException::illegal_argument(format!("Invalid strength: {strength}"))
            })?;
        }
        if let Some(decomposition) = &self.decomposition {
            collator.decomposition = decomposition_of(decomposition).ok_or_else(|| {
                JavaException::illegal_argument(format!("Invalid decomposition: {decomposition}"))
            })?;
        }
        self.collator = Some(collator);
        Ok(())
    }

    fn is_resource_loader_aware(&self) -> bool {
        true
    }
}
