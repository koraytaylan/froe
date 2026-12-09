//! A binary below a synchronous Lucene definition (`write-index-lifecycle.md`
//! §6.6): the pinned image's Tika answers froe reproduces, and the parses it
//! refuses by name.

use crate::writer::content_edit::fixture::Node;
use crate::writer::content_edit::problem::{EditError, EditProblem};

use super::lifecycle_lucene_tests::synchronous_lucene;
use super::lifecycle_tests::{commit, failure, node, repository};

/// A file node below `/content` with `jcr:mimeType` and a `jcr:data` read
/// from a scratch file holding `content`.
fn add_file(name: &str, mime: &str, content: &[u8]) -> Vec<String> {
    let file = std::env::temp_dir().join(format!(
        "froe-sync-binary-{}-{name}.bin",
        std::process::id()
    ));
    std::fs::write(&file, content).unwrap();
    vec![
        format!(
            r#"{{"op":"add-node","path":"/content/{name}","primaryType":"nt:unstructured","properties":{{"jcr:mimeType":{{"type":"String","value":"{mime}"}}}}}}"#
        ),
        format!(
            r#"{{"op":"set","path":"/content/{name}","property":"jcr:data","value":{{"type":"Binary","value":{{"file":"{}"}}}}}}"#,
            file.display()
        ),
    ]
}

fn try_files(files: &[(&str, &str, &[u8])]) -> String {
    let (mut store, head) = repository(
        vec![("lucene", synchronous_lucene())],
        Node::typed("nt:unstructured"),
    );
    let lines: Vec<String> = files
        .iter()
        .flat_map(|(name, mime, content)| add_file(name, mime, content))
        .collect();
    let borrowed: Vec<&str> = lines.iter().map(String::as_str).collect();
    let result = commit(&mut store, head, &borrowed);
    if let Ok((head, _)) = &result {
        assert!(
            node(&store, *head, "/oak:index/lucene")
                .child_node(":data")
                .unwrap()
                .is_some()
        );
    }
    failure(result)
}

#[test]
fn binaries_the_images_tika_answers_without_parsing_are_rebuilt() {
    assert_eq!(
        try_files(&[
            ("plain", "text/plain", b"hello"),
            ("picture", "image/png", b"\x89PNG"),
            ("archive", "application/gzip", b"xyz"),
            ("empty", "application/pdf", b""),
            ("unknown", "application/x-froe-unknown", b"x"),
        ]),
        "accepted"
    );
}

#[test]
fn a_binary_another_parser_would_read_is_refused_naming_it() {
    let (mut store, head) = repository(
        vec![("lucene", synchronous_lucene())],
        Node::typed("nt:unstructured"),
    );
    let lines = add_file("document", "application/pdf", b"%PDF-1.4");
    let borrowed: Vec<&str> = lines.iter().map(String::as_str).collect();
    let Err(EditError::Refused {
        problem: EditProblem::Refused { rule, details, .. },
        ..
    }) = commit(&mut store, head, &borrowed)
    else {
        panic!("a PDF is refused");
    };
    assert_eq!(rule, "R-sync-lucene");
    assert!(
        details.contains("/content/document/jcr:data")
            && details.contains("application/pdf goes to Tika's pdf.PDFParser"),
        "{details}"
    );
}
