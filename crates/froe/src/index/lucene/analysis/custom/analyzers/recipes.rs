//! What each analyzer class's `createComponents` and `initReader` build,
//! by match version (Lucene 4.7.2 `analysis/*/…Analyzer.java`,
//! `ShingleAnalyzerWrapper.java`; Oak 1.90.0 `OakAnalyzer.java`).
//!
//! Every component is built through its SPI factory with the analyzer's
//! match version, which constructs exactly what the analyzer's direct
//! constructor call does (the factories' defaults are the analyzers'
//! arguments; [`Step`] spells out the few that differ). The exceptions are
//! the stop filters and elision filters over the analyzers' own sets,
//! built directly, and `IndicTokenizer`, which no factory exposes. A
//! stem-exclusion `SetKeywordMarkerFilter` never appears: the
//! constructors Oak calls pass an empty exclusion set, and
//! `GermanAnalyzer`'s unconditional marker over an empty set marks
//! nothing.

use std::sync::Arc;

use super::super::arguments::Arguments;
use super::super::chain::AnalyzerComponents;
use super::super::char_array_set::CharArraySet;
use super::super::definition::{AnalyzerNode, LUCENE_MATCH_VERSION, PropertyValue};
use super::super::error::AnalysisResult;
use super::super::filters::{ElisionFilter, stop_filter};
use super::super::reader::CharStream;
use super::super::registry::{CHAR_FILTERS, TOKEN_FILTERS, TOKENIZERS};
use super::super::resources::ResourceLoader;
use super::super::stream::TokenStream;
use super::super::tokenizers::{CharKind, CharTokenizer};
use super::super::version::Version;
use super::super::word_lists::set_of;
use super::legacy::LegacyStemFilter;
use super::stop_sets::StopSource;

/// The analyzers with a `(Version)` constructor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Recipe {
    /// Oak's `OakAnalyzer`.
    Oak,
    /// `ArabicAnalyzer`.
    Arabic,
    /// `BulgarianAnalyzer`.
    Bulgarian,
    /// `BrazilianAnalyzer`.
    Brazilian,
    /// `CatalanAnalyzer`.
    Catalan,
    /// `CJKAnalyzer`.
    Cjk,
    /// `SoraniAnalyzer`.
    Sorani,
    /// `SimpleAnalyzer`.
    Simple,
    /// `StopAnalyzer`.
    Stop,
    /// `WhitespaceAnalyzer`.
    Whitespace,
    /// `CzechAnalyzer`.
    Czech,
    /// `DanishAnalyzer`.
    Danish,
    /// `GermanAnalyzer`.
    German,
    /// `GreekAnalyzer`.
    Greek,
    /// `EnglishAnalyzer`.
    English,
    /// `SpanishAnalyzer`.
    Spanish,
    /// `BasqueAnalyzer`.
    Basque,
    /// `PersianAnalyzer`.
    Persian,
    /// `FinnishAnalyzer`.
    Finnish,
    /// `FrenchAnalyzer`.
    French,
    /// `IrishAnalyzer`.
    Irish,
    /// `GalicianAnalyzer`.
    Galician,
    /// `HindiAnalyzer`.
    Hindi,
    /// `HungarianAnalyzer`.
    Hungarian,
    /// `ArmenianAnalyzer`.
    Armenian,
    /// `IndonesianAnalyzer`.
    Indonesian,
    /// `ItalianAnalyzer`.
    Italian,
    /// `LatvianAnalyzer`.
    Latvian,
    /// `DutchAnalyzer`.
    Dutch,
    /// `NorwegianAnalyzer`.
    Norwegian,
    /// `PortugueseAnalyzer`.
    Portuguese,
    /// `RomanianAnalyzer`.
    Romanian,
    /// `RussianAnalyzer`.
    Russian,
    /// `ShingleAnalyzerWrapper`.
    Shingle,
    /// `ClassicAnalyzer`.
    Classic,
    /// `StandardAnalyzer`.
    Standard,
    /// `UAX29URLEmailAnalyzer`.
    UrlEmail,
    /// `SwedishAnalyzer`.
    Swedish,
    /// `ThaiAnalyzer`.
    Thai,
    /// `TurkishAnalyzer`.
    Turkish,
}

/// The tokenizer an analyzer starts with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    /// A tokenizer factory by SPI name, with its defaults.
    Factory(&'static str),
    /// `IndicTokenizer`.
    Indic,
}

/// One filter of an analyzer's chain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    /// A filter factory by SPI name, with its defaults.
    Filter(&'static str),
    /// A filter factory by SPI name with arguments.
    FilterWith(&'static str, &'static [(&'static str, &'static str)]),
    /// `new SnowballFilter(result, new <language>Stemmer())`, which is
    /// what `SnowballPorterFilterFactory` builds for that language.
    Snowball(&'static str),
    /// `new StopFilter(matchVersion, result, stopwords)`.
    Stop,
    /// `new ElisionFilter(result, articles)` over a case-insensitive
    /// `LUCENE_CURRENT` set.
    Elision(&'static [&'static str]),
    /// `IrishAnalyzer`'s stop filter over `h`, `n`, `t`, with position
    /// increments off before 4.4.
    IrishHyphenations,
    /// `DutchAnalyzer`'s `StemmerOverrideFilter` over its default
    /// dictionary.
    DutchOverride,
    /// `FrenchAnalyzer`'s deprecated `FrenchStemFilter`, before 3.1.
    FrenchStem,
    /// `DutchAnalyzer`'s deprecated `DutchStemFilter` over its default stem
    /// dictionary, before 3.1.
    DutchStem,
}

/// An analyzer's components at one match version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Plan {
    source: Source,
    persian_char_filter: bool,
    steps: Vec<Step>,
}

impl Plan {
    fn new(source: &'static str, steps: Vec<Step>) -> Self {
        Self {
            source: Source::Factory(source),
            persian_char_filter: false,
            steps,
        }
    }
}

/// The usual chain: standard tokenizer and filter, lower case, stop, then
/// `rest`.
fn standard_chain(rest: &[Step]) -> Plan {
    let mut steps = vec![
        Step::Filter("standard"),
        Step::Filter("lowercase"),
        Step::Stop,
    ];
    steps.extend_from_slice(rest);
    Plan::new("standard", steps)
}

/// `CatalanAnalyzer.DEFAULT_ARTICLES`.
const CATALAN_ARTICLES: &[&str] = &["d", "l", "m", "n", "s", "t"];
/// `FrenchAnalyzer.DEFAULT_ARTICLES`.
const FRENCH_ARTICLES: &[&str] = &[
    "l", "m", "t", "qu", "n", "s", "j", "d", "c", "jusqu", "quoiqu", "lorsqu", "puisqu",
];
/// `IrishAnalyzer.DEFAULT_ARTICLES`.
const IRISH_ARTICLES: &[&str] = &["d", "m", "b"];
/// `IrishAnalyzer.HYPHENATIONS`.
const IRISH_HYPHENATIONS: &[&str] = &["h", "n", "t"];
/// `ItalianAnalyzer.DEFAULT_ARTICLES`.
const ITALIAN_ARTICLES: &[&str] = &[
    "c", "l", "all", "dall", "dell", "nell", "sull", "coll", "pell", "gl", "agl", "dagl", "degl",
    "negl", "sugl", "un", "m", "t", "s", "v", "d",
];
/// `DutchAnalyzer.DEFAULT_STEM_DICT`, as a `StemmerOverrideFilterFactory`
/// dictionary.
const DUTCH_STEM_DICTIONARY: &str = "fiets\tfiets\nbromfiets\tbromfiets\nei\teier\nkind\tkinder\n";
/// The `WordDelimiterFilterFactory` arguments for `OakAnalyzer`'s flags:
/// word and number parts and English possessives only.
const OAK_WORD_DELIMITER: &[(&str, &str)] = &[("splitOnCaseChange", "0"), ("splitOnNumerics", "0")];

/// `step` from `version` on, else `otherwise`.
fn since(version: Version, from: Version, step: Step, otherwise: Step) -> Step {
    if version.on_or_after(from) {
        step
    } else {
        otherwise
    }
}

impl Recipe {
    /// The stop set the `(Version)` constructor passes.
    pub(crate) fn default_stop_source(self, version: Version) -> StopSource {
        let modern = version.on_or_after(Version::Lucene31);
        match self {
            Self::Arabic => StopSource::Commented("org/apache/lucene/analysis/ar/stopwords.txt"),
            Self::Bulgarian => StopSource::Commented("org/apache/lucene/analysis/bg/stopwords.txt"),
            Self::Brazilian => StopSource::Commented("org/apache/lucene/analysis/br/stopwords.txt"),
            Self::Catalan => StopSource::Commented("org/apache/lucene/analysis/ca/stopwords.txt"),
            Self::Cjk => StopSource::Commented("org/apache/lucene/analysis/cjk/stopwords.txt"),
            Self::Sorani => StopSource::Lines("org/apache/lucene/analysis/ckb/stopwords.txt"),
            Self::Czech => StopSource::Commented("org/apache/lucene/analysis/cz/stopwords.txt"),
            Self::Greek => StopSource::Commented("org/apache/lucene/analysis/el/stopwords.txt"),
            Self::Basque => StopSource::Commented("org/apache/lucene/analysis/eu/stopwords.txt"),
            Self::Persian => StopSource::Commented("org/apache/lucene/analysis/fa/stopwords.txt"),
            Self::Irish => StopSource::Commented("org/apache/lucene/analysis/ga/stopwords.txt"),
            Self::Galician => StopSource::Lines("org/apache/lucene/analysis/gl/stopwords.txt"),
            Self::Hindi => StopSource::Commented("org/apache/lucene/analysis/hi/stopwords.txt"),
            Self::Armenian => StopSource::Commented("org/apache/lucene/analysis/hy/stopwords.txt"),
            Self::Indonesian => {
                StopSource::Commented("org/apache/lucene/analysis/id/stopwords.txt")
            }
            Self::Latvian => StopSource::Lines("org/apache/lucene/analysis/lv/stopwords.txt"),
            Self::Romanian => StopSource::Commented("org/apache/lucene/analysis/ro/stopwords.txt"),
            Self::Turkish => StopSource::Commented("org/apache/lucene/analysis/tr/stopwords.txt"),
            Self::Thai if version.on_or_after(Version::Lucene36) => {
                StopSource::Commented("org/apache/lucene/analysis/th/stopwords.txt")
            }
            Self::German if !modern => StopSource::German30,
            Self::French if !modern => StopSource::French30,
            Self::Russian if !modern => StopSource::Russian30,
            _ => self.snowball_stop_source(),
        }
    }

    /// The Snowball-format default sets, and English for the rest.
    fn snowball_stop_source(self) -> StopSource {
        let path = match self {
            Self::Danish => "org/apache/lucene/analysis/snowball/danish_stop.txt",
            Self::German => "org/apache/lucene/analysis/snowball/german_stop.txt",
            Self::Spanish => "org/apache/lucene/analysis/snowball/spanish_stop.txt",
            Self::Finnish => "org/apache/lucene/analysis/snowball/finnish_stop.txt",
            Self::French => "org/apache/lucene/analysis/snowball/french_stop.txt",
            Self::Hungarian => "org/apache/lucene/analysis/snowball/hungarian_stop.txt",
            Self::Italian => "org/apache/lucene/analysis/snowball/italian_stop.txt",
            Self::Dutch => "org/apache/lucene/analysis/snowball/dutch_stop.txt",
            Self::Norwegian => "org/apache/lucene/analysis/snowball/norwegian_stop.txt",
            Self::Portuguese => "org/apache/lucene/analysis/snowball/portuguese_stop.txt",
            Self::Russian => "org/apache/lucene/analysis/snowball/russian_stop.txt",
            Self::Swedish => "org/apache/lucene/analysis/snowball/swedish_stop.txt",
            _ => return StopSource::English,
        };
        StopSource::Snowball(path)
    }

    /// The components at `version`.
    pub(crate) fn plan(self, version: Version) -> Plan {
        match self {
            Self::Oak => Plan::new(
                "standard",
                vec![
                    Step::Filter("lowercase"),
                    Step::FilterWith("worddelimiter", OAK_WORD_DELIMITER),
                ],
            ),
            Self::Simple => Plan::new("lowercase", Vec::new()),
            Self::Stop => Plan::new("lowercase", vec![Step::Stop]),
            Self::Whitespace => Plan::new("whitespace", Vec::new()),
            Self::Shingle => standard_chain(&[Step::Filter("shingle")]),
            Self::Classic => Plan::new(
                "classic",
                vec![
                    Step::Filter("classic"),
                    Step::Filter("lowercase"),
                    Step::Stop,
                ],
            ),
            Self::UrlEmail => Plan::new(
                "uax29urlemail",
                vec![
                    Step::Filter("standard"),
                    Step::Filter("lowercase"),
                    Step::Stop,
                ],
            ),
            Self::Bulgarian => standard_chain(&[Step::Filter("bulgarianstem")]),
            Self::Danish => standard_chain(&[Step::Snowball("Danish")]),
            Self::Basque => standard_chain(&[Step::Snowball("Basque")]),
            Self::Finnish => standard_chain(&[Step::Snowball("Finnish")]),
            Self::Hungarian => standard_chain(&[Step::Snowball("Hungarian")]),
            Self::Armenian => standard_chain(&[Step::Snowball("Armenian")]),
            Self::Norwegian => standard_chain(&[Step::Snowball("Norwegian")]),
            Self::Romanian => standard_chain(&[Step::Snowball("Romanian")]),
            Self::Swedish => standard_chain(&[Step::Snowball("Swedish")]),
            Self::Galician => standard_chain(&[Step::Filter("galicianstem")]),
            Self::Indonesian => standard_chain(&[Step::Filter("indonesianstem")]),
            Self::Latvian => standard_chain(&[Step::Filter("latvianstem")]),
            Self::Spanish => standard_chain(&[since(
                version,
                Version::Lucene36,
                Step::Filter("spanishlightstem"),
                Step::Snowball("Spanish"),
            )]),
            Self::Portuguese => standard_chain(&[since(
                version,
                Version::Lucene36,
                Step::Filter("portugueselightstem"),
                Step::Snowball("Portuguese"),
            )]),
            Self::Czech if version.on_or_after(Version::Lucene31) => {
                standard_chain(&[Step::Filter("czechstem")])
            }
            Self::Standard | Self::Czech => standard_chain(&[]),
            _ => self.language_plan(version),
        }
    }

    /// The analyzers whose chains differ from the usual one.
    fn language_plan(self, version: Version) -> Plan {
        match self {
            Self::Arabic => arabic(version),
            Self::Brazilian => Plan::new(
                "standard",
                vec![
                    Step::Filter("lowercase"),
                    Step::Filter("standard"),
                    Step::Stop,
                    Step::Filter("brazilianstem"),
                ],
            ),
            Self::Catalan => elision_chain(
                version,
                Version::Lucene36,
                CATALAN_ARTICLES,
                Step::Snowball("Catalan"),
            ),
            Self::Italian => elision_chain(
                version,
                Version::Lucene32,
                ITALIAN_ARTICLES,
                since(
                    version,
                    Version::Lucene36,
                    Step::Filter("italianlightstem"),
                    Step::Snowball("Italian"),
                ),
            ),
            Self::Cjk => cjk(version),
            Self::Sorani => Plan::new(
                "standard",
                vec![
                    Step::Filter("standard"),
                    Step::Filter("soraninormalization"),
                    Step::Filter("lowercase"),
                    Step::Stop,
                    Step::Filter("soranistem"),
                ],
            ),
            Self::German => standard_chain(&german_stemming(version)),
            Self::Greek => greek(version),
            Self::English => english(version),
            Self::Persian => persian(version),
            Self::French => french(version),
            Self::Irish => irish(),
            Self::Hindi => hindi(version),
            Self::Dutch => dutch(version),
            Self::Russian => russian(version),
            Self::Thai => thai(version),
            _ => turkish(),
        }
    }
}

/// `ArabicAnalyzer.createComponents`.
fn arabic(version: Version) -> Plan {
    let source = if version.on_or_after(Version::Lucene31) {
        "standard"
    } else {
        "arabicletter"
    };
    Plan::new(
        source,
        vec![
            Step::Filter("lowercase"),
            Step::Stop,
            Step::Filter("arabicnormalization"),
            Step::Filter("arabicstem"),
        ],
    )
}

/// The Catalan and Italian chains: elision from `from` on.
fn elision_chain(
    version: Version,
    from: Version,
    articles: &'static [&'static str],
    stem: Step,
) -> Plan {
    let mut steps = vec![Step::Filter("standard")];
    if version.on_or_after(from) {
        steps.push(Step::Elision(articles));
    }
    steps.extend([Step::Filter("lowercase"), Step::Stop, stem]);
    Plan::new("standard", steps)
}

/// `CJKAnalyzer.createComponents`.
fn cjk(version: Version) -> Plan {
    if version.on_or_after(Version::Lucene36) {
        Plan::new(
            "standard",
            vec![
                Step::Filter("cjkwidth"),
                Step::Filter("lowercase"),
                Step::Filter("cjkbigram"),
                Step::Stop,
            ],
        )
    } else {
        Plan::new("cjk", vec![Step::Stop])
    }
}

/// `GermanAnalyzer`'s stemming by version.
fn german_stemming(version: Version) -> Vec<Step> {
    if version.on_or_after(Version::Lucene36) {
        vec![
            Step::Filter("germannormalization"),
            Step::Filter("germanlightstem"),
        ]
    } else if version.on_or_after(Version::Lucene31) {
        vec![Step::Snowball("German2")]
    } else {
        vec![Step::Filter("germanstem")]
    }
}

/// `GreekAnalyzer.createComponents`.
fn greek(version: Version) -> Plan {
    if version.on_or_after(Version::Lucene31) {
        Plan::new(
            "standard",
            vec![
                Step::Filter("greeklowercase"),
                Step::Filter("standard"),
                Step::Stop,
                Step::Filter("greekstem"),
            ],
        )
    } else {
        Plan::new("standard", vec![Step::Filter("greeklowercase"), Step::Stop])
    }
}

/// `EnglishAnalyzer.createComponents`.
fn english(version: Version) -> Plan {
    let mut steps = vec![Step::Filter("standard")];
    if version.on_or_after(Version::Lucene31) {
        steps.push(Step::Filter("englishpossessive"));
    }
    steps.extend([
        Step::Filter("lowercase"),
        Step::Stop,
        Step::Filter("porterstem"),
    ]);
    Plan::new("standard", steps)
}

/// `PersianAnalyzer.createComponents` and `initReader`.
fn persian(version: Version) -> Plan {
    let modern = version.on_or_after(Version::Lucene31);
    Plan {
        source: Source::Factory(if modern { "standard" } else { "arabicletter" }),
        persian_char_filter: modern,
        steps: vec![
            Step::Filter("lowercase"),
            Step::Filter("arabicnormalization"),
            Step::Filter("persiannormalization"),
            Step::Stop,
        ],
    }
}

/// `FrenchAnalyzer.createComponents`.
fn french(version: Version) -> Plan {
    if !version.on_or_after(Version::Lucene31) {
        return Plan::new(
            "standard",
            vec![
                Step::Filter("standard"),
                Step::Stop,
                Step::FrenchStem,
                Step::Filter("lowercase"),
            ],
        );
    }
    let stem = since(
        version,
        Version::Lucene36,
        Step::Filter("frenchlightstem"),
        Step::Snowball("French"),
    );
    Plan::new(
        "standard",
        vec![
            Step::Filter("standard"),
            Step::Elision(FRENCH_ARTICLES),
            Step::Filter("lowercase"),
            Step::Stop,
            stem,
        ],
    )
}

/// `IrishAnalyzer.createComponents`.
fn irish() -> Plan {
    Plan::new(
        "standard",
        vec![
            Step::Filter("standard"),
            Step::IrishHyphenations,
            Step::Elision(IRISH_ARTICLES),
            Step::Filter("irishlowercase"),
            Step::Stop,
            Step::Snowball("Irish"),
        ],
    )
}

/// `HindiAnalyzer.createComponents`.
fn hindi(version: Version) -> Plan {
    let source = if version.on_or_after(Version::Lucene36) {
        Source::Factory("standard")
    } else {
        Source::Indic
    };
    Plan {
        source,
        persian_char_filter: false,
        steps: vec![
            Step::Filter("lowercase"),
            Step::Filter("indicnormalization"),
            Step::Filter("hindinormalization"),
            Step::Stop,
            Step::Filter("hindistem"),
        ],
    }
}

/// `DutchAnalyzer.createComponents` with the `(Version)` constructor's
/// default stem dictionary.
fn dutch(version: Version) -> Plan {
    if version.on_or_after(Version::Lucene31) {
        standard_chain(&[Step::DutchOverride, Step::Snowball("Dutch")])
    } else {
        Plan::new(
            "standard",
            vec![Step::Filter("standard"), Step::Stop, Step::DutchStem],
        )
    }
}

/// `RussianAnalyzer.createComponents`.
fn russian(version: Version) -> Plan {
    if version.on_or_after(Version::Lucene31) {
        standard_chain(&[Step::Snowball("Russian")])
    } else {
        Plan::new(
            "russianletter",
            vec![
                Step::Filter("lowercase"),
                Step::Stop,
                Step::Snowball("Russian"),
            ],
        )
    }
}

/// `ThaiAnalyzer.createComponents`.
fn thai(version: Version) -> Plan {
    let mut steps = vec![Step::Filter("standard")];
    if version.on_or_after(Version::Lucene31) {
        steps.push(Step::Filter("lowercase"));
    }
    steps.extend([Step::Filter("thaiword"), Step::Stop]);
    Plan::new("standard", steps)
}

/// `TurkishAnalyzer.createComponents`.
fn turkish() -> Plan {
    Plan::new(
        "standard",
        vec![
            Step::Filter("standard"),
            Step::Filter("turkishlowercase"),
            Step::Stop,
            Step::Snowball("Turkish"),
        ],
    )
}

/// The arguments every factory gets from the analyzer: its version.
fn arguments_for(version: Version, extra: &[(&str, &str)]) -> Arguments {
    let mut arguments = Arguments::default();
    for (name, value) in extra {
        arguments.put(name, value);
    }
    arguments.put(LUCENE_MATCH_VERSION, version.name());
    arguments
}

/// A node holding one resource, for a factory that reads its arguments'
/// files through a loader.
fn resource_node(name: &str, text: &str) -> AnalyzerNode {
    let content = AnalyzerNode {
        properties: vec![(
            "jcr:data".to_owned(),
            PropertyValue::String(text.to_owned()),
        )],
        children: Vec::new(),
    };
    let resource = AnalyzerNode {
        properties: Vec::new(),
        children: vec![("jcr:content".to_owned(), content)],
    };
    AnalyzerNode {
        properties: Vec::new(),
        children: vec![(name.to_owned(), resource)],
    }
}

/// A filter through its factory, informed by `node` when it reads
/// resources.
fn factory_filter(
    input: Box<dyn TokenStream>,
    name: &str,
    version: Version,
    extra: &[(&str, &str)],
    node: &AnalyzerNode,
) -> AnalysisResult<Box<dyn TokenStream>> {
    let mut arguments = arguments_for(version, extra);
    let (mut factory, _) = TOKEN_FILTERS.new_instance(name, &mut arguments)?;
    if factory.is_resource_loader_aware() {
        factory.inform(&ResourceLoader::new(node))?;
    }
    factory.create(input)
}

/// A class analyzer: a recipe at a version, over its stop set.
pub(crate) struct ClassAnalyzer {
    plan: Plan,
    version: Version,
    stopwords: Arc<CharArraySet>,
}

impl ClassAnalyzer {
    /// The analyzer the recipe's constructor makes.
    pub(crate) fn new(recipe: Recipe, version: Version, stopwords: Arc<CharArraySet>) -> Self {
        Self {
            plan: recipe.plan(version),
            version,
            stopwords,
        }
    }

    /// One step over `input`.
    fn apply(
        &self,
        input: Box<dyn TokenStream>,
        step: Step,
    ) -> AnalysisResult<Box<dyn TokenStream>> {
        let empty = AnalyzerNode::default();
        let version = self.version;
        match step {
            Step::Filter(name) => factory_filter(input, name, version, &[], &empty),
            Step::FilterWith(name, extra) => factory_filter(input, name, version, extra, &empty),
            Step::Snowball(language) => factory_filter(
                input,
                "snowballporter",
                version,
                &[("language", language)],
                &empty,
            ),
            Step::DutchOverride => {
                let node = resource_node("dictionary.txt", DUTCH_STEM_DICTIONARY);
                factory_filter(
                    input,
                    "stemmeroverride",
                    version,
                    &[("dictionary", "dictionary.txt")],
                    &node,
                )
            }
            Step::Stop => Ok(Box::new(stop_filter(
                input,
                Some(Arc::clone(&self.stopwords)),
            ))),
            Step::Elision(articles) => {
                let articles = set_of(Version::LuceneCurrent, articles, true);
                Ok(Box::new(ElisionFilter::new(
                    input,
                    Some(Arc::new(articles)),
                )))
            }
            Step::IrishHyphenations => {
                let words = set_of(Version::LuceneCurrent, IRISH_HYPHENATIONS, true);
                let enabled = version.on_or_after(Version::Lucene44);
                Ok(Box::new(
                    stop_filter(input, Some(Arc::new(words)))
                        .with_position_increments(version, enabled)?,
                ))
            }
            Step::FrenchStem => Ok(Box::new(LegacyStemFilter::french(input))),
            Step::DutchStem => Ok(Box::new(LegacyStemFilter::dutch(input))),
        }
    }
}

impl AnalyzerComponents for ClassAnalyzer {
    fn init_reader(&self, reader: Box<dyn CharStream>) -> AnalysisResult<Box<dyn CharStream>> {
        if !self.plan.persian_char_filter {
            return Ok(reader);
        }
        let mut arguments = arguments_for(self.version, &[]);
        let (factory, _) = CHAR_FILTERS.new_instance("persian", &mut arguments)?;
        factory.create(reader)
    }

    fn create_components(&self) -> AnalysisResult<Box<dyn TokenStream>> {
        let mut stream: Box<dyn TokenStream> = match self.plan.source {
            Source::Factory(name) => {
                let mut arguments = arguments_for(self.version, &[]);
                let (factory, _) = TOKENIZERS.new_instance(name, &mut arguments)?;
                factory.create()?
            }
            Source::Indic => Box::new(CharTokenizer::new(CharKind::Indic, self.version)),
        };
        for &step in &self.plan.steps {
            stream = self.apply(stream, step)?;
        }
        Ok(stream)
    }
}
