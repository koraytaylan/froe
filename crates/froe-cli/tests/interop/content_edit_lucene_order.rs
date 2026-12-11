//! The order a synchronous Lucene definition numbers its documents in
//! (task 1212). Lucene returns hits of equal score by document number, so
//! the number is part of what a reader observes, and Oak's editor decides
//! it: `FulltextIndexEditor` adds a node's document as it **leaves** the
//! node, and the diff reaches siblings in `MapRecord` order — by each
//! name's hash, not by name.
//!
//! The cases build a subtree three levels deep, indexed at every level,
//! whose siblings' hash order is not their name order (`"zz"` hashes below
//! `"aaa"`, `"bb"` below both), and reach it through each path that
//! numbers documents:
//!
//! - **a new definition**, which the commit reindexes (`LO-start`, both
//!   definitions);
//! - **an incremental commit** adding a multi-level subtree (`LO-subtree`,
//!   both definitions; the incremental one keeps that segment);
//! - **`reindex` set** on an existing definition (`LO-reindex`), which
//!   rebuilds it over the whole subtree, the incremental commit's nodes
//!   included.
//!
//! Both definitions are among [`crate::content_edit_lucene::SYNCHRONOUS`],
//! so their enumerations are compared in document-number order, and their
//! `:data` is compared file by file ([`assert_directories_agree`]). Oak's
//! order is asserted not to be a name-sorted pre-order, so a walk that took
//! children by name, or added a parent before its children, fails here.

use super::*;

/// The definitions the cases add, by name.
pub(crate) const DEFINITIONS: &[&str] = &[INCREMENTAL, REINDEXED];

/// Created with the content, then updated by an incremental commit.
const INCREMENTAL: &str = "order-incremental";

/// Created with the content, then rebuilt by `reindex` set.
const REINDEXED: &str = "order-reindex";

fn root() -> String {
    format!("{EDITED}/lucene/order")
}

/// A node titled `title`, holding `children` (JSON members).
fn node(title: &str, children: &[String]) -> String {
    let children = if children.is_empty() {
        String::new()
    } else {
        format!(r#","children":{{{}}}"#, children.join(","))
    };
    format!(
        r#""primaryType":"nt:unstructured","properties":{{"jcr:title":{}}}{children}"#,
        string(title)
    )
}

/// A child member `name` titled `title`, holding `children`.
fn child(name: &str, title: &str, children: &[String]) -> String {
    format!(r#""{name}":{{{}}}"#, node(title, children))
}

/// A synchronous definition over [`root`] with `jcr:title` analyzed and
/// property-indexed.
fn definition() -> String {
    let rules = concat!(
        r#""indexRules":{"primaryType":"nt:unstructured","children":{"nt:unstructured":{"primaryType":"nt:unstructured","children":{"properties":{"primaryType":"nt:unstructured","children":{"#,
        r#""title":{"primaryType":"nt:unstructured","properties":{"name":{"type":"String","value":"jcr:title"},"propertyIndex":{"type":"Boolean","value":true},"analyzed":{"type":"Boolean","value":true}}}"#,
        r#"}}}}}}"#
    );
    format!(
        r#""primaryType":"oak:QueryIndexDefinition","properties":{{"type":{},"compatVersion":{},"includedPaths":{}}},"children":{{{rules}}}"#,
        string("lucene"),
        typed("Long", "2"),
        typed_values("String", &format!("\"{}\"", root()))
    )
}

/// Runs the cases on both sides.
pub(crate) fn run(r: &mut Runner) {
    let subtree = node(
        "order root",
        &[
            child(
                "aaa",
                "alpha parent",
                &[
                    child("zz", "alpha zz", &[child("c1", "alpha deep", &[])]),
                    child("bb", "alpha bb", &[]),
                ],
            ),
            child(
                "zz",
                "zeta parent",
                &[child("aaa", "zeta aaa", &[]), child("m", "zeta m", &[])],
            ),
            child("q", "a leaf", &[]),
        ],
    );
    let mut start = vec![add_with(&root(), &subtree)];
    for name in DEFINITIONS {
        start.push(add_with(
            &crate::content_edit_lucene::synchronous_path(name),
            &definition(),
        ));
    }
    r.run(&Case::saved("LO-start", &start));
    // Added in one commit: the editor's diff enters `new`, then its
    // children in hash order, each document at the node's `leave`.
    r.run(&Case::saved(
        "LO-subtree",
        &[add_with(
            &format!("{}/new", root()),
            &node(
                "new parent",
                &[
                    child("zz2", "new zz2", &[child("aaa3", "new deep", &[])]),
                    child("aaa2", "new aaa2", &[]),
                ],
            ),
        )],
    ));
    r.run(&Case::saved(
        "LO-reindex",
        &[set(
            &crate::content_edit_lucene::synchronous_path(REINDEXED),
            "reindex",
            &typed("Boolean", "true"),
        )],
    ));
}

/// Whether `name` is one of these cases' definitions, whose Oak order must
/// not be a name-sorted pre-order.
pub(crate) fn pins_the_order(name: &str) -> bool {
    DEFINITIONS.contains(&name)
}

/// Each definition's `:data` holds the files Oak's holds, byte for byte, a
/// `.si`'s `timestamp` diagnostic aside. Returns how many files were
/// compared.
pub(crate) fn assert_directories_agree(froe_store: &Path, oak_store: &Path) -> usize {
    DEFINITIONS
        .iter()
        .map(|name| {
            let path = crate::content_edit_lucene::synchronous_path(name);
            crate::content_edit_lucene_incremental::assert_data_agrees(froe_store, oak_store, &path)
        })
        .sum()
}
