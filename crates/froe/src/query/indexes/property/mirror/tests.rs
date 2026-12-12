use super::{MirrorQuery, count};
use crate::content::NodeState;
use crate::content::property::PropertyType;
use crate::query::QueryError;
use crate::query::indexes::property::test_support::{
    at, depth_first, filter, hash_set_order, mirror_key, with_cyclic_index,
    with_cyclic_index_matching, with_root,
};
use crate::query::indexes::property::{ChainedPaths, PathCursor, PathIterable};
use crate::query::model::filter::{Filter, PathRestriction};
use crate::query::model::index_api::Cursor;
use crate::query::model::settings::Settings;
use crate::writer::content_edit::fixture::Node;

/// The 30 `foo = 'x'` paths of QI §8.1 #1: varying depths and sibling
/// names, `a` indexed above its own indexed descendants, and the
/// multi-valued `m` of #3.
const X_PATHS: [&str; 30] = [
    "content/t1/a",
    "content/t1/a/b",
    "content/t1/a/b/c",
    "content/t1/a/zz",
    "content/t1/m",
    "content/t1/n1",
    "content/t1/n2",
    "content/t1/n3",
    "content/t1/n4",
    "content/t1/n5",
    "content/t1/n6",
    "content/t1/n7",
    "content/t1/n8",
    "content/t1/n9",
    "content/t1/q/r",
    "content/t1/q/s",
    "content/t1/q/t",
    "content/t1/q/u/v",
    "content/t1/q/u/w",
    "content/t1/alpha",
    "content/t1/beta",
    "content/t1/gamma",
    "content/t1/delta",
    "content/t1/epsilon",
    "content/t1/zeta",
    "content/t1/eta",
    "content/t1/theta",
    "content/t1/iota",
    "content/t1/kappa",
    "content/t1/lambda",
];

/// The five `foo = 'y'` paths, `m` among them.
const Y_PATHS: [&str; 5] = [
    "content/t1/y1",
    "content/t1/m",
    "content/t1/y2/y3",
    "content/t1/a/y4",
    "content/t1/y5",
];

/// `/oak:index/foo` with `:index` holding `keys`.
fn store(keys: Vec<(&str, Node)>) -> Node {
    let mut index = Node::default();
    for (key, node) in keys {
        index = index.child(key, node);
    }
    let definition = Node::typed("oak:QueryIndexDefinition")
        .string("type", "property")
        .names("propertyNames", &["foo"])
        .child(":index", index);
    Node::default().child(
        "oak:index",
        Node::typed("nt:unstructured").child("foo", definition),
    )
}

fn x_and_y() -> Node {
    store(vec![
        ("x", mirror_key(&X_PATHS)),
        ("y", mirror_key(&Y_PATHS)),
    ])
}

fn definition<'p>(root: &NodeState<'p>) -> NodeState<'p> {
    at(root, "oak:index/foo")
}

/// The rows `PropertyIndexPlan.execute` would give for `values` over
/// the mirror strategy alone: the strategy's iterable in a chain, in a
/// distinct `PathCursor`.
fn rows(
    root: &NodeState<'_>,
    filter: &Filter,
    values: Option<&[&str]>,
    settings: &Settings,
) -> Result<Vec<String>, QueryError> {
    let values = values.map(|values| values.iter().map(|value| (*value).to_owned()).collect());
    let query = MirrorQuery::new(filter, &definition(root), ":index", values, settings)?;
    let chain = ChainedPaths::new(vec![Box::new(query)]);
    let mut cursor = PathCursor::new(Box::new(chain), settings);
    let mut rows = Vec::new();
    while let Some(row) = cursor.next_row()? {
        rows.push(row.path);
    }
    Ok(rows)
}

fn no_restriction() -> Filter {
    filter(PathRestriction::NoRestriction, "/")
}

fn key_order(root: &NodeState<'_>, key: &str) -> Vec<String> {
    let mut expected = Vec::new();
    depth_first(
        &at(&definition(root), &format!(":index/{key}")),
        "",
        &mut expected,
    );
    expected
}

/// QI §8.1 #1: one key, depth-first in raw child order.
#[test]
fn equality_walks_one_key_depth_first_in_stored_order() {
    with_root(&x_and_y(), |root| {
        let rows = rows(root, &no_restriction(), Some(&["x"][..]), &Settings::IMAGE).expect("rows");
        assert_eq!(rows, key_order(root, "x"));
        assert_eq!(rows.len(), 30);
        let mut sorted = rows.clone();
        sorted.sort();
        assert_ne!(rows, sorted, "the map record's order is not sorted");
        let position = |path: &str| rows.iter().position(|row| row == path).expect("a row");
        assert!(position("/content/t1/a") < position("/content/t1/a/b"));
        assert!(position("/content/t1/a/b") < position("/content/t1/a/b/c"));
    });
}

/// QI §8.1 #2 and #3: keys in reverse `HashSet` order, whichever order
/// the `IN` list was written in, and a path under both keys once, at
/// its first (`y`) position.
#[test]
fn in_visits_keys_in_reverse_hash_set_order_and_returns_a_path_once() {
    let written = hash_set_order(&["x", "y"]);
    assert_eq!(written, hash_set_order(&["y", "x"]));
    assert_eq!(written, ["x", "y"], "the plan prints 'x', 'y'");
    with_root(&x_and_y(), |root| {
        let values: Vec<&str> = written.iter().map(String::as_str).collect();
        let rows = rows(
            root,
            &no_restriction(),
            Some(values.as_slice()),
            &Settings::IMAGE,
        )
        .expect("rows");
        let y_rows = key_order(root, "y");
        let x_rows: Vec<String> = key_order(root, "x")
            .into_iter()
            .filter(|path| !y_rows.contains(path))
            .collect();
        assert_eq!(rows, [y_rows.clone(), x_rows].concat());
        assert_eq!(rows.len(), 34);
        assert_eq!(rows.iter().filter(|row| *row == "/content/t1/m").count(), 1);
        let m = rows
            .iter()
            .position(|row| row == "/content/t1/m")
            .expect("m");
        assert!(m < y_rows.len(), "m is at its y-key position");
    });
}

/// QI §8.1 #4 and §2.3.2 consequence 3: `= ''` reaches the hidden `:`
/// key; every-value walks skip it, strip the key, and drop repeats.
#[test]
fn the_empty_value_is_found_by_equality_only() {
    let root = store(vec![
        ("x", mirror_key(&["content/a", "content/both"])),
        (":", mirror_key(&["content/e"])),
        ("y", mirror_key(&["content/both", "content/b"])),
    ]);
    with_root(&root, |root| {
        let equal =
            rows(root, &no_restriction(), Some(&[":"][..]), &Settings::IMAGE).expect("rows");
        assert_eq!(equal, ["/content/e"]);
        let every = rows(root, &no_restriction(), None, &Settings::IMAGE).expect("rows");
        assert!(!every.contains(&"/content/e".to_owned()));
        let mut expected = Vec::new();
        for (key, _) in definition(root)
            .child_node(":index")
            .expect("readable")
            .expect("present")
            .child_node_entries()
            .expect("readable")
        {
            if key.starts_with(':') {
                continue;
            }
            for path in key_order(root, &key) {
                if !expected.contains(&path) {
                    expected.push(path);
                }
            }
        }
        assert_eq!(every, expected);
        assert_eq!(every.len(), 3);
    });
}

/// QI §2.3.2 consequences 4 and 5: `ALL_CHILDREN` keeps the filter
/// path, its ancestors and its descendants; a hit on the key node is
/// the root.
#[test]
fn all_children_prunes_other_branches_and_the_key_node_is_the_root() {
    let key = mirror_key(&[
        "",
        "content",
        "content/t1",
        "content/t1/a/b",
        "content/t2/c",
        "other",
    ]);
    with_root(&store(vec![("x", key)]), |root| {
        let under = filter(PathRestriction::AllChildren, "/content/t1");
        let pruned = rows(root, &under, Some(&["x"][..]), &Settings::IMAGE).expect("rows");
        let mut kept = pruned.clone();
        kept.sort();
        assert_eq!(kept, ["/", "/content", "/content/t1", "/content/t1/a/b"]);
        let every = rows(root, &under, None, &Settings::IMAGE).expect("rows");
        assert_eq!(every, pruned);
        for restriction in [PathRestriction::Exact, PathRestriction::DirectChildren] {
            let unpruned = filter(restriction, "/content/t1");
            let all = rows(root, &unpruned, Some(&["x"][..]), &Settings::IMAGE).expect("rows");
            assert_eq!(all.len(), 6);
        }
    });
}

/// QI §2.3.2 consequence 6: the check at every 10000th hit throws once
/// the count passes `limitReads`. The iterator fetches one path ahead,
/// so the `next()` that would return the hit before the failing one
/// throws instead.
#[test]
fn the_read_limit_fires_after_the_same_rows() {
    let paths: Vec<String> = (0..10_001).map(|index| format!("n{index}")).collect();
    let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
    let settings = Settings {
        limit_reads: 9_999,
        ..Settings::IMAGE
    };
    with_root(&store(vec![("x", mirror_key(&paths))]), |root| {
        let query = MirrorQuery::new(
            &no_restriction(),
            &definition(root),
            ":index",
            Some(vec!["x".to_owned()]),
            &settings,
        )
        .expect("query");
        let mut iterator = query.iterator().expect("iterator");
        let mut delivered = 0;
        let error = loop {
            match iterator.has_next().and_then(|more| {
                assert!(more, "the limit is reached first");
                iterator.next()
            }) {
                Ok(_) => delivered += 1,
                Err(error) => break error,
            }
        };
        assert_eq!(delivered, 9_998);
        assert_eq!(
            error.java_class,
            "org.apache.jackrabbit.oak.query.RuntimeNodeTraversalException"
        );
        assert_eq!(
            error.message,
            "The query read or traversed more than 9999 nodes. To avoid affecting other \
             tasks, processing was stopped."
        );
        assert_eq!(error.phase, crate::query::ErrorPhase::WhileIterating);
    });
}

#[test]
fn a_path_prefix_is_prepended_and_pruned_against() {
    with_root(&store(vec![("x", mirror_key(&["a", "b/c"]))]), |root| {
        let under = filter(PathRestriction::AllChildren, "/p/b");
        let query = MirrorQuery::new(
            &under,
            &definition(root),
            ":index",
            Some(vec!["x".to_owned()]),
            &Settings::IMAGE,
        )
        .expect("query")
        .with_path_prefix("/p", true);
        let mut iterator = query.iterator().expect("iterator");
        let mut paths = Vec::new();
        while iterator.has_next().expect("has next") {
            paths.push(iterator.next().expect("next"));
        }
        assert_eq!(paths, ["/p/b/c"]);
    });
}

fn long(node: Node, name: &str, value: i64) -> Node {
    node.prop(name, PropertyType::Long, &value.to_string())
}

fn count_of(root: &NodeState<'_>, filter: Option<&Filter>, values: Option<&[&str]>) -> i64 {
    let values: Option<Vec<String>> =
        values.map(|values| values.iter().map(|value| (*value).to_owned()).collect());
    count(
        filter,
        root,
        &definition(root),
        ":index",
        values.as_deref(),
        100,
    )
    .expect("a count")
}

/// QI §8.1 #12: `entryCount` and `keyCount` on the definition.
#[test]
fn entry_and_key_counts_decide_the_count() {
    let mut root = x_and_y();
    let foo = &mut root.children[0].1.children[0].1;
    *foo = long(
        long(std::mem::take(foo), "entryCount", 1_000_000),
        "keyCount",
        100,
    );
    with_root(&root, |root| {
        assert_eq!(count_of(root, None, Some(&["x"][..])), 10_001);
        assert_eq!(count_of(root, None, Some(&["x", "y"][..])), 10_002);
        assert_eq!(count_of(root, None, None), 1_000_000);
        assert_eq!(count_of(root, None, Some(&[][..])), 0);
    });
}

/// QI §8.1 #1 and #11: no counters, so the visitor counts; at the
/// maximum the estimate scales by `Math.pow(1.1, averageDepth)`.
#[test]
fn the_visitor_counts_keys_without_counters() {
    with_root(&x_and_y(), |root| {
        assert_eq!(count_of(root, None, Some(&["x"][..])), 30);
        assert_eq!(count_of(root, None, Some(&["x", "y"][..])), 35);
        assert_eq!(count_of(root, None, Some(&["absent"][..])), 0);
        // From `:index`, every `match` node of both keys: 30 + 5.
        assert_eq!(count_of(root, None, None), 35);
    });
    let paths: Vec<String> = (0..150)
        .map(|index| format!("content/t1/n{index}/leaf"))
        .collect();
    let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
    with_root(&store(vec![("x", mirror_key(&paths))]), |root| {
        // 100 found at depth 4 below the key: 100 * 1.1^4 = 146.41.
        assert_eq!(count_of(root, None, Some(&["x"][..])), 146);
        // From `:index` they are at depth 5: 100 * 1.1^5 = 161.05, then
        // ten times that for "is not null".
        assert_eq!(count_of(root, None, None), 1_610);
    });
}

/// QI §2.3.3 step 3: the approximate counts, where a key without one
/// adds 10000 only after a key with one.
#[test]
fn approximate_counts_are_summed_in_set_order() {
    let index_counter = |node: Node| long(node, ":count_1", 1_000);
    let mut root = store(vec![
        ("x", mirror_key(&["content/a"])),
        ("y", long(mirror_key(&["content/b"]), ":count_7", 50)),
    ]);
    let index = &mut root.children[0].1.children[0].1.children[0].1;
    *index = index_counter(std::mem::take(index));
    with_root(&root, |root| {
        assert_eq!(count_of(root, None, Some(&["x", "y"][..])), 50);
        assert_eq!(count_of(root, None, Some(&["y", "x"][..])), 10_050);
        assert_eq!(count_of(root, None, None), 1_000);
    });
}

/// QI §2.3.3 path scaling and §8.1 #6: by the counter's estimates.
#[test]
fn all_children_scales_the_count_by_the_counter_index() {
    let mut root = x_and_y();
    let foo = &mut root.children[0].1.children[0].1;
    *foo = long(std::mem::take(foo), "entryCount", 1_000_000);
    let counter_data = long(
        Node::default().child(
            "content",
            Node::default().child("t1", long(Node::default(), ":cnt", 1_000)),
        ),
        ":cnt",
        10_000,
    );
    let counter = Node::typed("oak:QueryIndexDefinition")
        .string("type", "counter")
        .child(":index", counter_data);
    root.children[0].1 = std::mem::take(&mut root.children[0].1).child("counter", counter);
    root = root.child("content", Node::default().child("t1", Node::default()));
    with_root(&root, |root| {
        let under = filter(PathRestriction::AllChildren, "/content/t1");
        // 10001 entries; the subtree holds 1100 of 10100 nodes:
        // min(10001, 880) = 880, max(880, 1089) = 1089.
        assert_eq!(count_of(root, Some(&under), Some(&["x"][..])), 1_089);
        let nowhere = filter(PathRestriction::AllChildren, "/nowhere");
        assert_eq!(count_of(root, Some(&nowhere), Some(&["x"][..])), 0);
        let exact = filter(PathRestriction::Exact, "/content/t1");
        assert_eq!(count_of(root, Some(&exact), Some(&["x"][..])), 10_001);
    });
}

#[test]
fn a_missing_storage_node_has_no_paths() {
    with_root(&store(vec![]), |root| {
        let empty = definition(root);
        assert!(empty.child_node(":index").expect("readable").is_some());
    });
    let root = Node::default().child(
        "oak:index",
        Node::default().child("foo", Node::typed("oak:QueryIndexDefinition")),
    );
    with_root(&root, |root| {
        let query = MirrorQuery::new(
            &no_restriction(),
            &definition(root),
            ":index",
            None,
            &Settings::IMAGE,
        )
        .expect("query");
        assert!(
            !query
                .iterator()
                .expect("iterator")
                .has_next()
                .expect("has next")
        );
        assert_eq!(count_of(root, None, None), 0);
    });
}

/// Drains the distinct cursor over the strategy for `values` (`None`:
/// every key, as the probe asks), keeping the rows before the error.
fn drain(
    meta: &NodeState<'_>,
    filter: &Filter,
    values: Option<&[&str]>,
) -> (Vec<String>, Option<QueryError>) {
    let values = values.map(|values| values.iter().map(|value| (*value).to_owned()).collect());
    let query = MirrorQuery::new(filter, meta, ":index", values, &Settings::IMAGE).expect("query");
    let chain = ChainedPaths::new(vec![Box::new(query)]);
    let mut cursor = PathCursor::new(Box::new(chain), &Settings::IMAGE);
    let mut rows = Vec::new();
    loop {
        match cursor.next_row() {
            Ok(Some(row)) => rows.push(row.path),
            Ok(None) => return (rows, None),
            Err(error) => return (rows, Some(error)),
        }
    }
}

/// Review follow-up 3 (task 1375), as the image walks a cyclic
/// `:index` (`tests/fixtures/query-review-1375-3/out/cycle-*.tsv`): a
/// node record with `match` that is its own child returns a longer path
/// on every lap and keeps them all, so the image's heap runs out
/// (`cycle-self`, 27 802 rows into a 768 MiB heap); froe returns the
/// same rows until its bound and refuses as `R-query-heap`. Pruned by
/// an `ALL_CHILDREN` filter path, the walk ends with the key's own row
/// (`cycle-self-pruned`: `/` alone).
#[test]
fn a_matching_cycle_returns_each_lap_until_the_heap_bound_or_pruning() {
    with_cyclic_index(|meta| {
        let (rows, error) = drain(meta, &no_restriction(), None);
        let error = error.expect("refused");
        assert_eq!(error.refusal, Some("R-query-heap"), "{error}");
        assert_eq!(rows[..3], ["/", "/self", "/self/self"]);
        for (index, row) in rows.iter().enumerate() {
            assert_eq!(row.len(), 1 + 5 * index - usize::from(index > 0), "{index}");
        }
        let kept: usize = rows.iter().map(String::len).sum();
        // The cursor and `knownPaths` each keep about half the bound.
        assert!(kept as u64 > super::CYCLE_RETAINED_LIMIT / 4, "{kept}");
        assert!(rows.len() > 2_000 && rows.len() < 27_802, "{}", rows.len());

        let (rows, error) = drain(meta, &filter(PathRestriction::AllChildren, "/x"), None);
        assert!(error.is_none(), "{error:?}");
        assert_eq!(rows, ["/"]);
    });
}

/// Review follow-up 3 (task 1375): a cycle whose lap reaches no `match`
/// counts and returns nothing, and the image was still walking it after
/// 120 s (`cycle-nomatch`) until its heap runs out: refused as
/// `R-query-heap` with no row. A filter path the lap leaves prunes it,
/// and the walk ends with no row (`cycle-nomatch-pruned`).
#[test]
fn a_cycle_without_match_is_refused_unless_pruned() {
    with_cyclic_index_matching(false, |meta| {
        let (rows, error) = drain(meta, &no_restriction(), None);
        assert!(rows.is_empty(), "{rows:?}");
        let error = error.expect("refused");
        assert_eq!(error.refusal, Some("R-query-heap"), "{error}");
        assert_eq!(error.phase, crate::query::ErrorPhase::WhileIterating);

        let pruned = filter(PathRestriction::AllChildren, "/self/b");
        let (rows, error) = drain(meta, &pruned, None);
        assert!(error.is_none(), "{error:?}");
        assert!(rows.is_empty(), "{rows:?}");

        // Under the filter path pruning can no longer cut the lap.
        let under = filter(PathRestriction::AllChildren, "/self");
        let (rows, error) = drain(meta, &under, None);
        assert!(rows.is_empty(), "{rows:?}");
        assert_eq!(error.expect("refused").refusal, Some("R-query-heap"));
    });
}

/// Review follow-up 3 (task 1375): a wide lap — a key node with a
/// thousand `match` leaves beside the child `z` that is the key node
/// itself — reaches the read limit long before its short paths fill
/// the heap, so the image returns 109 998 rows and throws
/// `RuntimeNodeTraversalException` (`cycle-wide`); froe does the same.
/// Its leaves are in the map record's order, not the probe's
/// insertion order, so only the row count and the failure compare.
#[test]
fn a_wide_cycle_reaches_the_read_limit_after_the_same_rows() {
    use crate::segment::parsed_segment::ParsedSegment;
    use crate::writer::content_edit::fixture;
    let mut key = Node::default();
    for index in 0..1000 {
        key = key.child(&format!("m{index}"), Node::default().boolean("match", true));
    }
    key = key.child("z", Node::default().string("placeholder", "z"));
    let mut writer = fixture::writer();
    let record = fixture::write(&mut writer, &store(vec![("k", key)]));
    let mut segments = writer.finish().expect("segments");
    let (cyclic, placeholder, order) = {
        let root = NodeState::new(&segments, record);
        let key = at(&root, "oak:index/foo/:index/k");
        let order: Vec<String> = key
            .child_node_entries()
            .expect("children")
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        let z = key.child_node("z").expect("readable").expect("z");
        (key.record_identifier(), z.record_identifier(), order)
    };
    // `z` is visited after most leaves, as the probe's last child.
    let z = order.iter().position(|name| name == "z").expect("z");
    assert!(z > 500, "z is child {z}");
    // Point the map entry of `z` at the key node's own record.
    assert_eq!(cyclic.segment, placeholder.segment);
    let (_, bytes) = segments
        .segments
        .get(&cyclic.segment)
        .expect("the segment")
        .clone();
    let reference = |number: u32| {
        let mut slot = vec![0u8, 0];
        slot.extend_from_slice(&number.to_be_bytes());
        slot
    };
    let from = reference(placeholder.record_number);
    let found: Vec<usize> = bytes
        .windows(from.len())
        .enumerate()
        .filter(|(_, window)| *window == from.as_slice())
        .map(|(at, _)| at)
        .collect();
    // The record number may also sit in the segment's record table; the
    // map entry is the occurrence whose patch makes `z` the key node.
    let patched = found
        .iter()
        .find_map(|&offset| {
            let mut patched = bytes.clone();
            patched[offset..offset + 6].copy_from_slice(&reference(cyclic.record_number));
            let parsed = ParsedSegment::parse(cyclic.segment, &patched).ok()?;
            let mut candidate = crate::writer::memory_segments::MemorySegments {
                segments: segments.segments.clone(),
                write_order: segments.write_order.clone(),
            };
            candidate.segments.insert(
                cyclic.segment,
                (std::sync::Arc::new(parsed), patched.clone()),
            );
            let root = NodeState::new(&candidate, record);
            let key = root
                .child_node("oak:index")
                .ok()??
                .child_node("foo")
                .ok()??
                .child_node(":index")
                .ok()??
                .child_node("k")
                .ok()??;
            let z = key.child_node("z").ok()??;
            let leaves = key.child_node_entries().ok()?.len();
            (z.record_identifier() == cyclic && leaves == 1001).then_some(patched)
        })
        .expect("the map entry of z");
    let parsed = ParsedSegment::parse(cyclic.segment, &patched).expect("parsed");
    segments
        .segments
        .insert(cyclic.segment, (std::sync::Arc::new(parsed), patched));
    let root = NodeState::new(&segments, record);
    let (rows, error) = drain(&definition(&root), &no_restriction(), None);
    let error = error.expect("the read limit");
    assert_eq!(rows.len(), 109_998);
    assert_eq!(
        error.java_class,
        "org.apache.jackrabbit.oak.query.RuntimeNodeTraversalException"
    );
    assert_eq!(
        error.message,
        "The query read or traversed more than 100000 nodes. To avoid affecting other tasks, \
         processing was stopped."
    );
    assert_eq!(rows[0], format!("/{}", order[0]));
    assert_eq!(rows[z], format!("/z/{}", order[0]));
}
