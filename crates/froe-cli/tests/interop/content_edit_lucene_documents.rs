//! Synchronous Lucene documents whose shape Oak's maker and writer decide
//! in ways a root-owned, string-only definition never reaches
//! (`lucene-oak-documents.md` §3, §5; `write-index-lifecycle.md` §4.1):
//!
//! - a **nested** definition, whose editor's root is its owner, so every
//!   `:path` — reindexed, updated, deleted — is relative to that owner;
//! - facets: the dimensions in `FacetsConfig.build`'s hash order, the
//!   **declared** type's tag (an undeclared `LONG` is its text, a declared
//!   `Long` adds nothing), an empty array still making the document;
//! - `valueRegex` gating the node name, and the `:path`-only document it
//!   leaves skipped by the reindex and deleted by an update;
//! - a relative `nullCheckEnabled` property whose intermediate node is
//!   missing (no `:nullProps`);
//! - an aggregated multi-valued `BINARIES`, read as text.
//!
//! The root definitions are among [`crate::content_edit_lucene::SYNCHRONOUS`];
//! they and the nested one, dumped by its full path, are enumerated
//! document by document. The nested directory is also compared file by
//! file ([`assert_nested_directory_agrees`]).

use std::collections::BTreeMap;

use super::*;

/// The node owning the nested definition.
fn nested_owner() -> String {
    format!("{EDITED}/lucene/nested")
}

/// The nested definition's path.
pub(crate) fn nested_definition() -> String {
    format!("{}/oak:index/froe-edits-sync-nested", nested_owner())
}

fn root(name: &str) -> String {
    format!("{EDITED}/lucene/{name}")
}

fn flag(name: &str) -> String {
    format!(r#""{name}":{{"type":"Boolean","value":true}}"#)
}

fn named(key: &str, name: &str, members: &[String]) -> String {
    let mut properties = vec![format!(r#""name":{}"#, string(name))];
    properties.extend(members.iter().cloned());
    format!(
        r#""{key}":{{"primaryType":"nt:unstructured","properties":{{{}}}}}"#,
        properties.join(",")
    )
}

/// A synchronous definition over one `nt:unstructured` rule holding
/// `properties`, with `extra` definition members (JSON members, may be
/// empty), `included` its included path when there is one and `children`
/// more children (may be empty).
fn definition(
    included: Option<&str>,
    extra: &str,
    properties: &[String],
    children: &str,
) -> String {
    let mut members = vec![
        format!(r#""type":{}"#, string("lucene")),
        format!(r#""compatVersion":{}"#, typed("Long", "2")),
    ];
    if let Some(included) = included {
        members.push(format!(
            r#""includedPaths":{}"#,
            typed_values("String", &format!("\"{included}\""))
        ));
    }
    if !extra.is_empty() {
        members.push(extra.to_owned());
    }
    let rules = format!(
        r#""indexRules":{{"primaryType":"nt:unstructured","children":{{"nt:unstructured":{{"primaryType":"nt:unstructured","children":{{"properties":{{"primaryType":"nt:unstructured","children":{{{}}}}}}}}}}}}}"#,
        properties.join(",")
    );
    let children = if children.is_empty() {
        String::new()
    } else {
        format!(",{children}")
    };
    format!(
        r#""primaryType":"oak:QueryIndexDefinition","properties":{{{}}},"children":{{{rules}{children}}}"#,
        members.join(",")
    )
}

/// A node of `primary` with `properties` (JSON members) and `children`
/// (JSON members), either may be empty.
fn item(name: &str, primary: &str, properties: &str, children: &str) -> String {
    format!(
        r#""{name}":{{"primaryType":"{primary}","properties":{{{properties}}},"children":{{{children}}}}}"#
    )
}

fn container(children: &[String]) -> String {
    format!(
        r#""primaryType":"nt:unstructured","children":{{{}}}"#,
        children.join(",")
    )
}

fn title(text: &str) -> String {
    format!(r#""jcr:title":{}"#, string(text))
}

/// One case adding `name`'s content and its root definition.
fn with_definition(r: &mut Runner, id: &str, name: &str, content: &[String], definition: &str) {
    r.run(&Case::saved(
        id,
        &[
            add_with(&root(name), &container(content)),
            add_with(
                &crate::content_edit_lucene::synchronous_path(name),
                definition,
            ),
        ],
    ));
}

/// Runs the cases on both sides.
pub(crate) fn run(r: &mut Runner) {
    nested(r);
    facets(r);
    value_regex(r);
    null_checks(r);
    aggregated_binaries(r);
}

fn nested(r: &mut Runner) {
    let title_definition = named(
        "title",
        "jcr:title",
        &[
            flag("propertyIndex"),
            flag("analyzed"),
            flag("nodeScopeIndex"),
        ],
    );
    let index = format!(
        r#""oak:index":{{"primaryType":"nt:unstructured","children":{{"froe-edits-sync-nested":{{{}}}}}}}"#,
        definition(None, "", &[title_definition], "")
    );
    r.run(&Case::saved(
        "LD-nested-start",
        &[add_with(
            &nested_owner(),
            &container(&[
                item("a", "nt:unstructured", &title("alpha nested"), ""),
                item("b", "nt:unstructured", &title("beta nested"), ""),
                index,
            ]),
        )],
    ));
    // An update whose delete term is `/a`, and a removal deleting `/b`.
    r.run(&Case::saved(
        "LD-nested-update",
        &[
            set(
                &format!("{}/a", nested_owner()),
                "jcr:title",
                &string("gamma nested"),
            ),
            remove(&format!("{}/b", nested_owner())),
        ],
    ));
}

fn facets(r: &mut Runner) {
    let dimensions = ["zeta", "alpha", "m", "beta", "x1", "tags"];
    let mut properties: Vec<String> = dimensions
        .iter()
        .map(|name| named(name, name, &[flag("facets")]))
        .collect();
    properties.push(named("n", "n", &[flag("facets")]));
    properties.push(named("counts", "counts", &[flag("facets")]));
    properties.push(named(
        "dl",
        "dl",
        &[flag("facets"), format!(r#""type":{}"#, string("Long"))],
    ));
    properties.push(named("e", "e", &[flag("facets")]));
    let mut first: Vec<String> = dimensions
        .iter()
        .map(|name| format!(r#""{name}":{}"#, string(&format!("v-{name}"))))
        .collect();
    first.push(format!(r#""n":{}"#, typed("Long", "5")));
    first.push(format!(r#""counts":{}"#, typed_values("Long", "1,2")));
    first.push(format!(r#""dl":{}"#, typed("Long", "7")));
    with_definition(
        r,
        "LD-facets",
        "facets",
        &[
            item("f1", "nt:unstructured", &first.join(","), ""),
            // An empty array, and one of empty values: the array arm marks
            // the document dirty all the same.
            item(
                "f2",
                "nt:unstructured",
                &format!(r#""e":{}"#, typed_values("String", "")),
                "",
            ),
            item(
                "f3",
                "nt:unstructured",
                &format!(r#""e":{}"#, typed_values("String", r#""","""#)),
                "",
            ),
        ],
        &definition(Some(&root("facets")), "", &properties, ""),
    );
}

fn value_regex(r: &mut Runner) {
    let title_definition = named("title", "jcr:title", &[flag("nodeScopeIndex")]);
    with_definition(
        r,
        "LD-regex",
        "regex",
        &[
            item("r1", "nt:unstructured", &title("keep me"), ""),
            // Neither the title nor the name holds `keep`: a path-only
            // document, which the reindex does not add.
            item("r2", "nt:unstructured", &title("nothing"), ""),
            // The name alone holds it.
            item("keeper", "nt:unstructured", &title("other"), ""),
        ],
        &definition(
            Some(&root("regex")),
            &format!(r#""valueRegex":{}"#, string("keep")),
            &[title_definition],
            "",
        ),
    );
    // The update's document is path-only: the writer deletes `r1`'s term.
    r.run(&Case::saved(
        "LD-regex-delete",
        &[set(
            &format!("{}/r1", root("regex")),
            "jcr:title",
            &string("gone"),
        )],
    ));
}

fn null_checks(r: &mut Runner) {
    let properties = [
        named("title", "jcr:title", &[flag("propertyIndex")]),
        named("rel", "jcr:content/foo", &[flag("nullCheckEnabled")]),
        named("present", "jcr:content/bar", &[flag("notNullCheckEnabled")]),
    ];
    with_definition(
        r,
        "LD-nulls",
        "nulls",
        &[
            item("n1", "nt:unstructured", &title("no content"), ""),
            item(
                "n2",
                "nt:unstructured",
                &title("with content"),
                &item(
                    "jcr:content",
                    "nt:unstructured",
                    &format!(r#""bar":{}"#, string("x")),
                    "",
                ),
            ),
        ],
        &definition(Some(&root("nulls")), "", &properties, ""),
    );
}

fn aggregated_binaries(r: &mut Runner) {
    let blob = |text: &str| format!(r#"{{"base64":"{}"}}"#, base64(text.as_bytes()));
    let aggregates = r#""aggregates":{"primaryType":"nt:unstructured","children":{"nt:unstructured":{"primaryType":"nt:unstructured","children":{"include0":{"primaryType":"nt:unstructured","properties":{"path":{"type":"String","value":"*"}}}}}}}"#;
    with_definition(
        r,
        "LD-aggregate-binaries",
        "aggregate",
        &[item(
            "a1",
            "nt:unstructured",
            &title("top"),
            // No rule covers `oak:Unstructured`: the child is aggregated,
            // not indexed on its own.
            &item(
                "c",
                "oak:Unstructured",
                &format!(
                    r#""many":{}"#,
                    typed_values(
                        "Binary",
                        &format!("{},{}", blob("alpha text"), blob("beta words"))
                    )
                ),
                "",
            ),
        )],
        &definition(
            Some(&root("aggregate")),
            "",
            &[named("title", "jcr:title", &[flag("nodeScopeIndex")])],
            aggregates,
        ),
    );
}

/// Whether a digest line belongs to the nested definition's `:data`.
pub(crate) fn is_nested_index_data(path: &str) -> bool {
    let data = format!("{}/:data", nested_definition());
    path == data || path.starts_with(&format!("{data}/"))
}

/// The nested definition's `:data` holds the files Oak's holds: the same
/// names and lengths, and the same bytes, a `.si`'s `timestamp`
/// diagnostic aside. Returns how many files were compared.
pub(crate) fn assert_nested_directory_agrees(froe_store: &Path, oak_store: &Path) -> usize {
    let path = nested_definition();
    let theirs = crate::content_edit_lucene_incremental::read_directory(oak_store, &path, ":data");
    let ours = crate::content_edit_lucene_incremental::read_directory(froe_store, &path, ":data");
    let shape = |files: &BTreeMap<String, Vec<u8>>| -> Vec<(String, usize)> {
        files
            .iter()
            .map(|(file, bytes)| (file.clone(), bytes.len()))
            .collect()
    };
    assert!(!theirs.is_empty(), "{path}: Oak wrote no :data");
    assert_eq!(
        shape(&ours),
        shape(&theirs),
        "{path}/:data: froe's files (left) are not Oak's (right)"
    );
    let comparable = crate::content_edit_lucene_incremental::comparable;
    for (file, bytes) in &ours {
        assert!(
            comparable(file, bytes) == comparable(file, &theirs[file]),
            "{path}/:data/{file}: froe's bytes differ from Oak's"
        );
    }
    ours.len()
}
