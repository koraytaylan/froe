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
    construct: Option<Constructor<dyn TokenFilterFactory>>,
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
    entry("arabicnormalization", "org.apache.lucene.analysis.ar.ArabicNormalizationFilterFactory", Some(language_constructor!("arabicnormalization"))),
    entry("arabicstem", "org.apache.lucene.analysis.ar.ArabicStemFilterFactory", Some(language_constructor!("arabicstem"))),
    entry("bulgarianstem", "org.apache.lucene.analysis.bg.BulgarianStemFilterFactory", Some(language_constructor!("bulgarianstem"))),
    entry("brazilianstem", "org.apache.lucene.analysis.br.BrazilianStemFilterFactory", Some(language_constructor!("brazilianstem"))),
    entry("cjkbigram", "org.apache.lucene.analysis.cjk.CJKBigramFilterFactory", Some(cjk::CjkBigramFilterFactory::construct)),
    entry("cjkwidth", "org.apache.lucene.analysis.cjk.CJKWidthFilterFactory", Some(cjk::CjkWidthFilterFactory::construct)),
    entry("chinese", "org.apache.lucene.analysis.cn.ChineseFilterFactory", Some(cjk::ChineseFilterFactory::construct)),
    entry("soraninormalization", "org.apache.lucene.analysis.ckb.SoraniNormalizationFilterFactory", Some(language_constructor!("soraninormalization"))),
    entry("soranistem", "org.apache.lucene.analysis.ckb.SoraniStemFilterFactory", Some(language_constructor!("soranistem"))),
    entry("commongrams", "org.apache.lucene.analysis.commongrams.CommonGramsFilterFactory", Some(common_grams::CommonGramsFilterFactory::construct)),
    entry("commongramsquery", "org.apache.lucene.analysis.commongrams.CommonGramsQueryFilterFactory", Some(common_grams::CommonGramsFilterFactory::construct_query)),
    entry("dictionarycompoundword", "org.apache.lucene.analysis.compound.DictionaryCompoundWordTokenFilterFactory", Some(compound::DictionaryCompoundWordTokenFilterFactory::construct)),
    entry("hyphenationcompoundword", "org.apache.lucene.analysis.compound.HyphenationCompoundWordTokenFilterFactory", Some(compound::HyphenationCompoundWordTokenFilterFactory::construct)),
    entry("lowercase", "org.apache.lucene.analysis.core.LowerCaseFilterFactory", Some(core::LowerCaseFilterFactory::construct)),
    entry("stop", "org.apache.lucene.analysis.core.StopFilterFactory", Some(core::StopFilterFactory::construct)),
    entry("type", "org.apache.lucene.analysis.core.TypeTokenFilterFactory", Some(core::TypeTokenFilterFactory::construct)),
    entry("czechstem", "org.apache.lucene.analysis.cz.CzechStemFilterFactory", Some(language_constructor!("czechstem"))),
    entry("germanlightstem", "org.apache.lucene.analysis.de.GermanLightStemFilterFactory", Some(language_constructor!("germanlightstem"))),
    entry("germanminimalstem", "org.apache.lucene.analysis.de.GermanMinimalStemFilterFactory", Some(language_constructor!("germanminimalstem"))),
    entry("germannormalization", "org.apache.lucene.analysis.de.GermanNormalizationFilterFactory", Some(language_constructor!("germannormalization"))),
    entry("germanstem", "org.apache.lucene.analysis.de.GermanStemFilterFactory", Some(language_constructor!("germanstem"))),
    entry("greeklowercase", "org.apache.lucene.analysis.el.GreekLowerCaseFilterFactory", Some(language_case::CaseFilterFactory::construct_greek)),
    entry("greekstem", "org.apache.lucene.analysis.el.GreekStemFilterFactory", Some(language_constructor!("greekstem"))),
    entry("englishminimalstem", "org.apache.lucene.analysis.en.EnglishMinimalStemFilterFactory", Some(language_constructor!("englishminimalstem"))),
    entry("englishpossessive", "org.apache.lucene.analysis.en.EnglishPossessiveFilterFactory", Some(language_case::CaseFilterFactory::construct_english_possessive)),
    entry("kstem", "org.apache.lucene.analysis.en.KStemFilterFactory", Some(language_constructor!("kstem"))),
    entry("porterstem", "org.apache.lucene.analysis.en.PorterStemFilterFactory", Some(language_constructor!("porterstem"))),
    entry("spanishlightstem", "org.apache.lucene.analysis.es.SpanishLightStemFilterFactory", Some(language_constructor!("spanishlightstem"))),
    entry("persiannormalization", "org.apache.lucene.analysis.fa.PersianNormalizationFilterFactory", Some(language_constructor!("persiannormalization"))),
    entry("finnishlightstem", "org.apache.lucene.analysis.fi.FinnishLightStemFilterFactory", Some(language_constructor!("finnishlightstem"))),
    entry("frenchlightstem", "org.apache.lucene.analysis.fr.FrenchLightStemFilterFactory", Some(language_constructor!("frenchlightstem"))),
    entry("frenchminimalstem", "org.apache.lucene.analysis.fr.FrenchMinimalStemFilterFactory", Some(language_constructor!("frenchminimalstem"))),
    entry("irishlowercase", "org.apache.lucene.analysis.ga.IrishLowerCaseFilterFactory", Some(language_case::CaseFilterFactory::construct_irish)),
    entry("galicianminimalstem", "org.apache.lucene.analysis.gl.GalicianMinimalStemFilterFactory", Some(language_constructor!("galicianminimalstem"))),
    entry("galicianstem", "org.apache.lucene.analysis.gl.GalicianStemFilterFactory", Some(language_constructor!("galicianstem"))),
    entry("hindinormalization", "org.apache.lucene.analysis.hi.HindiNormalizationFilterFactory", Some(language_constructor!("hindinormalization"))),
    entry("hindistem", "org.apache.lucene.analysis.hi.HindiStemFilterFactory", Some(language_constructor!("hindistem"))),
    entry("hungarianlightstem", "org.apache.lucene.analysis.hu.HungarianLightStemFilterFactory", Some(language_constructor!("hungarianlightstem"))),
    entry("hunspellstem", "org.apache.lucene.analysis.hunspell.HunspellStemFilterFactory", Some(language_constructor!("hunspellstem"))),
    entry("indonesianstem", "org.apache.lucene.analysis.id.IndonesianStemFilterFactory", Some(language_constructor!("indonesianstem"))),
    entry("indicnormalization", "org.apache.lucene.analysis.in.IndicNormalizationFilterFactory", Some(language_constructor!("indicnormalization"))),
    entry("italianlightstem", "org.apache.lucene.analysis.it.ItalianLightStemFilterFactory", Some(language_constructor!("italianlightstem"))),
    entry("latvianstem", "org.apache.lucene.analysis.lv.LatvianStemFilterFactory", Some(language_constructor!("latvianstem"))),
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
    entry("stemmeroverride", "org.apache.lucene.analysis.miscellaneous.StemmerOverrideFilterFactory", Some(stemmer_override::StemmerOverrideFilterFactory::construct)),
    entry("trim", "org.apache.lucene.analysis.miscellaneous.TrimFilterFactory", Some(miscellaneous::TrimFilterFactory::construct)),
    entry("worddelimiter", "org.apache.lucene.analysis.miscellaneous.WordDelimiterFilterFactory", Some(word_delimiter::WordDelimiterFilterFactory::construct)),
    entry("scandinavianfolding", "org.apache.lucene.analysis.miscellaneous.ScandinavianFoldingFilterFactory", Some(folding::ScandinavianFoldingFilterFactory::construct)),
    entry("scandinaviannormalization", "org.apache.lucene.analysis.miscellaneous.ScandinavianNormalizationFilterFactory", Some(language_constructor!("scandinaviannormalization"))),
    entry("edgengram", "org.apache.lucene.analysis.ngram.EdgeNGramFilterFactory", Some(ngram::NGramFilterFactory::construct_edge)),
    entry("ngram", "org.apache.lucene.analysis.ngram.NGramFilterFactory", Some(ngram::NGramFilterFactory::construct_ngram)),
    entry("norwegianlightstem", "org.apache.lucene.analysis.no.NorwegianLightStemFilterFactory", Some(language_constructor!("norwegianlightstem"))),
    entry("norwegianminimalstem", "org.apache.lucene.analysis.no.NorwegianMinimalStemFilterFactory", Some(language_constructor!("norwegianminimalstem"))),
    entry("patternreplace", "org.apache.lucene.analysis.pattern.PatternReplaceFilterFactory", Some(pattern::PatternFactory::construct_replace_filter)),
    entry("patterncapturegroup", "org.apache.lucene.analysis.pattern.PatternCaptureGroupFilterFactory", Some(pattern::PatternFactory::construct_capture_group_filter)),
    entry("delimitedpayload", "org.apache.lucene.analysis.payloads.DelimitedPayloadTokenFilterFactory", Some(payloads::DelimitedPayloadTokenFilterFactory::construct)),
    entry("numericpayload", "org.apache.lucene.analysis.payloads.NumericPayloadTokenFilterFactory", Some(payloads::NumericPayloadTokenFilterFactory::construct)),
    entry("tokenoffsetpayload", "org.apache.lucene.analysis.payloads.TokenOffsetPayloadTokenFilterFactory", Some(payloads::PlainPayloadFilterFactory::token_offset)),
    entry("typeaspayload", "org.apache.lucene.analysis.payloads.TypeAsPayloadTokenFilterFactory", Some(payloads::PlainPayloadFilterFactory::type_as)),
    entry("position", "org.apache.lucene.analysis.position.PositionFilterFactory", Some(position::PositionFilterFactory::construct)),
    entry("portugueselightstem", "org.apache.lucene.analysis.pt.PortugueseLightStemFilterFactory", Some(language_constructor!("portugueselightstem"))),
    entry("portugueseminimalstem", "org.apache.lucene.analysis.pt.PortugueseMinimalStemFilterFactory", Some(language_constructor!("portugueseminimalstem"))),
    entry("portuguesestem", "org.apache.lucene.analysis.pt.PortugueseStemFilterFactory", Some(language_constructor!("portuguesestem"))),
    entry("reversestring", "org.apache.lucene.analysis.reverse.ReverseStringFilterFactory", Some(reverse::ReverseStringFilterFactory::construct)),
    entry("russianlightstem", "org.apache.lucene.analysis.ru.RussianLightStemFilterFactory", Some(language_constructor!("russianlightstem"))),
    entry("shingle", "org.apache.lucene.analysis.shingle.ShingleFilterFactory", Some(shingle::ShingleFilterFactory::construct)),
    entry("snowballporter", "org.apache.lucene.analysis.snowball.SnowballPorterFilterFactory", Some(language_constructor!("snowballporter"))),
    entry("classic", "org.apache.lucene.analysis.standard.ClassicFilterFactory", Some(standard::ClassicFilterFactory::classic)),
    entry("standard", "org.apache.lucene.analysis.standard.StandardFilterFactory", Some(standard::ClassicFilterFactory::standard)),
    entry("swedishlightstem", "org.apache.lucene.analysis.sv.SwedishLightStemFilterFactory", Some(language_constructor!("swedishlightstem"))),
    entry("synonym", "org.apache.lucene.analysis.synonym.SynonymFilterFactory", Some(synonym::SynonymFilterFactory::construct)),
    entry("thaiword", "org.apache.lucene.analysis.th.ThaiWordFilterFactory", Some(thai::ThaiWordFilterFactory::construct)),
    entry("turkishlowercase", "org.apache.lucene.analysis.tr.TurkishLowerCaseFilterFactory", Some(language_case::CaseFilterFactory::construct_turkish)),
    entry("elision", "org.apache.lucene.analysis.util.ElisionFilterFactory", Some(language_case::ElisionFilterFactory::construct)),
    entry("collationkey", "org.apache.lucene.collation.CollationKeyFilterFactory", Some(collation::CollationKeyFilterFactory::construct)),
];
