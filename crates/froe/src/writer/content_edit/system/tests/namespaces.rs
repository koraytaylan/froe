//! Namespace registration (`write-registration-and-blobs.md` §2).

use super::{
    MAPPINGS, StagedSegments, apply, bootstrap, hash_order, initial, node, operations, refusal,
    run, values,
};

fn register(prefix: &str, uri: &str) -> String {
    format!(r#"{{"op":"register-namespace","prefix":"{prefix}","uri":"{uri}"}}"#)
}

/// `rep:nsdata` as `Namespaces.buildIndexNode` writes it for `mappings`
/// in template order: `rep:prefixes` and `rep:uris` in the order of a
/// two-bucket `HashSet` filled with `""` and then the mappings in the
/// order of a default `HashMap` filled in template order.
fn expected_sets(mappings: &[(String, String)]) -> (Vec<String>, Vec<String>) {
    let prefixes: Vec<String> = mappings.iter().map(|(prefix, _)| prefix.clone()).collect();
    let map_order = hash_order(&prefixes, 16);
    let uri_of = |prefix: &String| {
        mappings
            .iter()
            .find(|(candidate, _)| candidate == prefix)
            .map(|(_, uri)| uri.clone())
            .unwrap()
    };
    let mut prefix_keys = vec![String::new()];
    prefix_keys.extend(map_order.iter().cloned());
    let mut uri_keys = vec![String::new()];
    uri_keys.extend(map_order.iter().map(uri_of));
    (hash_order(&prefix_keys, 2), hash_order(&uri_keys, 2))
}

/// The mapping properties of `rep:namespaces` in template order.
fn stored_mappings(
    staged: &StagedSegments<'_>,
    head: crate::segment::record::RecordIdentifier,
) -> Vec<(String, String)> {
    node(staged, head, "/jcr:system/rep:namespaces")
        .unwrap()
        .properties()
        .unwrap()
        .into_iter()
        .filter(|property| property.name != "jcr:primaryType")
        .map(|property| {
            let crate::content::node::PropertyValues::Single(
                crate::content::property::PropertyValue::String(uri),
            ) = &property.values
            else {
                panic!("a mapping is a single STRING");
            };
            (property.name.clone(), uri.clone())
        })
        .collect()
}

#[test]
fn a_registration_adds_the_mapping_and_rebuilds_namespace_data_in_hash_order() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let head = apply(
        &staged,
        head,
        &[&register("ex", "http://example.com/ns/1.0")],
    );
    assert_eq!(
        values(&staged, head, "/jcr:system/rep:namespaces", "ex"),
        ["http://example.com/ns/1.0"]
    );
    let mappings = stored_mappings(&staged, head);
    assert_eq!(mappings.len(), MAPPINGS.len() + 1);
    let (prefixes, uris) = expected_sets(&mappings);
    let data = "/jcr:system/rep:namespaces/rep:nsdata";
    assert_eq!(values(&staged, head, data, "rep:prefixes"), prefixes);
    assert_eq!(values(&staged, head, data, "rep:uris"), uris);
    assert_eq!(
        values(&staged, head, data, "jcr:primaryType"),
        ["rep:Unstructured"]
    );
    assert_eq!(
        values(&staged, head, data, "http%3A%2F%2Fwww.jcp.org%2Fjcr%2F1.0"),
        ["jcr"]
    );
    assert_eq!(
        values(&staged, head, data, "http%3A%2F%2Fexample.com%2Fns%2F1.0"),
        ["ex"]
    );
    assert_eq!(values(&staged, head, data, "internal"), ["rep"]);
}

#[test]
fn the_same_mapping_again_commits_nothing() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let batch = run(
        &staged,
        head,
        &operations(&[&register("jcr", "http://www.jcp.org/jcr/1.0")]),
    )
    .unwrap();
    assert_eq!(batch.head_after, None);
}

#[test]
fn oak_failures_are_mirrored() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let cases = [
        (register("jcr", "http://example.com/other"), "NS-5"),
        (register("other", "http://www.jcp.org/jcr/1.0"), "NS-5"),
        (register("xmlfoo", "http://example.com/xml"), "NS-3"),
        (
            register("", "http://example.com/empty"),
            "NamespaceRegistry",
        ),
        (register("e:x", "http://example.com/colon"), "NS-4"),
        (
            r#"{"op":"unregister-namespace","prefix":"none"}"#.to_owned(),
            "NamespaceRegistry",
        ),
        (
            r#"{"op":"unregister-namespace","prefix":"nt"}"#.to_owned(),
            "NS-5",
        ),
    ];
    for (line, rule) in cases {
        let (found, operation, details) = refusal(run(&staged, head, &operations(&[&line])));
        assert_eq!((found, operation), (rule, Some(0)), "{line}: {details}");
    }
}

#[test]
fn unregistering_removes_the_mapping_and_rebuilds_namespace_data() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let head = apply(
        &staged,
        head,
        &[&register("ex", "http://example.com/ns/1.0")],
    );
    let head = apply(
        &staged,
        head,
        &[r#"{"op":"unregister-namespace","prefix":"ex"}"#],
    );
    let data = "/jcr:system/rep:namespaces/rep:nsdata";
    assert_eq!(
        values(&staged, head, "/jcr:system/rep:namespaces", "ex"),
        Vec::<String>::new()
    );
    assert_eq!(
        values(&staged, head, data, "http%3A%2F%2Fexample.com%2Fns%2F1.0"),
        Vec::<String>::new()
    );
    let (prefixes, _) = expected_sets(&stored_mappings(&staged, head));
    assert_eq!(values(&staged, head, data, "rep:prefixes"), prefixes);
}

#[test]
fn a_later_operation_of_the_batch_uses_the_new_prefix() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let unregistered = run(
        &staged,
        head,
        &operations(&[
            r#"{"op":"add-node","path":"/content/ex:a","primaryType":"nt:unstructured"}"#,
        ]),
    );
    assert_eq!(refusal(unregistered).0, "NameValidator");
    let head = apply(
        &staged,
        head,
        &[
            &register("ex", "http://example.com/ns/1.0"),
            r#"{"op":"add-node","path":"/content/ex:a","primaryType":"nt:unstructured"}"#,
        ],
    );
    assert!(node(&staged, head, "/content/ex:a").is_some());
}

#[test]
fn item_edits_of_the_registry_run_the_namespace_editor() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let head = apply(
        &staged,
        head,
        &[
            r#"{"op":"set","path":"/jcr:system/rep:namespaces","property":"ex","value":{"type":"String","value":"http://example.com/ns/1.0"}}"#,
        ],
    );
    let data = "/jcr:system/rep:namespaces/rep:nsdata";
    assert_eq!(
        values(&staged, head, data, "http%3A%2F%2Fexample.com%2Fns%2F1.0"),
        ["ex"]
    );
    let changed = run(
        &staged,
        head,
        &operations(&[
            r#"{"op":"set","path":"/jcr:system/rep:namespaces","property":"ex","value":{"type":"String","value":"http://example.com/ns/2.0"}}"#,
        ]),
    );
    assert_eq!(refusal(changed).0, "NS-5");
    let mixin = run(
        &staged,
        head,
        &operations(&[
            r#"{"op":"set-mixins","path":"/jcr:system/rep:namespaces","mixins":["mix:title"]}"#,
        ]),
    );
    assert_eq!(refusal(mixin).0, "NS-4");
}
