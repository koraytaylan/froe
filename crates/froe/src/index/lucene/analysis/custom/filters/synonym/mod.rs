//! `analysis/synonym`: `SynonymFilterFactory`, which delegates to
//! `FSTSynonymFilterFactory` from `LUCENE_34` on and to
//! `SlowSynonymFilterFactory` before.

mod filter;
mod map;
mod parsers;
mod slow;

use std::sync::Arc;

use super::super::arguments::Arguments;
use super::super::error::{AnalysisError, AnalysisResult, JavaException};
use super::super::factory::{TokenFilterFactory, TokenizerFactory};
use super::super::java::trim_str;
use super::super::registry::TOKENIZERS;
use super::super::resources::{MalformedInput, ResourceLoader, decode_utf8};
use super::super::stream::TokenStream;
use super::super::version::Version;
use super::super::word_lists::{get_lines, split_file_names};
use filter::SynonymFilter;
use map::{RuleAnalyzer, SynonymMap, SynonymMapBuilder};
use parsers::{Format, Parser};
use slow::{SlowSynonymFilter, SlowSynonymMap};

/// `SynonymFilterFactory`: the delegate its version selects.
pub(crate) struct SynonymFilterFactory;

impl SynonymFilterFactory {
    /// The factory's `(Map<String,String>)` constructor.
    pub(crate) fn construct(
        arguments: &mut Arguments,
        version: Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        if version.on_or_after(Version::Lucene34) {
            return Ok(Box::new(FstSynonymFilterFactory::new(arguments, version)?));
        }
        // `args.containsKey("format")`, without consuming it.
        if let Some(format) = arguments.get("format") {
            arguments.put("format", &format);
            if format != "solr" {
                return Err(JavaException::illegal_argument(
                    "You must specify luceneMatchVersion >= 3.4 to use alternate synonyms formats",
                ));
            }
        }
        Ok(Box::new(SlowSynonymFilterFactory::new(arguments, version)?))
    }
}

/// The `tokenizerFactory` argument and the arguments it is built with:
/// `luceneMatchVersion`, then every argument the synonym factory left,
/// a `tokenizerFactory.` prefix stripped.
fn tokenizer_arguments(arguments: &mut Arguments, version: Version) -> Option<(String, Arguments)> {
    let name = arguments.get("tokenizerFactory")?;
    let mut tokenizer_arguments = Arguments::default();
    tokenizer_arguments.put(
        super::super::definition::LUCENE_MATCH_VERSION,
        version.name(),
    );
    for (key, value) in arguments.take_all() {
        let key = key.strip_prefix("tokenizerFactory.").unwrap_or(&key);
        tokenizer_arguments.put(key, &value);
    }
    Some((name, tokenizer_arguments))
}

/// `loadTokenizerFactory`: the SPI lookup (whose exception passes), then
/// the constructor and `inform`, whose exceptions arrive as a
/// `RuntimeException` over the exception reflection or `inform` threw.
fn load_tokenizer_factory(
    loader: &ResourceLoader<'_>,
    name: &str,
    arguments: &Arguments,
) -> AnalysisResult<Box<dyn TokenizerFactory>> {
    let entry = TOKENIZERS.lookup(name)?;
    let Some(construct) = entry.construct else {
        return Err(AnalysisError::Unsupported(format!(
            "the {} factory, which is not ported",
            entry.class_name
        )));
    };
    let reflected = |cause: JavaException| {
        let invocation =
            JavaException::without_message("java.lang.reflect.InvocationTargetException")
                .caused_by(cause);
        runtime_over(invocation)
    };
    let mut arguments = arguments.clone();
    let version =
        super::super::version_argument(&mut arguments, entry.class_name).map_err(reflected)?;
    let mut factory = construct(&mut arguments, version).map_err(|cause| {
        cause
            .into_refusal()
            .unwrap_or_else(|cause| reflected(cause).into())
    })?;
    if factory.is_resource_loader_aware() {
        match factory.inform(loader) {
            Err(AnalysisError::Java(cause)) => return Err(runtime_over(cause).into()),
            other => other?,
        }
    }
    Ok(factory)
}

/// `new RuntimeException(cause)`, whose message is `cause.toString()`.
fn runtime_over(cause: JavaException) -> JavaException {
    JavaException::with_units("java.lang.RuntimeException", &cause.link_units()).caused_by(cause)
}

/// `FSTSynonymFilterFactory`.
struct FstSynonymFilterFactory {
    ignore_case: bool,
    synonyms: String,
    format: Option<String>,
    expand: bool,
    tokenizer: Option<(String, Arguments)>,
    map: Option<Arc<SynonymMap>>,
}

impl FstSynonymFilterFactory {
    /// The Java constructor.
    fn new(arguments: &mut Arguments, version: Version) -> Result<Self, JavaException> {
        let ignore_case = arguments.get_boolean("ignoreCase", false);
        let synonyms = arguments.require("synonyms")?;
        let format = arguments.get("format");
        let expand = arguments.get_boolean("expand", true);
        let tokenizer = tokenizer_arguments(arguments, version);
        arguments.ensure_consumed()?;
        Ok(Self {
            ignore_case,
            synonyms,
            format,
            expand,
            tokenizer,
            map: None,
        })
    }

    /// `loader.findClass(formatClass, SynonymMap.Parser.class)` and the
    /// parser's `(boolean, boolean, Analyzer)` constructor, whose
    /// exception arrives as `new RuntimeException(e)`.
    fn parser_format(&self) -> AnalysisResult<Format> {
        let class_name = match self.format.as_deref() {
            None | Some("solr") => SOLR_PARSER,
            Some("wordnet") => WORDNET_PARSER,
            Some(other) => other,
        };
        let class = super::super::osgi::find_class(class_name, |class| {
            class.in_oak_lucene() && PARSERS.contains(&class.name.as_str())
        })?;
        match class.name.as_str() {
            SOLR_PARSER => Ok(Format::Solr),
            WORDNET_PARSER => Ok(Format::Wordnet),
            _ => Err(runtime_over(JavaException::new(
                "java.lang.NoSuchMethodException",
                format!(
                    "{}.<init>(boolean,boolean,org.apache.lucene.analysis.Analyzer)",
                    class.name
                ),
            ))
            .into()),
        }
    }
}

/// `SolrSynonymParser`'s binary name.
const SOLR_PARSER: &str = "org.apache.lucene.analysis.synonym.SolrSynonymParser";
/// `WordnetSynonymParser`'s binary name.
const WORDNET_PARSER: &str = "org.apache.lucene.analysis.synonym.WordnetSynonymParser";
/// The bundle's classes that extend `SynonymMap.Parser`, itself included.
const PARSERS: [&str; 3] = [
    SOLR_PARSER,
    WORDNET_PARSER,
    "org.apache.lucene.analysis.synonym.SynonymMap$Parser",
];

impl TokenFilterFactory for FstSynonymFilterFactory {
    fn create(&self, input: Box<dyn TokenStream>) -> AnalysisResult<Box<dyn TokenStream>> {
        match &self.map {
            Some(map) => Ok(Box::new(SynonymFilter::new(
                input,
                Arc::clone(map),
                self.ignore_case,
            ))),
            None => Ok(input),
        }
    }

    fn inform(&mut self, loader: &ResourceLoader<'_>) -> AnalysisResult<()> {
        let tokenizer = match &self.tokenizer {
            Some((name, arguments)) => Some(load_tokenizer_factory(loader, name, arguments)?),
            None => None,
        };
        let format = self.parser_format()?;
        let mut parser = Parser {
            builder: SynonymMapBuilder::new(true),
            analyzer: RuleAnalyzer::new(tokenizer, self.ignore_case),
            expand: self.expand,
        };
        for file in split_file_names(&self.synonyms) {
            let bytes = loader.open_resource(&file)?;
            let text = decode_utf8(&bytes, MalformedInput::Report)?;
            parser.parse(format, &text).map_err(|error| match error {
                AnalysisError::Java(exception)
                    if exception.class_name == "java.text.ParseException" =>
                {
                    JavaException::io("Error parsing synonyms file:")
                        .caused_by(exception)
                        .into()
                }
                other => other,
            })?;
        }
        self.map = parser.builder.build().map(Arc::new);
        Ok(())
    }

    fn is_resource_loader_aware(&self) -> bool {
        true
    }
}

/// `SlowSynonymFilterFactory`.
struct SlowSynonymFilterFactory {
    synonyms: String,
    ignore_case: bool,
    expand: bool,
    tokenizer: Option<(String, Arguments)>,
    map: Option<Arc<SlowSynonymMap>>,
}

impl SlowSynonymFilterFactory {
    /// The Java constructor.
    fn new(arguments: &mut Arguments, version: Version) -> Result<Self, JavaException> {
        let synonyms = arguments.require("synonyms")?;
        let ignore_case = arguments.get_boolean("ignoreCase", false);
        let expand = arguments.get_boolean("expand", true);
        let tokenizer = tokenizer_arguments(arguments, version);
        arguments.ensure_consumed()?;
        Ok(Self {
            synonyms,
            ignore_case,
            expand,
            tokenizer,
            map: None,
        })
    }
}

impl TokenFilterFactory for SlowSynonymFilterFactory {
    fn create(&self, input: Box<dyn TokenStream>) -> AnalysisResult<Box<dyn TokenStream>> {
        let map = self
            .map
            .clone()
            .unwrap_or_else(|| Arc::new(SlowSynonymMap::new(self.ignore_case)));
        Ok(Box::new(SlowSynonymFilter::new(input, map)))
    }

    fn inform(&mut self, loader: &ResourceLoader<'_>) -> AnalysisResult<()> {
        let tokenizer = match &self.tokenizer {
            Some((name, arguments)) => Some(load_tokenizer_factory(loader, name, arguments)?),
            None => None,
        };
        let mut rules = Vec::new();
        for file in split_file_names(&self.synonyms) {
            rules.extend(get_lines(loader, trim_str(&file))?);
        }
        let mut map = SlowSynonymMap::new(self.ignore_case);
        slow::parse_rules(&rules, &mut map, self.expand, tokenizer.as_deref())?;
        self.map = Some(Arc::new(map));
        Ok(())
    }

    fn is_resource_loader_aware(&self) -> bool {
        true
    }
}
