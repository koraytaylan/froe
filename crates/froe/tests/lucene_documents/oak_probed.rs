//! Branches whose expected documents were measured in the pinned image:
//! Oak 1.90.0's own `LuceneDocumentMaker` run over the same definitions as
//! memory node states, and the image's `FacetsConfig.build`, their fields
//! printed in order (`docs/analysis/lucene-oak-documents.md` §3.4, §3.7,
//! §3.8, §4.1.1, §5 and §7.1 cite each measurement). Where the memory node
//! state yields its properties in another order than the segment store
//! does, the case says so.
//!
//! The facet build order, the declared facet type, the facet dirty flag, the
//! relative null check, the `valueRegex` gate of the node name, a
//! non-string `valueRegex` and an aggregated `BINARIES`.

use super::*;

fn facet(name: &str) -> Node {
    Node::new().string("name", name).boolean("facets", true)
}

/// The facet build pass walks a `HashMap` keyed by `<dimension>_facet`:
/// the dimensions come out in Java hash order, two keys sharing a bucket
/// in the order the document added them. The node yields its properties as
/// `jcr:title`, `m`, `x1`, `beta`, `tags`, `zeta`, `alpha`; the pinned
/// image's `FacetsConfig.build` over facet fields added in that order
/// emits `beta`, `tags`, `x1`, `alpha`, `jcr:title`, `m`, `zeta` (and, over
/// `zeta`, `alpha`, `x1`, `jcr:title`, `m`, `beta`, `tags` — the order its
/// own `LuceneDocumentMaker` probe's memory node state yielded — `beta`,
/// `tags`, `alpha`, `x1`, `jcr:title`, `zeta`, `m`). Each dimension is its
/// doc value, its path term and its dimension term, then `:path`.
#[test]
fn the_facet_dimensions_follow_the_java_hash_order() {
    let dimensions = ["zeta", "alpha", "m", "beta", "x1", "jcr:title", "tags"];
    let definition = definition_with(
        dimensions
            .iter()
            .enumerate()
            .map(|(index, name)| {
                (
                    ["p0", "p1", "p2", "p3", "p4", "p5", "p6"][index],
                    facet(name),
                )
            })
            .collect(),
    );
    let mut subject = unstructured();
    for name in dimensions {
        subject = subject.string(name, &format!("v-{name}"));
    }
    let (_directory, made) = make("facet-order", &definition, &subject, marker_policy());
    let made = made.expect("the facets make the document");
    let added: Vec<&str> = made
        .facet_dimensions
        .iter()
        .map(|dimension| dimension.name.as_str())
        .collect();
    assert_eq!(
        added,
        ["jcr:title", "m", "x1", "beta", "tags", "zeta", "alpha"],
        "the order the facet fields were added in"
    );
    let mut expected = Vec::new();
    for dimension in ["beta", "tags", "x1", "alpha", "jcr:title", "m", "zeta"] {
        let field = format!("{dimension}_facet");
        let path = format!("{dimension}\u{1f}v-{dimension}");
        expected.push((field.clone(), Some(path.clone()), Vec::new()));
        expected.push((field.clone(), None, vec![path]));
        expected.push((field, None, vec![dimension.to_owned()]));
    }
    expected.push((":path".to_owned(), None, vec!["/content/page".to_owned()]));
    assert_eq!(fields(&made), expected);
}

/// The facet arms test the **declared** type, `STRING` when none is
/// declared, so an undeclared `LONG` or `BOOLEAN` is its text and a
/// `LONGS` is multi-valued; a declared `Long` adds nothing but its
/// dimension. Oak: `b␟true`, `n␟5`, `m␟1`, `m␟2`, then `:path`, with
/// `m` the one multi-valued dimension.
#[test]
fn a_facet_reads_its_values_as_the_declared_type() {
    let definition = definition_with(vec![
        ("n", facet("n")),
        ("m", facet("m")),
        ("b", facet("b")),
        ("dl", facet("dl").string("type", "Long")),
    ]);
    let subject = unstructured()
        .single("n", PropertyType::Long, "5")
        .multiple("m", PropertyType::Long, &["1", "2"])
        .boolean("b", true)
        .single("dl", PropertyType::Long, "7");
    let (_directory, made) = make("facet-types", &definition, &subject, marker_policy());
    let made = made.expect("the facets make the document");
    let paths: Vec<String> = fields(&made)
        .into_iter()
        .filter_map(|(_, doc_value, _)| doc_value)
        .collect();
    assert_eq!(paths, ["b\u{1f}true", "n\u{1f}5", "m\u{1f}1", "m\u{1f}2"]);
    assert_eq!(names(&made).last(), Some(&":path"));
    let mut dimensions: Vec<(String, bool)> = made
        .facet_dimensions
        .iter()
        .map(|dimension| (dimension.name.clone(), dimension.multi_valued))
        .collect();
    dimensions.sort();
    assert_eq!(
        dimensions,
        [
            ("b".to_owned(), false),
            ("dl".to_owned(), false),
            ("m".to_owned(), true),
            ("n".to_owned(), false),
        ]
    );
}

/// The array arm marks the document dirty whatever its values were: Oak
/// writes a `:path`-only document for `["", ""]` and for `[]`, and none for
/// a single empty string.
#[test]
fn an_empty_facet_array_still_makes_the_document() {
    let definition = definition_with(vec![("f", facet("f"))]);
    for (label, subject) in [
        (
            "facet-empty-values",
            unstructured().multiple("f", PropertyType::String, &["", ""]),
        ),
        (
            "facet-empty-array",
            unstructured().multiple("f", PropertyType::String, &[]),
        ),
    ] {
        let (_directory, made) = make(label, &definition, &subject, marker_policy());
        let made = made.unwrap_or_else(|| panic!("{label}: the array arm makes it dirty"));
        assert_eq!(names(&made), [":path"], "{label}");
        assert!(made.facet_dimensions[0].multi_valued, "{label}");
    }
    let subject = unstructured().string("f", "");
    let (_directory, made) = make("facet-empty-single", &definition, &subject, marker_policy());
    assert!(
        made.is_none(),
        "the single arm adds nothing for an empty value"
    );
}

/// `isPropertyNull`: a relative property whose intermediate node does not
/// exist is not null. Oak: no `:nullProps` without `jcr:content`, one
/// with a `jcr:content` lacking `foo`.
#[test]
fn a_relative_null_check_needs_its_intermediate_node() {
    let definition = definition_over(
        "nt:unstructured",
        vec![
            (
                "t",
                Node::new()
                    .string("name", "title")
                    .boolean("propertyIndex", true),
            ),
            (
                "rel",
                Node::new()
                    .string("name", "jcr:content/foo")
                    .boolean("nullCheckEnabled", true),
            ),
        ],
    );
    let subject = unstructured().string("title", "t");
    let (_directory, made) = make("null-missing", &definition, &subject, marker_policy());
    assert_eq!(names(&made.expect("a document")), [":path", "title"]);
    let subject = unstructured()
        .string("title", "t")
        .child("jcr:content", unstructured());
    let (_directory, made) = make("null-present", &definition, &subject, marker_policy());
    let made = made.expect("a document");
    assert_eq!(names(&made), [":path", "title", ":nullProps"]);
    assert_eq!(
        made.document.fields[2].tokens[0].bytes,
        b"jcr:content/foo".to_vec()
    );
}

/// One `nodeScopeIndex` definition over `title`, with `regex` adding the
/// definition-level `valueRegex`.
fn regex_definition(regex: impl FnOnce(Node) -> Node) -> Node {
    regex(definition_with(vec![(
        "t",
        Node::new()
            .string("name", "title")
            .boolean("nodeScopeIndex", true),
    )]))
}

/// The definition's `valueRegex` gates the node name's own `:fulltext`
/// value as it gates a property's. Oak, under `hello`: `other` adds only
/// `hello world`, `say-hello` adds its name after it.
#[test]
fn the_value_regex_gates_the_node_name() {
    let subject = unstructured().string("title", "hello world");
    let definition = regex_definition(|node| node.string("valueRegex", "hello"));
    let (_directory, made) = make("regex-name", &definition, &subject, marker_policy());
    let made = made.expect("a document");
    assert_eq!(
        fields(&made),
        [
            (":path".to_owned(), None, vec!["/content/page".to_owned()]),
            (
                ":fulltext".to_owned(),
                None,
                vec!["hello".to_owned(), "world".to_owned()]
            ),
        ]
    );
    // A pattern the name `page` matches lets it through.
    let definition = regex_definition(|node| node.string("valueRegex", "ag"));
    let subject = unstructured().string("title", "magic");
    let (_directory, made) = make("regex-name-match", &definition, &subject, marker_policy());
    assert_eq!(
        names(&made.expect("a document")),
        [":path", ":fulltext", ":fulltext"]
    );
}

/// `ConfigUtil.getOptionalValue(defn, "valueRegex", "")` reads a single
/// `LONG` as its text: Oak compiles `5`, so `x5y` passes and `abc` does
/// not.
#[test]
fn a_long_value_regex_is_its_text() {
    let definition = regex_definition(|node| node.single("valueRegex", PropertyType::Long, "5"));
    let subject = unstructured().string("title", "x5y");
    let (_directory, made) = make("regex-long-pass", &definition, &subject, marker_policy());
    assert_eq!(names(&made.expect("a document")), [":path", ":fulltext"]);
    let subject = unstructured().string("title", "abc");
    let (_directory, made) = make("regex-long-fail", &definition, &subject, marker_policy());
    assert_eq!(names(&made.expect("a document")), [":path"]);
}

/// `DefaultIndexWriter.updateDocument`: a `:path`-only document under a
/// `valueRegex` is not written — Oak made exactly that document for a
/// title the pattern does not find in a node whose name it does not find
/// either.
#[test]
fn a_path_only_document_under_a_value_regex_is_not_written() {
    let directory = TestDirectory::new("regex-path-only");
    let definition = regex_definition(|node| node.string("valueRegex", "hello"));
    publish(
        &directory.path,
        &definition,
        &unstructured().string("title", "nothing here"),
    );
    let repository = Repository::open(&directory.path).expect("open the repository");
    let root = repository.content_root().expect("the content root");
    let node = repository
        .node_at_path("/oak:index/test")
        .expect("resolve the definition")
        .expect("the definition exists");
    let mut warnings: Vec<IndexWarning> = Vec::new();
    let rules = IndexingRules::read(&node, "/oak:index/test", &root, &mut warnings)
        .expect("the definition reads");
    let page = repository
        .node_at_path("/content/page")
        .expect("resolve the node")
        .expect("the node exists");
    let rule = rules
        .applicable_rule(&page)
        .expect("resolve a rule")
        .expect("a rule applies");
    let maker = DocumentMaker::new("/oak:index/test", &rules, marker_policy());
    let made = maker
        .make(&page, "/content/page", &rule)
        .expect("make the document")
        .expect("the rule indexes every node of its type");
    assert_eq!(names(&made), [":path"]);
    assert!(maker.path_only_under_value_regex(&made.document));
}

/// `indexAggregatedNode` tests `Type.BINARY == property.getType()`, which
/// a `BINARIES` fails: its blobs are read as strings into unstored
/// `:fulltext` values. Oak: `top`, `alpha text`, `beta words`, the
/// child's primary type, the node name.
#[test]
fn an_aggregated_binaries_is_read_as_text() {
    let definition = definition_with(vec![(
        "t",
        Node::new()
            .string("name", "title")
            .boolean("nodeScopeIndex", true),
    )])
    .child(
        "aggregates",
        Node::new().child(
            "nt:unstructured",
            Node::new().child("include0", Node::new().string("path", "*")),
        ),
    );
    let subject = unstructured().string("title", "top").child(
        "c",
        unstructured().multiple("many", PropertyType::Binary, &["alpha text", "beta words"]),
    );
    let (_directory, made) = make("aggregate-binaries", &definition, &subject, marker_policy());
    let made = made.expect("a document");
    let values: Vec<(String, bool)> = made
        .document
        .fields
        .iter()
        .filter(|field| field.name == ":fulltext")
        .map(|field| {
            (
                field
                    .tokens
                    .iter()
                    .map(|token| String::from_utf8_lossy(&token.bytes).into_owned())
                    .collect::<Vec<_>>()
                    .join(" "),
                field.stored.is_some(),
            )
        })
        .collect();
    // The segment store yields the child's primary type before `many`,
    // where the probe's memory node state yielded it after.
    assert_eq!(
        values,
        [
            ("top".to_owned(), false),
            ("nt unstructured".to_owned(), false),
            ("alpha text".to_owned(), false),
            ("beta words".to_owned(), false),
            ("page".to_owned(), false),
        ]
    );
}

/// Each field as name, sorted-set doc value (as text) and terms.
fn fields(made: &MadeDocument) -> Vec<(String, Option<String>, Vec<String>)> {
    made.document
        .fields
        .iter()
        .map(|field| {
            let doc_value = match &field.doc_value {
                Some(DocValue::SortedSet(values)) => {
                    Some(String::from_utf8_lossy(&values[0]).into_owned())
                }
                _ => None,
            };
            (
                field.name.clone(),
                doc_value,
                field
                    .tokens
                    .iter()
                    .map(|token| String::from_utf8_lossy(&token.bytes).into_owned())
                    .collect(),
            )
        })
        .collect()
}

/// A multi-valued `valueRegex` is the `IllegalStateException` Oak's
/// constructor raises, measured in the pinned image: "Multiple values
/// provided for property valueRegex in index definition . Single value was
/// expected".
#[test]
fn a_multi_valued_value_regex_fails_as_oak_fails() {
    let directory = TestDirectory::new("regex-multi");
    let definition =
        regex_definition(|node| node.multiple("valueRegex", PropertyType::String, &["a", "b"]));
    publish(&directory.path, &definition, &unstructured());
    let repository = Repository::open(&directory.path).expect("open the repository");
    let root = repository.content_root().expect("the content root");
    let node = repository
        .node_at_path("/oak:index/test")
        .expect("resolve the definition")
        .expect("the definition exists");
    let mut warnings: Vec<IndexWarning> = Vec::new();
    let Err(failure) = IndexingRules::read(&node, "/oak:index/test", &root, &mut warnings) else {
        panic!("a multi-valued valueRegex fails the read");
    };
    let message = failure.to_string();
    assert!(
        message.contains("IllegalStateException")
            && message.contains(
                "Multiple values provided for property valueRegex in index definition . Single \
                 value was expected"
            ),
        "{message}"
    );
}
