//! The `jdk.xml` limits a hyphenation grammar can meet in the image's plain
//! `SAXParserFactory`: the name length its `jaxp.properties` sets
//! (`jdk.xml.maxXMLNameLimit=1000`, also holding namespace URIs), with the
//! `JAXP00010005` message, and the default limits below.
//!
//! Spec: `docs/clean-room/spec-jdk-xml.md` §2.1, §2.4 and §6 (the C4
//! column). Public references: the `java.xml` module summary (processing
//! limits) and `java.text.MessageFormat` (grouped integers). Probe corpus:
//! `crates/froe/tests/fixtures/clean-room/wp13-jdk-xml/`. Written
//! clean-room; no JDK or prior-port source consulted.
//!
//! The other limits this parser keeps (spec §6, decided by the WP13 probe
//! `cases`, `c4/*`): entity expansions (64,000, reading an external entity
//! included) and attributes per element (10,000) fail as the image fails,
//! with its message and location; the entity sizes and the entity
//! replacement count, whose failure points hang on how the scanners report
//! what they read, are refused once a grammar could reach them.

use std::collections::HashMap;

use super::input::{EntityKind, Scanner};
use super::{Unsupported, XmlError};

/// `jdk.xml.maxXMLNameLimit` in the image's `jaxp.properties`.
const NAME_LIMIT: usize = 1000;
/// `jdk.xml.entityExpansionLimit`, the default.
const EXPANSIONS: u64 = 64_000;
/// `jdk.xml.elementAttributeLimit`.
const ATTRIBUTES: usize = 10_000;
/// `jdk.xml.entityReplacementLimit`: nodes made inside general entities.
/// Every node takes at least one unit of an entity's text, so a parse that
/// starts general entities holding no more units than this in all cannot
/// reach it, nor the total entity size limit (50,000,000) after the DTD.
const REPLACEMENT_NODES: u64 = 3_000_000;
/// `jdk.xml.totalEntitySizeLimit`, which the declared values reach in the
/// DTD.
const TOTAL_ENTITY_SIZE: u64 = 50_000_000;
/// `jdk.xml.maxParameterEntitySizeLimit`: a parameter entity's declared
/// values, by name.
const PARAMETER_ENTITY_SIZE: u64 = 1_000_000;

/// The running counts of one parse.
#[derive(Default)]
pub(super) struct Counts {
    /// Entities started by a reference.
    expansions: u64,
    /// The units of the general entities started.
    general_text: u64,
    /// The units of the entity values declared.
    declared: u64,
    /// The units declared for each parameter entity.
    parameter: HashMap<Vec<u16>, u64>,
}

/// `n` as `MessageFormat` writes an integer argument in `en_US`: digits
/// grouped by three with commas.
fn grouped(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

impl Scanner<'_> {
    /// A name (or name part) of `length` units: past the limit, the fatal
    /// error at `at` (the current position when `None`).
    pub(super) fn check_name_limit(
        &self,
        length: usize,
        at: Option<(i32, i32)>,
    ) -> Result<(), XmlError> {
        if length <= NAME_LIMIT {
            return Ok(());
        }
        let message = format!(
            "JAXP00010005: The length of entity \"{}\" is \"{}\" that exceeds the \"{}\" limit set by \"jaxp.properties\".",
            self.entity_display_name(),
            grouped(length),
            grouped(NAME_LIMIT),
        );
        let mut error = self.fatal(message);
        if let (XmlError::Fatal(fatal), Some((line, column))) = (&mut error, at) {
            fatal.line = line;
            fatal.column = column;
        }
        Err(error)
    }

    /// A name `so_far` units long reaching the end of what the buffer
    /// holds, where the scanner loads more: past the limit it fails there,
    /// reported at the name's start `start`, with the length the buffer
    /// held of it.
    pub(super) fn check_name_before_load(
        &self,
        so_far: usize,
        start: (i32, i32),
    ) -> Result<(), XmlError> {
        match self.at_buffer_end() {
            Some(true) => self.check_name_limit(so_far, Some(start)),
            // A stand-in charset's reader: where its reads end is not
            // followed, so a name past the limit there is refused.
            None if so_far > NAME_LIMIT => Err(XmlError::Unsupported(Unsupported(
                "a name past the jdk.xml name limit read by a reader whose reads are not followed"
                    .to_owned(),
            ))),
            Some(false) | None => Ok(()),
        }
    }
}

impl Scanner<'_> {
    /// An entity a reference started, now the innermost one: one more
    /// expansion, failing past the limit where the entity starts (its line
    /// 1, column 1); a general entity's units counted.
    pub(super) fn entity_started(&mut self) -> Result<(), XmlError> {
        let kind = self.entity_kind();
        if kind == EntityKind::Subset {
            return Ok(());
        }
        self.limits.expansions += 1;
        if self.limits.expansions > EXPANSIONS {
            return Err(self.fatal(format!(
                "JAXP00010001: The parser has encountered more than \"{EXPANSIONS}\" entity expansions in this document; this is the limit imposed by the JDK."
            )));
        }
        if kind == EntityKind::General {
            self.limits.general_text += self.top().units.len() as u64;
            if self.limits.general_text > REPLACEMENT_NODES {
                return Err(XmlError::Unsupported(Unsupported(
                    "general entities holding more units than the jdk.xml entity replacement limit, where the parser's size and node counts could fail"
                        .to_owned(),
                )));
            }
        }
        Ok(())
    }

    /// An internal entity declared with `length` units: past the limits of
    /// the declared sizes, refused.
    pub(super) fn entity_declared(
        &mut self,
        parameter: bool,
        name: &[u16],
        length: usize,
    ) -> Result<(), XmlError> {
        let length = length as u64;
        self.limits.declared += length;
        let own = if parameter {
            let own = self.limits.parameter.entry(name.to_vec()).or_insert(0);
            *own += length;
            *own
        } else {
            0
        };
        if own > PARAMETER_ENTITY_SIZE || self.limits.declared > TOTAL_ENTITY_SIZE {
            return Err(XmlError::Unsupported(Unsupported(
                "entity values past the jdk.xml entity size limits, whose failure point hangs on the scanner's reads"
                    .to_owned(),
            )));
        }
        Ok(())
    }

    /// A namespace declaration's URI read while scanning the start tag (no
    /// DOCTYPE): past the name limit, the fatal error right after its value,
    /// naming the URI. With a DOCTYPE the validator binds the namespaces and
    /// counts nothing (probe `cases`, `c4/name/namespace-uri*`).
    pub(super) fn check_namespace_uri(&self, name: &[u16], uri: &[u16]) -> Result<(), XmlError> {
        let xmlns: Vec<u16> = "xmlns".encode_utf16().collect();
        let declares = name.starts_with(&xmlns)
            && (name.len() == xmlns.len() || name[xmlns.len()] == u16::from(b':'));
        if !declares || uri.len() <= NAME_LIMIT {
            return Ok(());
        }
        Err(self.fatal(format!(
            "JAXP00010005: The length of entity \"{}\" is \"{}\" that exceeds the \"{}\" limit set by \"jaxp.properties\".",
            String::from_utf16_lossy(uri),
            grouped(uri.len()),
            grouped(NAME_LIMIT),
        )))
    }

    /// The start tag `element` with `count` attributes so far: past the
    /// limit, the fatal error after the last one.
    pub(super) fn check_attribute_count(
        &self,
        element: &[u16],
        count: usize,
    ) -> Result<(), XmlError> {
        if count <= ATTRIBUTES {
            return Ok(());
        }
        Err(self.fatal(format!(
            "JAXP00010002:  Element \"{}\" has more than \"{}\" attributes, \"{}\" is the limit imposed by the JDK.",
            String::from_utf16_lossy(element),
            grouped(ATTRIBUTES),
            grouped(ATTRIBUTES),
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::super::super::super::error::AnalysisError;
    use super::grouped;
    use crate::clean_room::{self, Outcome};

    /// The grammars froe refuses (spec §6 decision): the image fails them
    /// on its entity size and replacement limits.
    const REFUSED: &[&str] = &[
        "c4/total/text-1000/50001",
        "c4/replacement/nested/4",
        "c4/parameter/declared/1000001",
    ];

    /// What loading `bytes` as a grammar gives: `OK`, the
    /// `SAXParseException` text `PatternParser` wraps, or the refusal.
    fn outcome(bytes: &[u8]) -> String {
        match super::super::super::load(bytes, None, "hyph.xml") {
            Ok(_) => "OK".to_owned(),
            Err(AnalysisError::Java(exception)) => {
                let text = exception.to_string();
                let inner = text.strip_prefix("java.io.IOException: ").unwrap_or(&text);
                inner.split(" | ").next().unwrap_or(inner).to_owned()
            }
            Err(AnalysisError::Unsupported(what)) => format!("unsupported: {what}"),
        }
    }

    /// The `jdk.xml` limit cases of `XmlLimitsProbe` for the hyphenation
    /// reader's parser (`c4/`): names, expansions, attributes and the
    /// refused sizes, as the image's plain SAX parser met them.
    #[test]
    fn grammars_meet_the_limits_where_the_image_does() {
        let file = clean_room::load("wp13-jdk-xml/cases.tsv.gz");
        let mut compared = 0;
        let mut failures = Vec::new();
        for case in &file.cases {
            let Some(rest) = case.identifier.strip_prefix("c4/") else {
                continue;
            };
            if rest.starts_with("stax/") || rest.starts_with("ucs/") {
                continue;
            }
            let Outcome::Returned { result } = &case.expected else {
                panic!("{}: the probe threw", case.identifier);
            };
            let image = result.split_once('|').map_or("", |(_, outcome)| outcome);
            let image = image.strip_prefix("E:").unwrap_or(image);
            let port = outcome(&case.input_bytes().expect("hex input"));
            let refused = REFUSED.contains(&case.identifier.as_str());
            let agrees = if refused {
                port.starts_with("unsupported: ")
            } else {
                clean_room::escape::unescape(image).is_ok_and(|image| port == image)
            };
            if !agrees {
                failures.push(format!(
                    "{}\n  image {image}\n  port  {port}",
                    case.identifier
                ));
            }
            compared += 1;
        }
        assert!(compared > 0);
        assert!(
            failures.is_empty(),
            "{} of {compared} differ:\n{}",
            failures.len(),
            failures.join("\n")
        );
    }

    #[test]
    fn integers_are_grouped_by_three_as_message_format_writes_them() {
        for (n, text) in [
            (0, "0"),
            (999, "999"),
            (1000, "1,000"),
            (8151, "8,151"),
            (123_456, "123,456"),
            (1_234_567, "1,234,567"),
        ] {
            assert_eq!(grouped(n), text);
        }
    }
}
