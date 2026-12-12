//! The planner-exactness follow-up of task 1354: old-format definitions,
//! `hasSyncPropertyDefinitions`, `persistence = file`, stored binaries in
//! restriction values, a strict path restriction over a definition that
//! does not cover the path, and a native restriction without a value.

#[allow(clippy::wildcard_imports, reason = "the parent's fixtures")]
use super::*;
use crate::index::lucene::documents::relative_includes::node_type_definition;
use crate::query::QueryError;

/// A hybrid (`async = [fast, nrt]`) copy of `definition`, which opens with
/// an empty near-real-time reader in a store whose lane has not run.
fn hybrid(definition: Node) -> Node {
    definition.multiple("async", ContentType::String, &["fast", "nrt"])
}

/// A hybrid `compatVersion` 2 definition whose one `nt:unstructured` rule
/// holds `properties`.
fn hybrid_rule(properties: Node) -> Node {
    hybrid(definition("2", "nt:unstructured", properties))
}

/// A `qtest` definition with `persistence` and, when given, `path`.
fn persisted(persistence: &str, path: Option<&str>) -> Node {
    let definition = qtest().string("persistence", persistence);
    match path {
        Some(path) => definition.string("path", path),
        None => definition,
    }
}

/// A store whose definitions isolate each gap: hybrid ones (planned
/// without `:data`) under `/oak:index`, and the `persistence` ones under
/// `/aside/oak:index`, off every path the planning tests query; small
/// binaries under `/content/blobs`.
fn gaps() -> Scratch {
    let scratch = Scratch::new("lucene-planner-gaps");
    let unstructured = || Node::typed("nt:unstructured");
    let old_format = Node::typed("oak:QueryIndexDefinition")
        .string("type", "lucene")
        .prop("compatVersion", ContentType::Long, "2")
        .boolean("fulltextEnabled", false)
        .multiple("includePropertyNames", ContentType::String, &["status"])
        .multiple(
            "declaringNodeTypes",
            ContentType::String,
            &["nt:unstructured"],
        );
    let index = unstructured()
        .child("covering", hybrid(qtest()))
        .child(
            "elsewhere",
            hybrid(qtest()).multiple("includedPaths", ContentType::String, &["/content/other"]),
        )
        .child("oldformat", hybrid(old_format))
        .child(
            "replaced",
            hybrid_rule(
                unstructured()
                    .child("a", property("status").boolean("sync", true))
                    .child("b", property("status")),
            ),
        )
        .child(
            "addedmixin",
            hybrid_rule(unstructured().child("primary", property("jcr:primaryType"))),
        )
        .child(
            "explicitmixin",
            hybrid_rule(
                unstructured()
                    .child("primary", property("jcr:primaryType"))
                    .child("jcr:mixinTypes", property("jcr:mixinTypes")),
            ),
        )
        .child(
            "patterned",
            hybrid_rule(
                unstructured().child("status", property("status").string("valuePattern", "a.*")),
            ),
        );
    let aside = unstructured().child(
        "oak:index",
        unstructured()
            .child("filed", persisted("file", Some("/var/oak/lucene")))
            .child("dotless", persisted("f\u{131}le", Some("/var/oak/lucene")))
            .child("nopath", persisted("FILE", None))
            .child("emptypath", persisted("file", Some("")))
            .child("other", persisted("memory", Some("/var/oak/lucene")))
            .child(
                "regexnested",
                Node::typed("oak:QueryIndexDefinition")
                    .string("type", "lucene")
                    .prop("compatVersion", ContentType::Long, "2")
                    .string(
                        "queryFilterRegex",
                        &format!("{}a{}", "(".repeat(101), ")".repeat(101)),
                    ),
            ),
    );
    let blobs = unstructured()
        .prop("abc", ContentType::Binary, "abc")
        .prop("xyz", ContentType::Binary, "xyz")
        .prop("name", ContentType::Binary, "covering");
    disk_store(
        &scratch.0,
        &standard_types(),
        vec![
            ("oak:index", index),
            ("content", unstructured().child("blobs", blobs)),
            ("aside", aside),
        ],
    );
    scratch
}

/// `index_node` over the store at `scratch`.
fn opened(
    scratch: &Scratch,
    path: &str,
) -> Result<Option<crate::query::indexes::lucene::planner::IndexNode>, QueryError> {
    let repository = Repository::open(&scratch.0).expect("the store");
    let settings = Settings::IMAGE;
    let cx = QueryContext {
        provider: &repository,
        root: repository.content_root().expect("a root"),
        settings: &settings,
        node_types: &NoTypes,
        data_store: None,
    };
    index_node(&cx, path)
}

/// `/content/blobs/@name` as a join's other selector hands it over: the
/// stored binary itself.
fn stored_binary(scratch: &Scratch, name: &str) -> PropertyValue {
    use crate::content::node::PropertyValues;
    use crate::content::property::PropertyValue as StoredValue;
    use crate::query::model::values::BinaryReference;
    let repository = Repository::open(&scratch.0).expect("the store");
    let root = repository.content_root().expect("a root");
    let blobs = root
        .child_node("content")
        .expect("read")
        .and_then(|content| content.child_node("blobs").expect("read"))
        .expect("the blobs");
    let property = blobs.property(name).expect("read").expect("the property");
    let PropertyValues::Single(StoredValue::Binary(binary)) = property.values else {
        panic!("{name} is not a single binary");
    };
    PropertyValue::single(
        PropertyType::Binary,
        Value::Binary(BinaryReference::Stored(binary)),
    )
}

/// The names of `plans`.
fn names(plans: Vec<IndexPlan>) -> Vec<String> {
    plans.into_iter().map(|plan| plan.plan_name).collect()
}

#[test]
fn an_old_format_definition_plans_with_the_rules_oak_synthesizes() {
    let scratch = gaps();
    let node = opened(&scratch, "/oak:index/oldformat")
        .expect("no refusal")
        .expect("an index node");
    // `createIndexRules`: one rule per declaring type, not inherited, whose
    // `status` is a property index (`fulltextEnabled = false`).
    let rules = &node.definition.rules.rules;
    assert_eq!(rules.len(), 1);
    assert_eq!(rules[0].node_type_name, "nt:unstructured");
    assert!(!rules[0].inherited);
    let status = rules[0]
        .config_of("status")
        .expect("no pattern failure")
        .expect("status");
    assert!(status.property_index && !status.analyzed);
    assert!(!node.definition.fulltext_enabled);
    let plans = plans_of(&scratch, &status_a());
    let result = plan_result(named(&plans, "/oak:index/oldformat")).expect("a result");
    assert!(result.prop_defns.get("status").is_some());
}

#[test]
fn sync_property_definitions_are_oaks_sync_props() {
    let scratch = gaps();
    let sync = |name: &str| {
        opened(&scratch, &format!("/oak:index/{name}"))
            .expect("no refusal")
            .expect("an index node")
            .definition
            .sync_property_definitions
    };
    // A `sync` definition a later same-named child replaced stays in
    // `syncProps`.
    assert!(sync("replaced"));
    // The `jcr:mixinTypes` definition `ensureNodeTypeIndexingIsConsistent`
    // adds joins `syncProps` whatever its `sync`; one the rule defines
    // itself, identical as it is, does not.
    assert!(sync("addedmixin"));
    assert!(!sync("explicitmixin"));
    let explicit = opened(&scratch, "/oak:index/explicitmixin")
        .expect("no refusal")
        .expect("an index node");
    assert_eq!(
        explicit.definition.rules.rules[0]
            .config_of("jcr:mixinTypes")
            .expect("no pattern failure"),
        Some(&node_type_definition("jcr:mixinTypes", false))
    );
    assert!(!sync("covering"));
    // A plan over `replaced` keeps the property-index result.
    let plans = plans_of(&scratch, &status_a());
    let result = plan_result(named(&plans, "/oak:index/replaced")).expect("a result");
    assert_eq!(
        result
            .property_index_result
            .as_ref()
            .map(|found| found.property_name.as_str()),
        Some("status")
    );
}

// A `queryFilterRegex` the constructor compiles, nested past froe's regex
// bound: Java compiles it, so it is refused, not taken for the
// `PatternSyntaxException` that would leave the index unplanned.
#[test]
fn a_definition_regex_past_froes_bound_is_refused() {
    let scratch = gaps();
    let error = opened(&scratch, "/aside/oak:index/regexnested").expect_err("refused");
    assert_eq!(error.refusal, Some("R-query-stack-depth"), "{error}");
}

#[test]
fn a_file_persisted_definition_without_data_reads_the_oak_jvms_file_system() {
    let scratch = gaps();
    // A `path` is opened from the Oak JVM's file system: refused, also for
    // a `persistence` that `equalsIgnoreCase` takes for `file` (a dotless
    // i upper-cases to `I`).
    for name in ["filed", "dotless"] {
        let error = opened(&scratch, &format!("/aside/oak:index/{name}")).expect_err("refused");
        assert_eq!(error.refusal, Some("R-query-file-persistence"), "{name}");
    }
    // No `path`, an empty one (`new File("").exists()` is false), or another
    // persistence: no directory, so a synchronous definition has no node.
    for name in ["nopath", "emptypath", "other"] {
        assert!(
            opened(&scratch, &format!("/aside/oak:index/{name}"))
                .expect("no refusal")
                .is_none(),
            "{name}"
        );
    }
}

#[test]
fn a_stored_binary_restriction_value_is_read_as_its_text() {
    let scratch = gaps();
    let with = |value: PropertyValue| {
        let mut filter = unstructured();
        filter
            .restrict_property("status", Operator::Equal, Some(value), None, NO_STORE)
            .expect("restricted");
        names(plans_of(&scratch, &filter))
    };
    // `valuePattern = a.*` over `getValue(STRING)` of the binary.
    let patterned = "/oak:index/patterned".to_owned();
    assert!(with(stored_binary(&scratch, "abc")).contains(&patterned));
    assert!(!with(stored_binary(&scratch, "xyz")).contains(&patterned));
    // `option(index name …)` is read the same way.
    let mut filter = status_a();
    filter
        .restrict_property(
            ":indexName",
            Operator::Equal,
            Some(stored_binary(&scratch, "name")),
            None,
            NO_STORE,
        )
        .expect("restricted");
    assert_eq!(
        names(plans_of(&scratch, &filter)),
        vec!["/oak:index/covering".to_owned()]
    );
}

#[test]
fn a_native_restriction_without_a_value_gives_no_plan() {
    let scratch = gaps();
    // `restrictProperty("native*lucene", NOT_EQUAL, null)`: `first` is
    // null, and `pv.getValue(STRING)` a NullPointerException `getPlans`
    // catches and logs.
    let mut filter = unstructured();
    restrict(&mut filter, "native*lucene", Operator::NotEqual, None);
    assert!(!names(plans_of(&scratch, &filter)).contains(&"/oak:index/covering".to_owned()));
    // With a value the full-text definition serves it.
    let mut filter = unstructured();
    restrict(
        &mut filter,
        "native*lucene",
        Operator::Equal,
        Some("title:t1"),
    );
    let plans = plans_of(&scratch, &filter);
    assert_eq!(
        named(&plans, "/oak:index/covering").estimated_entry_count,
        1
    );
}

#[test]
fn a_strict_path_restriction_refuses_a_definition_not_covering_the_path() {
    let scratch = gaps();
    let mut filter = status_a();
    filter.restrict_path(Some("/content/q"), PathRestriction::AllChildren);
    // `elsewhere` includes `/content/other` alone; it plans unless the
    // restriction is strict.
    for (strictness, planned) in [
        (StrictPathRestriction::Disable, true),
        (StrictPathRestriction::Warn, true),
        (StrictPathRestriction::Enable, false),
    ] {
        let mut settings = Settings::IMAGE;
        settings.strict_path_restriction = strictness;
        let names: Vec<String> = plans_with(&scratch, &filter, &[], &settings)
            .into_iter()
            .map(|plan| plan.plan_name)
            .collect();
        assert!(
            names.contains(&"/oak:index/covering".to_owned()),
            "{strictness:?}"
        );
        assert_eq!(
            names.contains(&"/oak:index/elsewhere".to_owned()),
            planned,
            "{strictness:?}"
        );
    }
}

/// Definitions whose opening fails inside `IndexTracker.findIndexNode`'s
/// `catch (Throwable e)` (marked bad, no index node), beside ones that
/// open: under `/oak:index`, every one hybrid so that it opens without
/// `:data` unless it holds one.
fn discovery_gaps() -> Scratch {
    let scratch = Scratch::new("lucene-planner-discovery");
    let tokenizer_without_name =
        || Node::default().child("tokenizer", Node::default().string("pattern", "x"));
    let index = Node::typed("nt:unstructured")
        .child("plain", hybrid(qtest()))
        .child(
            "badanalyzer",
            hybrid(qtest()).child(
                "analyzers",
                Node::default().child("default", tokenizer_without_name()),
            ),
        )
        .child(
            "badother",
            hybrid(qtest()).child(
                "analyzers",
                Node::default().child("other", tokenizer_without_name()),
            ),
        )
        .child(
            "missingfile",
            hybrid(qtest()).child(
                ":data",
                Node::default().multiple("dirListing", ContentType::String, &["segments_1"]),
            ),
        )
        .child(
            "binarytags",
            hybrid(qtest()).prop("tags", ContentType::Binary, "x").prop(
                "selectionPolicy",
                ContentType::Binary,
                "tag",
            ),
        )
        .child(
            "externaltags",
            hybrid(qtest()).external("tags", &["0123456789abcdef#3"], true),
        );
    disk_store(
        &scratch.0,
        &standard_types(),
        vec![
            ("oak:index", index),
            ("content", Node::typed("nt:unstructured")),
        ],
    );
    scratch
}

#[test]
fn an_analyzer_that_fails_to_build_opens_no_index_node() {
    // `LuceneIndexDefinition`'s constructor builds every child of
    // `analyzers` (`collectAnalyzers`): a tokenizer without `name` throws
    // its `NullPointerException` inside `findIndexNode`'s `try`, which
    // marks the index bad, whichever child it is.
    let scratch = discovery_gaps();
    assert!(
        opened(&scratch, "/oak:index/plain")
            .expect("opens")
            .is_some()
    );
    for name in ["badanalyzer", "badother"] {
        assert!(
            opened(&scratch, &format!("/oak:index/{name}"))
                .expect("no refusal")
                .is_none(),
            "{name}"
        );
    }
}

#[test]
fn a_listed_file_without_its_node_marks_the_index_bad() {
    // `dirListing` names `segments_1`, which `openInput` does not find: its
    // `FileNotFoundException` fails `FindSegmentsFile` (no earlier
    // generation, nothing ahead), the reader does not open, and the index is
    // marked bad rather than the store reported unreadable.
    let scratch = discovery_gaps();
    assert!(
        opened(&scratch, "/oak:index/missingfile")
            .expect("no refusal")
            .is_none()
    );
}

#[test]
fn binary_definition_strings_read_as_segment_text() {
    // `getOptionalValues(…, Type.STRINGS)` and `getOptionalValue` read an
    // inline `BINARY` as its UTF-8 text; an external one throws
    // `SegmentData.readString`'s `IllegalStateException` in the constructor,
    // so the index is marked bad.
    let scratch = discovery_gaps();
    let node = opened(&scratch, "/oak:index/binarytags")
        .expect("opens")
        .expect("an index node");
    assert_eq!(node.definition.tags, Some(vec!["x".to_owned()]));
    assert_eq!(node.definition.selection_policy.as_deref(), Some("tag"));
    assert!(
        opened(&scratch, "/oak:index/externaltags")
            .expect("no refusal")
            .is_none()
    );
}
