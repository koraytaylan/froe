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
//! The other limits this parser keeps (spec §6, decided by the WP13 probes
//! `cases`, `reduced`, `large`, `nodes` and `c4fuzz`) all fail as the image
//! fails, with its message and location: entity expansions (64,000, reading
//! an external entity included), attributes per element (10,000), the
//! accumulated entity size (50,000,000, `JAXP00010004`), a parameter
//! entity's declared size (1,000,000, `JAXP00010003`) and the nodes made in
//! entity references (3,000,000, `JAXP00010007`). The sizes are counted the
//! way the probes show the image's scanners report what they read: per
//! scanner call, in loads of 64 units from an internal entity's 1,024-unit
//! buffer (`Counts`).

use std::cell::Cell;
use std::collections::HashMap;

use super::Unsupported;
use super::XmlError;
use super::input::{EntityKind, Scanner};

/// `jdk.xml.maxXMLNameLimit` in the image's `jaxp.properties`.
const NAME_LIMIT: usize = 1000;
/// `jdk.xml.elementAttributeLimit`.
const ATTRIBUTES: usize = 10_000;

/// How a character-data event's `scanContent` calls ended.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum TextEnd {
    /// The one call stopped before the entity's end.
    First,
    /// The first call ran to the entity's end.
    Crossing,
    /// A second call ended the event.
    Second,
}

/// The counted limits' values, and what set them as the messages name it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Values {
    /// `jdk.xml.entityExpansionLimit`.
    pub(super) expansions: u64,
    /// `jdk.xml.totalEntitySizeLimit`.
    pub(super) total: u64,
    /// `jdk.xml.maxParameterEntitySizeLimit`.
    pub(super) parameter: u64,
    /// `jdk.xml.entityReplacementLimit`.
    pub(super) nodes: u64,
    /// The source the size and node messages name.
    pub(super) source: &'static str,
}

/// The image's values: the defaults, which secure processing sets.
const IMAGE: Values = Values {
    expansions: 64_000,
    total: 50_000_000,
    parameter: 1_000_000,
    nodes: 3_000_000,
    source: "FEATURE_SECURE_PROCESSING",
};

#[cfg(test)]
thread_local! {
    /// Lowered values for the probe's `reduced` documents, which set them
    /// as system properties.
    static LOWERED: Cell<Option<Values>> = const { Cell::new(None) };
}

/// The values the parses on this thread count against.
fn values() -> Values {
    #[cfg(test)]
    if let Some(values) = LOWERED.with(Cell::get) {
        return values;
    }
    IMAGE
}

/// Runs `body` with the limits the probe's `reduced` mode sets as system
/// properties.
#[cfg(test)]
pub(super) fn with_lowered<T>(body: impl FnOnce() -> T) -> T {
    let lowered = Values {
        expansions: 40,
        total: 600,
        parameter: 150,
        nodes: 25,
        source: "system property",
    };
    LOWERED.with(|cell| cell.set(Some(lowered)));
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(body));
    LOWERED.with(|cell| cell.set(None));
    result.unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

/// The running counts of one parse.
pub(super) struct Counts {
    values: Values,
    /// Entities started by a reference.
    expansions: u64,
    /// Declared entity values and what the scanner read inside general
    /// entities; set back to zero after the internal subset. `skipSpaces`
    /// across a load subtracts (see [`Scanner::skip_spaces`]).
    total: Cell<i64>,
    /// Nodes made inside general entities.
    nodes: Cell<u64>,
    /// The units declared for each parameter entity.
    parameter: HashMap<Vec<u16>, u64>,
    /// Units read inside a general entity since the last check.
    pending: Cell<i64>,
    /// Character data scanned whose `characters` event is still to come:
    /// it comes, a node, when the content scanner meets the next markup or
    /// reference (probe `nodes`).
    text: Cell<bool>,
    /// Whether that event's first `scanContent` call ran to an entity's
    /// end: a reference next in the entity around it ends the event before
    /// its `&` is taken (probe `align`, local `hex` runs).
    crossed: Cell<bool>,
    /// The scanner methods in progress that check once, at their end.
    batch: Cell<u32>,
    /// The references in progress, whose units are not counted.
    uncounted: Cell<u32>,
}

impl Default for Counts {
    fn default() -> Self {
        Self {
            values: values(),
            expansions: 0,
            total: Cell::new(0),
            nodes: Cell::new(0),
            parameter: HashMap::new(),
            pending: Cell::new(0),
            text: Cell::new(false),
            crossed: Cell::new(false),
            batch: Cell::new(0),
            uncounted: Cell::new(0),
        }
    }
}

/// [`grouped`] for a count.
fn grouped_u64(n: u64) -> String {
    grouped(usize::try_from(n).unwrap_or(usize::MAX))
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
    /// 1, column 1).
    pub(super) fn entity_started(&mut self) -> Result<(), XmlError> {
        if self.entity_kind() == EntityKind::Subset {
            return Ok(());
        }
        self.limits.expansions += 1;
        let limit = self.limits.values.expansions;
        if self.limits.expansions > limit {
            return Err(self.fatal(format!(
                "JAXP00010001: The parser has encountered more than \"{limit}\" entity expansions in this document; this is the limit imposed by the JDK."
            )));
        }
        Ok(())
    }

    /// `units` more of the value declared for entity `name`, as one
    /// `scanLiteral` call or one character between calls gives them: a
    /// parameter entity's own size, then the total, past their limits the
    /// fatal error here.
    pub(super) fn entity_value_read(
        &mut self,
        parameter: bool,
        name: &[u16],
        units: usize,
    ) -> Result<(), XmlError> {
        let units = units as u64;
        if parameter {
            let own = self.limits.parameter.entry(name.to_vec()).or_insert(0);
            *own += units;
            let own = *own;
            let limit = self.limits.values.parameter;
            if own > limit {
                return Err(self.fatal(format!(
                    "JAXP00010003: The length of entity \"%{}\" is \"{}\" that exceeds the \"{}\" limit set by \"{}\".",
                    String::from_utf16_lossy(name),
                    grouped_u64(own),
                    grouped_u64(limit),
                    self.limits.values.source,
                )));
            }
        }
        self.add_to_total(units.cast_signed())
    }

    /// The characters a built-in or character reference gives: added to
    /// the total.
    pub(super) fn reference_resolved(&self, units: usize) -> Result<(), XmlError> {
        self.add_to_total(units as i64)
    }

    /// The internal subset scanned: the total starts again.
    pub(super) fn internal_subset_scanned(&self) {
        self.limits.total.set(0);
    }

    /// `units` read by the scanner from the innermost entity: counted
    /// inside a general entity, unless a reference's.
    pub(super) fn units_read(&self, units: usize) {
        self.length_read(units as i64);
    }

    /// A length a scanner method reports, which `skipSpaces` makes
    /// negative across a load: counted as [`Scanner::units_read`].
    pub(super) fn length_read(&self, length: i64) {
        let counts = &self.limits;
        if counts.uncounted.get() == 0 && self.entity_kind() == EntityKind::General {
            counts.pending.set(counts.pending.get() + length);
        }
    }

    /// Character data scanned, its `characters` event a node: counted at
    /// once, unless its first `scanContent` call ran to the entity's end
    /// ([`TextEnd::Crossing`]), where the second goes on in the entity
    /// around it, or that one call ended at markup or a reference, which
    /// the content scanner takes the first character of (and the `/` of an
    /// end tag) before the event (probe `nodes`). An event a second call
    /// ended is counted at once even before markup (probe `align`,
    /// `c4/align/nodes/*`: text of 65 to 128 units).
    pub(super) fn text_scanned(&self, text: &[u16], ending: TextEnd) -> Result<(), XmlError> {
        if text.is_empty() && !self.limits.text.get() {
            return Ok(());
        }
        let markup = matches!(self.peek_at(0), Some(0x3C | 0x26));
        if ending == TextEnd::Crossing || (markup && ending == TextEnd::First) {
            self.limits.text.set(true);
            self.limits.crossed.set(ending == TextEnd::Crossing);
            return Ok(());
        }
        self.limits.text.set(false);
        self.limits.crossed.set(false);
        self.node_made()
    }

    /// Whether the pending character-data event ran to an entity's end.
    pub(super) fn text_crossed(&self) -> bool {
        self.limits.crossed.get()
    }

    /// Whether a character-data event whose first `scanContent` call ran
    /// to an entity's end goes on here.
    pub(super) fn text_continues(&self) -> bool {
        self.limits.text.get()
    }

    /// The markup or reference after character data met: its event's node
    /// counted, in the entity the scanner is in now.
    pub(super) fn text_ended(&self) -> Result<(), XmlError> {
        self.limits.crossed.set(false);
        if self.limits.text.replace(false) {
            return self.node_made();
        }
        Ok(())
    }

    /// The units read since the last check added to the total, unless a
    /// scanner method that checks once at its end is in progress.
    pub(super) fn check_units_read(&self) -> Result<(), XmlError> {
        let counts = &self.limits;
        if counts.batch.get() > 0 {
            return Ok(());
        }
        let pending = counts.pending.replace(0);
        if pending == 0 {
            return Ok(());
        }
        self.add_to_total(pending)
    }

    /// Runs a scanner method that checks what it read once, at its end.
    pub(super) fn checked_once<T>(
        &mut self,
        method: impl FnOnce(&mut Self) -> Result<T, XmlError>,
    ) -> Result<T, XmlError> {
        self.check_units_read()?;
        let counts = &self.limits;
        counts.batch.set(counts.batch.get() + 1);
        let result = method(self);
        let counts = &self.limits;
        counts.batch.set(counts.batch.get() - 1);
        let value = result?;
        self.check_units_read()?;
        Ok(value)
    }

    /// Runs the scanning of a reference, whose units are not counted.
    pub(super) fn uncounted<T>(
        &mut self,
        scan: impl FnOnce(&mut Self) -> Result<T, XmlError>,
    ) -> Result<T, XmlError> {
        self.check_units_read()?;
        let counts = &self.limits;
        counts.uncounted.set(counts.uncounted.get() + 1);
        let result = scan(self);
        let counts = &self.limits;
        counts.uncounted.set(counts.uncounted.get() - 1);
        result
    }

    /// Runs a scan inside a reference whose units are counted after all:
    /// an entity name in an attribute value.
    pub(super) fn counted<T>(
        &mut self,
        scan: impl FnOnce(&mut Self) -> Result<T, XmlError>,
    ) -> Result<T, XmlError> {
        let outer = self.limits.uncounted.replace(0);
        let result = scan(self);
        self.limits.uncounted.set(outer);
        result
    }

    /// The `units` a character reference gives: added to the total inside
    /// a general entity.
    pub(super) fn character_reference_resolved(&self, units: usize) -> Result<(), XmlError> {
        if self.entity_kind() != EntityKind::General {
            return Ok(());
        }
        self.add_to_total(units as i64)
    }

    /// A node the scanner made: counted inside a general entity, past the
    /// limit the fatal error here.
    pub(super) fn node_made(&self) -> Result<(), XmlError> {
        if self.entity_kind() != EntityKind::General {
            return Ok(());
        }
        let counts = &self.limits;
        let nodes = counts.nodes.get() + 1;
        counts.nodes.set(nodes);
        if nodes > counts.values.nodes {
            return Err(self.fatal(format!(
                "JAXP00010007: The total number of nodes in entity references is \"{}\" that is over the limit \"{}\" set by \"{}\".",
                grouped_u64(nodes),
                grouped_u64(counts.values.nodes),
                counts.values.source,
            )));
        }
        Ok(())
    }

    fn add_to_total(&self, units: i64) -> Result<(), XmlError> {
        let counts = &self.limits;
        let total = counts.total.get() + units;
        counts.total.set(total);
        if total > counts.values.total.cast_signed() {
            return Err(self.fatal(format!(
                "JAXP00010004: The accumulated size of entities is \"{}\" that exceeded the \"{}\" limit set by \"{}\".",
                grouped_u64(total.cast_unsigned()),
                grouped_u64(counts.values.total),
                counts.values.source,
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
    use super::grouped;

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
