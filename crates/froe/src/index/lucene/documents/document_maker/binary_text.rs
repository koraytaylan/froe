//! What a binary property's node declares to Oak's extraction, and what
//! Oak does when the definition's analyzer throws.

use crate::content::node::NodeState;
use crate::index::lucene::documents::extraction::BinaryGate;
use crate::index::{IndexError, IndexResult};

/// What Oak does when the definition's analyzer throws inside
/// `IndexWriter.updateDocument` (`lucene-language-analysis.md` §3.1,
/// `FulltextIndexEditor.addOrUpdate`): an `IOException` fails the commit
/// as `OakFulltext0003`, and any other exception but an
/// `IllegalArgumentException` leaves the editor and fails it too. An
/// `IllegalArgumentException` is caught, and the half-inverted document
/// stays in the segment, deleted; no filter of the image throws one
/// mid-stream, so froe does not write that document and refuses instead.
pub(super) fn analysis_failure(
    path: &str,
    failed: crate::index::lucene::analysis::AnalysisFailed,
) -> IndexError {
    use crate::index::lucene::analysis::custom::AnalysisError;
    const ILLEGAL_ARGUMENT: &[&str] = &[
        "java.lang.IllegalArgumentException",
        "java.lang.NumberFormatException",
        "java.util.regex.PatternSyntaxException",
        "java.nio.charset.IllegalCharsetNameException",
        "java.nio.charset.UnsupportedCharsetException",
    ];
    const INPUT_OUTPUT: &[&str] = &[
        "java.io.IOException",
        "java.io.FileNotFoundException",
        "java.io.EOFException",
        "java.nio.charset.CharacterCodingException",
        "java.nio.charset.MalformedInputException",
        "java.nio.charset.UnmappableCharacterException",
    ];
    match failed.error {
        AnalysisError::Unsupported(reason) => IndexError::Refused {
            path: path.to_owned(),
            rule: "R-analysis-gap",
            reason: format!("analyzing {}: {reason}", failed.field),
        },
        AnalysisError::Java(exception)
            if ILLEGAL_ARGUMENT.contains(&exception.class_name.as_str()) =>
        {
            IndexError::Refused {
                path: path.to_owned(),
                rule: "R-analysis-gap",
                reason: format!(
                    "the analyzer throws {exception} inverting {}: Oak keeps the half-inverted \
                     document, deleted, which froe does not write",
                    failed.field
                ),
            }
        }
        AnalysisError::Java(exception) if INPUT_OUTPUT.contains(&exception.class_name.as_str()) => {
            IndexError::AnalysisFailed {
                path: path.to_owned(),
                field: failed.field,
                exception: "CommitFailedException".to_owned(),
                details: format!("OakFulltext0003: Failed to index the node {path}: {exception}"),
            }
        }
        AnalysisError::Java(exception) => IndexError::AnalysisFailed {
            path: path.to_owned(),
            field: failed.field,
            exception: exception.class_name.clone(),
            details: exception.to_string(),
        },
    }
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
