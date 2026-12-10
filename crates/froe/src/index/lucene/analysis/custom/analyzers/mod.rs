//! `NodeStateAnalyzerFactory.createAnalyzerViaReflection`: an `Analyzer`
//! class of the `oak-lucene` bundle, named by the node's `class` property.
//!
//! Oak 1.90.0 (`NodeStateAnalyzerFactory.java`, lines 151–185 and 243–255):
//!
//! 1. `ClasspathResourceLoader.findClass(class, Analyzer.class)` —
//!    `Class.forName(name, true, loader).asSubclass(Analyzer.class)`, any
//!    exception wrapped as `RuntimeException("Cannot load class: " + name)`;
//! 2. `getVersion`: the node's `luceneMatchVersion`, else `LUCENE_47`;
//! 3. for a `StopwordAnalyzerBase` subclass with a `stopwords` child: that
//!    resource read by `WordlistLoader.getWordSet` (replacement-decoded,
//!    every line trimmed, none skipped);
//! 4. the public `(Version, CharArraySet)` constructor when stop words were
//!    read, else `(Version)`; reflection's exceptions wrapped as a
//!    `RuntimeException` reading `Error occurred while instantiating
//!    Analyzer for <class>`.
//!
//! The classes are those the bundle's class loader resolves: [`CLASSES`]
//! lists every `Analyzer` subclass the bundle embeds (the image's probe,
//! `GenVectors`' `probe.out`), with what each analyzer's
//! `createComponents` builds ([`recipes`]). A name outside that list is
//! only decided when no class loader could resolve it — the empty name and
//! names without a package; any other name could resolve through `OSGi`
//! imports froe cannot see, and is refused as unsupported.

mod legacy;
mod recipes;
mod stop_sets;
mod words;

use std::sync::Arc;

use super::chain::{AnalyzerKind, CustomAnalyzer};
use super::char_array_set::CharArraySet;
use super::definition::{AnalyzerNode, STOPWORDS, version_of};
use super::error::{AnalysisResult, JavaException};
use super::resources::blob_of;
use super::version::Version;
use super::word_lists::word_set_from_replacement_text;
use recipes::{ClassAnalyzer, Recipe};

/// One `Analyzer` subclass the bundle's class loader resolves.
pub(crate) struct AnalyzerClass {
    /// The binary class name.
    pub(crate) name: &'static str,
    /// Whether it extends `StopwordAnalyzerBase`.
    pub(crate) stop_base: bool,
    /// What its public `(Version)` constructor builds; `None` when it has
    /// no such constructor (and so no `(Version, CharArraySet)` one).
    pub(crate) recipe: Option<Recipe>,
}

/// A class without the constructors Oak looks for.
const fn without_constructor(name: &'static str, stop_base: bool) -> AnalyzerClass {
    AnalyzerClass {
        name,
        stop_base,
        recipe: None,
    }
}

/// A class with a `(Version)` constructor (and, when it extends
/// `StopwordAnalyzerBase`, a `(Version, CharArraySet)` one).
const fn with_recipe(name: &'static str, stop_base: bool, recipe: Recipe) -> AnalyzerClass {
    AnalyzerClass {
        name,
        stop_base,
        recipe: Some(recipe),
    }
}

/// The bundle's `Analyzer` subclasses: the image's probe of the embedded
/// jars, plus the abstract bases it does not list.
pub(crate) static CLASSES: &[AnalyzerClass] = &[
    with_recipe(
        "org.apache.jackrabbit.oak.plugins.index.lucene.OakAnalyzer",
        false,
        Recipe::Oak,
    ),
    without_constructor(
        "org.apache.jackrabbit.oak.plugins.index.lucene.util.SuggestHelper$1",
        false,
    ),
    without_constructor(
        "org.apache.jackrabbit.oak.plugins.index.lucene.util.TokenizerChain",
        false,
    ),
    without_constructor(
        "org.apache.jackrabbit.oak.plugins.index.lucene.util.fv.LSHAnalyzer",
        false,
    ),
    without_constructor("org.apache.lucene.analysis.Analyzer", false),
    without_constructor("org.apache.lucene.analysis.AnalyzerWrapper", false),
    without_constructor("org.apache.lucene.analysis.util.StopwordAnalyzerBase", true),
    with_recipe(
        "org.apache.lucene.analysis.ar.ArabicAnalyzer",
        true,
        Recipe::Arabic,
    ),
    with_recipe(
        "org.apache.lucene.analysis.bg.BulgarianAnalyzer",
        true,
        Recipe::Bulgarian,
    ),
    with_recipe(
        "org.apache.lucene.analysis.br.BrazilianAnalyzer",
        true,
        Recipe::Brazilian,
    ),
    with_recipe(
        "org.apache.lucene.analysis.ca.CatalanAnalyzer",
        true,
        Recipe::Catalan,
    ),
    with_recipe(
        "org.apache.lucene.analysis.cjk.CJKAnalyzer",
        true,
        Recipe::Cjk,
    ),
    with_recipe(
        "org.apache.lucene.analysis.ckb.SoraniAnalyzer",
        true,
        Recipe::Sorani,
    ),
    without_constructor("org.apache.lucene.analysis.cn.ChineseAnalyzer", false),
    without_constructor("org.apache.lucene.analysis.core.KeywordAnalyzer", false),
    with_recipe(
        "org.apache.lucene.analysis.core.SimpleAnalyzer",
        false,
        Recipe::Simple,
    ),
    with_recipe(
        "org.apache.lucene.analysis.core.StopAnalyzer",
        true,
        Recipe::Stop,
    ),
    with_recipe(
        "org.apache.lucene.analysis.core.WhitespaceAnalyzer",
        false,
        Recipe::Whitespace,
    ),
    with_recipe(
        "org.apache.lucene.analysis.cz.CzechAnalyzer",
        true,
        Recipe::Czech,
    ),
    with_recipe(
        "org.apache.lucene.analysis.da.DanishAnalyzer",
        true,
        Recipe::Danish,
    ),
    with_recipe(
        "org.apache.lucene.analysis.de.GermanAnalyzer",
        true,
        Recipe::German,
    ),
    with_recipe(
        "org.apache.lucene.analysis.el.GreekAnalyzer",
        true,
        Recipe::Greek,
    ),
    with_recipe(
        "org.apache.lucene.analysis.en.EnglishAnalyzer",
        true,
        Recipe::English,
    ),
    with_recipe(
        "org.apache.lucene.analysis.es.SpanishAnalyzer",
        true,
        Recipe::Spanish,
    ),
    with_recipe(
        "org.apache.lucene.analysis.eu.BasqueAnalyzer",
        true,
        Recipe::Basque,
    ),
    with_recipe(
        "org.apache.lucene.analysis.fa.PersianAnalyzer",
        true,
        Recipe::Persian,
    ),
    with_recipe(
        "org.apache.lucene.analysis.fi.FinnishAnalyzer",
        true,
        Recipe::Finnish,
    ),
    with_recipe(
        "org.apache.lucene.analysis.fr.FrenchAnalyzer",
        true,
        Recipe::French,
    ),
    with_recipe(
        "org.apache.lucene.analysis.ga.IrishAnalyzer",
        true,
        Recipe::Irish,
    ),
    with_recipe(
        "org.apache.lucene.analysis.gl.GalicianAnalyzer",
        true,
        Recipe::Galician,
    ),
    with_recipe(
        "org.apache.lucene.analysis.hi.HindiAnalyzer",
        true,
        Recipe::Hindi,
    ),
    with_recipe(
        "org.apache.lucene.analysis.hu.HungarianAnalyzer",
        true,
        Recipe::Hungarian,
    ),
    with_recipe(
        "org.apache.lucene.analysis.hy.ArmenianAnalyzer",
        true,
        Recipe::Armenian,
    ),
    with_recipe(
        "org.apache.lucene.analysis.id.IndonesianAnalyzer",
        true,
        Recipe::Indonesian,
    ),
    with_recipe(
        "org.apache.lucene.analysis.it.ItalianAnalyzer",
        true,
        Recipe::Italian,
    ),
    with_recipe(
        "org.apache.lucene.analysis.lv.LatvianAnalyzer",
        true,
        Recipe::Latvian,
    ),
    without_constructor(
        "org.apache.lucene.analysis.miscellaneous.LimitTokenCountAnalyzer",
        false,
    ),
    without_constructor(
        "org.apache.lucene.analysis.miscellaneous.PatternAnalyzer",
        false,
    ),
    without_constructor(
        "org.apache.lucene.analysis.miscellaneous.PerFieldAnalyzerWrapper",
        false,
    ),
    with_recipe(
        "org.apache.lucene.analysis.nl.DutchAnalyzer",
        false,
        Recipe::Dutch,
    ),
    with_recipe(
        "org.apache.lucene.analysis.no.NorwegianAnalyzer",
        true,
        Recipe::Norwegian,
    ),
    with_recipe(
        "org.apache.lucene.analysis.pt.PortugueseAnalyzer",
        true,
        Recipe::Portuguese,
    ),
    without_constructor(
        "org.apache.lucene.analysis.query.QueryAutoStopWordAnalyzer",
        false,
    ),
    with_recipe(
        "org.apache.lucene.analysis.ro.RomanianAnalyzer",
        true,
        Recipe::Romanian,
    ),
    with_recipe(
        "org.apache.lucene.analysis.ru.RussianAnalyzer",
        true,
        Recipe::Russian,
    ),
    with_recipe(
        "org.apache.lucene.analysis.shingle.ShingleAnalyzerWrapper",
        false,
        Recipe::Shingle,
    ),
    without_constructor(
        "org.apache.lucene.analysis.snowball.SnowballAnalyzer",
        false,
    ),
    with_recipe(
        "org.apache.lucene.analysis.standard.ClassicAnalyzer",
        true,
        Recipe::Classic,
    ),
    with_recipe(
        "org.apache.lucene.analysis.standard.StandardAnalyzer",
        true,
        Recipe::Standard,
    ),
    with_recipe(
        "org.apache.lucene.analysis.standard.UAX29URLEmailAnalyzer",
        true,
        Recipe::UrlEmail,
    ),
    with_recipe(
        "org.apache.lucene.analysis.sv.SwedishAnalyzer",
        true,
        Recipe::Swedish,
    ),
    without_constructor(
        "org.apache.lucene.analysis.synonym.FSTSynonymFilterFactory$1",
        false,
    ),
    with_recipe(
        "org.apache.lucene.analysis.th.ThaiAnalyzer",
        true,
        Recipe::Thai,
    ),
    with_recipe(
        "org.apache.lucene.analysis.tr.TurkishAnalyzer",
        true,
        Recipe::Turkish,
    ),
    without_constructor("org.apache.lucene.collation.CollationKeyAnalyzer", false),
    without_constructor(
        "org.apache.lucene.search.suggest.analyzing.AnalyzingInfixSuggester$1",
        false,
    ),
    without_constructor(
        "org.apache.lucene.search.suggest.analyzing.FreeTextSuggester$1",
        false,
    ),
];

/// `org.apache.lucene.util.Version`'s binary name, for the messages.
const VERSION_CLASS: &str = "org.apache.lucene.util.Version";
/// `CharArraySet`'s binary name, for the messages.
const CHAR_ARRAY_SET_CLASS: &str = "org.apache.lucene.analysis.util.CharArraySet";

/// `findClass`: the class, or the `RuntimeException` it raises.
///
/// # Panics
///
/// Never: `osgi::find_class` accepts a class only when [`CLASSES`] lists
/// its name, and any other class is its `ClassCastException`.
fn find_class(name: Option<&str>) -> AnalysisResult<&'static AnalyzerClass> {
    let Some(name) = name else {
        return Err(JavaException::runtime("Cannot load class: null")
            .caused_by(JavaException::null_pointer())
            .into());
    };
    let class = super::osgi::find_class(name, |class| {
        class.in_oak_lucene() && CLASSES.iter().any(|known| known.name == class.name)
    })?;
    Ok(CLASSES
        .iter()
        .find(|known| known.name == class.name)
        .expect("find_class accepted only a class CLASSES lists"))
}

/// `loadStopwordSet(node.getChildNode("stopwords"), "stopwords", version)`.
fn load_stopwords(node: &AnalyzerNode, version: Version) -> AnalysisResult<CharArraySet> {
    let bytes = blob_of(node, STOPWORDS)?;
    Ok(word_set_from_replacement_text(&bytes, version))
}

/// The `NoSuchMethodException` of `getConstructor`, wrapped.
fn missing_constructor(class: &AnalyzerClass, with_stopwords: bool) -> JavaException {
    let parameters = if with_stopwords {
        format!("{VERSION_CLASS},{CHAR_ARRAY_SET_CLASS}")
    } else {
        VERSION_CLASS.to_owned()
    };
    JavaException::runtime(format!(
        "Error occurred while instantiating Analyzer for class {}",
        class.name
    ))
    .caused_by(JavaException::new(
        "java.lang.NoSuchMethodException",
        format!("{}.<init>({parameters})", class.name),
    ))
}

/// Builds the analyzer a `class` node names.
pub(crate) fn create_via_reflection(node: &AnalyzerNode) -> AnalysisResult<CustomAnalyzer> {
    let class = find_class(node.string(super::definition::CLASS))?;
    let version = version_of(node)?;
    let stopwords = match node.child(STOPWORDS) {
        Some(child) if class.stop_base => Some(load_stopwords(child, version)?),
        _ => None,
    };
    let Some(recipe) = class.recipe else {
        return Err(missing_constructor(class, stopwords.is_some()).into());
    };
    let stopwords = match stopwords {
        Some(words) => words,
        None => stop_sets::load(recipe.default_stop_source(version))?,
    };
    Ok(CustomAnalyzer {
        kind: AnalyzerKind::Class(Box::new(ClassAnalyzer::new(
            recipe,
            version,
            Arc::new(stopwords),
        ))),
    })
}
