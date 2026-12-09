//! The 85 token filter factories of the bundle's SPI.

mod cjk;
mod collation;
mod common_grams;
mod compound;
mod core;
mod filtering;
mod folding;
mod java_pattern;
mod language_case;
mod miscellaneous;
mod ngram;
pub(crate) mod pattern;
mod payloads;
mod position;
mod reverse;
pub(crate) mod shingle;
pub(crate) mod standard;
mod synonym;
mod thai;
mod word_delimiter;
pub(crate) use core::stop_filter;
pub(crate) use language_case::ElisionFilter;
pub(crate) use thai::WordBreakIterator;

use super::factory::TokenFilterFactory;
use super::registry::{Constructor, Entry};

/// One entry, in a line.
const fn entry(
    name: &'static str,
    class_name: &'static str,
    construct: Option<Constructor<dyn TokenFilterFactory>>,
) -> Entry<dyn TokenFilterFactory> {
    Entry {
        name,
        class_name,
        construct,
    }
}

/// `META-INF/services/org.apache.lucene.analysis.util.TokenFilterFactory`, in
/// order. `None` marks the stemmers and language normalizers, which are
/// ported elsewhere.
#[rustfmt::skip]
pub(crate) static ENTRIES: &[Entry<dyn TokenFilterFactory>] = &[
    entry("arabicnormalization", "org.apache.lucene.analysis.ar.ArabicNormalizationFilterFactory", None),
    entry("arabicstem", "org.apache.lucene.analysis.ar.ArabicStemFilterFactory", None),
    entry("bulgarianstem", "org.apache.lucene.analysis.bg.BulgarianStemFilterFactory", None),
    entry("brazilianstem", "org.apache.lucene.analysis.br.BrazilianStemFilterFactory", None),
    entry("cjkbigram", "org.apache.lucene.analysis.cjk.CJKBigramFilterFactory", Some(cjk::CjkBigramFilterFactory::construct)),
    entry("cjkwidth", "org.apache.lucene.analysis.cjk.CJKWidthFilterFactory", Some(cjk::CjkWidthFilterFactory::construct)),
    entry("chinese", "org.apache.lucene.analysis.cn.ChineseFilterFactory", Some(cjk::ChineseFilterFactory::construct)),
    entry("soraninormalization", "org.apache.lucene.analysis.ckb.SoraniNormalizationFilterFactory", None),
    entry("soranistem", "org.apache.lucene.analysis.ckb.SoraniStemFilterFactory", None),
    entry("commongrams", "org.apache.lucene.analysis.commongrams.CommonGramsFilterFactory", Some(common_grams::CommonGramsFilterFactory::construct)),
    entry("commongramsquery", "org.apache.lucene.analysis.commongrams.CommonGramsQueryFilterFactory", Some(common_grams::CommonGramsFilterFactory::construct_query)),
    entry("dictionarycompoundword", "org.apache.lucene.analysis.compound.DictionaryCompoundWordTokenFilterFactory", Some(compound::DictionaryCompoundWordTokenFilterFactory::construct)),
    entry("hyphenationcompoundword", "org.apache.lucene.analysis.compound.HyphenationCompoundWordTokenFilterFactory", Some(compound::HyphenationCompoundWordTokenFilterFactory::construct)),
    entry("lowercase", "org.apache.lucene.analysis.core.LowerCaseFilterFactory", Some(core::LowerCaseFilterFactory::construct)),
    entry("stop", "org.apache.lucene.analysis.core.StopFilterFactory", Some(core::StopFilterFactory::construct)),
    entry("type", "org.apache.lucene.analysis.core.TypeTokenFilterFactory", Some(core::TypeTokenFilterFactory::construct)),
    entry("czechstem", "org.apache.lucene.analysis.cz.CzechStemFilterFactory", None),
    entry("germanlightstem", "org.apache.lucene.analysis.de.GermanLightStemFilterFactory", None),
    entry("germanminimalstem", "org.apache.lucene.analysis.de.GermanMinimalStemFilterFactory", None),
    entry("germannormalization", "org.apache.lucene.analysis.de.GermanNormalizationFilterFactory", None),
    entry("germanstem", "org.apache.lucene.analysis.de.GermanStemFilterFactory", None),
    entry("greeklowercase", "org.apache.lucene.analysis.el.GreekLowerCaseFilterFactory", Some(language_case::CaseFilterFactory::construct_greek)),
    entry("greekstem", "org.apache.lucene.analysis.el.GreekStemFilterFactory", None),
    entry("englishminimalstem", "org.apache.lucene.analysis.en.EnglishMinimalStemFilterFactory", None),
    entry("englishpossessive", "org.apache.lucene.analysis.en.EnglishPossessiveFilterFactory", Some(language_case::CaseFilterFactory::construct_english_possessive)),
    entry("kstem", "org.apache.lucene.analysis.en.KStemFilterFactory", None),
    entry("porterstem", "org.apache.lucene.analysis.en.PorterStemFilterFactory", None),
    entry("spanishlightstem", "org.apache.lucene.analysis.es.SpanishLightStemFilterFactory", None),
    entry("persiannormalization", "org.apache.lucene.analysis.fa.PersianNormalizationFilterFactory", None),
    entry("finnishlightstem", "org.apache.lucene.analysis.fi.FinnishLightStemFilterFactory", None),
    entry("frenchlightstem", "org.apache.lucene.analysis.fr.FrenchLightStemFilterFactory", None),
    entry("frenchminimalstem", "org.apache.lucene.analysis.fr.FrenchMinimalStemFilterFactory", None),
    entry("irishlowercase", "org.apache.lucene.analysis.ga.IrishLowerCaseFilterFactory", Some(language_case::CaseFilterFactory::construct_irish)),
    entry("galicianminimalstem", "org.apache.lucene.analysis.gl.GalicianMinimalStemFilterFactory", None),
    entry("galicianstem", "org.apache.lucene.analysis.gl.GalicianStemFilterFactory", None),
    entry("hindinormalization", "org.apache.lucene.analysis.hi.HindiNormalizationFilterFactory", None),
    entry("hindistem", "org.apache.lucene.analysis.hi.HindiStemFilterFactory", None),
    entry("hungarianlightstem", "org.apache.lucene.analysis.hu.HungarianLightStemFilterFactory", None),
    entry("hunspellstem", "org.apache.lucene.analysis.hunspell.HunspellStemFilterFactory", None),
    entry("indonesianstem", "org.apache.lucene.analysis.id.IndonesianStemFilterFactory", None),
    entry("indicnormalization", "org.apache.lucene.analysis.in.IndicNormalizationFilterFactory", None),
    entry("italianlightstem", "org.apache.lucene.analysis.it.ItalianLightStemFilterFactory", None),
    entry("latvianstem", "org.apache.lucene.analysis.lv.LatvianStemFilterFactory", None),
    entry("asciifolding", "org.apache.lucene.analysis.miscellaneous.ASCIIFoldingFilterFactory", Some(folding::AsciiFoldingFilterFactory::construct)),
    entry("capitalization", "org.apache.lucene.analysis.miscellaneous.CapitalizationFilterFactory", Some(folding::CapitalizationFilterFactory::construct)),
    entry("codepointcount", "org.apache.lucene.analysis.miscellaneous.CodepointCountFilterFactory", Some(miscellaneous::LengthFilterFactory::construct_code_point_count)),
    entry("hyphenatedwords", "org.apache.lucene.analysis.miscellaneous.HyphenatedWordsFilterFactory", Some(miscellaneous::PlainFilterFactory::construct_hyphenated_words)),
    entry("keepword", "org.apache.lucene.analysis.miscellaneous.KeepWordFilterFactory", Some(miscellaneous::KeepWordFilterFactory::construct)),
    entry("keywordmarker", "org.apache.lucene.analysis.miscellaneous.KeywordMarkerFilterFactory", Some(miscellaneous::KeywordMarkerFilterFactory::construct)),
    entry("keywordrepeat", "org.apache.lucene.analysis.miscellaneous.KeywordRepeatFilterFactory", Some(miscellaneous::PlainFilterFactory::construct_keyword_repeat)),
    entry("length", "org.apache.lucene.analysis.miscellaneous.LengthFilterFactory", Some(miscellaneous::LengthFilterFactory::construct_length)),
    entry("limittokencount", "org.apache.lucene.analysis.miscellaneous.LimitTokenCountFilterFactory", Some(miscellaneous::LimitFilterFactory::construct_count)),
    entry("limittokenposition", "org.apache.lucene.analysis.miscellaneous.LimitTokenPositionFilterFactory", Some(miscellaneous::LimitFilterFactory::construct_position)),
    entry("removeduplicates", "org.apache.lucene.analysis.miscellaneous.RemoveDuplicatesTokenFilterFactory", Some(miscellaneous::PlainFilterFactory::construct_remove_duplicates)),
    entry("stemmeroverride", "org.apache.lucene.analysis.miscellaneous.StemmerOverrideFilterFactory", None),
    entry("trim", "org.apache.lucene.analysis.miscellaneous.TrimFilterFactory", Some(miscellaneous::TrimFilterFactory::construct)),
    entry("worddelimiter", "org.apache.lucene.analysis.miscellaneous.WordDelimiterFilterFactory", Some(word_delimiter::WordDelimiterFilterFactory::construct)),
    entry("scandinavianfolding", "org.apache.lucene.analysis.miscellaneous.ScandinavianFoldingFilterFactory", Some(folding::ScandinavianFoldingFilterFactory::construct)),
    entry("scandinaviannormalization", "org.apache.lucene.analysis.miscellaneous.ScandinavianNormalizationFilterFactory", None),
    entry("edgengram", "org.apache.lucene.analysis.ngram.EdgeNGramFilterFactory", Some(ngram::NGramFilterFactory::construct_edge)),
    entry("ngram", "org.apache.lucene.analysis.ngram.NGramFilterFactory", Some(ngram::NGramFilterFactory::construct_ngram)),
    entry("norwegianlightstem", "org.apache.lucene.analysis.no.NorwegianLightStemFilterFactory", None),
    entry("norwegianminimalstem", "org.apache.lucene.analysis.no.NorwegianMinimalStemFilterFactory", None),
    entry("patternreplace", "org.apache.lucene.analysis.pattern.PatternReplaceFilterFactory", Some(pattern::PatternFactory::construct_replace_filter)),
    entry("patterncapturegroup", "org.apache.lucene.analysis.pattern.PatternCaptureGroupFilterFactory", Some(pattern::PatternFactory::construct_capture_group_filter)),
    entry("delimitedpayload", "org.apache.lucene.analysis.payloads.DelimitedPayloadTokenFilterFactory", Some(payloads::DelimitedPayloadTokenFilterFactory::construct)),
    entry("numericpayload", "org.apache.lucene.analysis.payloads.NumericPayloadTokenFilterFactory", Some(payloads::NumericPayloadTokenFilterFactory::construct)),
    entry("tokenoffsetpayload", "org.apache.lucene.analysis.payloads.TokenOffsetPayloadTokenFilterFactory", Some(payloads::PlainPayloadFilterFactory::token_offset)),
    entry("typeaspayload", "org.apache.lucene.analysis.payloads.TypeAsPayloadTokenFilterFactory", Some(payloads::PlainPayloadFilterFactory::type_as)),
    entry("position", "org.apache.lucene.analysis.position.PositionFilterFactory", Some(position::PositionFilterFactory::construct)),
    entry("portugueselightstem", "org.apache.lucene.analysis.pt.PortugueseLightStemFilterFactory", None),
    entry("portugueseminimalstem", "org.apache.lucene.analysis.pt.PortugueseMinimalStemFilterFactory", None),
    entry("portuguesestem", "org.apache.lucene.analysis.pt.PortugueseStemFilterFactory", None),
    entry("reversestring", "org.apache.lucene.analysis.reverse.ReverseStringFilterFactory", Some(reverse::ReverseStringFilterFactory::construct)),
    entry("russianlightstem", "org.apache.lucene.analysis.ru.RussianLightStemFilterFactory", None),
    entry("shingle", "org.apache.lucene.analysis.shingle.ShingleFilterFactory", Some(shingle::ShingleFilterFactory::construct)),
    entry("snowballporter", "org.apache.lucene.analysis.snowball.SnowballPorterFilterFactory", None),
    entry("classic", "org.apache.lucene.analysis.standard.ClassicFilterFactory", Some(standard::ClassicFilterFactory::classic)),
    entry("standard", "org.apache.lucene.analysis.standard.StandardFilterFactory", Some(standard::ClassicFilterFactory::standard)),
    entry("swedishlightstem", "org.apache.lucene.analysis.sv.SwedishLightStemFilterFactory", None),
    entry("synonym", "org.apache.lucene.analysis.synonym.SynonymFilterFactory", Some(synonym::SynonymFilterFactory::construct)),
    entry("thaiword", "org.apache.lucene.analysis.th.ThaiWordFilterFactory", Some(thai::ThaiWordFilterFactory::construct)),
    entry("turkishlowercase", "org.apache.lucene.analysis.tr.TurkishLowerCaseFilterFactory", Some(language_case::CaseFilterFactory::construct_turkish)),
    entry("elision", "org.apache.lucene.analysis.util.ElisionFilterFactory", Some(language_case::ElisionFilterFactory::construct)),
    entry("collationkey", "org.apache.lucene.collation.CollationKeyFilterFactory", Some(collation::CollationKeyFilterFactory::construct)),
];
