//! `PDFBox` 2.0.35's `org.apache.pdfbox.pdmodel.font.encoding`: the
//! code ↔ glyph-name encodings — the built-in ones (their tables in
//! `tables.rs`, generated from the image's classes), `Type1Encoding` from
//! AFM metrics and `DictionaryEncoding` from a font's `/Encoding`
//! dictionary.

mod tables;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::OnceLock;

use super::super::cos::{Dictionary, Object, Objects, PdfError, PdfResult};
use super::afm::FontMetrics;

/// `Encoding`: code → name and the inverse name → code.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Encoding {
    /// `codeToName`.
    code_to_name: HashMap<i32, String>,
    /// `inverted`.
    inverted: HashMap<String, i32>,
    /// What `getEncodingName()` answers.
    title: String,
}

impl Encoding {
    /// An empty encoding with the name `getEncodingName` answers (e.g.
    /// `"built-in (TTF)"` for a `BuiltInEncoding`, which the caller fills
    /// with [`Encoding::add`] in the source map's iteration order).
    pub(crate) fn new(encoding_name: &str) -> Self {
        Self {
            code_to_name: HashMap::new(),
            inverted: HashMap::new(),
            title: encoding_name.to_owned(),
        }
    }

    /// An encoding filled from a table with `add`.
    fn from_table(encoding_name: &str, table: &[(u8, &str)]) -> Self {
        let mut encoding = Self::new(encoding_name);
        for (code, name) in table {
            encoding.add(i32::from(*code), name);
        }
        encoding
    }

    /// `add(code, name)`: the reverse mapping keeps an existing entry.
    pub(crate) fn add(&mut self, code: i32, name: &str) {
        self.code_to_name.insert(code, name.to_owned());
        self.inverted.entry(name.to_owned()).or_insert(code);
    }

    /// `overwrite(code, name)`: drops the old name's reverse mapping when
    /// it pointed at this code, then maps both ways.
    pub(crate) fn overwrite(&mut self, code: i32, name: &str) {
        if let Some(old_name) = self.code_to_name.get(&code)
            && self.inverted.get(old_name) == Some(&code)
        {
            let old_name = old_name.clone();
            self.inverted.remove(&old_name);
        }
        self.inverted.insert(name.to_owned(), code);
        self.code_to_name.insert(code, name.to_owned());
    }

    /// `contains(String name)`.
    pub(crate) fn contains_name(&self, name: &str) -> bool {
        self.inverted.contains_key(name)
    }

    /// `contains(int code)`.
    pub(crate) fn contains_code(&self, code: i32) -> bool {
        self.code_to_name.contains_key(&code)
    }

    /// `getName(code)`: the name, or `.notdef`.
    pub(crate) fn name(&self, code: i32) -> &str {
        self.code_to_name
            .get(&code)
            .map_or(".notdef", String::as_str)
    }

    /// `getCodeToNameMap()`.
    pub(crate) fn code_to_name_map(&self) -> &HashMap<i32, String> {
        &self.code_to_name
    }

    /// `getNameToCodeMap()`.
    pub(crate) fn name_to_code_map(&self) -> &HashMap<String, i32> {
        &self.inverted
    }

    /// `getEncodingName()`.
    pub(crate) fn encoding_name(&self) -> &str {
        &self.title
    }
}

/// `StandardEncoding.INSTANCE`.
pub(crate) fn standard_encoding() -> &'static Encoding {
    static ENCODING: OnceLock<Encoding> = OnceLock::new();
    ENCODING.get_or_init(|| Encoding::from_table("StandardEncoding", tables::STANDARD))
}

/// `WinAnsiEncoding.INSTANCE`: the table, then `bullet` for every unused
/// code from 041 to 255.
pub(crate) fn win_ansi_encoding() -> &'static Encoding {
    static ENCODING: OnceLock<Encoding> = OnceLock::new();
    ENCODING.get_or_init(|| {
        let mut encoding = Encoding::from_table("WinAnsiEncoding", tables::WIN_ANSI);
        for code in 0o41..=255 {
            if !encoding.contains_code(code) {
                encoding.add(code, "bullet");
            }
        }
        encoding
    })
}

/// `MacRomanEncoding.INSTANCE`.
pub(crate) fn mac_roman_encoding() -> &'static Encoding {
    static ENCODING: OnceLock<Encoding> = OnceLock::new();
    ENCODING.get_or_init(|| Encoding::from_table("MacRomanEncoding", tables::MAC_ROMAN))
}

/// `MacOSRomanEncoding.INSTANCE`: `MacRomanEncoding` plus its additions
/// (by `add`; its name stays `MacRomanEncoding`).
pub(crate) fn mac_os_roman_encoding() -> &'static Encoding {
    static ENCODING: OnceLock<Encoding> = OnceLock::new();
    ENCODING.get_or_init(|| {
        let mut encoding = Encoding::from_table("MacRomanEncoding", tables::MAC_ROMAN);
        for (code, name) in tables::MAC_OS_ROMAN {
            encoding.add(i32::from(*code), name);
        }
        encoding
    })
}

/// `MacExpertEncoding.INSTANCE`.
pub(crate) fn mac_expert_encoding() -> &'static Encoding {
    static ENCODING: OnceLock<Encoding> = OnceLock::new();
    ENCODING.get_or_init(|| Encoding::from_table("MacExpertEncoding", tables::MAC_EXPERT))
}

/// `SymbolEncoding.INSTANCE`.
#[cfg(test)]
pub(crate) fn symbol_encoding() -> &'static Encoding {
    static ENCODING: OnceLock<Encoding> = OnceLock::new();
    ENCODING.get_or_init(|| Encoding::from_table("SymbolEncoding", tables::SYMBOL))
}

/// `ZapfDingbatsEncoding.INSTANCE`.
pub(crate) fn zapf_dingbats_encoding() -> &'static Encoding {
    static ENCODING: OnceLock<Encoding> = OnceLock::new();
    ENCODING.get_or_init(|| Encoding::from_table("ZapfDingbatsEncoding", tables::ZAPF_DINGBATS))
}

/// `Encoding.getInstance(COSName)`: only these four names.
pub(crate) fn instance(name: &str) -> Option<&'static Encoding> {
    match name {
        "StandardEncoding" => Some(standard_encoding()),
        "WinAnsiEncoding" => Some(win_ansi_encoding()),
        "MacRomanEncoding" => Some(mac_roman_encoding()),
        "MacExpertEncoding" => Some(mac_expert_encoding()),
        _ => None,
    }
}

/// `new Type1Encoding(fontMetrics)`: every char metric's code and name,
/// unencoded (-1) glyphs included, by `add`.
pub(crate) fn type1_encoding(metrics: &FontMetrics) -> Encoding {
    let mut encoding = Encoding::new("built-in (Type 1)");
    for metric in &metrics.char_metrics {
        encoding.add(metric.code, &metric.name);
    }
    encoding
}

/// `DictionaryEncoding` as the font code reads it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DictionaryEncoding {
    /// The resulting code ↔ name maps (and `getEncodingName`).
    encoding: Encoding,
    /// `getBaseEncoding()`.
    base_encoding: Option<Encoding>,
    /// `getDifferences()`.
    differences: HashMap<i32, String>,
}

/// `getCOSName(BASE_ENCODING)`: the resolved value when it is a name.
fn base_encoding_name(dictionary: &Dictionary, objects: &Objects) -> PdfResult<Option<String>> {
    Ok(match objects.lookup(dictionary, "BaseEncoding")? {
        Some(Object::Name(name)) => Some(name.to_string()),
        _ => None,
    })
}

impl DictionaryEncoding {
    /// `new DictionaryEncoding(fontEncoding)`, the Type 3 constructor: a
    /// valid `/BaseEncoding` name (PDFBOX-5963) fills the maps first.
    pub(crate) fn for_type3(dictionary: &Dictionary, objects: &Objects) -> PdfResult<Self> {
        let base = base_encoding_name(dictionary, objects)?
            .and_then(|name| instance(&name))
            .cloned();
        Self::build(dictionary, objects, base)
    }

    /// `new DictionaryEncoding(fontEncoding, isNonSymbolic, builtIn)`: the
    /// base is a valid `/BaseEncoding`, else `StandardEncoding` for a
    /// non-symbolic font, else the font's built-in encoding (none throws
    /// `IllegalArgumentException`).
    pub(crate) fn new(
        dictionary: &Dictionary,
        objects: &Objects,
        non_symbolic: bool,
        built_in: Option<&Encoding>,
    ) -> PdfResult<Self> {
        let mut base = None;
        if dictionary.contains("BaseEncoding") {
            base = base_encoding_name(dictionary, objects)?.and_then(|name| instance(&name));
        }
        let base = match base {
            Some(base) => base.clone(),
            None if non_symbolic => standard_encoding().clone(),
            None => built_in.cloned().ok_or_else(|| {
                PdfError::Runtime(
                    "java.lang.IllegalArgumentException: Symbolic fonts must have a built-in encoding"
                        .to_owned(),
                )
            })?,
        };
        Self::build(dictionary, objects, Some(base))
    }

    /// Copies the base's maps and applies the differences.
    fn build(
        dictionary: &Dictionary,
        objects: &Objects,
        base: Option<Encoding>,
    ) -> PdfResult<Self> {
        let encoding_name = base.as_ref().map_or_else(
            || "differences".to_owned(),
            |base| format!("{} with differences", base.encoding_name()),
        );
        let mut encoding = Encoding::new(&encoding_name);
        if let Some(base) = &base {
            encoding.code_to_name.clone_from(&base.code_to_name);
            encoding.inverted.clone_from(&base.inverted);
        }
        let mut result = Self {
            encoding,
            base_encoding: base,
            differences: HashMap::new(),
        };
        result.apply_differences(dictionary, objects)?;
        Ok(result)
    }

    /// `applyDifferences`: a number sets the current code, a name is
    /// written there (`overwrite`) and advances it; anything else is
    /// skipped.
    fn apply_differences(&mut self, dictionary: &Dictionary, objects: &Objects) -> PdfResult<()> {
        let Some(Object::Array(items)) = objects.lookup(dictionary, "Differences")? else {
            return Ok(());
        };
        let mut current = -1i32;
        for item in items.iter() {
            match objects.resolve(item)? {
                Object::Integer(value) => current = value as i32,
                // `COSFloat.intValue`: `BigDecimal.intValue`.
                Object::Real(real) => current = real.long as i32,
                Object::Name(name) => {
                    self.encoding.overwrite(current, &name);
                    self.differences.insert(current, name.to_string());
                    current = current.wrapping_add(1);
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// The encoding (code ↔ name, `getEncodingName`).
    pub(crate) fn encoding(&self) -> &Encoding {
        &self.encoding
    }

    /// `getBaseEncoding()`.
    pub(crate) fn base_encoding(&self) -> Option<&Encoding> {
        self.base_encoding.as_ref()
    }

    /// `getDifferences()`.
    pub(crate) fn differences(&self) -> &HashMap<i32, String> {
        &self.differences
    }
}
