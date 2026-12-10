//! Where the `StAX` reader Tika's `ParseContext` makes parts from
//! `parseSAX`'s pooled parser, on the shared scanners.
//!
//! Spec: `docs/clean-room/spec-jdk-xml.md` §3 (and §4 for the pooled
//! parser's side). Public references: the `javax.xml.stream` Javadoc and
//! the `java.xml` module summary (`accessExternalDTD`). Probe corpus:
//! `crates/froe/tests/fixtures/clean-room/wp13-jdk-xml/`. Written
//! clean-room; no JDK or prior-port source consulted.

use super::state::Parser;
use super::{Error, Result};

impl Parser<'_, '_> {
    /// A namespace declaration's URI where the parser does not bind
    /// namespaces while scanning (a DOCTYPE hands binding to the
    /// validator): the `StAX` reader still holds the URI to the name limit
    /// (probe `cases`, `c3/name/namespace-uri-with-doctype`).
    pub(super) fn check_stax_namespace_uri(
        &self,
        prefix: &str,
        local: &str,
        uri: &[u16],
    ) -> Result<()> {
        let declares = prefix == "xmlns" || (prefix.is_empty() && local == "xmlns");
        if self.stax && !self.bind_namespaces && declares {
            self.check_limit(super::limits::Limit::Name, uri.len())?;
        }
        Ok(())
    }

    /// A built-in entity reference's character in content. `parseSAX`'s
    /// parser hands it to the handler at once, before the reference counts
    /// as a node; the `StAX` reader returns it as a `CHARACTERS` event,
    /// counted before it is delivered (probe `reduced`,
    /// `replacement/builtin`).
    pub(super) fn deliver_built_in(&mut self, unit: u16) -> Result<()> {
        if self.stax {
            return Ok(());
        }
        self.emit_characters(&[unit])?;
        self.built_in_handled = true;
        Ok(())
    }

    /// After the DOCTYPE (and its internal subset): the `StAX` reader then
    /// reads an external subset from the file system when the file exists
    /// and goes on without it when it does not, so the outcome is the
    /// deployment's. Tika's SAX and DOM parsers do not load it at all.
    pub(super) fn refuse_external_dtd(&self) -> Result<()> {
        if self.stax && self.has_external_dtd {
            return Err(Self::deployment_file());
        }
        Ok(())
    }

    /// The refusal of an external subset or entity the `StAX` reader
    /// opens: what it reads, or whether the file is there at all, is the
    /// deployment's file system's.
    pub(super) fn deployment_file() -> Error {
        Error::Undecidable(
            crate::tika::Undecidable::Deployment,
            "the StAX reader opens an external DTD or entity on the deployment's file system"
                .into(),
        )
    }
}
