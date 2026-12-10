//! The 85 token filter factories of the bundle's SPI.

mod cjk;
mod collation;
mod common_grams;
mod compound;
mod core;
mod filtering;
mod folding;
mod java_pattern;
pub(crate) use java_pattern::syntax_message;
mod language_case;
mod language_filters;
mod miscellaneous;
mod ngram;
pub(crate) mod pattern;
mod payloads;
mod position;
mod reverse;
pub(crate) mod shingle;
pub(crate) mod standard;
mod stemmer_override;
mod synonym;
mod thai;
mod word_delimiter;
pub(crate) use core::stop_filter;
pub(crate) use language_case::ElisionFilter;
pub(crate) use thai::{ThaiWordBreaker, WordBreakIterator};

use super::factory::TokenFilterFactory;
use super::registry::{Constructor, Entry};
use language_filters::language_constructor;

/// One entry, in a line.
const fn entry(
    name: &'static str,
    class_name: &'static str,
    construct: Constructor<dyn TokenFilterFactory>,
) -> Entry<dyn TokenFilterFactory> {
    Entry {
        name,
        class_name,
        construct,
    }
}

/// `META-INF/services/org.apache.lucene.analysis.util.TokenFilterFactory`, in
/// order. The stemmers and language normalizers are `language`'s, built
/// through [`language_filters`]; `stemmeroverride` is ported here.
#[rustfmt::skip]
pub(crate) static ENTRIES: &[Entry<dyn TokenFilterFactory>] = &[
    entry("arabicnormalization", "org.apache.lucene.analysis.ar.ArabicNormalizationFilterFactory", language_constructor!("arabicnormalization")),
    entry("arabicstem", "org.apache.lucene.analysis.ar.ArabicStemFilterFactory", language_constructor!("arabicstem")),
    entry("bulgarianstem", "org.apache.lucene.analysis.bg.BulgarianStemFilterFactory", language_constructor!("bulgarianstem")),
    entry("brazilianstem", "org.apache.lucene.analysis.br.BrazilianStemFilterFactory", language_constructor!("brazilianstem")),
    entry("cjkbigram", "org.apache.lucene.analysis.cjk.CJKBigramFilterFactory", cjk::CjkBigramFilterFactory::construct),
    entry("cjkwidth", "org.apache.lucene.analysis.cjk.CJKWidthFilterFactory", cjk::CjkWidthFilterFactory::construct),
    entry("chinese", "org.apache.lucene.analysis.cn.ChineseFilterFactory", cjk::ChineseFilterFactory::construct),
    entry("soraninormalization", "org.apache.lucene.analysis.ckb.SoraniNormalizationFilterFactory", language_constructor!("soraninormalization")),
    entry("soranistem", "org.apache.lucene.analysis.ckb.SoraniStemFilterFactory", language_constructor!("soranistem")),
    entry("commongrams", "org.apache.lucene.analysis.commongrams.CommonGramsFilterFactory", common_grams::CommonGramsFilterFactory::construct),
    entry("commongramsquery", "org.apache.lucene.analysis.commongrams.CommonGramsQueryFilterFactory", common_grams::CommonGramsFilterFactory::construct_query),
    entry("dictionarycompoundword", "org.apache.lucene.analysis.compound.DictionaryCompoundWordTokenFilterFactory", compound::DictionaryCompoundWordTokenFilterFactory::construct),
    entry("hyphenationcompoundword", "org.apache.lucene.analysis.compound.HyphenationCompoundWordTokenFilterFactory", compound::HyphenationCompoundWordTokenFilterFactory::construct),
    entry("lowercase", "org.apache.lucene.analysis.core.LowerCaseFilterFactory", core::LowerCaseFilterFactory::construct),
    entry("stop", "org.apache.lucene.analysis.core.StopFilterFactory", core::StopFilterFactory::construct),
    entry("type", "org.apache.lucene.analysis.core.TypeTokenFilterFactory", core::TypeTokenFilterFactory::construct),
    entry("czechstem", "org.apache.lucene.analysis.cz.CzechStemFilterFactory", language_constructor!("czechstem")),
    entry("germanlightstem", "org.apache.lucene.analysis.de.GermanLightStemFilterFactory", language_constructor!("germanlightstem")),
    entry("germanminimalstem", "org.apache.lucene.analysis.de.GermanMinimalStemFilterFactory", language_constructor!("germanminimalstem")),
    entry("germannormalization", "org.apache.lucene.analysis.de.GermanNormalizationFilterFactory", language_constructor!("germannormalization")),
    entry("germanstem", "org.apache.lucene.analysis.de.GermanStemFilterFactory", language_constructor!("germanstem")),
    entry("greeklowercase", "org.apache.lucene.analysis.el.GreekLowerCaseFilterFactory", language_case::CaseFilterFactory::construct_greek),
    entry("greekstem", "org.apache.lucene.analysis.el.GreekStemFilterFactory", language_constructor!("greekstem")),
    entry("englishminimalstem", "org.apache.lucene.analysis.en.EnglishMinimalStemFilterFactory", language_constructor!("englishminimalstem")),
    entry("englishpossessive", "org.apache.lucene.analysis.en.EnglishPossessiveFilterFactory", language_case::CaseFilterFactory::construct_english_possessive),
    entry("kstem", "org.apache.lucene.analysis.en.KStemFilterFactory", language_constructor!("kstem")),
    entry("porterstem", "org.apache.lucene.analysis.en.PorterStemFilterFactory", language_constructor!("porterstem")),
    entry("spanishlightstem", "org.apache.lucene.analysis.es.SpanishLightStemFilterFactory", language_constructor!("spanishlightstem")),
    entry("persiannormalization", "org.apache.lucene.analysis.fa.PersianNormalizationFilterFactory", language_constructor!("persiannormalization")),
    entry("finnishlightstem", "org.apache.lucene.analysis.fi.FinnishLightStemFilterFactory", language_constructor!("finnishlightstem")),
    entry("frenchlightstem", "org.apache.lucene.analysis.fr.FrenchLightStemFilterFactory", language_constructor!("frenchlightstem")),
    entry("frenchminimalstem", "org.apache.lucene.analysis.fr.FrenchMinimalStemFilterFactory", language_constructor!("frenchminimalstem")),
    entry("irishlowercase", "org.apache.lucene.analysis.ga.IrishLowerCaseFilterFactory", language_case::CaseFilterFactory::construct_irish),
    entry("galicianminimalstem", "org.apache.lucene.analysis.gl.GalicianMinimalStemFilterFactory", language_constructor!("galicianminimalstem")),
    entry("galicianstem", "org.apache.lucene.analysis.gl.GalicianStemFilterFactory", language_constructor!("galicianstem")),
    entry("hindinormalization", "org.apache.lucene.analysis.hi.HindiNormalizationFilterFactory", language_constructor!("hindinormalization")),
    entry("hindistem", "org.apache.lucene.analysis.hi.HindiStemFilterFactory", language_constructor!("hindistem")),
    entry("hungarianlightstem", "org.apache.lucene.analysis.hu.HungarianLightStemFilterFactory", language_constructor!("hungarianlightstem")),
    entry("hunspellstem", "org.apache.lucene.analysis.hunspell.HunspellStemFilterFactory", language_constructor!("hunspellstem")),
    entry("indonesianstem", "org.apache.lucene.analysis.id.IndonesianStemFilterFactory", language_constructor!("indonesianstem")),
    entry("indicnormalization", "org.apache.lucene.analysis.in.IndicNormalizationFilterFactory", language_constructor!("indicnormalization")),
    entry("italianlightstem", "org.apache.lucene.analysis.it.ItalianLightStemFilterFactory", language_constructor!("italianlightstem")),
    entry("latvianstem", "org.apache.lucene.analysis.lv.LatvianStemFilterFactory", language_constructor!("latvianstem")),
    entry("asciifolding", "org.apache.lucene.analysis.miscellaneous.ASCIIFoldingFilterFactory", folding::AsciiFoldingFilterFactory::construct),
    entry("capitalization", "org.apache.lucene.analysis.miscellaneous.CapitalizationFilterFactory", folding::CapitalizationFilterFactory::construct),
    entry("codepointcount", "org.apache.lucene.analysis.miscellaneous.CodepointCountFilterFactory", miscellaneous::LengthFilterFactory::construct_code_point_count),
    entry("hyphenatedwords", "org.apache.lucene.analysis.miscellaneous.HyphenatedWordsFilterFactory", miscellaneous::PlainFilterFactory::construct_hyphenated_words),
    entry("keepword", "org.apache.lucene.analysis.miscellaneous.KeepWordFilterFactory", miscellaneous::KeepWordFilterFactory::construct),
    entry("keywordmarker", "org.apache.lucene.analysis.miscellaneous.KeywordMarkerFilterFactory", miscellaneous::KeywordMarkerFilterFactory::construct),
    entry("keywordrepeat", "org.apache.lucene.analysis.miscellaneous.KeywordRepeatFilterFactory", miscellaneous::PlainFilterFactory::construct_keyword_repeat),
    entry("length", "org.apache.lucene.analysis.miscellaneous.LengthFilterFactory", miscellaneous::LengthFilterFactory::construct_length),
    entry("limittokencount", "org.apache.lucene.analysis.miscellaneous.LimitTokenCountFilterFactory", miscellaneous::LimitFilterFactory::construct_count),
    entry("limittokenposition", "org.apache.lucene.analysis.miscellaneous.LimitTokenPositionFilterFactory", miscellaneous::LimitFilterFactory::construct_position),
    entry("removeduplicates", "org.apache.lucene.analysis.miscellaneous.RemoveDuplicatesTokenFilterFactory", miscellaneous::PlainFilterFactory::construct_remove_duplicates),
    entry("stemmeroverride", "org.apache.lucene.analysis.miscellaneous.StemmerOverrideFilterFactory", stemmer_override::StemmerOverrideFilterFactory::construct),
    entry("trim", "org.apache.lucene.analysis.miscellaneous.TrimFilterFactory", miscellaneous::TrimFilterFactory::construct),
    entry("worddelimiter", "org.apache.lucene.analysis.miscellaneous.WordDelimiterFilterFactory", word_delimiter::WordDelimiterFilterFactory::construct),
    entry("scandinavianfolding", "org.apache.lucene.analysis.miscellaneous.ScandinavianFoldingFilterFactory", folding::ScandinavianFoldingFilterFactory::construct),
    entry("scandinaviannormalization", "org.apache.lucene.analysis.miscellaneous.ScandinavianNormalizationFilterFactory", language_constructor!("scandinaviannormalization")),
    entry("edgengram", "org.apache.lucene.analysis.ngram.EdgeNGramFilterFactory", ngram::NGramFilterFactory::construct_edge),
    entry("ngram", "org.apache.lucene.analysis.ngram.NGramFilterFactory", ngram::NGramFilterFactory::construct_ngram),
    entry("norwegianlightstem", "org.apache.lucene.analysis.no.NorwegianLightStemFilterFactory", language_constructor!("norwegianlightstem")),
    entry("norwegianminimalstem", "org.apache.lucene.analysis.no.NorwegianMinimalStemFilterFactory", language_constructor!("norwegianminimalstem")),
    entry("patternreplace", "org.apache.lucene.analysis.pattern.PatternReplaceFilterFactory", pattern::PatternFactory::construct_replace_filter),
    entry("patterncapturegroup", "org.apache.lucene.analysis.pattern.PatternCaptureGroupFilterFactory", pattern::PatternFactory::construct_capture_group_filter),
    entry("delimitedpayload", "org.apache.lucene.analysis.payloads.DelimitedPayloadTokenFilterFactory", payloads::DelimitedPayloadTokenFilterFactory::construct),
    entry("numericpayload", "org.apache.lucene.analysis.payloads.NumericPayloadTokenFilterFactory", payloads::NumericPayloadTokenFilterFactory::construct),
    entry("tokenoffsetpayload", "org.apache.lucene.analysis.payloads.TokenOffsetPayloadTokenFilterFactory", payloads::PlainPayloadFilterFactory::token_offset),
    entry("typeaspayload", "org.apache.lucene.analysis.payloads.TypeAsPayloadTokenFilterFactory", payloads::PlainPayloadFilterFactory::type_as),
    entry("position", "org.apache.lucene.analysis.position.PositionFilterFactory", position::PositionFilterFactory::construct),
    entry("portugueselightstem", "org.apache.lucene.analysis.pt.PortugueseLightStemFilterFactory", language_constructor!("portugueselightstem")),
    entry("portugueseminimalstem", "org.apache.lucene.analysis.pt.PortugueseMinimalStemFilterFactory", language_constructor!("portugueseminimalstem")),
    entry("portuguesestem", "org.apache.lucene.analysis.pt.PortugueseStemFilterFactory", language_constructor!("portuguesestem")),
    entry("reversestring", "org.apache.lucene.analysis.reverse.ReverseStringFilterFactory", reverse::ReverseStringFilterFactory::construct),
    entry("russianlightstem", "org.apache.lucene.analysis.ru.RussianLightStemFilterFactory", language_constructor!("russianlightstem")),
    entry("shingle", "org.apache.lucene.analysis.shingle.ShingleFilterFactory", shingle::ShingleFilterFactory::construct),
    entry("snowballporter", "org.apache.lucene.analysis.snowball.SnowballPorterFilterFactory", language_constructor!("snowballporter")),
    entry("classic", "org.apache.lucene.analysis.standard.ClassicFilterFactory", standard::ClassicFilterFactory::classic),
    entry("standard", "org.apache.lucene.analysis.standard.StandardFilterFactory", standard::ClassicFilterFactory::standard),
    entry("swedishlightstem", "org.apache.lucene.analysis.sv.SwedishLightStemFilterFactory", language_constructor!("swedishlightstem")),
    entry("synonym", "org.apache.lucene.analysis.synonym.SynonymFilterFactory", synonym::SynonymFilterFactory::construct),
    entry("thaiword", "org.apache.lucene.analysis.th.ThaiWordFilterFactory", thai::ThaiWordFilterFactory::construct),
    entry("turkishlowercase", "org.apache.lucene.analysis.tr.TurkishLowerCaseFilterFactory", language_case::CaseFilterFactory::construct_turkish),
    entry("elision", "org.apache.lucene.analysis.util.ElisionFilterFactory", language_case::ElisionFilterFactory::construct),
    entry("collationkey", "org.apache.lucene.collation.CollationKeyFilterFactory", collation::CollationKeyFilterFactory::construct),
];
