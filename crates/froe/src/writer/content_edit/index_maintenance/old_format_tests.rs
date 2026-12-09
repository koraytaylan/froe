//! `IndexDefinition.updateDefinition` on the synchronous Lucene path
//! (`write-index-lifecycle.md` §6.6.1): the `indexRules` a definition in
//! the old format gets, checked against what Oak 1.90.0's own
//! `updateDefinition` writes for the same definitions — each expected
//! listing is the output of a probe that runs it over the definition's
//! state, nodes in `:childOrder` order and properties sorted by name.

use crate::content::node::{NodeState, PropertyValues};
use crate::content::property::PropertyType;
use crate::writer::content_edit::fixture::Node;

use super::lifecycle_tests::{
    boolean, child, commit, long, node, repository, set_line, text, texts, titled,
};

/// Oak's `Type` name of a property, as `Type.toString` gives it.
fn type_name(property_type: PropertyType, multiple: bool) -> String {
    let name = match property_type {
        PropertyType::String => "STRING",
        PropertyType::Binary => "BINARY",
        PropertyType::Long => "LONG",
        PropertyType::Double => "DOUBLE",
        PropertyType::Date => "DATE",
        PropertyType::Boolean => "BOOLEAN",
        PropertyType::Name => "NAME",
        PropertyType::Path => "PATH",
        PropertyType::Reference => "REFERENCE",
        PropertyType::WeakReference => "WEAKREFERENCE",
        PropertyType::Uri => "URI",
        PropertyType::Decimal => "DECIMAL",
    };
    if multiple {
        format!("{name}S")
    } else {
        name.to_owned()
    }
}

/// The probe's listing of `state` at `path`: its properties sorted by
/// name, then its children in `:childOrder` order, the rest sorted.
fn dump(path: &str, state: &NodeState<'_>, out: &mut Vec<String>) {
    let mut properties: Vec<String> = state
        .properties()
        .unwrap()
        .into_iter()
        .map(|property| {
            let (multiple, value) = match &property.values {
                PropertyValues::Single(value) => (false, value.as_text().unwrap()),
                PropertyValues::Multiple(values) => (
                    true,
                    format!(
                        "[{}]",
                        values
                            .iter()
                            .map(|value| value.as_text().unwrap())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                ),
            };
            format!(
                "{}={}={value}",
                property.name,
                type_name(property.property_type, multiple)
            )
        })
        .collect();
    properties.sort();
    out.push(format!("{path} {{{}}}", properties.join(", ")));
    let mut names = texts(state, ":childOrder");
    let mut rest: Vec<String> = state
        .child_node_entries()
        .unwrap()
        .into_iter()
        .map(|(name, _)| name)
        .filter(|name| !names.contains(name))
        .collect();
    rest.sort();
    names.extend(rest);
    for name in names {
        dump(
            &format!("{path}/{name}"),
            &child(state, &name).unwrap(),
            out,
        );
    }
}

/// A Lucene definition in the old format, over `oakCodec` so plan 0010's
/// writer reproduces it.
fn old_format() -> Node {
    Node::typed("oak:QueryIndexDefinition")
        .string("type", "lucene")
        .string(
            "codec",
            crate::index::lucene::documents::rules::OAK_CODEC_NAME,
        )
}

fn untyped() -> Node {
    Node::default()
}

/// Commits a content change over `definition` reindexed and returns the
/// listing of its `indexRules` and the definition after the commit.
fn rewritten(definition: Node) -> Vec<String> {
    let (mut store, head) = repository(
        vec![("lucene", definition.boolean("reindex", true))],
        Node::typed("nt:unstructured"),
    );
    let (head, _) = commit(
        &mut store,
        head,
        &[&set_line("/content", "x", "String", r#""y""#)],
    )
    .unwrap();
    let definition = node(&store, head, "/oak:index/lucene");
    let mut out = Vec::new();
    dump(
        "/indexRules",
        &child(&definition, "indexRules").unwrap(),
        &mut out,
    );
    out
}

#[test]
fn ordered_property_names_get_property_index_rules() {
    let definition = old_format()
        .boolean("fulltextEnabled", false)
        .multiple(
            "includePropertyNames",
            PropertyType::String,
            &["jcr:title", "count"],
        )
        .multiple("orderedProps", PropertyType::String, &["count"])
        .child(
            "properties",
            untyped().child("count", untyped().string("type", "Long")),
        );
    assert_eq!(
        rewritten(definition),
        [
            "/indexRules {:childOrder=NAMES=[nt:base], jcr:primaryType=NAME=nt:unstructured}",
            "/indexRules/nt:base {includePropertyTypes=STRING=all, jcr:primaryType=NAME=nt:unstructured}",
            "/indexRules/nt:base/properties {:childOrder=NAMES=[count, jcr:title], jcr:primaryType=NAME=nt:unstructured}",
            "/indexRules/nt:base/properties/count {jcr:primaryType=NAME=nt:unstructured, name=STRING=count, ordered=BOOLEAN=true, propertyIndex=BOOLEAN=true, type=STRING=Long}",
            "/indexRules/nt:base/properties/jcr:title {jcr:primaryType=NAME=nt:unstructured, name=STRING=jcr:title, propertyIndex=BOOLEAN=true}",
        ]
    );
}

#[test]
fn declared_types_and_excludes_get_fulltext_rules_with_the_catch_all() {
    let definition = old_format()
        .multiple("excludePropertyNames", PropertyType::String, &["Secret"])
        .names("declaringNodeTypes", &["nt:unstructured"])
        .child(
            "properties",
            untyped()
                .child(
                    "jcr:title",
                    untyped().prop("boost", PropertyType::Double, "2.0"),
                )
                .child("leaf", untyped().boolean("analyzed", false))
                .child("branch", untyped().child("deeper", untyped())),
        );
    assert_eq!(
        rewritten(definition),
        [
            "/indexRules {:childOrder=NAMES=[nt:unstructured], jcr:primaryType=NAME=nt:unstructured}",
            "/indexRules/nt:unstructured {includePropertyTypes=STRING=all, inherited=BOOLEAN=false, jcr:primaryType=NAME=nt:unstructured}",
            "/indexRules/nt:unstructured/properties {:childOrder=NAMES=[jcr:title, secret, leaf, prop0], jcr:primaryType=NAME=nt:unstructured}",
            "/indexRules/nt:unstructured/properties/jcr:title {analyzed=BOOLEAN=true, boost=DOUBLE=2.0, jcr:primaryType=NAME=nt:unstructured, name=STRING=jcr:title, nodeScopeIndex=BOOLEAN=true, propertyIndex=BOOLEAN=false, useInExcerpt=BOOLEAN=true}",
            "/indexRules/nt:unstructured/properties/secret {index=BOOLEAN=false, jcr:primaryType=NAME=nt:unstructured, name=STRING=secret}",
            "/indexRules/nt:unstructured/properties/leaf {analyzed=BOOLEAN=false, jcr:primaryType=NAME=nt:unstructured, name=STRING=leaf, nodeScopeIndex=BOOLEAN=true, propertyIndex=BOOLEAN=false, useInExcerpt=BOOLEAN=true}",
            "/indexRules/nt:unstructured/properties/prop0 {analyzed=BOOLEAN=true, isRegexp=BOOLEAN=true, jcr:primaryType=NAME=nt:unstructured, name=STRING=^[^\\/]*$, nodeScopeIndex=BOOLEAN=true, propertyIndex=BOOLEAN=false, useInExcerpt=BOOLEAN=true}",
        ]
    );
}

#[test]
fn relative_names_take_generated_node_names_and_their_copied_settings() {
    let definition = old_format()
        .multiple(
            "includePropertyNames",
            PropertyType::String,
            &["jcr:content/jcr:title", "title"],
        )
        .boolean("oak.experimental.storage", false)
        .multiple(
            "includePropertyTypes",
            PropertyType::String,
            &["String", "Name"],
        )
        .child(
            "properties",
            untyped().child(
                "jcr:content",
                untyped().child("jcr:title", untyped().string("name", "renamed")),
            ),
        );
    assert_eq!(
        rewritten(definition),
        [
            "/indexRules {:childOrder=NAMES=[nt:base], jcr:primaryType=NAME=nt:unstructured}",
            "/indexRules/nt:base {includePropertyTypes=STRINGS=[String, Name], jcr:primaryType=NAME=nt:unstructured}",
            "/indexRules/nt:base/properties {:childOrder=NAMES=[prop0, title], jcr:primaryType=NAME=nt:unstructured}",
            "/indexRules/nt:base/properties/prop0 {analyzed=BOOLEAN=true, jcr:primaryType=NAME=nt:unstructured, name=STRING=renamed, nodeScopeIndex=BOOLEAN=true, propertyIndex=BOOLEAN=false, useInExcerpt=BOOLEAN=false}",
            "/indexRules/nt:base/properties/title {analyzed=BOOLEAN=true, jcr:primaryType=NAME=nt:unstructured, name=STRING=title, nodeScopeIndex=BOOLEAN=true, propertyIndex=BOOLEAN=false, useInExcerpt=BOOLEAN=false}",
        ]
    );
}

#[test]
fn clashing_node_names_share_one_node_and_both_stay_in_the_child_order() {
    let definition = old_format()
        .multiple(
            "includePropertyNames",
            PropertyType::String,
            &["a/b", "prop0", "c"],
        )
        .multiple("excludePropertyNames", PropertyType::String, &["X/Y"])
        .child(
            "properties",
            untyped()
                .child("prop0", untyped().string("type", "Date"))
                .child("zeta", Node::typed("nt:folder").string("type", "Long"))
                .child(
                    "a",
                    untyped().child("b", untyped().prop("weight", PropertyType::Long, "5")),
                ),
        );
    assert_eq!(
        rewritten(definition),
        [
            "/indexRules {:childOrder=NAMES=[nt:base], jcr:primaryType=NAME=nt:unstructured}",
            "/indexRules/nt:base {includePropertyTypes=STRING=all, jcr:primaryType=NAME=nt:unstructured}",
            "/indexRules/nt:base/properties {:childOrder=NAMES=[zeta, prop0, c, prop0, prop1], jcr:primaryType=NAME=nt:unstructured}",
            "/indexRules/nt:base/properties/zeta {analyzed=BOOLEAN=true, jcr:primaryType=NAME=nt:folder, name=STRING=zeta, nodeScopeIndex=BOOLEAN=true, propertyIndex=BOOLEAN=false, type=STRING=Long, useInExcerpt=BOOLEAN=true}",
            "/indexRules/nt:base/properties/prop0 {analyzed=BOOLEAN=true, index=BOOLEAN=false, jcr:primaryType=NAME=nt:unstructured, name=STRING=x/y, nodeScopeIndex=BOOLEAN=true, propertyIndex=BOOLEAN=false, type=STRING=Date, useInExcerpt=BOOLEAN=true}",
            "/indexRules/nt:base/properties/c {analyzed=BOOLEAN=true, jcr:primaryType=NAME=nt:unstructured, name=STRING=c, nodeScopeIndex=BOOLEAN=true, propertyIndex=BOOLEAN=false, useInExcerpt=BOOLEAN=true}",
            "/indexRules/nt:base/properties/prop0 {analyzed=BOOLEAN=true, index=BOOLEAN=false, jcr:primaryType=NAME=nt:unstructured, name=STRING=x/y, nodeScopeIndex=BOOLEAN=true, propertyIndex=BOOLEAN=false, type=STRING=Date, useInExcerpt=BOOLEAN=true}",
            "/indexRules/nt:base/properties/prop1 {analyzed=BOOLEAN=true, jcr:primaryType=NAME=nt:unstructured, name=STRING=a/b, nodeScopeIndex=BOOLEAN=true, propertyIndex=BOOLEAN=false, useInExcerpt=BOOLEAN=true, weight=LONG=5}",
        ]
    );
}

/// A property index over `jcr:title` of `nt:unstructured` nodes in the
/// old format — declared, because the fixture's type registry records no
/// subtypes under `nt:base`.
fn old_format_title_index() -> Node {
    old_format()
        .boolean("fulltextEnabled", false)
        .names("declaringNodeTypes", &["nt:unstructured"])
        .multiple("includePropertyNames", PropertyType::String, &["jcr:title"])
}

/// The paths the definition at `/oak:index/lucene` finds for `jcr:title`
/// = `value`.
fn titled_paths(
    store: &crate::writer::memory_segments::MemorySegments,
    head: crate::segment::record::RecordIdentifier,
    value: &str,
) -> Vec<String> {
    let definition = node(store, head, "/oak:index/lucene");
    let read =
        crate::index::definition::IndexDefinition::read(&definition, "/oak:index/lucene").unwrap();
    let mut found = crate::index::lucene::term_lookup::stored_paths_for_term(
        store,
        &definition,
        &read,
        "jcr:title",
        value,
        10,
    )
    .unwrap();
    found.sort();
    found
}

#[test]
fn a_reindexed_old_format_definition_is_rewritten_and_its_clone_is_the_rewrite() {
    let (mut store, head) = repository(
        vec![(
            "lucene",
            old_format_title_index()
                .boolean("reindex", true)
                .child("properties", untyped()),
        )],
        Node::typed("nt:unstructured").child("a", titled("alpha")),
    );
    let (head, staged) = commit(
        &mut store,
        head,
        &[&set_line("/content", "x", "String", r#""y""#)],
    )
    .unwrap();
    let definition = node(&store, head, "/oak:index/lucene");
    // `updateDefinition`: the flat settings and `properties` gone,
    // `:version` from the base state, which has no `:data`.
    assert_eq!(long(&definition, ":version"), Some(2));
    for name in ["fulltextEnabled", "includePropertyNames"] {
        assert!(definition.property(name).unwrap().is_none(), "{name}");
    }
    assert!(child(&definition, "properties").is_none());
    assert!(child(&definition, "indexRules").is_some());
    assert!(definition.property("declaringNodeTypes").unwrap().is_none());
    // `ReindexOperations.apply(true)` clones the builder's state as it
    // stands: rewritten, with the reindex bookkeeping.
    let stored = child(&definition, ":index-definition").unwrap();
    assert!(child(&stored, "indexRules").is_some());
    assert!(child(&stored, "properties").is_none());
    assert!(stored.property("includePropertyNames").unwrap().is_none());
    assert_eq!(long(&stored, ":version"), Some(2));
    assert_eq!(boolean(&stored, "reindex"), Some(false));
    assert_eq!(long(&stored, "reindexCount"), Some(1));
    assert_eq!(long(&stored, "seed"), long(&definition, "seed"));
    assert!(
        staged
            .index
            .actions
            .iter()
            .any(|action| action.action.starts_with("indexRules written")),
        "{:?}",
        staged.index.actions
    );
    assert_eq!(titled_paths(&store, head, "alpha"), ["/content/a"]);
}

#[test]
fn an_incremental_commit_rewrites_the_definition_and_keeps_the_old_format_clone() {
    let (mut store, head) = repository(
        vec![("lucene", old_format_title_index())],
        Node::typed("nt:unstructured").child("a", titled("alpha")),
    );
    let (head, _) = commit(
        &mut store,
        head,
        &[&set_line("/content/a", "jcr:title", "String", r#""beta""#)],
    )
    .unwrap();
    let definition = node(&store, head, "/oak:index/lucene");
    assert!(child(&definition, "indexRules").is_some());
    assert!(definition.property("fulltextEnabled").unwrap().is_none());
    assert_eq!(long(&definition, ":version"), Some(2));
    // `createIndexDefinition` cloned the base state before the rewrite.
    let stored = child(&definition, ":index-definition").unwrap();
    assert!(child(&stored, "indexRules").is_none());
    assert_eq!(boolean(&stored, "fulltextEnabled"), Some(false));
    assert!(stored.property("creationTimestamp").unwrap().is_some());
    assert_eq!(titled_paths(&store, head, "beta"), ["/content/a"]);
    // The next commit reads the old-format clone, with the rules Oak
    // synthesizes in memory, and rewrites nothing.
    let (head, staged) = commit(
        &mut store,
        head,
        &[&set_line("/content/a", "jcr:title", "String", r#""gamma""#)],
    )
    .unwrap();
    assert!(
        !staged
            .index
            .actions
            .iter()
            .any(|action| action.action.starts_with("indexRules written"))
    );
    assert_eq!(titled_paths(&store, head, "gamma"), ["/content/a"]);
}

#[test]
fn the_seed_reaches_an_existing_clone_and_refresh_is_read_strictly() {
    let rules = Node::typed("nt:unstructured").child(
        "nt:unstructured",
        Node::typed("nt:unstructured").child(
            "properties",
            Node::typed("nt:unstructured").child(
                "title",
                Node::typed("nt:unstructured")
                    .string("name", "jcr:title")
                    .boolean("propertyIndex", true),
            ),
        ),
    );
    let definition = old_format()
        .prop("seed", PropertyType::String, "7")
        .string("refresh", "true")
        .child("indexRules", rules.clone())
        .child(
            ":index-definition",
            old_format()
                .string("marker", "old")
                .child("indexRules", rules),
        );
    let (mut store, head) = repository(
        vec![("lucene", definition)],
        Node::typed("nt:unstructured").child("a", titled("alpha")),
    );
    let (head, _) = commit(
        &mut store,
        head,
        &[&set_line("/content/a", "jcr:title", "String", r#""beta""#)],
    )
    .unwrap();
    let definition = node(&store, head, "/oak:index/lucene");
    // `getBoolean` is strict: a `STRING` "true" refreshes nothing and
    // stays.
    assert_eq!(text(&definition, "refresh").as_deref(), Some("true"));
    // `getLongPropertyOrNull` converts: the `STRING` "7" is the seed, and
    // the clone, which has none, gets it.
    assert_eq!(text(&definition, "seed").as_deref(), Some("7"));
    let stored = child(&definition, ":index-definition").unwrap();
    assert_eq!(text(&stored, "marker").as_deref(), Some("old"));
    assert_eq!(long(&stored, "seed"), Some(7));
}
