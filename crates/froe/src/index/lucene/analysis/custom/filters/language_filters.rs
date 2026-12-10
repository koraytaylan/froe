//! The stemmers and language normalizers of the bundle's SPI, built by
//! `language::build` and run inside the pull chain.
//!
//! `language::build` is `forName(name, args)` and `inform(loader)` in one,
//! and its filters transform whole streams. Lucene splits the two phases,
//! and where a failure surfaces decides how Oak reports it (a constructor's
//! exception arrives wrapped by the SPI loader, an `IOException` from
//! `inform` wrapped by Oak's `init`), so this module keeps Lucene's split:
//!
//! * the constructor reads the factory's arguments in the Java factory's
//!   order through [`Arguments`], so a leftover is refused in `HashMap`
//!   order and a bad integer with `Integer.parseInt`'s exception, and
//!   hands what it read to `language::build`;
//! * `inform` (`SnowballPorterFilterFactory` and
//!   `HunspellStemFilterFactory`, the two of these that are
//!   `ResourceLoaderAware`) resolves the stemmer class through the bundle's
//!   class loader and reads the resources through Oak's loader first, so
//!   their failures are the exact exceptions; it then builds the language
//!   filter over the bytes it read;
//! * `create` builds a fresh language filter per component set, because
//!   Java's `create` makes a new filter whose state (Snowball's fields,
//!   Hunspell's term buffer) belongs to that component set.
//!
//! [`LanguageTokenFilter`] runs a language filter one input token at a
//! time: every filter of these 39 maps one token to one or more tokens
//! without looking ahead, so feeding it a one-token stream per pull is
//! what Lucene's `incrementToken` does.

use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};

use super::super::arguments::Arguments;
use super::super::error::{AnalysisError, AnalysisResult, JavaException};
use super::super::factory::TokenFilterFactory;
use super::super::resources::ResourceLoader;
use super::super::stream::{Attributes, TokenStream, delegate_to_input_except_reset};
use super::super::version::Version;
use super::super::word_lists::get_word_set;
use crate::index::lucene::analysis::language::{
    self, BuildError, FactoryArguments, LanguageFilter, Term, TermStream,
};

/// The registry entry's constructor for the language factory `$name`.
macro_rules! language_constructor {
    ($name:literal) => {{
        fn construct(
            arguments: &mut $crate::index::lucene::analysis::custom::arguments::Arguments,
            version: $crate::index::lucene::analysis::custom::version::Version,
        ) -> Result<
            Box<dyn $crate::index::lucene::analysis::custom::factory::TokenFilterFactory>,
            $crate::index::lucene::analysis::custom::error::JavaException,
        > {
            language_filters::LanguageFilterFactory::construct($name, arguments, version)
        }
        construct
    }};
}

pub(crate) use language_constructor;

/// The `ResourceLoaderAware` factories among these, and how `inform`
/// reads their resources.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Informed {
    /// No resources: built whole by the constructor.
    No,
    /// `SnowballPorterFilterFactory`: the stemmer class, then `protected`.
    Snowball,
    /// `HunspellStemFilterFactory`: the dictionaries, then the affix file.
    Hunspell,
}

/// A language token filter factory, constructed as its Java class is.
pub(crate) struct LanguageFilterFactory {
    /// The SPI name `language::build` answers to.
    name: &'static str,
    /// What the constructor read, as `language::build` takes it.
    arguments: BTreeMap<String, String>,
    /// Whether and how `inform` reads resources.
    informed: Informed,
    /// The match version, for `getWordSet`.
    version: Version,
    /// Every resource `inform` opened, by name.
    resources: BTreeMap<String, Vec<u8>>,
}

impl LanguageFilterFactory {
    /// The Java factory's `(Map<String,String>)` constructor.
    pub(crate) fn construct(
        name: &'static str,
        arguments: &mut Arguments,
        version: Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        let mut read = BTreeMap::new();
        read.insert("luceneMatchVersion".to_owned(), version.name().to_owned());
        let informed = read_arguments(name, arguments, &mut read)?;
        let factory = Self {
            name,
            arguments: read,
            informed,
            version,
            resources: BTreeMap::new(),
        };
        if informed == Informed::No {
            // The constructor's own checks (`invalid variant: …`) come
            // before the refusal of leftovers, as in Java.
            factory
                .build(&factory.resources)
                .map_err(|error| constructor_refusal(name, error))?;
        }
        arguments.ensure_consumed()?;
        Ok(Box::new(factory))
    }

    /// `language::build` over the resources `inform` read.
    fn build(
        &self,
        resources: &BTreeMap<String, Vec<u8>>,
    ) -> Result<Box<dyn LanguageFilter>, BuildError> {
        language::build(self.name, self.arguments(), &ReadResources(resources))
    }

    /// What the constructor read, as `language::build` takes it.
    ///
    /// # Panics
    ///
    /// Never: the only argument `FactoryArguments::new` parses is
    /// `luceneMatchVersion`, which the constructor wrote as a
    /// [`Version`]'s own name.
    fn arguments(&self) -> FactoryArguments {
        FactoryArguments::new(self.arguments.clone())
            .expect("luceneMatchVersion is a Version's own name")
    }

    /// `SnowballPorterFilterFactory.inform`: the stemmer class through the
    /// bundle's class loader, then the `protected` word files.
    fn inform_snowball(&mut self, loader: &ResourceLoader<'_>) -> AnalysisResult<()> {
        let language = self.arguments.get("language").cloned().unwrap_or_default();
        let class_name = format!("org.tartarus.snowball.ext.{language}Stemmer");
        super::super::osgi::find_class(
            &class_name,
            super::super::osgi::LoadedClass::in_oak_lucene,
        )?;
        if let Some(files) = self.arguments.get("protected") {
            get_word_set(loader, self.version, files, false)?;
        }
        self.read_through(loader)
    }

    /// Builds the filter once with Oak's loader, keeping every resource it
    /// opened; a resource that fails to open fails as Oak's loader fails.
    ///
    /// # Panics
    ///
    /// Never: a resource is missing only after the loader failed to open
    /// it, which the recording loader keeps; and the `Snowball` and
    /// `Hunspell` builds answer no configuration error here, because the
    /// constructor read and checked every argument they take, `inform`
    /// found the stemmer class first and every class the bundle holds
    /// under `org.tartarus.snowball.ext` is a ported program
    /// (`every_snowball_class_of_the_bundle_is_a_ported_program`).
    fn read_through(&mut self, loader: &ResourceLoader<'_>) -> AnalysisResult<()> {
        let recording = RecordingLoader {
            loader,
            opened: RefCell::new(BTreeMap::new()),
            failure: RefCell::new(None),
        };
        let built = language::build(self.name, self.arguments(), &recording);
        match built {
            Ok(_) => {
                self.resources = recording.opened.into_inner();
                Ok(())
            }
            Err(BuildError::MissingResource { name }) => Err(recording
                .failure
                .into_inner()
                .unwrap_or_else(|| panic!("the loader's failure to open {name} is recorded"))),
            Err(BuildError::Java(exception)) => Err(exception.into()),
            Err(BuildError::Undecidable { reason }) => Err(undecidable(self.name, &reason)),
            Err(other) => panic!("the {} factory's inform answered {other}", self.name),
        }
    }
}

impl TokenFilterFactory for LanguageFilterFactory {
    /// The filter over the resources `inform` read: the build the
    /// constructor (or `inform`) already ran, which cannot fail again.
    fn create(&self, input: Box<dyn TokenStream>) -> AnalysisResult<Box<dyn TokenStream>> {
        let filter = self
            .build(&self.resources)
            .unwrap_or_else(|error| panic!("the {} factory built before: {error}", self.name));
        Ok(Box::new(LanguageTokenFilter::new(input, filter)))
    }

    fn inform(&mut self, loader: &ResourceLoader<'_>) -> AnalysisResult<()> {
        match self.informed {
            Informed::No => Ok(()),
            Informed::Snowball => self.inform_snowball(loader),
            Informed::Hunspell => self.read_through(loader),
        }
    }

    fn is_resource_loader_aware(&self) -> bool {
        self.informed != Informed::No
    }
}

/// The arguments each Java constructor reads, in its order, moved from
/// `arguments` into `read`; what is left is refused by the caller.
fn read_arguments(
    name: &str,
    arguments: &mut Arguments,
    read: &mut BTreeMap<String, String>,
) -> Result<Informed, JavaException> {
    let mut forward = |key: &str, value: Option<String>| {
        if let Some(value) = value {
            read.insert(key.to_owned(), value);
        }
    };
    match name {
        "indonesianstem" => forward("stemDerivational", arguments.get("stemDerivational")),
        "norwegianlightstem" | "norwegianminimalstem" => {
            forward("variant", arguments.get("variant"));
        }
        "snowballporter" => {
            forward("language", Some(arguments.get_or("language", "English")));
            forward("protected", arguments.get("protected"));
            return Ok(Informed::Snowball);
        }
        "hunspellstem" => {
            forward("dictionary", Some(arguments.require("dictionary")?));
            forward("affix", arguments.get("affix"));
            forward("ignoreCase", arguments.get("ignoreCase"));
            forward("strictAffixParsing", arguments.get("strictAffixParsing"));
            // `getInt` is `Integer.parseInt`, which takes any Unicode
            // decimal digits: forward the value it parsed.
            let cap = arguments.get_int("recursionCap", 2)?;
            forward("recursionCap", Some(cap.to_string()));
            return Ok(Informed::Hunspell);
        }
        _ => {}
    }
    Ok(Informed::No)
}

/// A constructor-time failure of `language::build`: the constructors'
/// checks throw `IllegalArgumentException` with the message it carries.
///
/// # Panics
///
/// Never: a factory built whole by its constructor is one `language`
/// answers to (`every_language_factory_is_registered_with_a_constructor`),
/// opens no resource and compiles no affix condition — only `inform`
/// reads resources, and only Hunspell's affixes are patterns.
fn constructor_refusal(name: &str, error: BuildError) -> JavaException {
    match error {
        BuildError::Configuration { message } => JavaException::illegal_argument(message),
        BuildError::Java(exception) => exception,
        other => panic!("the {name} factory's constructor answered {other}"),
    }
}

/// A decided refusal of `language::build` (`R-analysis-undecidable`):
/// Java's outcome depends on the consumer JVM's thread stack.
fn undecidable(name: &str, reason: &str) -> AnalysisError {
    AnalysisError::Unsupported(format!(
        "the {name} factory's {reason}, which depends on the consumer JVM"
    ))
}

/// Oak's loader as `language::build` asks it, remembering what it read and
/// the first failure.
struct RecordingLoader<'loader, 'node> {
    loader: &'loader ResourceLoader<'node>,
    opened: RefCell<BTreeMap<String, Vec<u8>>>,
    failure: RefCell<Option<AnalysisError>>,
}

impl language::ResourceLoader for RecordingLoader<'_, '_> {
    fn open(&self, name: &str) -> Option<Vec<u8>> {
        match self.loader.open_resource(name) {
            Ok(bytes) => {
                self.opened
                    .borrow_mut()
                    .insert(name.to_owned(), bytes.clone());
                Some(bytes)
            }
            Err(error) => {
                self.failure.borrow_mut().get_or_insert(error);
                None
            }
        }
    }
}

/// The resources `inform` read, served again to `create`.
struct ReadResources<'resources>(&'resources BTreeMap<String, Vec<u8>>);

impl language::ResourceLoader for ReadResources<'_> {
    fn open(&self, name: &str) -> Option<Vec<u8>> {
        self.0.get(name).cloned()
    }
}

/// A language filter as a pull-model `TokenFilter`: each input token goes
/// through it as a one-token stream, and the tokens it makes come out one
/// per `incrementToken`.
pub(crate) struct LanguageTokenFilter {
    input: Box<dyn TokenStream>,
    filter: Box<dyn LanguageFilter>,
    pending: VecDeque<Term>,
    failure: Option<JavaException>,
}

impl LanguageTokenFilter {
    fn new(input: Box<dyn TokenStream>, filter: Box<dyn LanguageFilter>) -> Self {
        Self {
            input,
            filter,
            pending: VecDeque::new(),
            failure: None,
        }
    }
}

impl TokenStream for LanguageTokenFilter {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        loop {
            if let Some(term) = self.pending.pop_front() {
                write_term(term, attributes);
                return Ok(true);
            }
            if let Some(exception) = self.failure.take() {
                return Err(exception.into());
            }
            if !self.input.increment_token(attributes)? {
                return Ok(false);
            }
            let filtered = self.filter.filter(TermStream {
                terms: vec![read_term(attributes)],
                ..TermStream::default()
            });
            self.pending.extend(filtered.terms);
            self.failure = filtered
                .failure
                .map(|thrown| JavaException::new(&thrown.class, thrown.message));
        }
    }

    fn reset(&mut self) -> AnalysisResult<()> {
        self.pending.clear();
        self.failure = None;
        self.input.reset()
    }

    delegate_to_input_except_reset!();
}

/// The attributes as a language [`Term`].
fn read_term(attributes: &Attributes) -> Term {
    let non_negative = |value: i32| u32::try_from(value).unwrap_or(0);
    Term {
        term: attributes.term.to_vec(),
        position_increment: non_negative(attributes.position_increment),
        position_length: non_negative(attributes.position_length),
        start_offset: non_negative(attributes.start_offset),
        end_offset: non_negative(attributes.end_offset),
        token_type: attributes.token_type.clone(),
        keyword: attributes.keyword,
        flags: u32::from_ne_bytes(attributes.flags.to_ne_bytes()),
        payload: attributes.payload.clone(),
        stop: language::StreamEnd::default(),
    }
}

/// A language [`Term`] back into the attributes; the term buffer is only
/// rewritten when the text changed, as Lucene's filters only write then.
fn write_term(term: Term, attributes: &mut Attributes) {
    let bounded = |value: u32| i32::try_from(value).unwrap_or(i32::MAX);
    if *attributes.term != term.term {
        *attributes.term = term.term;
    }
    attributes.position_increment = bounded(term.position_increment);
    attributes.position_length = bounded(term.position_length);
    attributes.start_offset = bounded(term.start_offset);
    attributes.end_offset = bounded(term.end_offset);
    attributes.set_type(&term.token_type);
    attributes.keyword = term.keyword;
    attributes.flags = i32::from_ne_bytes(term.flags.to_ne_bytes());
    attributes.payload = term.payload;
}

#[cfg(test)]
mod tests {
    use super::super::super::chain::{AnalysisFailure, AnalyzedToken};
    use super::super::super::definition::{AnalyzerNode, PropertyValue, create_instance};
    use super::super::super::error::AnalysisError;
    use super::super::ENTRIES;
    use crate::index::lucene::analysis::language;

    /// Every `org.tartarus.snowball.ext.*Stemmer` the bundle holds — the
    /// classes `inform`'s `findClass` finds — builds as a Snowball filter,
    /// so `read_through` never meets the build's unknown-language answer.
    #[test]
    fn every_snowball_class_of_the_bundle_is_a_ported_program() {
        struct Nothing;
        impl language::ResourceLoader for Nothing {
            fn open(&self, _: &str) -> Option<Vec<u8>> {
                None
            }
        }
        let bundles = include_str!("../data/osgi/bundles.txt");
        let languages: Vec<&str> = bundles
            .lines()
            .skip_while(|line| *line != "@ org/tartarus/snowball/ext/")
            .skip(1)
            .take_while(|line| !line.starts_with('@') && !line.starts_with("source "))
            .map(|line| {
                line.strip_suffix("Stemmer.class")
                    .unwrap_or_else(|| panic!("{line} is a stemmer"))
            })
            .collect();
        assert_eq!(languages.len(), 23, "{languages:?}");
        for name in languages {
            let arguments = language::FactoryArguments::from_pairs(&[
                ("language", name),
                ("luceneMatchVersion", "LUCENE_47"),
            ])
            .expect("arguments");
            assert!(
                language::build("snowballporter", arguments, &Nothing).is_ok(),
                "{name}"
            );
        }
    }

    /// A Hunspell affix condition nested past the regular-expression
    /// port's bound is refused as depending on the consumer JVM's stack.
    #[test]
    fn an_affix_condition_past_the_bound_is_refused_as_undecidable() {
        let file = |text: String| AnalyzerNode {
            properties: Vec::new(),
            children: vec![(
                "jcr:content".to_owned(),
                AnalyzerNode {
                    properties: vec![(
                        "jcr:data".to_owned(),
                        PropertyValue::Binary(text.into_bytes()),
                    )],
                    children: Vec::new(),
                },
            )],
        };
        let condition = format!("{}a{}", "(".repeat(101), ")".repeat(101));
        let mut node = chain(
            "HunspellStem",
            &[
                ("name", "HunspellStem"),
                ("dictionary", "words.dic"),
                ("affix", "words.aff"),
            ],
        );
        let filter = &mut node.children[1].1.children[0].1;
        filter
            .children
            .push(("words.dic".to_owned(), file("1\nfoo/A\n".to_owned())));
        filter.children.push((
            "words.aff".to_owned(),
            file(format!("SET UTF-8\nSFX A Y 1\nSFX A 0 s {condition}\n")),
        ));
        match create_instance(&node) {
            Err(AnalysisError::Unsupported(reason)) => {
                assert!(reason.contains("thread stack"), "{reason}");
                assert!(reason.contains("consumer JVM"), "{reason}");
            }
            other => panic!("expected the stack refusal, got {:?}", other.map(|_| ())),
        }
    }

    /// A node with `tokenizer` whitespace and one filter with properties.
    fn chain(filter: &str, properties: &[(&str, &str)]) -> AnalyzerNode {
        let string = |value: &str| PropertyValue::String(value.to_owned());
        let tokenizer = AnalyzerNode {
            properties: vec![("name".to_owned(), string("whitespace"))],
            children: Vec::new(),
        };
        let filter_node = AnalyzerNode {
            properties: properties
                .iter()
                .map(|(name, value)| ((*name).to_owned(), string(value)))
                .collect(),
            children: Vec::new(),
        };
        AnalyzerNode {
            properties: Vec::new(),
            children: vec![
                ("tokenizer".to_owned(), tokenizer),
                (
                    "filters".to_owned(),
                    AnalyzerNode {
                        properties: Vec::new(),
                        children: vec![(filter.to_owned(), filter_node)],
                    },
                ),
            ],
        }
    }

    fn terms(node: &AnalyzerNode, text: &str) -> Vec<String> {
        let analyzer = create_instance(node).expect("built");
        let value = analyzer.session().analyze("f", text).expect("analyzed");
        value.tokens.iter().map(AnalyzedToken::term_text).collect()
    }

    #[test]
    fn every_language_factory_is_registered_with_a_constructor() {
        for name in language::factory_names() {
            let entry = ENTRIES
                .iter()
                .find(|entry| entry.name == name)
                .unwrap_or_else(|| panic!("{name} is not in the SPI"));
            // The constructor is the entry's by type.
            let _: crate::index::lucene::analysis::custom::registry::Constructor<_> =
                entry.construct;
        }
    }

    #[test]
    fn a_stemmer_runs_in_the_chain() {
        assert_eq!(
            terms(&chain("PorterStem", &[]), "running ponies"),
            ["run", "poni"]
        );
        assert_eq!(
            terms(
                &chain("snowballporter", &[("language", "German")]),
                "Häuser"
            ),
            ["Haus"]
        );
    }

    #[test]
    fn leftover_arguments_are_refused_by_the_constructor() {
        let Err(AnalysisError::Java(exception)) =
            create_instance(&chain("kstem", &[("bogus", "1")]))
        else {
            panic!("expected a Java exception");
        };
        let cause = exception
            .cause
            .and_then(|cause| cause.cause)
            .expect("cause");
        assert_eq!(
            cause.message.as_deref(),
            Some("Unknown parameters: {bogus=1}")
        );
    }

    #[test]
    fn an_unknown_snowball_language_fails_to_load_its_class() {
        let Err(AnalysisError::Java(exception)) =
            create_instance(&chain("snowballporter", &[("language", "english")]))
        else {
            panic!("expected a Java exception");
        };
        assert_eq!(exception.class_name, "java.lang.RuntimeException");
        assert_eq!(
            exception.message.as_deref(),
            Some("Cannot load class: org.tartarus.snowball.ext.englishStemmer")
        );
    }

    /// `lucene-language-analysis.md` §3.1: a filter that throws mid-stream
    /// reaches the caller as an [`AnalysisFailure`] with the tokens before
    /// it and the Java exception's class.
    #[test]
    fn a_mid_stream_exception_surfaces_with_its_class() {
        let analyzer = create_instance(&chain("elision", &[("articles", ",")])).expect("built");
        let failure: AnalysisFailure = analyzer
            .session()
            .analyze("f", "avant l'avion")
            .expect_err("elision over a null set throws");
        assert_eq!(failure.tokens.len(), 1);
        let AnalysisError::Java(exception) = failure.error else {
            panic!("expected a Java exception");
        };
        assert_eq!(exception.class_name, "java.lang.NullPointerException");
    }

    /// A language filter that throws on every term, as `elision` over a
    /// null set throws in `language`.
    #[derive(Debug)]
    struct Throwing;

    impl language::LanguageFilter for Throwing {
        fn filter(&self, mut input: language::TermStream) -> language::TermStream {
            input.fail_at(
                0,
                language::JavaException::new("java.lang.NullPointerException", "x"),
            );
            input
        }
    }

    #[test]
    fn a_language_filter_failure_becomes_the_java_exception() {
        use super::super::super::arguments::Arguments;
        use super::super::super::reader::StringReader;
        use super::super::super::registry::TOKENIZERS;
        use super::super::super::stream::{Attributes, TokenStream};

        let mut arguments = Arguments::default();
        arguments.put("luceneMatchVersion", "LUCENE_47");
        let (tokenizer, _) = TOKENIZERS
            .new_instance("whitespace", &mut arguments)
            .expect("tokenizer");
        let mut stream = super::LanguageTokenFilter::new(
            tokenizer.create().expect("created"),
            Box::new(Throwing),
        );
        stream
            .set_reader(Box::new(StringReader::new("a b".encode_utf16().collect())))
            .expect("reader");
        stream.reset().expect("reset");
        let Err(AnalysisError::Java(exception)) =
            stream.increment_token(&mut Attributes::default())
        else {
            panic!("expected the filter's exception");
        };
        assert_eq!(exception.class_name, "java.lang.NullPointerException");
        assert_eq!(exception.message.as_deref(), Some("x"));
    }
}
