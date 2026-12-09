//! §2 and §4 against Oak 1.90.0's own reading: the aggregates reader, the
//! matcher's type test and recursion limit, the walk's child order, the
//! property includes' tree order, the rule a subtype applies through, and
//! the type definitions a rule synthesizes (`IndexDefinition`,
//! `Aggregate`, `FulltextDocumentMaker`).

use super::fixtures::{
    Node, TestDirectory, definition_with, make, marker_policy, names, publish, unstructured,
};
use super::*;

/// The `:fulltext` terms of a made document, in field order.
fn fulltext_terms(made: &MadeDocument, field: &str) -> Vec<String> {
    made.document
        .fields
        .iter()
        .filter(|candidate| candidate.name == field)
        .flat_map(|candidate| {
            candidate
                .tokens
                .iter()
                .map(|token| String::from_utf8_lossy(&token.bytes).into_owned())
        })
        .collect()
}

/// The rule every case here starts from: `nt:base`, inherited, one
/// node-scope `jcr:title`.
fn titled_definition() -> Node {
    definition_with(vec![(
        "title",
        Node::new()
            .string("name", "jcr:title")
            .boolean("analyzed", true)
            .boolean("nodeScopeIndex", true),
    )])
}

fn with_aggregate(definition: Node, node_type: &str, aggregate: Node) -> Node {
    definition.child("aggregates", Node::new().child(node_type, aggregate))
}

fn titled(title: &str) -> Node {
    unstructured().string("jcr:title", title)
}

/// [`make`], keeping the maker's error.
fn try_make(
    name: &str,
    definition: &Node,
    subject: &Node,
) -> (TestDirectory, Result<Option<MadeDocument>, String>) {
    let directory = TestDirectory::new(name);
    publish(&directory.path, definition, subject);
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
        .map_err(|error| error.to_string());
    (directory, made)
}

/// `collectAggregates` reads **every** child of `aggregates/<type>` as an
/// include, whatever its name, and skips one whose `path` is not a
/// `STRING` (`NodeState.getString`).
#[test]
fn every_aggregate_child_with_a_string_path_is_an_include() {
    let definition = with_aggregate(
        titled_definition(),
        "nt:unstructured",
        Node::new()
            .child("content", Node::new().string("path", "inner"))
            .child("include0", Node::new().string("primaryType", "nt:file"))
            .child(
                "include1",
                Node::new().single("path", PropertyType::Name, "other"),
            ),
    );
    let subject = unstructured()
        .child("inner", titled("innercorn"))
        .child("other", titled("othercorn"));
    let (_directory, made) = make("aggregate-any-name", &definition, &subject, marker_policy());
    let terms = fulltext_terms(&made.expect("a document"), ":fulltext");
    assert!(
        terms.contains(&"innercorn".to_owned()),
        "an include named `content` is read: {terms:?}"
    );
    assert!(
        !terms.contains(&"othercorn".to_owned()),
        "a `NAME` path is no `STRING`, so that include is skipped: {terms:?}"
    );
}

/// A `STRING` path with no element leaves `elements` empty, and Java
/// indexes `elements[0]` unguarded the first time a document consults it.
#[test]
fn an_include_whose_path_has_no_element_fails_as_oak_does() {
    let definition = with_aggregate(
        titled_definition(),
        "nt:unstructured",
        Node::new().child("include0", Node::new().string("path", "/")),
    );
    let subject = unstructured().child("inner", titled("innercorn"));
    let (_directory, made) = try_make("aggregate-empty-path", &definition, &subject);
    let error = made.expect_err("Oak's matcher throws");
    assert!(error.contains("ArrayIndexOutOfBoundsException"), "{error}");
}

/// `NodeInclude.match` tests `primaryType` with `matchingType`: the
/// primary type **or any mixin**.
#[test]
fn an_includes_type_matches_a_mixin() {
    let definition = with_aggregate(
        titled_definition(),
        "nt:unstructured",
        Node::new().child(
            "include0",
            Node::new()
                .string("path", "*")
                .string("primaryType", "mix:title"),
        ),
    );
    let subject = unstructured()
        .child(
            "mixed",
            titled("mixedcorn").multiple("jcr:mixinTypes", PropertyType::Name, &["mix:title"]),
        )
        .child("plain", titled("plaincorn"));
    let (_directory, made) = make("aggregate-mixin", &definition, &subject, marker_policy());
    let terms = fulltext_terms(&made.expect("a document"), ":fulltext");
    assert!(terms.contains(&"mixedcorn".to_owned()), "{terms:?}");
    assert!(!terms.contains(&"plaincorn".to_owned()), "{terms:?}");
}

/// Every matcher is rooted in the rule's **combined** aggregate, built
/// with the default limit of five: the stored `reaggregateLimit` bounds
/// nothing, and a re-aggregation stops when the stack would reach five.
#[test]
fn the_reaggregation_limit_is_always_five() {
    let definition = with_aggregate(
        titled_definition(),
        "nt:unstructured",
        Node::new()
            .single("reaggregateLimit", PropertyType::Long, "1")
            .child("include0", Node::new().string("path", "a")),
    );
    let words = [
        "onecorn",
        "twocorn",
        "threecorn",
        "fourcorn",
        "fivecorn",
        "sixcorn",
        "sevencorn",
    ];
    let mut chain = titled(words[words.len() - 1]);
    for word in words.iter().rev().skip(1) {
        chain = titled(word).child("a", chain);
    }
    let subject = unstructured().child("a", chain);
    let (_directory, made) = make("aggregate-limit", &definition, &subject, marker_policy());
    let terms = fulltext_terms(&made.expect("a document"), ":fulltext");
    for word in &words[..5] {
        assert!(terms.contains(&(*word).to_owned()), "{word}: {terms:?}");
    }
    for word in &words[5..] {
        assert!(!terms.contains(&(*word).to_owned()), "{word}: {terms:?}");
    }
}

/// `new IndexingRule(rule, ntName)`: the `nt:base` rule applies to an
/// `nt:unstructured` node with **that** name's aggregate, so one declared
/// under `nt:base` aggregates nothing for it.
#[test]
fn a_subtype_node_takes_its_own_types_aggregate() {
    let definition = with_aggregate(
        titled_definition(),
        "nt:base",
        Node::new().child("include0", Node::new().string("path", "inner")),
    );
    let subject = unstructured().child("inner", titled("innercorn"));
    let (_directory, made) = make("aggregate-subtype", &definition, &subject, marker_policy());
    let terms = fulltext_terms(&made.expect("a document"), ":fulltext");
    assert!(!terms.contains(&"innercorn".to_owned()), "{terms:?}");
}

/// `rootIncludePath` is the **matched** path, so a `*` include writes
/// `fullnode:<child name>`.
#[test]
fn a_relative_node_field_names_the_matched_path() {
    let definition = with_aggregate(
        titled_definition(),
        "nt:unstructured",
        Node::new().child(
            "include0",
            Node::new()
                .string("path", "*")
                .boolean("relativeNode", true),
        ),
    );
    let subject = unstructured().child("meta", titled("metacorn"));
    let (_directory, made) = make("aggregate-matched", &definition, &subject, marker_policy());
    let made = made.expect("a document");
    let terms = fulltext_terms(&made, "fullnode:meta");
    assert!(terms.contains(&"metacorn".to_owned()), "{terms:?}");
    assert!(!names(&made).contains(&"fullnode:*"));
}

/// Without a `*` element live, `collectAggregatesForDirectMatchers` visits
/// the named children in a `HashMap`'s order — `zz` (bucket 0) before `a`
/// (bucket 1) — where a `*` makes it the stored order, `a` first.
#[test]
fn named_children_are_visited_in_hash_order() {
    let subject = unstructured()
        .child("a", titled("acorn"))
        .child("zz", titled("zzcorn"));
    let direct = with_aggregate(
        titled_definition(),
        "nt:unstructured",
        Node::new()
            .child("include0", Node::new().string("path", "a"))
            .child("include1", Node::new().string("path", "zz")),
    );
    let (_directory, made) = make("aggregate-direct", &direct, &subject, marker_policy());
    let terms = fulltext_terms(&made.expect("a document"), ":fulltext");
    let at = |word: &str| terms.iter().position(|term| term == word).expect(word);
    assert!(at("zzcorn") < at("acorn"), "{terms:?}");

    let patterned = with_aggregate(
        titled_definition(),
        "nt:unstructured",
        Node::new()
            .child("include0", Node::new().string("path", "a"))
            .child("include1", Node::new().string("path", "zz"))
            .child("include2", Node::new().string("path", "*/none")),
    );
    let (_directory, made) = make("aggregate-pattern", &patterned, &subject, marker_policy());
    let terms = fulltext_terms(&made.expect("a document"), ":fulltext");
    let at = |word: &str| terms.iter().position(|term| term == word).expect(word);
    assert!(at("acorn") < at("zzcorn"), "{terms:?}");
}

/// `collectPropConfigs` adds a `PropertyInclude` per relative definition in
/// **tree order**, and keeps one whose definition a later case-insensitive
/// `put` replaced in `propDefns`.
#[test]
fn property_includes_follow_tree_order_and_survive_a_replacement() {
    let relative = |name: &str| {
        Node::new()
            .string("name", name)
            .boolean("propertyIndex", true)
    };
    let definition = definition_with(vec![
        ("zeta", relative("jcr:content/zeta")),
        ("alpha", relative("jcr:content/alpha")),
        ("upper", relative("jcr:content/Zeta")),
    ])
    .string("codec", "oakCodec");
    // `:childOrder` on `properties` is the tree order.
    let definition = {
        let mut definition = definition;
        let rules = &mut definition.children[0].1;
        let rule = &mut rules.children[0].1;
        let properties = rule.children[0].1.clone().multiple(
            ":childOrder",
            PropertyType::Name,
            &["zeta", "alpha", "upper"],
        );
        rule.children[0].1 = properties;
        definition
    };
    let subject = unstructured().child(
        "jcr:content",
        unstructured()
            .string("zeta", "z")
            .string("alpha", "a")
            .string("Zeta", "Z"),
    );
    let (_directory, made) = make(
        "property-include-order",
        &definition,
        &subject,
        marker_policy(),
    );
    let made = made.expect("a document");
    let included: Vec<&str> = names(&made)
        .into_iter()
        .filter(|name| name.starts_with("jcr:content/"))
        .collect();
    assert_eq!(
        included,
        ["jcr:content/zeta", "jcr:content/alpha", "jcr:content/Zeta"]
    );
}

/// The **definition's** `nodeTypeIndex` gives every rule `jcr:primaryType`
/// and `jcr:mixinTypes` property definitions in place of its own, and
/// `ensureNodeTypeIndexingIsConsistent` adds `jcr:mixinTypes` beside an
/// indexed `jcr:primaryType`.
#[test]
fn the_synthesized_type_definitions_reach_the_document() {
    let subject = unstructured().multiple("jcr:mixinTypes", PropertyType::Name, &["mix:title"]);
    let node_type_index = definition_with(vec![(
        "ignored",
        Node::new()
            .string("name", "jcr:title")
            .boolean("propertyIndex", true),
    )])
    .boolean("nodeTypeIndex", true)
    .string("codec", "oakCodec");
    let (_directory, made) = make(
        "node-type-index",
        &node_type_index,
        &subject,
        marker_policy(),
    );
    let made = made.expect("every node of the type is indexed");
    let fields = names(&made);
    assert!(fields.contains(&"jcr:primaryType"), "{fields:?}");
    assert!(fields.contains(&"jcr:mixinTypes"), "{fields:?}");
    assert!(!fields.contains(&"jcr:title"), "{fields:?}");

    let primary_only = definition_with(vec![(
        "type",
        Node::new()
            .string("name", "jcr:primaryType")
            .boolean("propertyIndex", true),
    )])
    .string("codec", "oakCodec");
    let (_directory, made) = make(
        "primary-type-only",
        &primary_only,
        &subject,
        marker_policy(),
    );
    let made = made.expect("a document");
    let fields = names(&made);
    assert!(fields.contains(&"jcr:mixinTypes"), "{fields:?}");
}
