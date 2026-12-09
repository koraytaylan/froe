//! Each language analyzer's `createComponents`, branch for branch.
//!
//! A chain is a tokenizer and a list of [`Step`]s; the steps that are
//! language filters are built from the SPI factory that creates the same
//! filter, so this file states *which* filter each class puts *where* for
//! which version, and nothing about how a filter works.

use std::collections::BTreeMap;

use super::super::stemmers::{Stemmer, dutch_default_dictionary, stem_filter};
use super::super::{
    BuildError, FactoryArguments, LanguageFilter, MatchVersion, ResourceLoader, TermSet,
};
use super::Tokenizer;
use super::core_filters::{
    LowerCaseFilter, PositionIncrements, StandardFilter, StemmerOverrideFilter, StopFilter,
};
use super::stop_sets::{self, Source};
use MatchVersion::{Lucene31, Lucene32, Lucene36, Lucene44};

/// One filter of a chain.
pub(super) enum Step {
    /// `StandardFilter(matchVersion)`.
    Standard,
    /// `LowerCaseFilter(matchVersion)`.
    LowerCase,
    /// `StopFilter` over a set.
    Stop(TermSet, PositionIncrements),
    /// The filter an SPI factory creates with these arguments (the
    /// version is added).
    Factory(&'static str, &'static [(&'static str, &'static str)]),
    /// `ElisionFilter` over a case-insensitive article set of the class.
    Elision(&'static [&'static str]),
    /// `StemmerOverrideFilter` over `DutchAnalyzer.DEFAULT_STEM_DICT`.
    DutchOverride,
    /// A deprecated stem filter with no SPI factory, which only the
    /// pre-`LUCENE_31` chains use.
    Deprecated(Stemmer),
}

impl Step {
    /// Builds the filter.
    pub(super) fn instantiate(
        self,
        version: MatchVersion,
    ) -> Result<Box<dyn LanguageFilter>, BuildError> {
        Ok(match self {
            Self::Standard => Box::new(StandardFilter::new(version)),
            Self::LowerCase => Box::new(LowerCaseFilter::new(version)),
            Self::Stop(words, increments) => Box::new(StopFilter::new(words, increments)),
            Self::DutchOverride => Box::new(StemmerOverrideFilter::new(&DUTCH_STEM_DICTIONARY)),
            Self::Factory(name, arguments) => {
                let mut map: BTreeMap<String, String> = arguments
                    .iter()
                    .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                    .collect();
                map.insert("luceneMatchVersion".into(), version.name().into());
                super::super::build(name, FactoryArguments::new(map)?, &NoResources)?
            }
            Self::Elision(articles) => {
                // The Java sets are built at `LUCENE_CURRENT`; for sets of
                // ASCII articles the version cannot change a lookup.
                let map = BTreeMap::from([
                    ("articles".to_owned(), ARTICLES.to_owned()),
                    ("ignoreCase".to_owned(), "true".to_owned()),
                    ("luceneMatchVersion".to_owned(), "LUCENE_CURRENT".to_owned()),
                ]);
                super::super::build("elision", FactoryArguments::new(map)?, &Articles(articles))?
            }
            Self::Deprecated(stemmer) => stem_filter(stemmer),
        })
    }
}

/// The resource name the article sets are served under.
const ARTICLES: &str = "articles.txt";

/// Serves one article list as a resource.
struct Articles(&'static [&'static str]);

impl ResourceLoader for Articles {
    fn open(&self, name: &str) -> Option<Vec<u8>> {
        (name == ARTICLES).then(|| self.0.join("\n").into_bytes())
    }
}

/// The steps that read no resource.
struct NoResources;

impl ResourceLoader for NoResources {
    fn open(&self, _name: &str) -> Option<Vec<u8>> {
        None
    }
}

/// `DutchAnalyzer.DEFAULT_STEM_DICT`.
const DUTCH_STEM_DICTIONARY: [(&str, &str); 4] = [
    ("fiets", "fiets"),
    ("bromfiets", "bromfiets"),
    ("ei", "eier"),
    ("kind", "kinder"),
];

/// What `createComponents` assembles.
pub(super) struct Chain {
    /// Whether `initReader` adds `PersianCharFilter`.
    pub(super) persian_char_filter: bool,
    /// The tokenizer.
    pub(super) tokenizer: Tokenizer,
    /// The filters, in order.
    pub(super) steps: Vec<Step>,
}

impl Chain {
    fn standard(version: MatchVersion, steps: Vec<Step>) -> Self {
        Self {
            persian_char_filter: false,
            tokenizer: Tokenizer::Standard(version),
            steps,
        }
    }
}

/// One analyzer class.
pub(super) struct Class {
    /// The fully qualified class name Oak's `@class` names.
    pub(super) name: &'static str,
    /// Whether it extends `StopwordAnalyzerBase`.
    pub(super) takes_stopwords: bool,
    /// `createComponents`, given the version and the definition's own stop
    /// set when it has one.
    pub(super) chain: fn(MatchVersion, Option<TermSet>) -> Chain,
}

/// Classes with no `(Version)` constructor.
pub(super) const WITHOUT_VERSION_CONSTRUCTOR: [&str; 2] = [
    "org.apache.lucene.analysis.cn.ChineseAnalyzer",
    "org.apache.lucene.analysis.snowball.SnowballAnalyzer",
];

/// Finds a class by name.
pub(super) fn find(name: &str) -> Option<&'static Class> {
    CLASSES.iter().find(|class| class.name == name)
}

const fn class(name: &'static str, chain: fn(MatchVersion, Option<TermSet>) -> Chain) -> Class {
    Class {
        name,
        takes_stopwords: true,
        chain,
    }
}

/// Every class, by name.
static CLASSES: [Class; 32] = [
    class("org.apache.lucene.analysis.ar.ArabicAnalyzer", arabic),
    class("org.apache.lucene.analysis.bg.BulgarianAnalyzer", bulgarian),
    class("org.apache.lucene.analysis.br.BrazilianAnalyzer", brazilian),
    class("org.apache.lucene.analysis.ca.CatalanAnalyzer", catalan),
    class("org.apache.lucene.analysis.cjk.CJKAnalyzer", cjk),
    class("org.apache.lucene.analysis.ckb.SoraniAnalyzer", sorani),
    class("org.apache.lucene.analysis.cz.CzechAnalyzer", czech),
    class("org.apache.lucene.analysis.da.DanishAnalyzer", danish),
    class("org.apache.lucene.analysis.de.GermanAnalyzer", german),
    class("org.apache.lucene.analysis.el.GreekAnalyzer", greek),
    class("org.apache.lucene.analysis.en.EnglishAnalyzer", english),
    class("org.apache.lucene.analysis.es.SpanishAnalyzer", spanish),
    class("org.apache.lucene.analysis.eu.BasqueAnalyzer", basque),
    class("org.apache.lucene.analysis.fa.PersianAnalyzer", persian),
    class("org.apache.lucene.analysis.fi.FinnishAnalyzer", finnish),
    class("org.apache.lucene.analysis.fr.FrenchAnalyzer", french),
    class("org.apache.lucene.analysis.ga.IrishAnalyzer", irish),
    class("org.apache.lucene.analysis.gl.GalicianAnalyzer", galician),
    class("org.apache.lucene.analysis.hi.HindiAnalyzer", hindi),
    class("org.apache.lucene.analysis.hu.HungarianAnalyzer", hungarian),
    class("org.apache.lucene.analysis.hy.ArmenianAnalyzer", armenian),
    class(
        "org.apache.lucene.analysis.id.IndonesianAnalyzer",
        indonesian,
    ),
    class("org.apache.lucene.analysis.it.ItalianAnalyzer", italian),
    class("org.apache.lucene.analysis.lv.LatvianAnalyzer", latvian),
    Class {
        name: "org.apache.lucene.analysis.nl.DutchAnalyzer",
        takes_stopwords: false,
        chain: dutch,
    },
    class("org.apache.lucene.analysis.no.NorwegianAnalyzer", norwegian),
    class(
        "org.apache.lucene.analysis.pt.PortugueseAnalyzer",
        portuguese,
    ),
    class("org.apache.lucene.analysis.ro.RomanianAnalyzer", romanian),
    class("org.apache.lucene.analysis.ru.RussianAnalyzer", russian),
    class("org.apache.lucene.analysis.sv.SwedishAnalyzer", swedish),
    class("org.apache.lucene.analysis.th.ThaiAnalyzer", thai),
    class("org.apache.lucene.analysis.tr.TurkishAnalyzer", turkish),
];

/// The class's own stop set when the definition gave none.
fn stop_or(given: Option<TermSet>, default: Source) -> TermSet {
    given.unwrap_or_else(|| stop_sets::load(default))
}

/// A `stopwords.txt` beside the class, read with `#` comments.
fn commented(package: &'static str) -> Source {
    Source::Commented(match package {
        "ar" => "org/apache/lucene/analysis/ar/stopwords.txt",
        "bg" => "org/apache/lucene/analysis/bg/stopwords.txt",
        "br" => "org/apache/lucene/analysis/br/stopwords.txt",
        "ca" => "org/apache/lucene/analysis/ca/stopwords.txt",
        "cjk" => "org/apache/lucene/analysis/cjk/stopwords.txt",
        "cz" => "org/apache/lucene/analysis/cz/stopwords.txt",
        "el" => "org/apache/lucene/analysis/el/stopwords.txt",
        "eu" => "org/apache/lucene/analysis/eu/stopwords.txt",
        "fa" => "org/apache/lucene/analysis/fa/stopwords.txt",
        "ga" => "org/apache/lucene/analysis/ga/stopwords.txt",
        "hi" => "org/apache/lucene/analysis/hi/stopwords.txt",
        "hy" => "org/apache/lucene/analysis/hy/stopwords.txt",
        "id" => "org/apache/lucene/analysis/id/stopwords.txt",
        "ro" => "org/apache/lucene/analysis/ro/stopwords.txt",
        "th" => "org/apache/lucene/analysis/th/stopwords.txt",
        _ => "org/apache/lucene/analysis/tr/stopwords.txt",
    })
}

/// A Snowball `<language>_stop.txt`.
fn snowball_stop(language: &'static str) -> Source {
    Source::Snowball(match language {
        "danish" => "org/apache/lucene/analysis/snowball/danish_stop.txt",
        "dutch" => "org/apache/lucene/analysis/snowball/dutch_stop.txt",
        "finnish" => "org/apache/lucene/analysis/snowball/finnish_stop.txt",
        "french" => "org/apache/lucene/analysis/snowball/french_stop.txt",
        "german" => "org/apache/lucene/analysis/snowball/german_stop.txt",
        "hungarian" => "org/apache/lucene/analysis/snowball/hungarian_stop.txt",
        "italian" => "org/apache/lucene/analysis/snowball/italian_stop.txt",
        "norwegian" => "org/apache/lucene/analysis/snowball/norwegian_stop.txt",
        "portuguese" => "org/apache/lucene/analysis/snowball/portuguese_stop.txt",
        "russian" => "org/apache/lucene/analysis/snowball/russian_stop.txt",
        "spanish" => "org/apache/lucene/analysis/snowball/spanish_stop.txt",
        _ => "org/apache/lucene/analysis/snowball/swedish_stop.txt",
    })
}

fn stop(words: TermSet) -> Step {
    Step::Stop(words, PositionIncrements::Preserved)
}

fn snowball(language: &'static str) -> Step {
    let arguments: &'static [(&str, &str)] = match language {
        "Armenian" => &[("language", "Armenian")],
        "Basque" => &[("language", "Basque")],
        "Catalan" => &[("language", "Catalan")],
        "Danish" => &[("language", "Danish")],
        "Dutch" => &[("language", "Dutch")],
        "Finnish" => &[("language", "Finnish")],
        "French" => &[("language", "French")],
        "German2" => &[("language", "German2")],
        "Hungarian" => &[("language", "Hungarian")],
        "Irish" => &[("language", "Irish")],
        "Italian" => &[("language", "Italian")],
        "Norwegian" => &[("language", "Norwegian")],
        "Portuguese" => &[("language", "Portuguese")],
        "Romanian" => &[("language", "Romanian")],
        "Russian" => &[("language", "Russian")],
        "Spanish" => &[("language", "Spanish")],
        "Swedish" => &[("language", "Swedish")],
        _ => &[("language", "Turkish")],
    };
    Step::Factory("snowballporter", arguments)
}

/// The shape most classes share: standard, lower case, stop, then the
/// stemmer.
fn plain(version: MatchVersion, words: TermSet, stemmer: Step) -> Chain {
    Chain::standard(
        version,
        vec![Step::Standard, Step::LowerCase, stop(words), stemmer],
    )
}

fn arabic(version: MatchVersion, given: Option<TermSet>) -> Chain {
    let words = stop_or(given, commented("ar"));
    Chain {
        persian_char_filter: false,
        tokenizer: if version.on_or_after(Lucene31) {
            Tokenizer::Standard(version)
        } else {
            Tokenizer::ArabicLetter(version)
        },
        steps: vec![
            Step::LowerCase,
            stop(words),
            Step::Factory("arabicnormalization", &[]),
            Step::Factory("arabicstem", &[]),
        ],
    }
}

fn bulgarian(version: MatchVersion, given: Option<TermSet>) -> Chain {
    let words = stop_or(given, commented("bg"));
    plain(version, words, Step::Factory("bulgarianstem", &[]))
}

fn brazilian(version: MatchVersion, given: Option<TermSet>) -> Chain {
    let words = stop_or(given, commented("br"));
    Chain::standard(
        version,
        vec![
            Step::LowerCase,
            Step::Standard,
            stop(words),
            Step::Factory("brazilianstem", &[]),
        ],
    )
}

fn catalan(version: MatchVersion, given: Option<TermSet>) -> Chain {
    let words = stop_or(given, commented("ca"));
    let mut steps = vec![Step::Standard];
    if version.on_or_after(Lucene36) {
        steps.push(Step::Elision(&["d", "l", "m", "n", "s", "t"]));
    }
    steps.extend([Step::LowerCase, stop(words), snowball("Catalan")]);
    Chain::standard(version, steps)
}

fn cjk(version: MatchVersion, given: Option<TermSet>) -> Chain {
    let words = stop_or(given, commented("cjk"));
    if version.on_or_after(Lucene36) {
        Chain::standard(
            version,
            vec![
                Step::Factory("cjkwidth", &[]),
                Step::LowerCase,
                Step::Factory("cjkbigram", &[]),
                stop(words),
            ],
        )
    } else {
        Chain {
            persian_char_filter: false,
            tokenizer: Tokenizer::Cjk,
            steps: vec![stop(words)],
        }
    }
}

fn sorani(version: MatchVersion, given: Option<TermSet>) -> Chain {
    let words = stop_or(
        given,
        Source::Plain("org/apache/lucene/analysis/ckb/stopwords.txt"),
    );
    Chain::standard(
        version,
        vec![
            Step::Standard,
            Step::Factory("soraninormalization", &[]),
            Step::LowerCase,
            stop(words),
            Step::Factory("soranistem", &[]),
        ],
    )
}

fn czech(version: MatchVersion, given: Option<TermSet>) -> Chain {
    let words = stop_or(given, commented("cz"));
    let mut steps = vec![Step::Standard, Step::LowerCase, stop(words)];
    if version.on_or_after(Lucene31) {
        steps.push(Step::Factory("czechstem", &[]));
    }
    Chain::standard(version, steps)
}

fn danish(version: MatchVersion, given: Option<TermSet>) -> Chain {
    plain(
        version,
        stop_or(given, snowball_stop("danish")),
        snowball("Danish"),
    )
}

fn german(version: MatchVersion, given: Option<TermSet>) -> Chain {
    let default = if version.on_or_after(Lucene31) {
        snowball_stop("german")
    } else {
        Source::Literal(stop_sets::GERMAN_30)
    };
    let mut steps = vec![
        Step::Standard,
        Step::LowerCase,
        stop(stop_or(given, default)),
    ];
    if version.on_or_after(Lucene36) {
        steps.push(Step::Factory("germannormalization", &[]));
        steps.push(Step::Factory("germanlightstem", &[]));
    } else if version.on_or_after(Lucene31) {
        steps.push(snowball("German2"));
    } else {
        steps.push(Step::Factory("germanstem", &[]));
    }
    Chain::standard(version, steps)
}

fn greek(version: MatchVersion, given: Option<TermSet>) -> Chain {
    let words = stop_or(given, commented("el"));
    let modern = version.on_or_after(Lucene31);
    let mut steps = vec![Step::Factory("greeklowercase", &[])];
    if modern {
        steps.push(Step::Standard);
    }
    steps.push(stop(words));
    if modern {
        steps.push(Step::Factory("greekstem", &[]));
    }
    Chain::standard(version, steps)
}

fn english(version: MatchVersion, given: Option<TermSet>) -> Chain {
    let words = stop_or(given, Source::Literal(stop_sets::ENGLISH));
    let mut steps = vec![Step::Standard];
    if version.on_or_after(Lucene31) {
        steps.push(Step::Factory("englishpossessive", &[]));
    }
    steps.extend([
        Step::LowerCase,
        stop(words),
        Step::Factory("porterstem", &[]),
    ]);
    Chain::standard(version, steps)
}

fn spanish(version: MatchVersion, given: Option<TermSet>) -> Chain {
    let stemmer = if version.on_or_after(Lucene36) {
        Step::Factory("spanishlightstem", &[])
    } else {
        snowball("Spanish")
    };
    plain(version, stop_or(given, snowball_stop("spanish")), stemmer)
}

fn basque(version: MatchVersion, given: Option<TermSet>) -> Chain {
    plain(version, stop_or(given, commented("eu")), snowball("Basque"))
}

fn persian(version: MatchVersion, given: Option<TermSet>) -> Chain {
    let words = stop_or(given, commented("fa"));
    let modern = version.on_or_after(Lucene31);
    Chain {
        persian_char_filter: modern,
        tokenizer: if modern {
            Tokenizer::Standard(version)
        } else {
            Tokenizer::ArabicLetter(version)
        },
        steps: vec![
            Step::LowerCase,
            Step::Factory("arabicnormalization", &[]),
            Step::Factory("persiannormalization", &[]),
            stop(words),
        ],
    }
}

fn finnish(version: MatchVersion, given: Option<TermSet>) -> Chain {
    plain(
        version,
        stop_or(given, snowball_stop("finnish")),
        snowball("Finnish"),
    )
}

fn french(version: MatchVersion, given: Option<TermSet>) -> Chain {
    if !version.on_or_after(Lucene31) {
        let words = stop_or(given, Source::Literal(stop_sets::FRENCH_30));
        return Chain::standard(
            version,
            vec![
                Step::Standard,
                stop(words),
                Step::Deprecated(Stemmer::French),
                Step::LowerCase,
            ],
        );
    }
    let words = stop_or(given, snowball_stop("french"));
    let stemmer = if version.on_or_after(Lucene36) {
        Step::Factory("frenchlightstem", &[])
    } else {
        snowball("French")
    };
    Chain::standard(
        version,
        vec![
            Step::Standard,
            Step::Factory("elision", &[]),
            Step::LowerCase,
            stop(words),
            stemmer,
        ],
    )
}

fn irish(version: MatchVersion, given: Option<TermSet>) -> Chain {
    let words = stop_or(given, commented("ga"));
    let hyphenations = TermSet::of(MatchVersion::Current, true, ["h", "n", "t"]);
    let increments = if version.on_or_after(Lucene44) {
        PositionIncrements::Preserved
    } else {
        PositionIncrements::Discarded
    };
    Chain::standard(
        version,
        vec![
            Step::Standard,
            Step::Stop(hyphenations, increments),
            Step::Elision(&["d", "m", "b"]),
            Step::Factory("irishlowercase", &[]),
            stop(words),
            snowball("Irish"),
        ],
    )
}

fn galician(version: MatchVersion, given: Option<TermSet>) -> Chain {
    let words = stop_or(
        given,
        Source::Plain("org/apache/lucene/analysis/gl/stopwords.txt"),
    );
    plain(version, words, Step::Factory("galicianstem", &[]))
}

fn hindi(version: MatchVersion, given: Option<TermSet>) -> Chain {
    let words = stop_or(given, commented("hi"));
    Chain {
        persian_char_filter: false,
        tokenizer: if version.on_or_after(Lucene36) {
            Tokenizer::Standard(version)
        } else {
            Tokenizer::Indic(version)
        },
        steps: vec![
            Step::LowerCase,
            Step::Factory("indicnormalization", &[]),
            Step::Factory("hindinormalization", &[]),
            stop(words),
            Step::Factory("hindistem", &[]),
        ],
    }
}

fn hungarian(version: MatchVersion, given: Option<TermSet>) -> Chain {
    plain(
        version,
        stop_or(given, snowball_stop("hungarian")),
        snowball("Hungarian"),
    )
}

fn armenian(version: MatchVersion, given: Option<TermSet>) -> Chain {
    plain(
        version,
        stop_or(given, commented("hy")),
        snowball("Armenian"),
    )
}

fn indonesian(version: MatchVersion, given: Option<TermSet>) -> Chain {
    plain(
        version,
        stop_or(given, commented("id")),
        Step::Factory("indonesianstem", &[]),
    )
}

fn italian(version: MatchVersion, given: Option<TermSet>) -> Chain {
    let words = stop_or(given, snowball_stop("italian"));
    let mut steps = vec![Step::Standard];
    if version.on_or_after(Lucene32) {
        steps.push(Step::Elision(&[
            "c", "l", "all", "dall", "dell", "nell", "sull", "coll", "pell", "gl", "agl", "dagl",
            "degl", "negl", "sugl", "un", "m", "t", "s", "v", "d",
        ]));
    }
    steps.extend([Step::LowerCase, stop(words)]);
    steps.push(if version.on_or_after(Lucene36) {
        Step::Factory("italianlightstem", &[])
    } else {
        snowball("Italian")
    });
    Chain::standard(version, steps)
}

fn latvian(version: MatchVersion, given: Option<TermSet>) -> Chain {
    let words = stop_or(
        given,
        Source::Plain("org/apache/lucene/analysis/lv/stopwords.txt"),
    );
    plain(version, words, Step::Factory("latvianstem", &[]))
}

fn dutch(version: MatchVersion, _given: Option<TermSet>) -> Chain {
    let words = stop_sets::load(snowball_stop("dutch"));
    if version.on_or_after(Lucene31) {
        Chain::standard(
            version,
            vec![
                Step::Standard,
                Step::LowerCase,
                stop(words),
                Step::DutchOverride,
                snowball("Dutch"),
            ],
        )
    } else {
        Chain::standard(
            version,
            vec![
                Step::Standard,
                stop(words),
                // `origStemdict`: the default dictionary, which the
                // `(Version)` constructor passes whatever the version.
                Step::Deprecated(Stemmer::Dutch {
                    dictionary: Some(dutch_default_dictionary()),
                }),
            ],
        )
    }
}

fn norwegian(version: MatchVersion, given: Option<TermSet>) -> Chain {
    plain(
        version,
        stop_or(given, snowball_stop("norwegian")),
        snowball("Norwegian"),
    )
}

fn portuguese(version: MatchVersion, given: Option<TermSet>) -> Chain {
    let stemmer = if version.on_or_after(Lucene36) {
        Step::Factory("portugueselightstem", &[])
    } else {
        snowball("Portuguese")
    };
    plain(
        version,
        stop_or(given, snowball_stop("portuguese")),
        stemmer,
    )
}

fn romanian(version: MatchVersion, given: Option<TermSet>) -> Chain {
    plain(
        version,
        stop_or(given, commented("ro")),
        snowball("Romanian"),
    )
}

fn russian(version: MatchVersion, given: Option<TermSet>) -> Chain {
    if version.on_or_after(Lucene31) {
        return plain(
            version,
            stop_or(given, snowball_stop("russian")),
            snowball("Russian"),
        );
    }
    let words = stop_or(given, Source::Literal(stop_sets::RUSSIAN_30));
    Chain {
        persian_char_filter: false,
        tokenizer: Tokenizer::RussianLetter(version),
        steps: vec![Step::LowerCase, stop(words), snowball("Russian")],
    }
}

fn swedish(version: MatchVersion, given: Option<TermSet>) -> Chain {
    plain(
        version,
        stop_or(given, snowball_stop("swedish")),
        snowball("Swedish"),
    )
}

fn thai(version: MatchVersion, given: Option<TermSet>) -> Chain {
    let default = if version.on_or_after(Lucene36) {
        commented("th")
    } else {
        Source::Literal(stop_sets::ENGLISH)
    };
    let words = stop_or(given, default);
    let mut steps = vec![Step::Standard];
    if version.on_or_after(Lucene31) {
        steps.push(Step::LowerCase);
    }
    steps.extend([Step::Factory("thaiword", &[]), stop(words)]);
    Chain::standard(version, steps)
}

fn turkish(version: MatchVersion, given: Option<TermSet>) -> Chain {
    Chain::standard(
        version,
        vec![
            Step::Standard,
            Step::Factory("turkishlowercase", &[]),
            stop(stop_or(given, commented("tr"))),
            snowball("Turkish"),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::CLASSES;

    const PACKAGE: &str = "org.apache.lucene.analysis.";

    #[test]
    fn every_class_is_in_the_analysis_package_once() {
        for (at, class) in CLASSES.iter().enumerate() {
            assert!(class.name.starts_with(PACKAGE), "{}", class.name);
            assert!(
                CLASSES[at + 1..]
                    .iter()
                    .all(|other| other.name != class.name),
                "{} twice",
                class.name
            );
        }
    }
}
