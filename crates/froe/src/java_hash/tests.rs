use super::{JavaHashMap, JavaHashSet, spread_hash, table_size_for};

/// `count` distinct keys whose spread hashes agree in the bits of `mask`
/// (with value `target`), in ascending signed spread-hash order.
fn colliding_keys(mask: i32, target: i32, count: usize) -> Vec<String> {
    let mut keys: Vec<String> = (0..)
        .map(|number| format!("key{number}"))
        .filter(|key| spread_hash(key) & mask == target)
        .take(count)
        .collect();
    keys.sort_by_key(|key| spread_hash(key));
    keys
}

fn keys_of<V>(map: &JavaHashMap<V>) -> Vec<String> {
    map.keys().map(str::to_owned).collect()
}

fn map_of(keys: &[String]) -> JavaHashMap<usize> {
    let mut map = JavaHashMap::new();
    for (position, key) in keys.iter().enumerate() {
        map.insert(key.clone(), position);
    }
    map
}

/// The bucket indexes `write-access-control.md` §2.5.1 lists for the
/// built-in privilege names, computed there with the JDK's own
/// `String.hashCode`.
#[test]
fn bucket_indexes_match_the_jdk_computed_privilege_table() {
    let table: [(&str, [i32; 3]); 26] = [
        ("jcr:read", [3, 3, 35]),
        ("jcr:write", [2, 18, 18]),
        ("rep:write", [7, 7, 7]),
        ("jcr:all", [6, 6, 38]),
        ("jcr:readAccessControl", [5, 5, 5]),
        ("jcr:modifyAccessControl", [5, 5, 37]),
        ("jcr:versionManagement", [3, 3, 3]),
        ("jcr:lockManagement", [9, 25, 57]),
        ("jcr:modifyProperties", [6, 22, 54]),
        ("jcr:addChildNodes", [12, 12, 44]),
        ("jcr:removeNode", [2, 2, 2]),
        ("jcr:namespaceManagement", [4, 4, 4]),
        ("rep:userManagement", [10, 26, 26]),
        ("jcr:removeChildNodes", [10, 26, 58]),
        ("jcr:nodeTypeManagement", [3, 3, 3]),
        ("rep:readNodes", [15, 15, 15]),
        ("rep:readProperties", [10, 26, 26]),
        ("rep:addProperties", [9, 25, 57]),
        ("rep:alterProperties", [7, 7, 39]),
        ("rep:removeProperties", [13, 13, 13]),
        ("jcr:lifecycleManagement", [5, 5, 37]),
        ("jcr:retentionManagement", [3, 19, 51]),
        ("jcr:workspaceManagement", [10, 26, 26]),
        ("jcr:nodeTypeDefinitionManagement", [6, 6, 6]),
        ("rep:privilegeManagement", [1, 1, 33]),
        ("rep:indexDefinitionManagement", [5, 5, 5]),
    ];
    for (name, buckets) in table {
        let found = [16, 32, 64].map(|capacity| spread_hash(name) & (capacity - 1));
        assert_eq!(found, buckets, "{name}");
    }
}

#[test]
fn iteration_is_by_bucket_then_by_insertion() {
    // The worked examples of write-access-control.md §2.5.1.
    let mut set = JavaHashSet::new();
    set.insert("jcr:read".to_owned());
    set.insert("jcr:write".to_owned());
    assert_eq!(set.iter().collect::<Vec<_>>(), ["jcr:write", "jcr:read"]);

    let mut set = JavaHashSet::new();
    set.insert("jcr:addChildNodes".to_owned());
    set.insert("jcr:removeNode".to_owned());
    assert_eq!(
        set.iter().collect::<Vec<_>>(),
        ["jcr:removeNode", "jcr:addChildNodes"]
    );

    // jcr:read and jcr:versionManagement share bucket 3 of 16.
    for insertion in [
        ["jcr:read", "jcr:versionManagement"],
        ["jcr:versionManagement", "jcr:read"],
    ] {
        let mut set = JavaHashSet::new();
        for name in insertion {
            set.insert(name.to_owned());
        }
        assert_eq!(set.iter().collect::<Vec<_>>(), insertion);
    }
}

#[test]
fn the_table_doubles_past_three_quarters_full() {
    let keys: Vec<String> = (0..25).map(|number| format!("name{number}")).collect();
    let mut map = JavaHashMap::new();
    assert_eq!(map.capacity(), 0);
    let mut capacities = Vec::new();
    for key in &keys {
        map.insert(key.clone(), ());
        capacities.push(map.capacity());
    }
    assert_eq!(capacities[0], 16);
    assert_eq!(capacities[11], 16);
    assert_eq!(capacities[12], 32);
    assert_eq!(capacities[23], 32);
    assert_eq!(capacities[24], 64);
    // Replacing a value is no insertion.
    assert_eq!(map.insert(keys[0].clone(), ()), Some(()));
    assert_eq!(map.len(), 25);
}

#[test]
fn table_sizes_follow_table_size_for() {
    assert_eq!(
        [0, 1, 2, 3, 16, 17, 1 << 30].map(table_size_for),
        [1, 1, 2, 4, 16, 32, 1 << 30]
    );
    assert_eq!(JavaHashMap::<()>::for_mappings(12).threshold, 16);
    assert_eq!(JavaHashMap::<()>::for_mappings(13).threshold, 32);
}

/// The specification's closed form (`write-session-semantics.md` §4.3),
/// valid while no bin is treeified: a map iterates by
/// `(spread & (C − 1), insertion index)`, and its copy by
/// `(spread & (C′ − 1), spread & (C − 1), insertion index)`.
#[test]
fn list_bins_and_copies_match_the_closed_form() {
    for count in [1, 3, 7, 12, 13, 24, 25, 40, 97, 200] {
        let keys: Vec<String> = (0..count)
            .map(|number| format!("child-{}", number * 7919 % 1009))
            .collect();
        let map = map_of(&keys);
        let capacity = map.capacity() as i32;
        let mut expected: Vec<(i32, usize)> = (0..keys.len())
            .map(|position| (spread_hash(&keys[position]) & (capacity - 1), position))
            .collect();
        expected.sort_unstable();
        let expected: Vec<String> = expected
            .into_iter()
            .map(|(_, position)| keys[position].clone())
            .collect();
        assert_eq!(keys_of(&map), expected, "{count} keys");

        let copy = map.copy_with(|position| *position);
        let copied_capacity = copy.capacity() as i32;
        assert!(copied_capacity <= capacity);
        let mut expected: Vec<(i32, i32, usize)> = (0..keys.len())
            .map(|position| {
                let hash = spread_hash(&keys[position]);
                (
                    hash & (copied_capacity - 1),
                    hash & (capacity - 1),
                    position,
                )
            })
            .collect();
        expected.sort_unstable();
        let expected: Vec<String> = expected
            .into_iter()
            .map(|(_, _, position)| keys[position].clone())
            .collect();
        assert_eq!(keys_of(&copy), expected, "copy of {count} keys");
    }
}

#[test]
fn a_copy_is_presized_with_math_ceil() {
    let sized = |count: usize| {
        let keys: Vec<String> = (0..count).map(|number| format!("k{number}")).collect();
        map_of(&keys).copy_with(|_| ()).capacity()
    };
    // ceil(n / 0.75) rounded up to a power of two (JDK 19 and later).
    assert_eq!(sized(3), 4);
    assert_eq!(sized(6), 8);
    assert_eq!(sized(7), 16);
    assert_eq!(sized(12), 16);
    assert_eq!(sized(13), 32);
    assert_eq!(JavaHashMap::<()>::new().copy_with(|()| ()).capacity(), 0);
}

#[test]
fn a_hash_set_from_a_collection_is_presized_for_at_least_twelve() {
    let names = ["a", "b", "c"];
    let set = JavaHashSet::from_collection(&names);
    assert_eq!(set.capacity(), 16);
    let many: Vec<String> = (0..13).map(|number| format!("n{number}")).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    let set = JavaHashSet::from_collection(&many);
    assert_eq!(set.capacity(), 32);
    assert_eq!(set.len(), 13);
}

#[test]
fn a_long_bin_in_a_small_table_resizes_instead_of_treeifying() {
    // Nine keys sharing their low five spread bits: the ninth append
    // finds the bin at eight entries in a 16-bucket table.
    let keys = colliding_keys(31, 7, 10);
    let mut map = JavaHashMap::new();
    for key in &keys[..8] {
        map.insert(key.clone(), ());
    }
    assert_eq!(map.capacity(), 16);
    map.insert(keys[8].clone(), ());
    assert_eq!(map.capacity(), 32);
    map.insert(keys[9].clone(), ());
    assert_eq!(map.capacity(), 64);
    assert!(!keys.iter().any(|key| map.is_in_tree_bin(key)));
}

#[test]
fn a_treeified_bin_iterates_from_its_root_then_in_list_order() {
    // Nine keys in one bucket of 64, inserted in ascending hash order:
    // treeify balances them with the fourth at the root (CLR's ascending
    // insertions 1..9), and moveRootToFront puts it first.
    let keys = colliding_keys(63, 5, 9);
    let mut map = JavaHashMap::with_initial_capacity(64);
    for key in &keys {
        map.insert(key.clone(), ());
    }
    assert_eq!(map.capacity(), 64);
    assert!(keys.iter().all(|key| map.is_in_tree_bin(key)));
    assert_eq!(map.tree_root_key(&keys[0]), Some(keys[3].as_str()));
    let mut expected = vec![keys[3].clone()];
    expected.extend(keys[..3].iter().cloned());
    expected.extend(keys[4..].iter().cloned());
    assert_eq!(keys_of(&map), expected);
    assert_eq!(map.tree_invariants_hold(&keys[0]), Some(true));
}

#[test]
fn a_tree_bin_links_a_new_key_after_its_tree_parent() {
    let keys = colliding_keys(63, 9, 10);
    let mut map = JavaHashMap::with_initial_capacity(64);
    for key in &keys[1..] {
        map.insert(key.clone(), ());
    }
    // The smallest hash descends leftmost: its tree parent is the leftmost
    // node, keys[1], and it is linked directly after it.
    map.insert(keys[0].clone(), ());
    let order = keys_of(&map);
    let parent = order.iter().position(|key| *key == keys[1]).unwrap();
    assert_eq!(order[parent + 1], keys[0]);
    assert_eq!(map.tree_invariants_hold(&keys[0]), Some(true));
}

#[test]
fn tree_bins_survive_insertion_removal_and_resizes() {
    let keys = colliding_keys(63, 17, 40);
    let mut map = JavaHashMap::with_initial_capacity(64);
    // A scrambled insertion order exercises every rotation.
    let mut order: Vec<usize> = (0..keys.len()).collect();
    order.sort_by_key(|position| (position * 17) % 41);
    for position in &order {
        map.insert(keys[*position].clone(), *position);
        assert!(map.tree_invariants_hold(&keys[*position]).unwrap_or(true));
    }
    let before_removal = keys_of(&map);
    for position in order.iter().step_by(3) {
        assert_eq!(map.remove(&keys[*position]), Some(*position));
        let any = keys
            .iter()
            .find(|key| map.contains_key(key))
            .expect("keys remain");
        assert!(map.tree_invariants_hold(any).unwrap_or(true));
    }
    // Removal keeps the survivors' relative order, apart from the root
    // moved to the front.
    let survivors: Vec<String> = keys_of(&map);
    assert_eq!(
        survivors.len(),
        keys.len() - order.iter().step_by(3).count()
    );
    assert!(
        survivors
            .iter()
            .all(|key| before_removal.contains(key) && map.get(key).is_some())
    );

    // Forcing resizes splits the bin: every key stays reachable, once.
    for number in 0..200 {
        map.insert(format!("filler{number}"), 0);
    }
    assert!(map.capacity() >= 256);
    let iterated = keys_of(&map);
    assert_eq!(iterated.len(), map.len());
    let distinct: std::collections::BTreeSet<&String> = iterated.iter().collect();
    assert_eq!(distinct.len(), iterated.len());
    for key in &survivors {
        assert!(map.contains_key(key));
        assert!(map.tree_invariants_hold(key).unwrap_or(true));
    }
}

#[test]
fn removal_from_a_list_bin_keeps_the_rest_in_order() {
    let keys = colliding_keys(15, 3, 5);
    let mut map = map_of(&keys);
    assert_eq!(map.remove(&keys[2]), Some(2));
    assert_eq!(map.remove(&keys[0]), Some(0));
    assert_eq!(map.remove("absent"), None);
    assert_eq!(
        keys_of(&map),
        [keys[1].clone(), keys[3].clone(), keys[4].clone()]
    );
    // A freed slot is reused without disturbing the order.
    map.insert(keys[0].clone(), 0);
    assert_eq!(
        keys_of(&map),
        [
            keys[1].clone(),
            keys[3].clone(),
            keys[4].clone(),
            keys[0].clone()
        ]
    );
    assert_eq!(map.len(), 4);
}

#[test]
fn a_hash_set_answers_membership_and_removal() {
    let mut set = JavaHashSet::new();
    assert!(set.insert("jcr:read".to_owned()));
    assert!(!set.insert("jcr:read".to_owned()));
    assert!(set.contains("jcr:read"));
    assert!(set.remove("jcr:read"));
    assert!(!set.remove("jcr:read"));
    assert!(!set.contains("jcr:read"));
    assert_eq!(set.len(), 0);

    let mut map = JavaHashMap::new();
    map.insert("a".to_owned(), 1);
    *map.get_mut("a").unwrap() += 1;
    assert_eq!(map.get("a"), Some(&2));
}
