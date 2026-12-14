//! The `jdk.xml` processing limits the image's parsers enforce, counted
//! where the scanners report what they read.
//!
//! Spec: `docs/clean-room/spec-jdk-xml.md` §2 (values, what each limit
//! counts, error keys) and §3 (the `StAX` reader's expansion limit). Public
//! references: the `java.xml` module summary ("Implementation Note: JAXP
//! properties", processing limits). Probe corpus:
//! `crates/froe/tests/fixtures/clean-room/wp13-jdk-xml/`. Written
//! clean-room; no JDK or prior-port source consulted.
//!
//! The scanners (Apache side) decide *when* to report; this module only
//! adds up what they report and compares. Every comparison is "more than
//! the limit": reaching a limit is allowed. A failure is the fatal error
//! keyed as the table in spec §2.1 names it.

use std::collections::HashMap;

use super::state::{NameType, Parser};
use super::{Error, Result};

/// `jdk.xml.elementAttributeLimit`.
pub(super) const ELEMENT_ATTRIBUTE_LIMIT: usize = 10_000;
/// `jdk.xml.maxXMLNameLimit`, as the image's `jaxp.properties` sets it.
pub(super) const MAX_NAME_LIMIT: usize = 1_000;
/// Froe-side work budget for cumulative UTF-16 units expanded across internal
/// parameter-entity starts (independent of `jdk.xml.totalEntitySizeLimit`).
pub(super) const MAX_PARAMETER_ENTITY_EXPANDED_UNITS: u64 = 50_000_000;

/// The counted limits' values (spec §2.1, probed in the image).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct LimitValues {
    /// `jdk.xml.entityExpansionLimit` of `parseSAX`'s parser: 20, as
    /// Tika's `XMLReaderUtils` sets it.
    pub(super) sax_expansions: u64,
    /// `jdk.xml.entityExpansionLimit` of the `StAX` reader: the default.
    pub(super) stax_expansions: u64,
    /// `jdk.xml.totalEntitySizeLimit`.
    pub(super) total_entity_size: u64,
    /// `jdk.xml.maxParameterEntitySizeLimit`.
    pub(super) parameter_entity_size: u64,
    /// `jdk.xml.entityReplacementLimit`.
    pub(super) replacement_nodes: u64,
}

impl Default for LimitValues {
    fn default() -> Self {
        Self {
            sax_expansions: 20,
            stax_expansions: 64_000,
            total_entity_size: 50_000_000,
            parameter_entity_size: 1_000_000,
            replacement_nodes: 3_000_000,
        }
    }
}

/// A limit a scanner checks a single length against.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Limit {
    /// A name's length in UTF-16 units.
    Name,
}

/// The running counts of one parse; a new parser starts at zero.
#[derive(Default, Debug)]
pub(super) struct Limits {
    /// What the counts are compared with.
    pub(super) values: LimitValues,
    /// Starts of declared internal entities.
    expansions: u64,
    /// Declared entity values and text read inside general entities. The
    /// DTD scanner sets it back to zero after the internal subset.
    pub(super) total_entity_size: u64,
    /// Each parameter entity's declared size, by name.
    parameter_sizes: HashMap<String, u64>,
    /// Cumulative UTF-16 units expanded across internal parameter-entity starts.
    parameter_entity_expanded_units: u64,
    /// Nodes produced inside general entities.
    nodes: u64,
}

fn over(key: &str) -> Result<()> {
    Err(Error::Fatal(key.to_owned()))
}

impl Parser<'_, '_> {
    /// A single length against `limit`. A method, as the scanners call
    /// every limit check on the parser.
    #[allow(clippy::unused_self)]
    pub(super) fn check_limit(&self, limit: Limit, length: usize) -> Result<()> {
        match limit {
            Limit::Name if length > MAX_NAME_LIMIT => over("MaxXMLNameLimit"),
            Limit::Name => Ok(()),
        }
    }

    /// `size` more units of the value declared for entity `name` (or, in
    /// content, of a built-in reference's character): a parameter entity's
    /// own running size and the total both grow.
    pub(super) fn check_declared_entity_limit(
        &mut self,
        is_parameter: bool,
        name: &str,
        size: usize,
    ) -> Result<()> {
        let size = size as u64;
        if is_parameter {
            let own = self
                .limits
                .parameter_sizes
                .entry(name.to_owned())
                .or_insert(0);
            *own += size;
            if *own > self.limits.values.parameter_entity_size {
                return over("MaxEntitySizeLimit");
            }
        }
        self.add_to_total(size)
    }

    /// `length` units the scanner read in the current entity, of the kind
    /// `name_type` says (`None` for text): inside a general entity they add
    /// to the total, a reference's name excepted, and an element or
    /// attribute name is one more node.
    pub(super) fn check_entity_limit(
        &mut self,
        name_type: Option<NameType>,
        length: usize,
    ) -> Result<()> {
        if !self.in_general_entity() {
            return Ok(());
        }
        if name_type != Some(NameType::Reference) {
            self.add_to_total(length as u64)?;
        }
        if matches!(
            name_type,
            Some(NameType::ElementStart | NameType::AttributeName)
        ) {
            self.count_node()?;
        }
        Ok(())
    }

    /// Charges `units` from an internal parameter-entity expansion against
    /// froe's cumulative parameter-entity work budget.
    pub(super) fn charge_parameter_entity_expansion(&mut self, units: usize) -> Result<()> {
        self.limits.parameter_entity_expanded_units = self
            .limits
            .parameter_entity_expanded_units
            .saturating_add(units as u64);
        if self.limits.parameter_entity_expanded_units > MAX_PARAMETER_ENTITY_EXPANDED_UNITS {
            return Err(Error::Undecidable(
                crate::tika::Undecidable::Hang,
                "XML parser: cumulative parameter entity expansion exceeds froe's work budget"
                    .into(),
            ));
        }
        Ok(())
    }

    /// One node the document scanner reports: counted inside a general
    /// entity.
    pub(super) fn check_node_count(&mut self) -> Result<()> {
        if self.in_general_entity() {
            self.count_node()?;
        }
        Ok(())
    }

    /// One more start of a declared internal entity. The `StAX` reader
    /// fails one start earlier than `parseSAX`'s parser: at a limit of 40
    /// its 40th start already fails (probe `reduced`, `expansions/flat`).
    pub(super) fn count_expansion(&mut self) -> Result<()> {
        self.limits.expansions += 1;
        let (counted, limit) = if self.stax {
            (
                self.limits.expansions + 1,
                self.limits.values.stax_expansions,
            )
        } else {
            (self.limits.expansions, self.limits.values.sax_expansions)
        };
        if counted > limit {
            return over("EntityExpansionLimit");
        }
        Ok(())
    }

    fn in_general_entity(&self) -> bool {
        self.current.as_ref().is_some_and(|entity| entity.is_ge)
    }

    fn add_to_total(&mut self, size: u64) -> Result<()> {
        self.limits.total_entity_size += size;
        if self.limits.total_entity_size > self.limits.values.total_entity_size {
            return over("TotalEntitySizeLimit");
        }
        Ok(())
    }

    fn count_node(&mut self) -> Result<()> {
        self.limits.nodes += 1;
        if self.limits.nodes > self.limits.values.replacement_nodes {
            return over("EntityReplacementLimit");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::tika::sink::Step;
    use crate::tika::xml::sax::{self, Attribute, ContentHandler, SaxError};

    struct NoopHandler;

    impl ContentHandler for NoopHandler {
        fn start_element(&mut self, _: &str, _: &str, _: &str, _: &[Attribute]) -> Step {
            Ok(())
        }

        fn end_element(&mut self, _: &str, _: &str, _: &str) -> Step {
            Ok(())
        }

        fn characters(&mut self, _: &[u16]) -> Step {
            Ok(())
        }
    }

    #[test]
    fn repeated_parameter_entity_hits_expansion_work_budget() {
        let padding = "a".repeat(99_993);
        let refs = "%p;".repeat(1_000);
        let xml = format!("<!DOCTYPE r [<!ENTITY % p \"<!--{padding}-->\">{refs}]><r/>");
        let mut handler = NoopHandler;
        let err = sax::parse_stax(xml.as_bytes(), &mut handler).unwrap_err();
        assert!(
            matches!(
                err,
                SaxError::Undecidable(crate::tika::Undecidable::Hang, _)
            ),
            "unexpected error: {err:?}"
        );
    }
}
