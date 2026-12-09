//! `analysis/core`'s filters: lower case, stop words and token types.

use std::collections::HashSet;
use std::sync::Arc;

use super::super::arguments::{Arguments, equals_ignore_case};
use super::super::char_array_set::{CharArraySet, lower_case_in_place};
use super::super::error::{AnalysisResult, JavaException};
use super::super::factory::TokenFilterFactory;
use super::super::resources::ResourceLoader;
use super::super::stream::{Attributes, TokenStream, delegate_to_input};
use super::super::version::Version;
use super::super::word_lists::{
    self, ENGLISH_STOP_WORDS, get_lines, get_snowball_word_set, get_word_set, split_file_names,
};
use super::filtering::{Accept, FilteringTokenFilter};

/// `LowerCaseFilter`: `CharacterUtils.toLowerCase` over the term.
pub(crate) struct LowerCaseFilter {
    input: Box<dyn TokenStream>,
    per_unit: bool,
}

impl LowerCaseFilter {
    pub(crate) fn new(input: Box<dyn TokenStream>, version: Version) -> Self {
        Self {
            input,
            per_unit: !version.on_or_after(Version::Lucene31),
        }
    }
}

impl TokenStream for LowerCaseFilter {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        if !self.input.increment_token(attributes)? {
            return Ok(false);
        }
        lower_case_in_place(&mut attributes.term, self.per_unit);
        Ok(true)
    }

    delegate_to_input!();
}

/// `LowerCaseFilterFactory`.
pub(crate) struct LowerCaseFilterFactory {
    version: Version,
}

impl LowerCaseFilterFactory {
    pub(crate) fn construct(
        arguments: &mut Arguments,
        version: Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        arguments.ensure_consumed()?;
        Ok(Box::new(Self { version }))
    }
}

impl TokenFilterFactory for LowerCaseFilterFactory {
    fn create(&self, input: Box<dyn TokenStream>) -> AnalysisResult<Box<dyn TokenStream>> {
        Ok(Box::new(LowerCaseFilter::new(input, self.version)))
    }
}

/// `StopFilter`'s rule: keep what the set does not contain. A `null` set
/// (a `words` argument naming no file) throws on the first token.
pub(crate) struct StopWords(pub(crate) Option<Arc<CharArraySet>>);

impl Accept for StopWords {
    fn accept(&mut self, attributes: &Attributes) -> AnalysisResult<bool> {
        match &self.0 {
            Some(words) => Ok(!words.contains(&attributes.term)),
            None => Err(JavaException::null_pointer().into()),
        }
    }
}

/// `StopFilter`.
pub(crate) fn stop_filter(
    input: Box<dyn TokenStream>,
    words: Option<Arc<CharArraySet>>,
) -> FilteringTokenFilter<StopWords> {
    FilteringTokenFilter::new(input, StopWords(words))
}

/// `StopFilterFactory`.
pub(crate) struct StopFilterFactory {
    version: Version,
    files: Option<String>,
    format: Option<String>,
    ignore_case: bool,
    enable_position_increments: bool,
    words: Option<Arc<CharArraySet>>,
}

/// `StopFilterFactory.FORMAT_WORDSET`.
const FORMAT_WORDSET: &str = "wordset";
/// `StopFilterFactory.FORMAT_SNOWBALL`.
const FORMAT_SNOWBALL: &str = "snowball";

impl StopFilterFactory {
    pub(crate) fn construct(
        arguments: &mut Arguments,
        version: Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        let files = arguments.get("words");
        let format = arguments
            .get("format")
            .or_else(|| files.as_ref().map(|_| FORMAT_WORDSET.to_owned()));
        let ignore_case = arguments.get_boolean("ignoreCase", false);
        let enable_position_increments = arguments.get_boolean("enablePositionIncrements", true);
        arguments.ensure_consumed()?;
        Ok(Box::new(Self {
            version,
            files,
            format,
            ignore_case,
            enable_position_increments,
            words: None,
        }))
    }
}

impl TokenFilterFactory for StopFilterFactory {
    fn create(&self, input: Box<dyn TokenStream>) -> AnalysisResult<Box<dyn TokenStream>> {
        let words = self.words.clone();
        Ok(Box::new(
            stop_filter(input, words)
                .with_position_increments(self.version, self.enable_position_increments)?,
        ))
    }

    fn inform(&mut self, loader: &ResourceLoader<'_>) -> AnalysisResult<()> {
        let words = match (&self.files, &self.format) {
            (Some(files), Some(format)) if equals_ignore_case(FORMAT_WORDSET, format) => {
                get_word_set(loader, self.version, files, self.ignore_case)?
            }
            (Some(files), Some(format)) if equals_ignore_case(FORMAT_SNOWBALL, format) => {
                get_snowball_word_set(loader, self.version, files, self.ignore_case)?
            }
            (Some(_), format) => {
                return Err(word_lists::unknown_format(format.as_deref().unwrap_or("null")).into());
            }
            (None, Some(format)) => {
                return Err(JavaException::illegal_argument(format!(
                    "'format' can not be specified w/o an explicit 'words' file: {format}"
                ))
                .into());
            }
            (None, None) => Some(word_lists::set_of(
                self.version,
                &ENGLISH_STOP_WORDS,
                self.ignore_case,
            )),
        };
        self.words = words.map(Arc::new);
        Ok(())
    }

    fn is_resource_loader_aware(&self) -> bool {
        true
    }
}

/// `TypeTokenFilter`'s rule. A `null` type set — `types` naming no file —
/// throws on the first token.
pub(crate) struct StopTypes {
    types: Option<Arc<HashSet<String>>>,
    use_white_list: bool,
}

impl Accept for StopTypes {
    fn accept(&mut self, attributes: &Attributes) -> AnalysisResult<bool> {
        let Some(types) = &self.types else {
            return Err(JavaException::null_pointer().into());
        };
        Ok(self.use_white_list == types.contains(&attributes.token_type))
    }
}

/// `TypeTokenFilterFactory`.
pub(crate) struct TypeTokenFilterFactory {
    version: Version,
    files: String,
    enable_position_increments: bool,
    use_white_list: bool,
    types: Option<Arc<HashSet<String>>>,
}

impl TypeTokenFilterFactory {
    pub(crate) fn construct(
        arguments: &mut Arguments,
        version: Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        let files = arguments.require("types")?;
        let enable_position_increments = arguments.get_boolean("enablePositionIncrements", true);
        let use_white_list = arguments.get_boolean("useWhitelist", false);
        arguments.ensure_consumed()?;
        Ok(Box::new(Self {
            version,
            files,
            enable_position_increments,
            use_white_list,
            types: None,
        }))
    }
}

impl TokenFilterFactory for TypeTokenFilterFactory {
    fn create(&self, input: Box<dyn TokenStream>) -> AnalysisResult<Box<dyn TokenStream>> {
        let rule = StopTypes {
            types: self.types.clone(),
            use_white_list: self.use_white_list,
        };
        Ok(Box::new(
            FilteringTokenFilter::new(input, rule)
                .with_position_increments(self.version, self.enable_position_increments)?,
        ))
    }

    fn inform(&mut self, loader: &ResourceLoader<'_>) -> AnalysisResult<()> {
        let files = split_file_names(&self.files);
        if files.is_empty() {
            return Ok(());
        }
        let mut types = HashSet::new();
        for file in files {
            for line in get_lines(loader, super::super::java::trim_str(&file))? {
                types.insert(String::from_utf16_lossy(&line));
            }
        }
        self.types = Some(Arc::new(types));
        Ok(())
    }

    fn is_resource_loader_aware(&self) -> bool {
        true
    }
}
