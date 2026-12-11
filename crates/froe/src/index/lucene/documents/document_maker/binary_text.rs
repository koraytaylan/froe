//! What a binary property's node declares to Oak's extraction, and what
//! Oak does when a document's inversion throws.

use crate::content::node::NodeState;
use crate::index::lucene::documents::extraction::BinaryGate;
use crate::index::{IndexError, IndexResult};

/// What Oak does when `IndexWriter.updateDocument` throws while inverting
/// a document — an analyzer's exception or one of `DocInverterPerField`'s
/// checks (`lucene-language-analysis.md` §3.1,
/// `FulltextIndexEditor.addOrUpdate`): `None` for an
/// `IllegalArgumentException`, which Oak catches and logs, going on with
/// the commit (`addOrUpdate` returns `false`, so the node is not counted
/// into `indexedNodes`) while Lucene keeps the half-inverted document,
/// deleted; an `IOException` fails the commit as `OakFulltext0003`; any
/// other exception leaves the editor and fails it as itself. A case froe
/// refuses by decision (an analyzer whose answer depends on the consumer
/// JVM) is `R-analysis-undecidable`.
#[must_use]
pub fn inversion_failure(
    path: &str,
    failed: &crate::index::lucene::writer::InversionFailure,
) -> Option<IndexError> {
    use crate::index::lucene::analysis::custom::AnalysisError;
    const INPUT_OUTPUT: &[&str] = &[
        "java.io.IOException",
        "java.io.FileNotFoundException",
        "java.io.EOFException",
        "java.nio.charset.CharacterCodingException",
        "java.nio.charset.MalformedInputException",
        "java.nio.charset.UnmappableCharacterException",
    ];
    if failed.is_illegal_argument() {
        return None;
    }
    Some(match &failed.error {
        AnalysisError::Unsupported(reason) | AnalysisError::Undecidable(_, reason) => {
            IndexError::Refused {
                path: path.to_owned(),
                rule: crate::index::lucene::analysis::custom::unsupported_rule(reason),
                reason: format!("analyzing {}: {reason}", failed.field),
            }
        }
        AnalysisError::Java(exception) if INPUT_OUTPUT.contains(&exception.class_name.as_str()) => {
            IndexError::AnalysisFailed {
                path: path.to_owned(),
                field: failed.field.clone(),
                exception: "CommitFailedException".to_owned(),
                details: format!("OakFulltext0003: Failed to index the node {path}: {exception}"),
            }
        }
        AnalysisError::Java(exception) => IndexError::AnalysisFailed {
            path: path.to_owned(),
            field: failed.field.clone(),
            exception: exception.class_name.clone(),
            details: exception.to_string(),
        },
    })
}

/// What `newBinary` reads of the node gating a binary: `getString` of
/// `jcr:mimeType` and `jcr:encoding`, strict single `STRING`s.
pub(super) fn binary_gate(node: &NodeState<'_>) -> IndexResult<BinaryGate> {
    let mime = node.property("jcr:mimeType")?;
    let encoding = node.property("jcr:encoding")?;
    Ok(BinaryGate {
        declares_mime_type: mime.is_some(),
        mime_type: crate::index::strict_string(mime.as_ref()).map(str::to_owned),
        encoding: crate::index::strict_string(encoding.as_ref()).map(str::to_owned),
    })
}
