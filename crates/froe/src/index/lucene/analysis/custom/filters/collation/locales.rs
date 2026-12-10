//! `Collator.getInstance(new Locale(language, country, variant))`: which
//! built-in rules a locale gets, and their table, built once.
//!
//! Spec: `docs/clean-room/spec-java-collator.md` §2 and §4. The rule strings are
//! `data/jdk/collation-rules.tsv`, dumped through
//! `RuleBasedCollator.getRules()` by
//! `tests/fixtures/clean-room/wp9-collator/CollatorProbe.java` (`data`
//! mode): the root rules, each distinct tailoring as the text after the
//! root, and which tailoring each available locale (by `toString()`) uses.
//! The lookup order follows the `ResourceBundle.Control` Javadoc's candidate
//! list; written clean-room, fitted to the 8680 resolution vectors.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use super::super::super::error::JavaException;
use super::collator::{Collator, build};
use super::decomposition::Decomposition;
use super::table::Table;

/// The probe's dump.
const DATA: &str = include_str!("../../data/jdk/collation-rules.tsv");

/// The parsed dump.
struct Data {
    root: Vec<u16>,
    tailorings: Vec<Vec<u16>>,
    /// Available locale (`toString()`) to tailoring, `None` for the root.
    locales: HashMap<String, Option<usize>>,
    /// Built tables: the root first, then each tailoring.
    tables: Vec<OnceLock<Arc<Table>>>,
}

/// A dump field's UTF-16 units (`\uXXXX`, `\t`, `\n`, `\r`, `\\`).
fn unescape(field: &str) -> Vec<u16> {
    let bytes = field.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] != b'\\' {
            out.push(u16::from(bytes[at]));
            at += 1;
            continue;
        }
        match bytes.get(at + 1) {
            Some(b'u') => {
                let digits = field.get(at + 2..at + 6).expect("a four-digit escape");
                out.push(u16::from_str_radix(digits, 16).expect("hex digits"));
                at += 6;
            }
            Some(b't') => {
                out.push(0x09);
                at += 2;
            }
            Some(b'n') => {
                out.push(0x0a);
                at += 2;
            }
            Some(b'r') => {
                out.push(0x0d);
                at += 2;
            }
            _ => {
                out.push(0x5c);
                at += 2;
            }
        }
    }
    out
}

fn data() -> &'static Data {
    static DATA_CELL: OnceLock<Data> = OnceLock::new();
    DATA_CELL.get_or_init(|| {
        let mut root = Vec::new();
        let mut tailorings: Vec<(usize, Vec<u16>)> = Vec::new();
        let mut locales = HashMap::new();
        for line in DATA.lines().filter(|line| !line.starts_with('#')).skip(1) {
            let mut fields = line.split('\t');
            let (Some(id), Some(input), Some(result)) =
                (fields.next(), fields.next(), fields.next())
            else {
                continue;
            };
            if id == "root" {
                root = unescape(result);
            } else if let Some(index) = id.strip_prefix("tailoring/") {
                tailorings.push((index.parse().expect("a tailoring index"), unescape(result)));
            } else if id.starts_with("locale/") {
                let index: i64 = result.parse().expect("a tailoring index");
                let tailoring = usize::try_from(index).ok();
                locales.insert(String::from_utf16_lossy(&unescape(input)), tailoring);
            }
        }
        tailorings.sort_by_key(|(index, _)| *index);
        let tailorings: Vec<Vec<u16>> = tailorings.into_iter().map(|(_, rules)| rules).collect();
        let tables = (0..=tailorings.len()).map(|_| OnceLock::new()).collect();
        Data {
            root,
            tailorings,
            locales,
            tables,
        }
    })
}

/// The table of `tailoring` (`None` for the root rules).
fn table(tailoring: Option<usize>) -> Result<Arc<Table>, JavaException> {
    let data = data();
    let slot = tailoring.map_or(0, |index| index + 1);
    if let Some(table) = data.tables[slot].get() {
        return Ok(Arc::clone(table));
    }
    let mut rules = data.root.clone();
    if let Some(index) = tailoring {
        rules.extend_from_slice(&data.tailorings[index]);
    }
    let built = Arc::new(build(&rules)?);
    Ok(Arc::clone(data.tables[slot].get_or_init(|| built)))
}

/// A locale as `new Locale(language, country, variant)` normalises it,
/// with the script a lookup adds.
#[derive(Clone)]
struct Locale {
    language: String,
    script: String,
    country: String,
    variant: String,
}

impl Locale {
    fn new(language: &str, script: &str, country: &str, variant: &str) -> Self {
        Self {
            language: language.to_owned(),
            script: script.to_owned(),
            country: country.to_owned(),
            variant: variant.to_owned(),
        }
    }

    /// `toString()`, the key available locales are listed by.
    fn key(&self) -> String {
        let mut out = self.language.clone();
        if !self.country.is_empty() || !self.variant.is_empty() || !self.script.is_empty() {
            out.push('_');
            out.push_str(&self.country);
        }
        if !self.variant.is_empty() {
            out.push('_');
            out.push_str(&self.variant);
        }
        if !self.script.is_empty() {
            out.push_str("_#");
            out.push_str(&self.script);
        }
        out
    }
}

/// `ResourceBundle.Control.getCandidateLocales` without the special cases:
/// variants shortened at `_` or `-`, then the country, then the language.
fn default_candidates(locale: &Locale) -> Vec<Locale> {
    let parts: Vec<&str> = if locale.variant.is_empty() {
        Vec::new()
    } else {
        locale.variant.split(['_', '-']).collect()
    };
    let variants: Vec<String> = (1..=parts.len())
        .rev()
        .map(|count| parts[..count].join("_"))
        .collect();
    let (language, country) = (locale.language.as_str(), locale.country.as_str());
    let mut out = Vec::new();
    if !locale.script.is_empty() {
        let script = locale.script.as_str();
        out.extend(
            variants
                .iter()
                .map(|variant| Locale::new(language, script, country, variant)),
        );
        if !country.is_empty() {
            out.push(Locale::new(language, script, country, ""));
        }
        out.push(Locale::new(language, script, "", ""));
    }
    out.extend(
        variants
            .iter()
            .map(|variant| Locale::new(language, "", country, variant)),
    );
    if !country.is_empty() {
        out.push(Locale::new(language, "", country, ""));
    }
    if !language.is_empty() {
        out.push(Locale::new(language, "", "", ""));
    }
    out
}

/// The lookup's candidate keys, most specific first, root last.
fn candidate_keys(language: &str, country: &str, variant: &str) -> Vec<String> {
    let mut language = language.to_ascii_lowercase();
    match language.as_str() {
        "iw" => "he".clone_into(&mut language),
        "ji" => "yi".clone_into(&mut language),
        "in" => "id".clone_into(&mut language),
        _ => {}
    }
    let mut locale = Locale::new(&language, "", &country.to_ascii_uppercase(), variant);
    let mut keys = Vec::new();
    match (
        locale.language.as_str(),
        locale.country.as_str(),
        locale.variant.as_str(),
    ) {
        ("ja", "JP", "JP") => keys.push("ja_JP_JP_#u-ca-japanese".to_owned()),
        ("th", "TH", "TH") => keys.push("th_TH_TH_#u-nu-thai".to_owned()),
        ("no", "NO", "NY") => locale = Locale::new("nn", "", "NO", ""),
        _ => {}
    }
    if locale.language == "zh" {
        match locale.country.as_str() {
            "CN" | "SG" => "Hans".clone_into(&mut locale.script),
            "HK" | "MO" | "TW" => "Hant".clone_into(&mut locale.script),
            _ => {}
        }
    }
    let mut candidates = default_candidates(&locale);
    match locale.language.as_str() {
        "nn" => candidates.extend(default_candidates(&Locale::new("no", "", "NO", "NY"))),
        "no" | "nb" => {
            let other = if locale.language == "no" { "nb" } else { "no" };
            candidates = candidates
                .into_iter()
                .flat_map(|candidate| {
                    let mut twin = candidate.clone();
                    other.clone_into(&mut twin.language);
                    [candidate, twin]
                })
                .collect();
        }
        _ => {}
    }
    keys.extend(candidates.iter().map(Locale::key));
    keys.push(String::new());
    keys
}

/// The tailoring `Collator.getInstance` picks for the locale, `None` for
/// the root rules.
pub(super) fn tailoring_for(language: &str, country: &str, variant: &str) -> Option<usize> {
    let data = data();
    candidate_keys(language, country, variant)
        .iter()
        .find_map(|key| data.locales.get(key).copied())
        .flatten()
}

/// `Collator.getInstance(new Locale(language, country, variant))`: tertiary
/// strength, no decomposition.
pub(super) fn collator_for(
    language: &str,
    country: &str,
    variant: &str,
) -> Result<Collator, JavaException> {
    collator_of(tailoring_for(language, country, variant))
}

/// The locale collator over `tailoring`.
pub(super) fn collator_of(tailoring: Option<usize>) -> Result<Collator, JavaException> {
    Ok(Collator::from_table(table(tailoring)?, Decomposition::None))
}

/// Whether a locale (by its `toString()`) is available.
#[cfg(test)]
pub(super) fn is_available(key: &str) -> bool {
    data().locales.contains_key(key)
}

/// The tailoring of an available locale, by its `toString()` (`None` for
/// the root rules or an unavailable locale).
#[cfg(test)]
pub(super) fn tailoring_of_available(key: &str) -> Option<usize> {
    data().locales.get(key).copied().flatten()
}

/// `getRules()` of the collator over `tailoring`.
#[cfg(test)]
pub(super) fn rules_of(tailoring: Option<usize>) -> Vec<u16> {
    let data = data();
    let mut rules = data.root.clone();
    if let Some(index) = tailoring {
        rules.extend_from_slice(&data.tailorings[index]);
    }
    rules
}
