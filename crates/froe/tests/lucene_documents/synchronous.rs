//! What the synchronous editor of a definition without `async` builds and
//! plan 0010's reindex refuses: function restrictions, `dynamicBoost` and
//! `similarityTags` (`oak-search`/`oak-lucene` 1.90.0
//! `FulltextDocumentMaker`, `LuceneDocumentMaker`,
//! `FunctionIndexProcessor`) — and the 1.90.0 branches every reading
//! shares: the ordered doc value's declared type, and a binary the rule's
//! type list leaves out.

use super::*;

fn make_synchronous(
    name: &str,
    definition: &Node,
    subject: &Node,
) -> (TestDirectory, Option<MadeDocument>) {
    make_read_by(
        name,
        definition,
        subject,
        marker_policy(),
        IndexingRules::read_for_synchronous_editor,
    )
}

fn function(text: &str) -> Node {
    Node::new().string("function", text)
}

fn field<'made>(made: &'made MadeDocument, name: &str) -> &'made Field {
    made.document
        .fields
        .iter()
        .find(|field| field.name == name)
        .unwrap_or_else(|| panic!("no field {name}"))
}

fn doc_value(made: &MadeDocument, name: &str) -> DocValue {
    field(made, name).doc_value.clone().expect("a doc value")
}

/// `indexFunctionRestrictions` runs between the null-check and the
/// not-null-check markers; an ordered function writes `:dv` and the
/// function's text first, then its typed field.
#[test]
fn a_function_restriction_is_indexed_under_its_polish_notation() {
    let definition = definition_over(
        "nt:unstructured",
        vec![
            ("title", analyzed("jcr:title")),
            (
                "lowerTitle",
                function("fn:lower-case(@jcr:title)").boolean("ordered", true),
            ),
            (
                "absent",
                Node::new()
                    .string("name", "jcr:description")
                    .boolean("nullCheckEnabled", true),
            ),
            (
                "present",
                analyzed("jcr:title").boolean("notNullCheckEnabled", true),
            ),
        ],
    );
    let subject = unstructured().string("jcr:title", "Hello World");
    let (_directory, made) = make_synchronous("function-lower", &definition, &subject);
    let made = made.expect("the node yields a document");
    assert_eq!(
        names(&made),
        vec![
            ":path",
            "full:jcr:title",
            ":nullProps",
            ":dvfunction*lower*@jcr:title",
            "function*lower*@jcr:title",
            ":notNullProps",
            ":fulltext",
        ]
    );
    assert_eq!(
        doc_value(&made, ":dvfunction*lower*@jcr:title"),
        DocValue::Sorted(b"hello world".to_vec())
    );
    assert_eq!(
        describe(field(&made, "function*lower*@jcr:title")),
        (
            "function*lower*@jcr:title".to_owned(),
            IndexOptions::Documents,
            false,
            false,
            vec!["hello world".to_owned()]
        )
    );
}

/// `coalesce` takes its second argument when the first is absent; `first`
/// keeps one value; a stored value's `length` is its record's UTF-8 byte
/// count and makes a `LONG`; the synthesized `:localname`.
#[test]
fn the_functions_compute_as_oaks_stack_does() {
    let definition = definition_over(
        "nt:unstructured",
        vec![
            ("title", analyzed("jcr:title")),
            (
                "coalesced",
                function("coalesce([jcr:missing], [jcr:title])"),
            ),
            ("first", function("first([tags])")),
            ("length", function("length([tags])")),
            ("local", function("upper(localname())")),
            ("absent", function("lower([jcr:missing])")),
        ],
    );
    let subject = unstructured().string("jcr:title", "Hello").multiple(
        "tags",
        PropertyType::String,
        &["ab", "çd"],
    );
    let (_directory, made) = make_synchronous("function-stack", &definition, &subject);
    let made = made.expect("the node yields a document");
    // The restrictions come in the `properties` node's tree order, which
    // without `:childOrder` is the stored map's.
    assert_eq!(
        names(&made),
        vec![
            ":path",
            "full:jcr:title",
            "function*first*@tags",
            "function*upper*@:localname",
            "function*length*@tags",
            "function*length*@tags",
            "function*coalesce*@jcr:missing*@jcr:title",
            ":fulltext",
        ]
    );
    let tokens = |at: usize| describe(&made.document.fields[at]).4;
    assert_eq!(tokens(2), ["ab"]);
    assert_eq!(tokens(3), ["PAGE"]);
    assert_eq!(tokens(6), ["Hello"]);
    // Two `LongField`s, whose full-precision terms are the lengths 2 and 3
    // ("çd" is three UTF-8 bytes): a long's first trie term is the
    // shift-0 prefix byte `0x20` and its value's sortable bits.
    let full_precision = |at: usize| made.document.fields[at].tokens[0].bytes.clone();
    assert_eq!(full_precision(4)[0], 0x20);
    assert_eq!(full_precision(4).last(), Some(&2));
    assert_eq!(full_precision(5).last(), Some(&3));
}

/// A property name holding `*` splits into a token no function knows, and
/// Oak's stack pops empty: `NoSuchElementException` fails the commit.
#[test]
fn a_function_that_empties_its_stack_fails_the_document() {
    let definition = definition_over(
        "nt:unstructured",
        vec![
            ("title", analyzed("jcr:title")),
            ("starred", function("lower([a*b])")),
        ],
    );
    let subject = unstructured().string("jcr:title", "Hello");
    let directory = TestDirectory::new("function-empty-stack");
    publish(&directory.path, &definition, &subject);
    let repository = Repository::open(&directory.path).expect("open the repository");
    let root = repository.content_root().expect("the content root");
    let node = repository
        .node_at_path("/oak:index/test")
        .expect("resolve the definition")
        .expect("the definition exists");
    let rules = IndexingRules::read_for_synchronous_editor(
        &node,
        "/oak:index/test",
        &root,
        &mut Vec::new(),
    )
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
    let error = maker
        .make(&page, "/content/page", &rule)
        .expect_err("Oak's commit fails");
    assert!(
        error.to_string().contains("NoSuchElementException"),
        "{error}"
    );
}

/// `dynamicBoost`: every child of the property's parent with a single
/// `name` and a finite `confidence` gives an `AugmentedField` per token of
/// the name, and the whole name when it splits; a confidence that is no
/// number is skipped.
#[test]
fn dynamic_boost_writes_one_weighted_field_per_tag_token() {
    let definition = definition_over(
        "nt:unstructured",
        vec![
            ("title", analyzed("jcr:title")),
            (
                "predicted",
                Node::new()
                    .string("name", "predictedTags")
                    .boolean("dynamicBoost", true),
            ),
        ],
    );
    let tag = |name: &str, confidence: &str, confidence_type: PropertyType| {
        Node::new()
            .string("name", name)
            .single("confidence", confidence_type, confidence)
    };
    let subject = unstructured()
        .string("predictedTags", "x")
        .child("t1", tag("Animal:Dog/Puppy", "0.75", PropertyType::Double))
        .child("t2", tag("cat", "abc", PropertyType::String))
        .child("t3", tag("dog", "2.0", PropertyType::Double))
        .child("t4", tag("bird", "2.5", PropertyType::String));
    let (_directory, made) = make_synchronous("dynamic-boost", &definition, &subject);
    let made = made.expect("the node yields a document");
    // The tags come in the stored child order: `t3` before `t1`.
    assert_eq!(
        names(&made),
        vec![
            ":path",
            "/dog",
            "/animal",
            "/puppy",
            "/animal:dog/puppy",
            "/bird",
            ":fulltext",
        ]
    );
    let animal = field(&made, "/animal");
    assert_eq!(
        describe(animal),
        (
            "/animal".to_owned(),
            IndexOptions::Documents,
            false,
            true,
            vec!["1".to_owned()]
        )
    );
    assert!((animal.boost - 0.75).abs() < f32::EPSILON);
    // `/dog` is already present when `t1` comes: its 0.75 is dropped.
    assert!((field(&made, "/dog").boost - 2.0).abs() < f32::EPSILON);
    assert!((field(&made, "/bird").boost - 2.5).abs() < f32::EPSILON);
}

/// `similarityTags`: the single value as a stored, analyzed `simtags`.
#[test]
fn similarity_tags_are_a_stored_analyzed_field() {
    let definition = definition_over(
        "nt:unstructured",
        vec![
            ("title", analyzed("jcr:title")),
            (
                "tags",
                Node::new()
                    .string("name", "tags")
                    .boolean("similarityTags", true),
            ),
        ],
    );
    let subject = unstructured().string("tags", "Red blue");
    let (_directory, made) = make_synchronous("similarity-tags", &definition, &subject);
    let made = made.expect("the node yields a document");
    assert_eq!(names(&made), vec![":path", "simtags", ":fulltext"]);
    let simtags = field(&made, "simtags");
    assert_eq!(
        simtags.stored,
        Some(StoredValue::Text("Red blue".to_owned()))
    );
    assert_eq!(describe(simtags).4, ["red", "blue"]);
}

/// `PropertyDefinition.getType()` is `STRING` when `type` is not set, so
/// an ordered `LONG` is a sorted doc value of its text; a declared type the
/// value does not convert to adds nothing and fails nothing.
#[test]
fn an_ordered_value_takes_the_declared_type_or_string() {
    let definition = definition_over(
        "nt:unstructured",
        vec![
            ("title", analyzed("jcr:title")),
            (
                "count",
                Node::new().string("name", "count").boolean("ordered", true),
            ),
            (
                "when",
                Node::new()
                    .string("name", "when")
                    .string("type", "Date")
                    .boolean("ordered", true),
            ),
            (
                "rank",
                Node::new()
                    .string("name", "rank")
                    .string("type", "Long")
                    .boolean("ordered", true),
            ),
        ],
    );
    let subject = unstructured()
        .single("count", PropertyType::Long, "42")
        .string("when", "not a date")
        .single("rank", PropertyType::Double, "2.75");
    let (_directory, made) = make("ordered-declared", &definition, &subject, marker_policy());
    let made = made.expect("the node yields a document");
    // In the node's stored property order.
    assert_eq!(
        names(&made),
        vec![":path", ":dvrank", ":dvcount", ":fulltext"]
    );
    assert_eq!(
        doc_value(&made, ":dvcount"),
        DocValue::Sorted(b"42".to_vec())
    );
    // `getValue(Type.LONG)` of a `DOUBLE` is its `(long)` cast.
    assert_eq!(doc_value(&made, ":dvrank"), DocValue::Numeric(2));
}

/// `else if (BINARY && includeTypeForFullText)`: a binary the rule's type
/// list leaves out takes the last branch, whose typed field reads the
/// binary as a string.
#[test]
fn a_binary_the_rule_leaves_out_is_a_typed_string() {
    let definition = definition_over(
        "nt:unstructured",
        vec![
            ("title", analyzed("jcr:title")),
            (
                "data",
                Node::new()
                    .string("name", "jcr:data")
                    .boolean("propertyIndex", true),
            ),
        ],
    );
    let definition = with_rule_types(definition, &["String"]);
    let subject = unstructured().single("jcr:data", PropertyType::Binary, "some bytes");
    let (_directory, made) = make("binary-excluded", &definition, &subject, marker_policy());
    let made = made.expect("the node yields a document");
    assert_eq!(names(&made), vec![":path", "jcr:data", ":fulltext"]);
    assert_eq!(describe(field(&made, "jcr:data")).4, ["some bytes"]);

    // Included, a binary under a definition that is not fulltext-enabled
    // still takes the binary branch, and marks the document dirty.
    let definition = definition_over(
        "nt:unstructured",
        vec![
            ("title", analyzed("jcr:title")),
            (
                "data",
                Node::new()
                    .string("name", "jcr:data")
                    .boolean("propertyIndex", true),
            ),
        ],
    );
    let subject = unstructured().string("jcr:mimeType", "text/plain").single(
        "jcr:data",
        PropertyType::Binary,
        "some bytes",
    );
    let (_directory, made) = make("binary-included", &definition, &subject, marker_policy());
    let made = made.expect("the node yields a document");
    assert_eq!(names(&made), vec![":path", ":fulltext", ":fulltext"]);
}

/// `definition` with `includePropertyTypes` on its one rule.
fn with_rule_types(mut definition: Node, types: &[&str]) -> Node {
    let rules = &mut definition
        .children
        .iter_mut()
        .find(|(name, _)| name == "indexRules")
        .expect("indexRules")
        .1;
    let rule = &mut rules.children[0].1;
    *rule = rule
        .clone()
        .multiple("includePropertyTypes", PropertyType::String, types);
    definition
}

/// `maxFieldLength` 0: `LimitTokenCountAnalyzer(analyzer, 0)` pulls no
/// token, so every analyzed field is in the document with no term — and
/// still takes a norm. Plan 0010's reindex refuses the definition.
#[test]
fn a_maximum_field_length_of_zero_empties_every_analyzed_field() {
    let mut definition = definition_over("nt:unstructured", vec![("title", analyzed("jcr:title"))]);
    definition = definition.single("maxFieldLength", PropertyType::Long, "0");
    let subject = unstructured().string("jcr:title", "Hello World");
    let (_directory, made) = make_synchronous("field-length-zero", &definition, &subject);
    let made = made.expect("the node yields a document");
    assert_eq!(names(&made), vec![":path", "full:jcr:title", ":fulltext"]);
    for field in &made.document.fields[1..] {
        assert!(field.tokens.is_empty(), "{} keeps no term", field.name);
    }

    let directory = TestDirectory::new("field-length-zero-reindex");
    publish(&directory.path, &definition, &subject);
    let repository = Repository::open(&directory.path).expect("open the repository");
    let root = repository.content_root().expect("the content root");
    let node = repository
        .node_at_path("/oak:index/test")
        .expect("resolve the definition")
        .expect("the definition exists");
    let refused = IndexingRules::read(&node, "/oak:index/test", &root, &mut Vec::new());
    assert!(refused.is_err(), "plan 0010's reindex keeps its refusal");
}

/// `useInSimilarity` (checked against Oak 1.90.0's `LuceneDocumentMaker`):
/// a binary goes to `indexSimilarityBinaries` ahead of every other branch
/// — `sim:<name>` of its big-endian doubles in `Double.toString`, then
/// `simbin:<name>` of its bytes — and a string value to
/// `indexSimilarityStrings` after its `:fulltext`, where a part
/// `Double.parseDouble` refuses drops only the `simbin` field. The
/// `sim:` field's tokens are `LSHAnalyzer`'s: one position, the min-hashes.
#[test]
fn use_in_similarity_writes_the_lsh_and_binary_fields() {
    let similar = |name: &str, node_scope: bool| {
        Node::new()
            .string("name", name)
            .boolean("nodeScopeIndex", node_scope)
            .boolean("useInSimilarity", true)
    };
    let definition = definition_over(
        "nt:unstructured",
        vec![
            ("title", analyzed("jcr:title")),
            ("vec", similar("vec", true)),
            ("bad", similar("bad", true)),
            ("fv", similar("fv", false)),
        ],
    );
    let subject = unstructured()
        .string("bad", "x,1")
        .string("vec", "0.5,1.5,2.5,3.5,4.5,5.5")
        .single("fv", PropertyType::Binary, "ABCDEFGHabcdefgh!!");
    let (_directory, made) = make_synchronous("similarity", &definition, &subject);
    let made = made.expect("the node yields a document");
    let names = names(&made);
    for expected in ["sim:fv", "simbin:fv", "sim:bad", "sim:vec", "simbin:vec"] {
        assert!(names.contains(&expected), "{expected} in {names:?}");
    }
    assert!(!names.contains(&"simbin:bad"), "{names:?}");
    assert_eq!(
        field(&made, "sim:fv").stored,
        Some(StoredValue::Text(
            "2393736.541207228 1.2926117907728089E161".to_owned()
        ))
    );
    assert_eq!(
        field(&made, "simbin:fv").stored,
        Some(StoredValue::Binary(b"ABCDEFGHabcdefgh!!".to_vec()))
    );
    let mut expected = Vec::new();
    for value in [0.5f64, 1.5, 2.5, 3.5, 4.5, 5.5] {
        expected.extend_from_slice(&value.to_be_bytes());
    }
    assert_eq!(
        field(&made, "simbin:vec").stored,
        Some(StoredValue::Binary(expected))
    );
    let lsh = field(&made, "sim:vec");
    assert_eq!(lsh.tokens.len(), 512);
    assert_eq!(lsh.tokens[0].position_increment, 1);
    assert!(
        lsh.tokens[1..]
            .iter()
            .all(|token| token.position_increment == 0)
    );
    // Fewer than five features: no shingle, no token.
    assert_eq!(field(&made, "sim:bad").tokens, Vec::new());
}
