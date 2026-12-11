//! The nested Lucene definition the import and reindex phases carry.
//!
//! Oak consults a definition under any node's `oak:index`, and scopes it
//! to that node — its **owner**: the editors start there with the path
//! `/`, so the subtree indexed, the path filter and every document's
//! `:path` are relative to the owner (`write-index-lifecycle.md` §4.1).
//! The fixture's own definitions all live under `/oak:index`, so the two
//! phases install this one in Oak, let Oak's own lane build it, and use
//! Oak's result as the oracle.
//!
//! The owner is `/content/slingshot`: Sling's sample application, whose
//! folders hold HTML, CSS, scripts, fonts and an image, so the nested
//! index carries binaries through Tika and children whose stored order is
//! not their name order. It is off the ancestor chain of every subtree the
//! reindex phase's statements are restricted to, so the nested index is
//! never a candidate for them and their plans stay the ones they name.

use super::*;

/// The node whose `oak:index` holds the nested definition.
pub(crate) const NESTED_OWNER: &str = "/content/slingshot";

/// The nested definition's path.
pub(crate) const NESTED_DEFINITION: &str = "/content/slingshot/oak:index/froeNested";

/// The subtree the definition excludes, **relative to the owner**: Oak
/// evaluates a nested definition's path filter on owner-relative paths, so
/// this names `/content/slingshot/resources/fonts`. An absolute reading
/// would exclude nothing, and the comparison with Oak would say so.
pub(crate) const NESTED_EXCLUDED: &str = "/resources/fonts";

/// Installs the nested definition through Sling, flagged last, and waits
/// for Oak's own lane to build it. Returns its `reindexCount` once built.
///
/// The shape is the fixture's own `lucene` — an `nt:base` rule over strings
/// and binaries with the catch-all regular expression — with a relative
/// exclusion, `evaluatePathRestrictions` (so each document carries its
/// owner-relative `:ancestors`) and one ordered property, so the scoping
/// shows in every field the document maker writes.
pub(crate) fn install_nested_definition(port: u16) -> i64 {
    let index = format!("{NESTED_OWNER}/oak:index");
    sling_post_fields(port, &index, &[("jcr:primaryType", "nt:unstructured")]);
    sling_post_fields(
        port,
        NESTED_DEFINITION,
        &[
            ("jcr:primaryType", "oak:QueryIndexDefinition"),
            ("type", "lucene"),
            ("async", "async"),
            ("compatVersion@TypeHint", "Long"),
            ("compatVersion", "2"),
            ("evaluatePathRestrictions@TypeHint", "Boolean"),
            ("evaluatePathRestrictions", "true"),
            ("excludedPaths@TypeHint", "String[]"),
            ("excludedPaths", NESTED_EXCLUDED),
        ],
    );
    let rule = format!("{NESTED_DEFINITION}/indexRules/nt:base");
    sling_post_fields(
        port,
        &format!("{NESTED_DEFINITION}/indexRules"),
        &[("jcr:primaryType", "nt:unstructured")],
    );
    sling_post_fields(
        port,
        &rule,
        &[
            ("jcr:primaryType", "nt:unstructured"),
            ("includePropertyTypes@TypeHint", "String[]"),
            ("includePropertyTypes", "String"),
            ("includePropertyTypes", "Binary"),
        ],
    );
    sling_post_fields(
        port,
        &format!("{rule}/properties"),
        &[("jcr:primaryType", "nt:unstructured")],
    );
    sling_post_fields(
        port,
        &format!("{rule}/properties/title"),
        &[
            ("jcr:primaryType", "nt:unstructured"),
            ("name", "jcr:title"),
            ("propertyIndex@TypeHint", "Boolean"),
            ("propertyIndex", "true"),
            ("ordered@TypeHint", "Boolean"),
            ("ordered", "true"),
        ],
    );
    sling_post_fields(
        port,
        &format!("{rule}/properties/prop0"),
        &[
            ("jcr:primaryType", "nt:unstructured"),
            ("name", "^[^\\/]*$"),
            ("isRegexp@TypeHint", "Boolean"),
            ("isRegexp", "true"),
            ("analyzed@TypeHint", "Boolean"),
            ("analyzed", "true"),
            ("nodeScopeIndex@TypeHint", "Boolean"),
            ("nodeScopeIndex", "true"),
            ("useInExcerpt@TypeHint", "Boolean"),
            ("useInExcerpt", "true"),
            ("propertyIndex@TypeHint", "Boolean"),
            ("propertyIndex", "false"),
        ],
    );
    sling_post_fields(
        port,
        NESTED_DEFINITION,
        &[("reindex@TypeHint", "Boolean"), ("reindex", "true")],
    );
    let count = sling_wait_until_reindexed(port, NESTED_DEFINITION, 0);
    eprintln!("  Oak's lane built {NESTED_DEFINITION} (reindexCount {count})");
    count
}

/// A copy of the fixture on which Oak itself has installed and built the
/// nested definition: booted, installed, built by the lane, stopped and
/// extracted into `extracted`.
pub(crate) fn oak_store_with_the_nested_definition(extracted: &Path, label: &str, port: u16) {
    let volume = PodmanVolume::new(&format!("froe-interop-{label}"));
    bootstrap_volume(&format!("froe-{label}-bootstrap"), port, &volume.name);
    store_into_volume(&oak_store(), &volume.name);
    let sling = PodmanContainer::run_detached(&format!("froe-{label}"), port, &volume.name);
    wait_for_sling(port, &format!("froe-{label}"));
    lucene_reindex_lanes::install_lane_probe(port);
    install_nested_definition(port);
    // The commit that finishes the build draws the definition's `seed`
    // after the cycle took its checkpoint, so until the lane's next cycle
    // `/:async` names a checkpoint whose definition has no seed — and an
    // out-of-band build there draws a different one. A store whose lane
    // has run on since, as every store in service has, is what an import
    // starts from.
    let built = lucene_reindex_lanes::reference_checkpoints(port);
    if !lucene_reindex_lanes::wait_for_a_later_cycle(port, &built, Duration::from_secs(300)) {
        eprintln!("  no lane moved past {built:?} within 300 s; the store is checked below");
    }
    drop(sling);
    let _ = std::fs::remove_dir_all(extracted);
    store_from_volume(&volume.name, extracted);
    let repository = froe::Repository::open(extracted).expect("open the extracted store");
    assert!(
        repository
            .node_at_path(&format!("{NESTED_DEFINITION}/:data"))
            .expect("resolve the nested :data")
            .is_some(),
        "Oak's lane built {NESTED_DEFINITION}, so the extracted store must carry its :data"
    );
    assert_eq!(
        seed_at_the_lane_checkpoint(&repository, &lane_checkpoint(extracted)),
        seed_of(
            &repository
                .node_at_path(NESTED_DEFINITION)
                .expect("resolve the nested definition")
                .expect("the nested definition exists")
        ),
        "the lane checkpoint must hold {NESTED_DEFINITION} as Oak built it"
    );
}

/// The nested definition's `seed` in the named checkpoint's state.
fn seed_at_the_lane_checkpoint(repository: &froe::Repository, checkpoint: &str) -> Option<String> {
    let checkpoints = repository.checkpoints().expect("list the checkpoints");
    let (_, node) = checkpoints
        .iter()
        .find(|(name, _)| name == checkpoint)
        .unwrap_or_else(|| panic!("the store does not hold the lane checkpoint {checkpoint}"));
    let mut current = node
        .child_node("root")
        .expect("read the checkpoint")
        .expect("a checkpoint holds a root");
    for name in NESTED_DEFINITION.split('/').filter(|name| !name.is_empty()) {
        match current.child_node(name).expect("descend the checkpoint") {
            Some(child) => current = child,
            None => return None,
        }
    }
    seed_of(&current)
}

/// A definition node's `seed`, rendered.
fn seed_of(node: &froe::content::node::NodeState<'_>) -> Option<String> {
    node.property("seed")
        .expect("read seed")
        .map(|property| format!("{:?}", property.values))
}
