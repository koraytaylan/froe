//! `StemmerOverrideFilter` and its factory (Lucene 4.7.2,
//! `org.apache.lucene.analysis.miscellaneous`).
//!
//! The factory reads `dictionary` (word files, `splitFileNames`) and
//! `ignoreCase`; `inform` reads every file with `getLines(loader,
//! file.trim())` and splits each line with `split("\t", 2)` — a line
//! without a tab (lines arrive trimmed, so a trailing tab is gone too)
//! throws `ArrayIndexOutOfBoundsException`, which Oak's `init` passes on
//! unwrapped. `StemmerOverrideFilter.Builder.add` keys the map by the
//! input's UTF-8 (lower-cased per code point under `ignoreCase`), so the
//! first mapping of a key wins and an unpaired surrogate becomes U+FFFD in
//! keys and stems alike; `build` turns the keys back into code points for
//! the FST. The filter looks a non-keyword term up code point by code
//! point (lower-cased under `ignoreCase`), and on a match replaces the
//! term and marks it a keyword. A dictionary without entries builds no
//! FST, and the filter then passes every token through.

use std::collections::HashMap;
use std::sync::Arc;

use super::super::arguments::Arguments;
use super::super::error::{AnalysisResult, JavaException};
use super::super::factory::TokenFilterFactory;
use super::super::java::trim_str;
use super::super::jdk_character::{char_count, code_point_at, to_lower_case};
use super::super::resources::ResourceLoader;
use super::super::stream::{Attributes, TokenStream, delegate_to_input};
use super::super::word_lists::{get_lines, split_file_names};

/// `StemmerOverrideMap`: whole terms, as code points, to their stems.
#[derive(Debug, Default)]
pub(crate) struct StemmerOverrideMap {
    stems: HashMap<Vec<u32>, Vec<u16>>,
    ignore_case: bool,
}

impl StemmerOverrideMap {
    /// `Builder.add(input, output)`: the first mapping of a key wins.
    fn add(&mut self, input: &[u16], output: &[u16]) {
        let mut key = Vec::with_capacity(input.len());
        let mut at = 0;
        while at < input.len() {
            let point = code_point_at(input, at, input.len());
            at += char_count(point);
            key.push(if self.ignore_case {
                to_lower_case(point)
            } else {
                point
            });
        }
        // `UnicodeUtil.UTF16toUTF8` writes U+FFFD for an unpaired
        // surrogate, and the FST is built from that UTF-8.
        for point in &mut key {
            if (0xd800..0xe000).contains(point) {
                *point = 0xfffd;
            }
        }
        let stem = String::from_utf16_lossy(output).encode_utf16().collect();
        self.stems.entry(key).or_insert(stem);
    }

    /// `StemmerOverrideMap.get`: the stem of the whole term, if any.
    fn get(&self, term: &[u16]) -> Option<&[u16]> {
        let mut key = Vec::with_capacity(term.len());
        let mut at = 0;
        while at < term.len() {
            let point = code_point_at(term, at, term.len());
            at += char_count(point);
            key.push(if self.ignore_case {
                to_lower_case(point)
            } else {
                point
            });
        }
        self.stems.get(&key).map(Vec::as_slice)
    }
}

/// `StemmerOverrideFilter`.
pub(crate) struct StemmerOverrideFilter {
    input: Box<dyn TokenStream>,
    map: Arc<StemmerOverrideMap>,
}

impl TokenStream for StemmerOverrideFilter {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        if !self.input.increment_token(attributes)? {
            return Ok(false);
        }
        if !attributes.keyword
            && let Some(stem) = self.map.get(&attributes.term)
        {
            let stem = stem.to_vec();
            *attributes.term = stem;
            attributes.keyword = true;
        }
        Ok(true)
    }

    delegate_to_input!();
}

/// `StemmerOverrideFilterFactory`.
pub(crate) struct StemmerOverrideFilterFactory {
    dictionary_files: Option<String>,
    ignore_case: bool,
    map: Option<Arc<StemmerOverrideMap>>,
}

impl StemmerOverrideFilterFactory {
    pub(crate) fn construct(
        arguments: &mut Arguments,
        _version: super::super::version::Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        let dictionary_files = arguments.get("dictionary");
        let ignore_case = arguments.get_boolean("ignoreCase", false);
        arguments.ensure_consumed()?;
        Ok(Box::new(Self {
            dictionary_files,
            ignore_case,
            map: None,
        }))
    }
}

impl TokenFilterFactory for StemmerOverrideFilterFactory {
    fn create(&self, input: Box<dyn TokenStream>) -> AnalysisResult<Box<dyn TokenStream>> {
        Ok(match &self.map {
            Some(map) if !map.stems.is_empty() => Box::new(StemmerOverrideFilter {
                input,
                map: Arc::clone(map),
            }),
            _ => input,
        })
    }

    fn inform(&mut self, loader: &ResourceLoader<'_>) -> AnalysisResult<()> {
        let Some(dictionary_files) = &self.dictionary_files else {
            return Ok(());
        };
        let files = split_file_names(dictionary_files);
        if files.is_empty() {
            return Ok(());
        }
        let mut map = StemmerOverrideMap {
            stems: HashMap::new(),
            ignore_case: self.ignore_case,
        };
        for file in files {
            for line in get_lines(loader, trim_str(&file))? {
                let Some(tab) = line.iter().position(|&unit| unit == u16::from(b'\t')) else {
                    return Err(JavaException::array_index_out_of_bounds(
                        "Index 1 out of bounds for length 1",
                    )
                    .into());
                };
                map.add(&line[..tab], &line[tab + 1..]);
            }
        }
        self.map = Some(Arc::new(map));
        Ok(())
    }

    fn is_resource_loader_aware(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::StemmerOverrideMap;

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    #[test]
    fn the_first_mapping_of_a_key_wins() {
        let mut map = StemmerOverrideMap::default();
        map.add(&units("fiets"), &units("one"));
        map.add(&units("fiets"), &units("two"));
        assert_eq!(map.get(&units("fiets")), Some(&units("one")[..]));
        assert_eq!(map.get(&units("Fiets")), None);
    }

    #[test]
    fn ignore_case_lower_cases_keys_and_terms_per_code_point() {
        let mut map = StemmerOverrideMap {
            ignore_case: true,
            ..StemmerOverrideMap::default()
        };
        map.add(&units("FIETS"), &units("Fiets"));
        assert_eq!(map.get(&units("fiEts")), Some(&units("Fiets")[..]));
    }

    #[test]
    fn unpaired_surrogates_become_replacement_characters() {
        let mut map = StemmerOverrideMap::default();
        map.add(&[0xd800], &[0xdc00]);
        assert_eq!(map.get(&[0xd800]), None);
        assert_eq!(map.get(&[0xfffd]), Some(&[0xfffd_u16][..]));
    }
}
