//! `WordDelimiterFilterFactory` and the filter it builds, every option of
//! Lucene 4.7.2's: the nine flags, protected words and a character type
//! table read from `types` files.

mod filter;
mod iterator;
mod types;

use std::sync::Arc;

use super::super::arguments::Arguments;
use super::super::char_array_set::CharArraySet;
use super::super::error::{AnalysisResult, JavaException};
use super::super::factory::TokenFilterFactory;
use super::super::resources::ResourceLoader;
use super::super::stream::TokenStream;
use super::super::version::Version;
use super::super::word_lists::{get_lines, get_word_set, split_file_names};
pub(crate) use filter::WordDelimiterFilter;
use filter::{
    CATENATE_ALL, CATENATE_NUMBERS, CATENATE_WORDS, GENERATE_NUMBER_PARTS, GENERATE_WORD_PARTS,
    PRESERVE_ORIGINAL, SPLIT_ON_CASE_CHANGE, SPLIT_ON_NUMERICS, STEM_ENGLISH_POSSESSIVE,
};
use iterator::DEFAULT_WORD_DELIMITER_TABLE;

/// The flag arguments in the order the constructor reads them, with their
/// defaults.
const FLAG_ARGUMENTS: [(&str, i32, i32); 9] = [
    ("generateWordParts", 1, GENERATE_WORD_PARTS),
    ("generateNumberParts", 1, GENERATE_NUMBER_PARTS),
    ("catenateWords", 0, CATENATE_WORDS),
    ("catenateNumbers", 0, CATENATE_NUMBERS),
    ("catenateAll", 0, CATENATE_ALL),
    ("splitOnCaseChange", 1, SPLIT_ON_CASE_CHANGE),
    ("splitOnNumerics", 1, SPLIT_ON_NUMERICS),
    ("preserveOriginal", 0, PRESERVE_ORIGINAL),
    ("stemEnglishPossessive", 1, STEM_ENGLISH_POSSESSIVE),
];

/// `WordDelimiterFilterFactory`.
pub(crate) struct WordDelimiterFilterFactory {
    version: Version,
    word_files: Option<String>,
    types: Option<String>,
    flags: i32,
    type_table: Option<Arc<Vec<u8>>>,
    protected_words: Option<Arc<CharArraySet>>,
}

impl WordDelimiterFilterFactory {
    /// The constructor: each flag an integer, non-zero meaning on.
    pub(crate) fn construct(
        arguments: &mut Arguments,
        version: Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        let mut flags = 0;
        for (name, default, flag) in FLAG_ARGUMENTS {
            if arguments.get_int(name, default)? != 0 {
                flags |= flag;
            }
        }
        let word_files = arguments.get("protected");
        let types = arguments.get("types");
        arguments.ensure_consumed()?;
        Ok(Box::new(Self {
            version,
            word_files,
            types,
            flags,
            type_table: None,
            protected_words: None,
        }))
    }
}

impl TokenFilterFactory for WordDelimiterFilterFactory {
    fn create(&self, input: Box<dyn TokenStream>) -> AnalysisResult<Box<dyn TokenStream>> {
        let table = self
            .type_table
            .clone()
            .unwrap_or_else(|| Arc::clone(&DEFAULT_WORD_DELIMITER_TABLE));
        Ok(Box::new(WordDelimiterFilter::new(
            input,
            table,
            self.flags,
            self.protected_words.clone(),
        )))
    }

    fn inform(&mut self, loader: &ResourceLoader<'_>) -> AnalysisResult<()> {
        if let Some(files) = &self.word_files {
            self.protected_words = get_word_set(loader, self.version, files, false)?.map(Arc::new);
        }
        if let Some(types) = &self.types {
            let mut rules = Vec::new();
            for file in split_file_names(types) {
                rules.extend(get_lines(loader, super::super::java::trim_str(&file))?);
            }
            self.type_table = Some(Arc::new(types::parse_types(&rules)?));
        }
        Ok(())
    }

    fn is_resource_loader_aware(&self) -> bool {
        true
    }
}
