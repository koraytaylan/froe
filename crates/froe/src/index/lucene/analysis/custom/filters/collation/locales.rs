//! `Collator.getInstance(new Locale(language, country, variant))` on the
//! pinned image: which `CollationData` bundle's tailoring is appended to the
//! default rules, and the collator built from them.
//!
//! `data/jdk/collation-rules.txt` was written inside the image by
//! `CollationData.java` (kept beside the vectors): the default rules
//! (`sun.util.locale.provider.CollationRules.DEFAULTRULES`) and, per bundle
//! in `jdk.localedata`, the suffix `getRules()` shows after them. The rules
//! are the `OpenJDK` locale data (GPL version 2 with the Classpath Exception, from the
//! Unicode/ICU-derived `sun.text.resources.ext.CollationData_*` classes).
//!
//! Resolution follows `ResourceBundle.Control.getCandidateLocales` over the
//! bundles that exist: the `Locale` constructor lower-cases the language and
//! upper-cases the country (ASCII only) and maps `iw`/`ji`/`in` to
//! `he`/`yi`/`id`; Norwegian (`no`, `nb`, `nn`) always reaches `no`;
//! otherwise `language_COUNTRY`, then `language`, then the root. The
//! constructor never sets a script, so `sr_Latn` is unreachable. The
//! extractor's grid of 8680 triples, kept as a fixture, checks this.
//!
//! `CollatorProviderImpl` builds `new RuleBasedCollator(DEFAULTRULES +
//! tailoring)` and sets `NO_DECOMPOSITION`; a tailoring that failed to parse
//! would fall back to the default rules, which a test shows none does. The
//! JVM caches the collator per locale; the port caches the built tables per
//! bundle, which is the same thing because tables are immutable.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use super::super::super::error::JavaException;
use super::collator::Collator;
use super::decomposition::Decomposition;
use super::tables::{Tables, build};

/// The root bundle's name in the data file.
const ROOT: &str = "root";

/// `(bundle, rules)`: the root line holds the default rules, every other
/// line the tailoring.
fn bundles() -> &'static Vec<(String, Vec<u16>)> {
    static BUNDLES: OnceLock<Vec<(String, Vec<u16>)>> = OnceLock::new();
    BUNDLES.get_or_init(|| parse(include_str!("../../data/jdk/collation-rules.txt")))
}

/// Reads the data file: `bundle<TAB>rules`, `\uXXXX` escapes.
fn parse(text: &str) -> Vec<(String, Vec<u16>)> {
    text.lines()
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| line.split_once('\t'))
        .map(|(name, rules)| (name.to_owned(), unescape(rules)))
        .collect()
}

/// Decodes `\uXXXX` escapes into UTF-16.
pub(crate) fn unescape(text: &str) -> Vec<u16> {
    let mut units = Vec::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("\\u") {
        units.extend(rest[..at].encode_utf16());
        let hex = &rest[at + 2..at + 6];
        units.push(u16::from_str_radix(hex, 16).unwrap_or(0));
        rest = &rest[at + 6..];
    }
    units.extend(rest.encode_utf16());
    units
}

/// The rules of one bundle.
fn rules_of(bundle: &str) -> Option<&'static [u16]> {
    bundles()
        .iter()
        .find(|(name, _)| name == bundle)
        .map(|(_, rules)| rules.as_slice())
}

/// The bundle `new Locale(language, country, variant)` resolves to.
pub(crate) fn resolve(language: &str, country: &str, _variant: &str) -> &'static str {
    let language = language.to_ascii_lowercase();
    let country = country.to_ascii_uppercase();
    let language = match language.as_str() {
        "iw" => "he",
        "ji" => "yi",
        "in" => "id",
        other => other,
    };
    if matches!(language, "no" | "nb" | "nn") {
        return name_of("no").unwrap_or(ROOT);
    }
    if !country.is_empty()
        && let Some(name) = name_of(&format!("{language}_{country}"))
    {
        return name;
    }
    if !language.is_empty()
        && language != ROOT
        && let Some(name) = name_of(language)
    {
        return name;
    }
    ROOT
}

/// The stored name equal to `bundle`.
fn name_of(bundle: &str) -> Option<&'static str> {
    bundles()
        .iter()
        .find(|(name, _)| name == bundle)
        .map(|(name, _)| name.as_str())
}

/// `DEFAULTRULES + tailoring` of a bundle.
pub(crate) fn full_rules(bundle: &str) -> Vec<u16> {
    let mut rules = rules_of(ROOT).unwrap_or_default().to_vec();
    if bundle != ROOT {
        rules.extend_from_slice(rules_of(bundle).unwrap_or_default());
    }
    rules
}

/// The tables of one bundle, built once.
fn tables_of(bundle: &'static str) -> Result<Arc<Tables>, JavaException> {
    static CACHE: OnceLock<Mutex<HashMap<&'static str, Arc<Tables>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(tables) = cache
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(bundle)
    {
        return Ok(Arc::clone(tables));
    }
    let tables = match build(&full_rules(bundle)) {
        Ok(tables) => tables,
        Err(error) if error.class_name == "java.text.ParseException" => build(&full_rules(ROOT))?,
        Err(error) => return Err(error),
    };
    let tables = Arc::new(tables);
    cache
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(bundle, Arc::clone(&tables));
    Ok(tables)
}

/// `Collator.getInstance(new Locale(language, country, variant))`.
pub(crate) fn collator_for(
    language: &str,
    country: &str,
    variant: &str,
) -> Result<Collator, JavaException> {
    let bundle = resolve(language, country, variant);
    Ok(Collator::from_tables(
        tables_of(bundle)?,
        Decomposition::None,
    ))
}
