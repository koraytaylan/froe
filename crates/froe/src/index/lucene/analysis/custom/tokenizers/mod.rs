//! The 16 tokenizer factories of the bundle's SPI.

mod char_tokenizer;
mod chinese;
mod cjk;
mod keyword;
mod ngram;
mod path_hierarchy;
pub(crate) mod standard;

pub(crate) use char_tokenizer::{CharKind, CharTokenizer, CharacterBuffer};
pub(crate) use ngram::check_gram_sizes;

use super::factory::TokenizerFactory;
use super::registry::Entry;

/// `META-INF/services/org.apache.lucene.analysis.util.TokenizerFactory`, in order.
pub(crate) static ENTRIES: &[Entry<dyn TokenizerFactory>] = &[
    Entry {
        name: "arabicletter",
        class_name: "org.apache.lucene.analysis.ar.ArabicLetterTokenizerFactory",
        construct: char_tokenizer::CharTokenizerFactory::arabic_letter,
    },
    Entry {
        name: "cjk",
        class_name: "org.apache.lucene.analysis.cjk.CJKTokenizerFactory",
        construct: cjk::CjkTokenizerFactory::construct,
    },
    Entry {
        name: "chinese",
        class_name: "org.apache.lucene.analysis.cn.ChineseTokenizerFactory",
        construct: chinese::ChineseTokenizerFactory::construct,
    },
    Entry {
        name: "keyword",
        class_name: "org.apache.lucene.analysis.core.KeywordTokenizerFactory",
        construct: keyword::KeywordTokenizerFactory::construct,
    },
    Entry {
        name: "letter",
        class_name: "org.apache.lucene.analysis.core.LetterTokenizerFactory",
        construct: char_tokenizer::CharTokenizerFactory::letter,
    },
    Entry {
        name: "lowercase",
        class_name: "org.apache.lucene.analysis.core.LowerCaseTokenizerFactory",
        construct: char_tokenizer::CharTokenizerFactory::lower_case,
    },
    Entry {
        name: "whitespace",
        class_name: "org.apache.lucene.analysis.core.WhitespaceTokenizerFactory",
        construct: char_tokenizer::CharTokenizerFactory::whitespace,
    },
    Entry {
        name: "edgengram",
        class_name: "org.apache.lucene.analysis.ngram.EdgeNGramTokenizerFactory",
        construct: ngram::NGramTokenizerFactory::construct_edge,
    },
    Entry {
        name: "ngram",
        class_name: "org.apache.lucene.analysis.ngram.NGramTokenizerFactory",
        construct: ngram::NGramTokenizerFactory::construct_ngram,
    },
    Entry {
        name: "pathhierarchy",
        class_name: "org.apache.lucene.analysis.path.PathHierarchyTokenizerFactory",
        construct: path_hierarchy::PathHierarchyTokenizerFactory::construct,
    },
    Entry {
        name: "pattern",
        class_name: "org.apache.lucene.analysis.pattern.PatternTokenizerFactory",
        construct: super::filters::pattern::PatternFactory::construct_tokenizer,
    },
    Entry {
        name: "russianletter",
        class_name: "org.apache.lucene.analysis.ru.RussianLetterTokenizerFactory",
        construct: char_tokenizer::CharTokenizerFactory::russian_letter,
    },
    Entry {
        name: "classic",
        class_name: "org.apache.lucene.analysis.standard.ClassicTokenizerFactory",
        construct: standard::GrammarTokenizerFactory::classic,
    },
    Entry {
        name: "standard",
        class_name: "org.apache.lucene.analysis.standard.StandardTokenizerFactory",
        construct: standard::GrammarTokenizerFactory::standard,
    },
    Entry {
        name: "uax29urlemail",
        class_name: "org.apache.lucene.analysis.standard.UAX29URLEmailTokenizerFactory",
        construct: standard::GrammarTokenizerFactory::url_email,
    },
    Entry {
        name: "wikipedia",
        class_name: "org.apache.lucene.analysis.wikipedia.WikipediaTokenizerFactory",
        construct: standard::WikipediaTokenizerFactory::construct,
    },
];
