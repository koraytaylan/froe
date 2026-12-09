//! The 4 char filter factories of the bundle's SPI.

pub(crate) mod html_strip;
mod mapping;
mod mapping_rules;
mod persian;

use super::factory::CharFilterFactory;
use super::registry::{Constructor, Entry};

/// One entry, in a line.
const fn entry(
    name: &'static str,
    class_name: &'static str,
    construct: Option<Constructor<dyn CharFilterFactory>>,
) -> Entry<dyn CharFilterFactory> {
    Entry {
        name,
        class_name,
        construct,
    }
}

/// `META-INF/services/org.apache.lucene.analysis.util.CharFilterFactory`, in order.
#[rustfmt::skip]
pub(crate) static ENTRIES: &[Entry<dyn CharFilterFactory>] = &[
    entry("htmlstrip", "org.apache.lucene.analysis.charfilter.HTMLStripCharFilterFactory", Some(html_strip::HtmlStripCharFilterFactory::construct)),
    entry("mapping", "org.apache.lucene.analysis.charfilter.MappingCharFilterFactory", Some(mapping::MappingCharFilterFactory::construct)),
    entry("persian", "org.apache.lucene.analysis.fa.PersianCharFilterFactory", Some(persian::PersianCharFilterFactory::construct)),
    entry("patternreplace", "org.apache.lucene.analysis.pattern.PatternReplaceCharFilterFactory", Some(super::filters::pattern::PatternFactory::construct_char_filter)),
];
