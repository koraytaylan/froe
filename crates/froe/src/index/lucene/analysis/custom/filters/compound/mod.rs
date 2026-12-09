//! `analysis.compound`: `DictionaryCompoundWordTokenFilterFactory` and
//! `HyphenationCompoundWordTokenFilterFactory` with the filters they build.

mod filter;
mod hyphenation;

use std::sync::Arc;

use super::super::arguments::Arguments;
use super::super::char_array_set::CharArraySet;
use super::super::error::{AnalysisResult, JavaException};
use super::super::factory::TokenFilterFactory;
use super::super::resources::ResourceLoader;
use super::super::stream::TokenStream;
use super::super::version::Version;
use super::super::word_lists::get_word_set;
use filter::{CompoundWordTokenFilter, Decomposition, Sizes};
use hyphenation::HyphenationTree;

/// `CompoundWordTokenFilterBase.DEFAULT_MIN_WORD_SIZE`.
const DEFAULT_MIN_WORD_SIZE: i32 = 5;
/// `CompoundWordTokenFilterBase.DEFAULT_MIN_SUBWORD_SIZE`.
const DEFAULT_MIN_SUBWORD_SIZE: i32 = 2;
/// `CompoundWordTokenFilterBase.DEFAULT_MAX_SUBWORD_SIZE`.
const DEFAULT_MAX_SUBWORD_SIZE: i32 = 15;

/// The three sizes and `onlyLongestMatch`, read in the factories' order.
fn read_sizes(arguments: &mut Arguments, only_longest_match: bool) -> Result<Sizes, JavaException> {
    Ok(Sizes {
        min_word_size: arguments.get_int("minWordSize", DEFAULT_MIN_WORD_SIZE)?,
        min_subword_size: arguments.get_int("minSubwordSize", DEFAULT_MIN_SUBWORD_SIZE)?,
        max_subword_size: arguments.get_int("maxSubwordSize", DEFAULT_MAX_SUBWORD_SIZE)?,
        only_longest_match: arguments.get_boolean("onlyLongestMatch", only_longest_match),
    })
}

/// `DictionaryCompoundWordTokenFilterFactory`.
pub(crate) struct DictionaryCompoundWordTokenFilterFactory {
    version: Version,
    dictionary_files: String,
    sizes: Sizes,
    dictionary: Option<Arc<CharArraySet>>,
}

impl DictionaryCompoundWordTokenFilterFactory {
    /// The constructor: `dictionary` required, `onlyLongestMatch` on by
    /// default.
    pub(crate) fn construct(
        arguments: &mut Arguments,
        version: Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        let dictionary_files = arguments.require("dictionary")?;
        let sizes = read_sizes(arguments, true)?;
        arguments.ensure_consumed()?;
        Ok(Box::new(Self {
            version,
            dictionary_files,
            sizes,
            dictionary: None,
        }))
    }
}

impl TokenFilterFactory for DictionaryCompoundWordTokenFilterFactory {
    /// The input unchanged when the dictionary names no file.
    fn create(&self, input: Box<dyn TokenStream>) -> AnalysisResult<Box<dyn TokenStream>> {
        let Some(dictionary) = &self.dictionary else {
            return Ok(input);
        };
        let decomposition = Decomposition::Dictionary(Arc::clone(dictionary));
        Ok(Box::new(CompoundWordTokenFilter::new(
            input,
            self.version,
            self.sizes,
            decomposition,
        )?))
    }

    fn inform(&mut self, loader: &ResourceLoader<'_>) -> AnalysisResult<()> {
        self.dictionary =
            get_word_set(loader, self.version, &self.dictionary_files, false)?.map(Arc::new);
        Ok(())
    }

    fn is_resource_loader_aware(&self) -> bool {
        true
    }
}

/// `HyphenationCompoundWordTokenFilterFactory`.
pub(crate) struct HyphenationCompoundWordTokenFilterFactory {
    version: Version,
    dictionary_files: Option<String>,
    hyphenator_file: String,
    encoding: Option<String>,
    sizes: Sizes,
    dictionary: Option<Arc<CharArraySet>>,
    hyphenator: Option<Arc<HyphenationTree>>,
}

impl HyphenationCompoundWordTokenFilterFactory {
    /// The constructor: `hyphenator` required, `dictionary` and `encoding`
    /// optional, `onlyLongestMatch` off by default.
    pub(crate) fn construct(
        arguments: &mut Arguments,
        version: Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        let dictionary_files = arguments.get("dictionary");
        let encoding = arguments.get("encoding");
        let hyphenator_file = arguments.require("hyphenator")?;
        let sizes = read_sizes(arguments, false)?;
        arguments.ensure_consumed()?;
        Ok(Box::new(Self {
            version,
            dictionary_files,
            hyphenator_file,
            encoding,
            sizes,
            dictionary: None,
            hyphenator: None,
        }))
    }
}

impl TokenFilterFactory for HyphenationCompoundWordTokenFilterFactory {
    fn create(&self, input: Box<dyn TokenStream>) -> AnalysisResult<Box<dyn TokenStream>> {
        let Some(hyphenator) = &self.hyphenator else {
            return Err(JavaException::null_pointer().into());
        };
        let decomposition =
            Decomposition::Hyphenation(Arc::clone(hyphenator), self.dictionary.clone());
        Ok(Box::new(CompoundWordTokenFilter::new(
            input,
            self.version,
            self.sizes,
            decomposition,
        )?))
    }

    /// The dictionary first, then the grammar from the resource stream,
    /// its name the system identifier.
    fn inform(&mut self, loader: &ResourceLoader<'_>) -> AnalysisResult<()> {
        if let Some(files) = &self.dictionary_files {
            self.dictionary = get_word_set(loader, self.version, files, false)?.map(Arc::new);
        }
        let bytes = loader.open_resource(&self.hyphenator_file)?;
        let tree = hyphenation::load(&bytes, self.encoding.as_deref(), &self.hyphenator_file)?;
        self.hyphenator = Some(Arc::new(tree));
        Ok(())
    }

    fn is_resource_loader_aware(&self) -> bool {
        true
    }
}
