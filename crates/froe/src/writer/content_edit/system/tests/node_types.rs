//! Node type registration (`write-registration-and-blobs.md` §3).

use super::{
    StagedSegments, apply, bootstrap, cnd_line, copy_order, hash_order, initial, node, operations,
    refusal, run, values,
};

const REGISTER_EX: &str =
    r#"{"op":"register-namespace","prefix":"ex","uri":"http://example.com/ns/1.0"}"#;

const TYPES: &str = "/jcr:system/jcr:nodeTypes";

#[test]
fn a_cnd_import_registers_compiles_and_serves_later_operations() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let cnd = "<ex='http://example.com/ns/1.0'>\n[ex:Thing] > nt:unstructured\n  \
               - ex:size (LONG) = '1' mandatory autocreated\n  + ex:child (nt:folder)";
    let head = apply(
        &staged,
        head,
        &[
            &cnd_line(cnd),
            r#"{"op":"add-node","path":"/content/t","primaryType":"ex:Thing"}"#,
        ],
    );
    let thing = format!("{TYPES}/ex:Thing");
    assert_eq!(
        values(&staged, head, &thing, "jcr:primaryType"),
        ["rep:NodeType"]
    );
    assert_eq!(
        values(&staged, head, &thing, "jcr:supertypes"),
        ["nt:unstructured"]
    );
    assert_eq!(
        values(&staged, head, &thing, "rep:supertypes"),
        ["nt:unstructured", "nt:base"]
    );
    assert_eq!(
        values(&staged, head, &thing, "rep:mandatoryProperties"),
        ["ex:size", "jcr:primaryType"]
    );
    let definition = format!("{thing}/jcr:propertyDefinition");
    assert_eq!(
        values(&staged, head, &definition, "jcr:requiredType"),
        ["LONG"]
    );
    assert_eq!(
        values(&staged, head, &definition, "jcr:defaultValues"),
        ["1"]
    );
    let compiled = format!("{thing}/rep:namedPropertyDefinitions/ex:size/LONG");
    assert_eq!(
        values(&staged, head, &compiled, "rep:declaringNodeType"),
        ["ex:Thing"]
    );
    let inherited = format!("{thing}/rep:namedPropertyDefinitions/rep:primaryType/NAME");
    assert_eq!(
        values(&staged, head, &inherited, "rep:declaringNodeType"),
        ["nt:base"]
    );
    assert!(
        values(
            &staged,
            head,
            &format!("{TYPES}/nt:unstructured"),
            "rep:primarySubtypes"
        )
        .contains(&"ex:Thing".to_owned())
    );
    assert_eq!(values(&staged, head, "/content/t", "ex:size"), ["1"]);
}

#[test]
fn primary_subtypes_are_appended_in_the_hash_order_of_the_compiled_types() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let mut cnd = String::from("<ex='http://example.com/ns/1.0'>\n");
    for name in ["zeta", "alpha", "m", "b2", "qq", "type7", "x"] {
        cnd.push_str("[ex:");
        cnd.push_str(name);
        cnd.push_str("] > nt:unstructured\n");
    }
    let head = apply(&staged, head, &[&cnd_line(&cnd)]);
    let stored: Vec<String> = node(&staged, head, TYPES)
        .unwrap()
        .child_node_entries()
        .unwrap()
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    let order = copy_order(&hash_order(&stored, 16));
    let expected: Vec<String> = order
        .into_iter()
        .filter(|name| {
            let path = format!("{TYPES}/{name}");
            values(&staged, head, &path, "jcr:isMixin") == ["false"]
                && values(&staged, head, &path, "rep:supertypes")
                    .contains(&"nt:unstructured".to_owned())
        })
        .collect();
    assert_eq!(expected.len(), 8, "rep:root and the seven new types");
    assert_eq!(
        values(
            &staged,
            head,
            &format!("{TYPES}/nt:unstructured"),
            "rep:primarySubtypes"
        ),
        expected
    );
}

#[test]
fn a_trivial_change_is_accepted_and_a_major_one_scans_the_repository() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let head = apply(
        &staged,
        head,
        &[
            &cnd_line("<ex='http://example.com/ns/1.0'>\n[ex:Thing] > nt:unstructured"),
            r#"{"op":"add-node","path":"/content/t","primaryType":"ex:Thing"}"#,
        ],
    );
    let update = |property: &str| {
        format!(
            r#"{{"op":"register-node-types","allowUpdate":true,"types":[{{"name":"ex:Thing","supertypes":["nt:unstructured"],"properties":[{property}]}}]}}"#
        )
    };
    let head = apply(
        &staged,
        head,
        &[&update(r#"{"name":"ex:optional","requiredType":"String"}"#)],
    );
    assert_eq!(
        values(
            &staged,
            head,
            &format!("{TYPES}/ex:Thing/jcr:propertyDefinition"),
            "jcr:name"
        ),
        ["ex:optional"]
    );
    let major = run(
        &staged,
        head,
        &operations(&[&update(
            r#"{"name":"ex:required","requiredType":"String","mandatory":true}"#,
        )]),
    );
    let (rule, operation, details) = refusal(major);
    assert_eq!((rule, operation), ("TypeEditor", Some(0)), "{details}");
}

#[test]
fn unregistering_a_used_type_fails_the_scan_and_an_unused_one_is_removed() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let head = apply(
        &staged,
        head,
        &[
            &cnd_line(
                "<ex='http://example.com/ns/1.0'>\n[ex:Used] > nt:unstructured\n\
                 [ex:Unused] > nt:unstructured",
            ),
            r#"{"op":"add-node","path":"/content/u","primaryType":"ex:Used"}"#,
        ],
    );
    let used = run(
        &staged,
        head,
        &operations(&[r#"{"op":"unregister-node-types","names":["ex:Used"]}"#]),
    );
    assert_eq!(refusal(used).0, "TypeEditor");
    let head = apply(
        &staged,
        head,
        &[r#"{"op":"unregister-node-types","names":["ex:Unused"]}"#],
    );
    assert!(node(&staged, head, &format!("{TYPES}/ex:Unused")).is_none());
    assert!(
        !values(
            &staged,
            head,
            &format!("{TYPES}/nt:unstructured"),
            "rep:primarySubtypes"
        )
        .contains(&"ex:Unused".to_owned())
    );
}

#[test]
fn registered_types_are_skipped_unless_reregistered() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let batch = run(
        &staged,
        head,
        &operations(&[&cnd_line(
            "[nt:folder] > nt:hierarchyNode\n  + * (nt:hierarchyNode) VERSION",
        )]),
    )
    .unwrap();
    assert_eq!(batch.head_after, None);
}

#[test]
fn a_refused_cnd_namespace_is_ignored() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let head = apply(
        &staged,
        head,
        &[&cnd_line(
            "<ex='http://example.com/ns/1.0'>\n<jcr='http://example.com/other'>\n[ex:B]",
        )],
    );
    assert_eq!(
        values(&staged, head, "/jcr:system/rep:namespaces", "jcr"),
        ["http://www.jcp.org/jcr/1.0"]
    );
    assert_eq!(
        values(&staged, head, &format!("{TYPES}/ex:B"), "jcr:supertypes"),
        ["nt:base"]
    );
}

#[test]
fn oak_failures_of_type_registration_are_mirrored() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let template = |body: &str| {
        format!(r#"{{"op":"register-node-types","types":[{{"name":"ex:T",{body}}}]}}"#)
    };
    let cases = [
        (cnd_line("[ex:A"), "CndImporter"),
        (cnd_line("[ex:A] > ex:missing"), "NodeTypeManager"),
        (template(r#""supertypes":["ex:missing"]"#), "NT-35"),
        (
            template(r#""children":[{"name":"c","requiredPrimaryTypes":["ex:missing"]}]"#),
            "NT-33",
        ),
        (
            r#"{"op":"register-node-types","types":[{"name":"nt:folder"}]}"#.to_owned(),
            "NodeTypeManager",
        ),
        (
            r#"{"op":"unregister-node-types","names":["ex:none"]}"#.to_owned(),
            "NodeTypeManager",
        ),
    ];
    for (line, rule) in cases {
        let (found, operation, details) =
            refusal(run(&staged, head, &operations(&[REGISTER_EX, &line])));
        assert_eq!((found, operation), (rule, Some(1)), "{line}: {details}");
    }
}

#[test]
fn definition_nodes_with_literal_word_constraints_are_accepted() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let definition = format!(
        "{TYPES}/nt:propertyDefinition/rep:namedPropertyDefinitions/jcr:requiredType/STRING"
    );
    assert!(
        values(&staged, head, &definition, "jcr:valueConstraints").contains(&"STRING".to_owned())
    );
    // Every definition node written since satisfied those constraints.
    let head = apply(
        &staged,
        head,
        &[&cnd_line(
            "<ex='http://example.com/ns/1.0'>\n[ex:C]\n  - ex:p (DATE) ABORT",
        )],
    );
    assert_eq!(
        values(
            &staged,
            head,
            &format!("{TYPES}/ex:C/jcr:propertyDefinition"),
            "jcr:onParentVersion"
        ),
        ["ABORT"]
    );
}

#[test]
fn uri_and_path_defaults_are_converted_as_the_value_factory_does() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let cnd = "<ex='http://example.com/ns/1.0'>\n\
               [ex:U]\n  - ex:u (URI) = 'http://example.com/a?b#c'\n\
               [ex:P]\n  - ex:p (PATH) = '/a/./b/../c[1]/{http://example.com/ns/1.0}d[2]'";
    let head = apply(&staged, head, &[&cnd_line(cnd)]);
    let definition = |name: &str| format!("{TYPES}/{name}/jcr:propertyDefinition");
    assert_eq!(
        values(&staged, head, &definition("ex:U"), "jcr:defaultValues"),
        ["http://example.com/a?b#c"]
    );
    assert_eq!(
        values(&staged, head, &definition("ex:P"), "jcr:defaultValues"),
        ["/a/c/ex:d[2]"]
    );
    for (default, kind) in [("(URI) = 'a b'", "URI"), ("(PATH) = '/..'", "path")] {
        let cnd = format!("[ex:E]\n  - ex:x {default}");
        let (rule, _, details) = refusal(run(
            &staged,
            head,
            &operations(&[REGISTER_EX, &cnd_line(&cnd)]),
        ));
        assert_eq!(rule, "CndImporter", "{details}");
        assert!(
            details.contains("ValueFormatException"),
            "{kind}: {details}"
        );
    }
    let template = r#"{"op":"register-node-types","types":[{"name":"ex:F","properties":[{"name":"ex:u","requiredType":"URI","defaultValues":{"type":"URI","values":["a b"]}}]}]}"#;
    let (rule, _, _) = refusal(run(&staged, head, &operations(&[REGISTER_EX, template])));
    assert_eq!(rule, "ValueFactory");
}

/// The scan a type removal triggers gives a typeless node its parent's
/// default for it, but `TypeEditor.childNodeChanged` sets it on its own
/// builder — the parent's: the parent takes the default, the node stays
/// typeless (Oak 1.90.0; task 1210, interop case R-5).
#[test]
fn a_scan_writes_a_typeless_nodes_default_onto_its_parent() {
    use crate::writer::content_edit::fixture::Node;
    let content = Node::typed("nt:unstructured").child(
        "holder",
        Node::typed("ex:Holder").child("typeless", Node::default()),
    );
    let (segments, head) = super::initial_store(&[], content);
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let head = apply(
        &staged,
        head,
        &[&cnd_line(
            "<ex='http://example.com/ns/1.0'>\n\
             [ex:Kid] > nt:unstructured\n\
             [ex:Holder] > nt:base\n  + * (nt:base) = ex:Kid\n\
             [ex:Unused] > nt:unstructured",
        )],
    );
    let head = apply(
        &staged,
        head,
        &[r#"{"op":"unregister-node-types","names":["ex:Unused"]}"#],
    );
    assert_eq!(
        values(&staged, head, "/content/holder/typeless", "jcr:primaryType"),
        Vec::<String>::new()
    );
    assert_eq!(
        values(&staged, head, "/content/holder", "jcr:primaryType"),
        ["ex:Kid"]
    );
}

/// The scan's default for a typeless node, written onto its parent, when
/// `ex:Holder` declares `holder_definitions` and its supertype `ex:Base`
/// declares `base_definitions`.
fn scanned_default(holder_definitions: &str, base_definitions: &str) -> Vec<String> {
    use crate::writer::content_edit::fixture::Node;
    let content = Node::typed("nt:unstructured").child(
        "holder",
        Node::typed("ex:Holder").child("typeless", Node::default()),
    );
    let (segments, head) = super::initial_store(&[], content);
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let head = apply(
        &staged,
        head,
        &[&cnd_line(&format!(
            "<ex='http://example.com/ns/1.0'>\n\
             [ex:Kid] > nt:unstructured\n\
             [ex:Other] > nt:unstructured\n\
             [ex:Zed] > nt:unstructured\n\
             [ex:Base] > nt:base{base_definitions}\n\
             [ex:Holder] > ex:Base{holder_definitions}\n\
             [ex:Unused] > nt:unstructured"
        ))],
    );
    let head = apply(
        &staged,
        head,
        &[r#"{"op":"unregister-node-types","names":["ex:Unused"]}"#],
    );
    values(&staged, head, "/content/holder", "jcr:primaryType")
}

/// The scan reads the registry `TypeRegistration` rebuilt in memory, whose
/// residual definitions iterate in `HashMap` order: of `nt:base` (bucket
/// 11 of 16) and `ex:Other` (bucket 2), `ex:Other` comes first — as the
/// image's `java.util.HashMap` iterates them — so its default is taken.
#[test]
fn a_scan_takes_the_first_default_in_the_in_memory_registrys_hash_order() {
    assert_eq!(
        scanned_default(
            "\n  + * (nt:base) = ex:Kid\n  + * (ex:Other) = ex:Other",
            ""
        ),
        ["ex:Other"]
    );
}

/// `ex:Other` and `ex:Zed` share bucket 2: the key put first comes first —
/// the type's own definition, then the supertype's merged one.
#[test]
fn within_one_bucket_a_types_own_definition_precedes_a_merged_one() {
    assert_eq!(
        scanned_default("\n  + * (ex:Other) = ex:Other", "\n  + * (ex:Zed) = ex:Zed"),
        ["ex:Other"]
    );
    assert_eq!(
        scanned_default("\n  + * (ex:Zed) = ex:Zed", "\n  + * (ex:Other) = ex:Other"),
        ["ex:Zed"]
    );
}

/// The order the registry `TypeRegistration` leaves in memory iterates
/// `ex:P`'s named property definitions of `ex:p`, declared by
/// `definitions`.
fn property_order(definitions: &str) -> Vec<String> {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let head = apply(
        &staged,
        head,
        &[&cnd_line(&format!(
            "<ex='http://example.com/ns/1.0'>\n[ex:P] > nt:base{definitions}"
        ))],
    );
    let root = crate::writer::content_edit::system::content_root(&staged, head)
        .unwrap()
        .record_identifier();
    let (_, orders) =
        crate::writer::content_edit::system::commit::compile_types(&staged, head, root).unwrap();
    orders["ex:P"]["rep:namedPropertyDefinitions/ex:p"].clone()
}

/// Property definition lists iterate as the image's `java.util.HashMap`
/// does: `DATE` (bucket 1 of 16) before `LONG` (15) whatever the
/// declaration order; `LONG` and `NAME` share bucket 15, so the key put
/// first — compiled from the definition child the type node's stored order
/// reaches first — comes first, and swapping the declarations swaps them.
#[test]
fn property_definition_lists_iterate_in_the_in_memory_hash_order() {
    for definitions in [
        "\n  - ex:p (LONG) mandatory\n  - ex:p (DATE) mandatory",
        "\n  - ex:p (DATE) mandatory\n  - ex:p (LONG) mandatory",
    ] {
        assert_eq!(property_order(definitions), ["DATE", "LONG"]);
    }
    let name_declared_first =
        property_order("\n  - ex:p (NAME) mandatory\n  - ex:p (LONG) mandatory");
    let long_declared_first =
        property_order("\n  - ex:p (LONG) mandatory\n  - ex:p (NAME) mandatory");
    assert_eq!(name_declared_first.len(), 2);
    assert_eq!(
        name_declared_first,
        long_declared_first.into_iter().rev().collect::<Vec<_>>()
    );
}

#[test]
fn self_referential_autocreated_cnd_type_returns_error_instead_of_stack_overflow() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let cnd = "<ex='http://example.com/ns/1.0'>\n\
               [ex:SelfCycle] > nt:unstructured\n  \
               + ex:child (ex:SelfCycle) = ex:SelfCycle autocreated";
    let (rule, _, details) = refusal(run(
        &staged,
        head,
        &operations(&[
            &cnd_line(cnd),
            r#"{"op":"add-node","path":"/content/t","primaryType":"ex:SelfCycle"}"#,
        ]),
    ));
    assert_eq!(rule, "Session");
    assert!(details.contains("Cyclic autocreated"), "{details}");
}
