//! The index lifecycle's interop cases (`write-index-lifecycle.md` §10,
//! L1 … L22) and a `valuePattern` the java-regex engine evaluates.

use super::*;

/// The index cases' content subtree.
fn root() -> String {
    format!("{EDITED}/idx")
}

/// A root-level definition's path.
fn definition(name: &str) -> String {
    format!("/oak:index/froe-edits-{name}")
}

/// The members of a `property` definition on `names`, plus `extra`
/// properties (JSON members, may be empty).
fn property_definition(names: &[&str], extra: &str) -> String {
    let list = names
        .iter()
        .map(|name| format!("\"{name}\""))
        .collect::<Vec<_>>()
        .join(",");
    let separator = if extra.is_empty() { "" } else { "," };
    format!(
        r#""primaryType":"oak:QueryIndexDefinition","properties":{{"type":{},"propertyNames":{}{separator}{extra}}}"#,
        string("property"),
        typed_values("Name", &list)
    )
}

/// The members of a node carrying the lifecycle marker.
fn marked_members(value: &str) -> String {
    format!(
        r#""primaryType":"nt:unstructured","properties":{{"froeLifecycleMarker":{}}}"#,
        string(value)
    )
}

/// A node carrying the lifecycle marker.
fn marked(value: &str) -> String {
    format!("{{{}}}", marked_members(value))
}

/// Oak builds the index cases' starting state: marked nodes that exist
/// before any definition does.
pub(crate) fn setup(port: u16) {
    oak_apply(
        port,
        &add_with(
            &root(),
            &format!(
                r#""primaryType":"nt:unstructured","children":{{"pre1":{m},"pre2":{m},"scope":{{"primaryType":"nt:unstructured","children":{{"in":{{"primaryType":"nt:unstructured","children":{{"m1":{m}}}}},"out":{{"primaryType":"nt:unstructured","children":{{"m2":{m}}}}}}}}}}}"#,
                m = marked("v1")
            ),
        ),
    );
}

/// Runs the index cases on both sides.
pub(crate) fn run(r: &mut Runner) {
    let x = root();
    let marker = definition("marker");
    r.run(&Case::saved(
        "L1",
        &[
            add_with(&marker, &property_definition(&["froeLifecycleMarker"], "")),
            add_with(&format!("{x}/n1"), &marked_members("v1")),
            add_with(&format!("{x}/n2"), &marked_members("v2")),
        ],
    ));
    r.run(&Case::saved(
        "L2",
        &[add_with(
            &format!("{x}/scope/oak:index"),
            &format!(
                r#""primaryType":"nt:unstructured","children":{{"marker":{{{}}}}}"#,
                property_definition(
                    &["froeLifecycleMarker"],
                    &format!(r#""includedPaths":{}"#, typed_values("String", "\"/in\""))
                )
            ),
        )],
    ));
    r.run(&Case::saved(
        "L3",
        &[
            set(&marker, "reindex", &typed("Boolean", "true")),
            set(&format!("{x}/n1"), "froeLifecycleMarker", &string("v3")),
        ],
    ));
    let unique = definition("unique");
    let unique_definition = property_definition(
        &["froeUniqueMarker"],
        r#""unique":{"type":"Boolean","value":true}"#,
    );
    r.run(&Case::refused(
        "L4",
        &[
            add_with(&unique, &unique_definition),
            add_with(
                &format!("{x}/u1"),
                &format!(
                    r#""primaryType":"nt:unstructured","properties":{{"froeUniqueMarker":{}}}"#,
                    string("same")
                ),
            ),
            add_with(
                &format!("{x}/u2"),
                &format!(
                    r#""primaryType":"nt:unstructured","properties":{{"froeUniqueMarker":{}}}"#,
                    string("same")
                ),
            ),
        ],
        "OakConstraint0030",
        "constraint 30: Uniqueness constraint violated",
    ));
    run_part_2(r);
    run_part_3(r);
    run_part_4(r);
}

/// Continues [`run`]: part 2.
fn run_part_2(r: &mut Runner) {
    let x = root();
    let marker = definition("marker");
    let unique = definition("unique");
    let unique_definition = property_definition(
        &["froeUniqueMarker"],
        r#""unique":{"type":"Boolean","value":true}"#,
    );
    r.run(&Case::saved(
        "L4b",
        &[
            add_with(&unique, &unique_definition),
            add_with(
                &format!("{x}/u1"),
                &format!(
                    r#""primaryType":"nt:unstructured","properties":{{"froeUniqueMarker":{}}}"#,
                    string("same")
                ),
            ),
        ],
    ));
    // Two keys duplicated in one incremental batch: Oak reports the first
    // of `keysToCheckForUniqueness`, a `HashSet`, in Java's iteration
    // order — "c" (bucket 3) before "b0" (bucket 14).
    let both = format!(
        r#""primaryType":"nt:unstructured","properties":{{"froeUniqueMarker":{}}}"#,
        typed_values("String", r#""b0","c""#)
    );
    r.run(&Case::refused(
        "L4c",
        &[
            add_with(&format!("{x}/u3"), &both),
            add_with(&format!("{x}/u4"), &both),
        ],
        "having value c: ",
        "having value c: ",
    ));
    // The same in a reindex, with keys sharing one hash code: "BB" and
    // "Aa" stay in value order in Oak's key sets, so "BB" is reported.
    let colliding = format!(
        r#""primaryType":"nt:unstructured","properties":{{"froeCollidingMarker":{}}}"#,
        typed_values("String", r#""BB","Aa""#)
    );
    r.run(&Case::refused(
        "L4d",
        &[
            add_with(
                &definition("colliding"),
                &property_definition(
                    &["froeCollidingMarker"],
                    r#""unique":{"type":"Boolean","value":true}"#,
                ),
            ),
            add_with(&format!("{x}/c1"), &colliding),
            add_with(&format!("{x}/c2"), &colliding),
        ],
        "having value BB: ",
        "having value BB: ",
    ));
    r.run(&Case::saved(
        "L5",
        &[
            set(
                &marker,
                "propertyNames",
                &typed_values("Name", "\"froeOtherMarker\""),
            ),
            set(&format!("{x}/n2"), "froeLifecycleMarker", &string("v4")),
            set(&format!("{x}/n2"), "froeOtherMarker", &string("o1")),
        ],
    ));
    r.run(&Case::saved(
        "L7",
        &[
            remove(&marker),
            add_with(&marker, &property_definition(&["froeLifecycleMarker"], "")),
            set(&format!("{x}/n1"), "froeLifecycleMarker", &string("v5")),
        ],
    ));
    r.run(&Case::saved(
        "L22",
        &[
            set(
                &marker,
                "corrupt",
                &typed("Date", "\"2026-01-01T00:00:00.000Z\""),
            ),
            set(&format!("{x}/n2"), "froeLifecycleMarker", &string("v6")),
        ],
    ));
    r.run(&Case::saved(
        "L22b",
        &[set(&marker, "reindex", &typed("Boolean", "true"))],
    ));
    r.run(&Case::saved(
        "L8",
        &[
            rename(&marker, "froe-edits-renamed"),
            move_to(&format!("{x}/scope"), &format!("{x}/scope2")),
        ],
    ));
    r.run(&Case::saved(
        "L9",
        &[copy(&format!("{x}/scope2"), &format!("{x}/scope3"))],
    ));
}

/// Continues [`run`]: part 3.
fn run_part_3(r: &mut Runner) {
    let x = root();
    r.run(&Case::saved(
        "L10",
        &[add_with(
            &format!("{x}/sub"),
            &format!(
                r#""primaryType":"nt:unstructured","children":{{"oak:index":{{"primaryType":"nt:unstructured","children":{{"def":{{{}}}}}}},"m":{}}}"#,
                property_definition(&["froeLifecycleMarker"], r#""reindex":{"type":"Boolean","value":false}"#),
                marked("v1")
            ),
        )],
    ));
    r.run(&Case::saved(
        "L11",
        &[add_with(
            &definition("unknown"),
            &format!(
                r#""primaryType":"oak:QueryIndexDefinition","properties":{{"type":{}}}"#,
                string("froeNoSuchType")
            ),
        )],
    ));
    r.run(&Case::saved(
        "L11b",
        &[set(&format!("{x}/n1"), "p", &string("after unknown"))],
    ));
    r.run(&Case::saved(
        "L12",
        &[add_with(
            &definition("async"),
            &property_definition(
                &["froeAsyncMarker"],
                r#""reindex":{"type":"Boolean","value":true},"reindex-async":{"type":"Boolean","value":true}"#,
            ),
        )],
    ));
    r.run(&Case::saved(
        "L13",
        &[add_with(
            &definition("new"),
            &property_definition(
                &["froeLifecycleMarker"],
                r#""supersedes":{"type":"String","values":["/oak:index/froe-edits-renamed"]}"#,
            ),
        )],
    ));
    r.run(&Case::saved(
        "L13b",
        &[set(&format!("{x}/n1"), "q", &string("next commit"))],
    ));
    counter_cases(r);
    reference_cases(r);
    hybrid_cases(r);
}

/// Continues [`run`]: part 4.
fn run_part_4(r: &mut Runner) {
    let x = root();
    r.run(&Case::saved(
        "regex-valuePattern",
        &[
            add_with(
                &definition("pattern"),
                &property_definition(
                    &["froePatternMarker"],
                    r#""valuePattern":{"type":"String","value":"froe-[a-z]+(-\\d{2})?"}"#,
                ),
            ),
            add_with(
                &format!("{x}/p1"),
                &format!(
                    r#""primaryType":"nt:unstructured","properties":{{"froePatternMarker":{}}}"#,
                    string("froe-abc-12")
                ),
            ),
            add_with(
                &format!("{x}/p2"),
                &format!(
                    r#""primaryType":"nt:unstructured","properties":{{"froePatternMarker":{}}}"#,
                    string("froe-123")
                ),
            ),
        ],
    ));
    r.run(&Case::either(
        "L20",
        &[add_with(
            &definition("nrt-only"),
            &property_definition(
                &["froeNrtMarker"],
                r#""async":{"type":"String","values":["nrt"]}"#,
            ),
        )],
    ));
    r.run(&Case::either(
        "L21",
        &[add_with(
            &definition("no-names"),
            &format!(
                r#""primaryType":"oak:QueryIndexDefinition","properties":{{"type":{}}}"#,
                string("property")
            ),
        )],
    ));
    r.run(&Case::saved(
        "L6",
        &[
            remove(&definition("renamed")),
            remove(&format!("{x}/scope2/oak:index")),
        ],
    ));
}

/// L14 and L15: a nested synchronous counter.
fn counter_cases(r: &mut Runner) {
    let x = root();
    r.run(&Case::saved(
        "L14",
        &[add_with(
            &format!("{x}/cnt"),
            r#""primaryType":"nt:unstructured","children":{"oak:index":{"primaryType":"nt:unstructured","children":{"counter":{"primaryType":"oak:QueryIndexDefinition","properties":{"type":{"type":"String","value":"counter"},"resolution":{"type":"Long","value":1},"seed":{"type":"Long","value":42}}}}},"a":{"primaryType":"nt:unstructured"},"b":{"primaryType":"nt:unstructured","children":{"c":{"primaryType":"nt:unstructured"}}}}"#,
        )],
    ));
    r.run(&Case::saved(
        "L14b",
        &[
            add(&format!("{x}/cnt/d"), "nt:unstructured"),
            add(&format!("{x}/cnt/b/e"), "nt:unstructured"),
            remove(&format!("{x}/cnt/a")),
        ],
    ));
    r.run(&Case::saved(
        "L15",
        &[move_to(&format!("{x}/cnt"), &format!("{x}/cnt2"))],
    ));
}

/// L16: a nested reference definition and referential integrity.
fn reference_cases(r: &mut Runner) {
    let x = root();
    r.run(&Case::saved(
        "L16",
        &[add_with(
            &format!("{x}/refs"),
            r#""primaryType":"nt:unstructured","children":{"oak:index":{"primaryType":"nt:unstructured","children":{"refs":{"primaryType":"oak:QueryIndexDefinition","properties":{"type":{"type":"String","value":"reference"}}}}},"target":{"primaryType":"nt:unstructured","mixins":["mix:referenceable"]}}"#,
        )],
    ));
    let target = r.oak_value(&format!("{x}/refs/target"), "jcr:uuid");
    r.run(&Case::saved(
        "L16-reference",
        &[add_with(
            &format!("{x}/refs/holder"),
            &format!(
                r#""primaryType":"nt:unstructured","properties":{{"ref":{},"weak":{}}}"#,
                typed("Reference", &format!("\"{target}\"")),
                typed("WeakReference", &format!("\"{target}\""))
            ),
        )],
    ));
    r.run(&Case::refused(
        "L16-integrity",
        &[remove(&format!("{x}/refs/target"))],
        "OakIntegrity0001",
        "unable to delete referenced node",
    ));
}

/// L17 … L19: a hybrid Lucene definition's `:property-index`.
fn hybrid_cases(r: &mut Runner) {
    let x = root();
    let property = |name: &str, extra: &str| {
        format!(
            r#""{name}":{{"primaryType":"nt:unstructured","properties":{{"name":{},"propertyIndex":{{"type":"Boolean","value":true}},{extra}}}}}"#,
            string(name)
        )
    };
    let rules = format!(
        r#""indexRules":{{"primaryType":"nt:unstructured","children":{{"nt:unstructured":{{"primaryType":"nt:unstructured","children":{{"properties":{{"primaryType":"nt:unstructured","children":{{{},{}}}}}}}}}}}}}"#,
        property("froeSync", r#""sync":{"type":"Boolean","value":true}"#),
        property("froeUnique", r#""unique":{"type":"Boolean","value":true}"#)
    );
    let hybrid = |lanes: &str| {
        format!(
            r#""primaryType":"oak:QueryIndexDefinition","properties":{{"type":{},"async":{},"compatVersion":{}}},"children":{{{rules}}}"#,
            string("lucene"),
            typed_values("String", lanes),
            typed("Long", "2")
        )
    };
    r.run(&Case::saved(
        "L17",
        &[add_with(
            &definition("hybrid"),
            &hybrid("\"async\",\"nrt\""),
        )],
    ));
    let with = |name: &str, value: &str| {
        format!(
            r#""primaryType":"nt:unstructured","properties":{{"{name}":{}}}"#,
            string(value)
        )
    };
    r.run(&Case::saved(
        "L17-values",
        &[
            add_with(&format!("{x}/h1"), &with("froeSync", "one")),
            add_with(&format!("{x}/h2"), &with("froeUnique", "only")),
        ],
    ));
    r.run(&Case::refused(
        "L18",
        &[add_with(&format!("{x}/h3"), &with("froeUnique", "only"))],
        "OakConstraint0030",
        "constraint 30: Uniqueness constraint violated",
    ));
    // Several keys violated at once: Oak names the first its
    // `HashSetValuedHashMap` yields, `BB` (`getValueKeys`'s hash sets).
    let held = ["other", "b", "Ab", "BB", "ab", "Aa"];
    r.run(&Case::saved(
        "L18b-holders",
        &held
            .iter()
            .enumerate()
            .map(|(at, value)| add_with(&format!("{x}/k{at}"), &with("froeUnique", value)))
            .collect::<Vec<_>>(),
    ));
    r.run(&Case::refused(
        "L18b",
        &[add_with(
            &format!("{x}/all"),
            &format!(
                r#""primaryType":"nt:unstructured","properties":{{"froeUnique":{}}}"#,
                typed_values("String", r#""only","other","b","Ab","BB","ab","Aa""#)
            ),
        )],
        "Uniqueness constraint violated for property [froeUnique] with value [BB]",
        "constraint 30: Uniqueness constraint violated for property [froeUnique] with value [BB]",
    ));
    // A lane list with `nrt` alone: `getAsyncLaneName` throws, naming the
    // definition as `toString` prints it.
    let hybrid_path = definition("hybrid");
    let message: &'static str = Box::leak(
        format!("No valid async name found for index [{hybrid_path}], definition {{ ")
            .into_boxed_str(),
    );
    r.run(&Case::refused(
        "L18c",
        &[set(
            &hybrid_path,
            "async",
            &typed_values("String", r#""nrt""#),
        )],
        message,
        message,
    ));
    // F-8: the fulltext editor's reindex writes to a `ReadOnlyBuilder`.
    r.run(&Case::refused(
        "L19",
        &[add_with(
            &format!("{x}/nrt"),
            &format!(
                r#""primaryType":"nt:unstructured","children":{{"oak:index":{{"primaryType":"nt:unstructured","children":{{"def":{{{}}}}}}}}}"#,
                hybrid("\"async\",\"nrt\"")
            ),
        )],
        "ReadyOnlyBuilderException: This builder is read-only.",
        "ReadyOnlyBuilderException: This builder is read-only.",
    ));
}
