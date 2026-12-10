//! FOP's hyphenation, as `analysis.compound.hyphenation` carries it: the
//! XML grammar's `PatternParser`, the `HyphenationTree` it fills and the
//! ternary trees beneath.

use std::fmt::Write as _;

mod parser;
mod ternary;
mod tree;
mod xml;

use super::super::super::error::{AnalysisError, AnalysisResult, JavaException};
use super::super::super::image::USER_DIRECTORY;
use crate::java_charset::JdkCharsets;
pub(crate) use tree::HyphenationTree;
use xml::XmlError;

/// `HyphenationTree.loadPatterns(InputSource)` over a resource's bytes:
/// the stream, the factory's `encoding` (`null` letting the parser
/// decide) and the resource name as system identifier, which expands
/// against the Sling process's `user.dir`, `/opt/sling`: the grammar is
/// read as in the image, whatever directory froe runs in.
///
/// A fatal parse error arrives as `PatternParser.parse` rethrows it, an
/// `IOException` wrapping the `SAXParseException`; an exception of the
/// handler itself unwrapped.
pub(crate) fn load(
    bytes: &[u8],
    encoding: Option<&str>,
    system_id: &str,
) -> AnalysisResult<HyphenationTree> {
    let user_directory = xml::user_directory_uri(USER_DIRECTORY);
    xml::forget_reads();
    // `x-JISAutoDetect` chooses its decoder from where Xerces' reads cut
    // the stream: a parse whose reads chose another than the run used runs
    // again with the characters they gave, until the reads agree. Each run
    // reads one more of the parse's cut-dependent readers as Java does
    // (`xml::decode::remember`), so the runs end.
    let (tree, parsed) = loop {
        let mut tree = HyphenationTree::new();
        let parsed = {
            let mut handler = parser::PatternParser::new(&mut tree);
            xml::parse(
                bytes,
                encoding,
                system_id,
                &user_directory,
                &JdkCharsets,
                &mut handler,
            )
        };
        if !matches!(parsed, Err(XmlError::Rerun)) {
            break (tree, parsed);
        }
    };
    xml::forget_reads();
    let mut tree = tree;
    match parsed {
        Ok(()) => {}
        Err(XmlError::Rerun) => unreachable!("the loop above runs a rerun again"),
        Err(XmlError::Fatal(fatal)) => return Err(sax_failure(fatal).into()),
        Err(XmlError::Handler(exception)) => return Err(exception.into()),
        Err(XmlError::Unsupported(xml::Unsupported(what))) => {
            return Err(AnalysisError::Unsupported(format!(
                "{}{system_id}: {what}",
                crate::index::lucene::analysis::custom::HYPHENATION_GRAMMAR_PREFIX
            )));
        }
        Err(XmlError::Undecidable(cause, what)) => {
            return Err(AnalysisError::Undecidable(
                cause,
                format!(
                    "{}{system_id}: {what}",
                    crate::index::lucene::analysis::custom::HYPHENATION_GRAMMAR_PREFIX
                ),
            ));
        }
    }
    tree.finish()?;
    Ok(tree)
}

/// `new IOException(saxParseException)`: its message the exception's
/// `toString()`, its cause the exception with its own cause.
fn sax_failure(fatal: xml::Fatal) -> JavaException {
    let mut description = String::from("org.xml.sax.SAXParseException");
    if let Some(system_id) = &fatal.system_id {
        description.push_str("; systemId: ");
        description.push_str(system_id);
    }
    if fatal.line != -1 {
        let _ = write!(description, "; lineNumber: {}", fatal.line);
    }
    if fatal.column != -1 {
        let _ = write!(description, "; columnNumber: {}", fatal.column);
    }
    let _ = write!(description, "; {}", fatal.message);
    let mut cause = JavaException::new("org.xml.sax.SAXParseException", fatal.message);
    if let Some(inner) = fatal.cause {
        cause = cause.caused_by(*inner);
    }
    JavaException::io(description).caused_by(cause)
}
