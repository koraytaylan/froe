//! Differential tests of the generic collections: every `HashOrderProbe`
//! script (spec §9.1) replayed through [`GenericJavaHashMap`] /
//! [`GenericJavaHashSet`], over the existing corpora (the orders
//! [`super::JavaHashMap`] is tested against) and the generic corpora of
//! probe keys that are not strings (`C`: `Comparable`, chosen `hashCode`;
//! `N`: not `Comparable`, chosen `hashCode`).
//!
//! Spec: docs/clean-room/spec-java-hash-collections.md §3, §4, §9.
//! Probe corpus: tests/fixtures/clean-room/wp3-hash-collections/.
//! Written clean-room; no JDK or prior-port source consulted.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::hash::Hash;

use super::probe_tests::{FUZZ, HAND_PICKED, Script, decimal, parse_script};
use super::{
    GenericJavaHashMap, GenericJavaHashSet, JavaHashed, JavaLinkedHashSet, JavaListValuedHashMap,
};
use crate::clean_room::{self, Case, Outcome};
use crate::tika::pdf::cos::ObjectKey;

const GENERIC_HAND_PICKED: &str = "wp3-hash-collections/hash-order-generic.tsv.gz";
const GENERIC_FUZZ: &str = "wp3-hash-collections/hash-order-generic-fuzz-seed-20261211.tsv.gz";

/// The probe's `ComparableKey`: a chosen hash, ordered by id then hash.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ComparableKey {
    hash: i32,
    id: i32,
}

impl JavaHashed for ComparableKey {
    fn java_hash_code(&self) -> i32 {
        self.hash
    }

    fn java_equals(&self, other: &Self) -> bool {
        self == other
    }

    fn java_compare_to(&self, other: &Self) -> Option<Ordering> {
        Some(self.id.cmp(&other.id).then(self.hash.cmp(&other.hash)))
    }
}

/// The probe's `PlainKey`: a chosen hash, equal when the hashes are, not
/// `Comparable`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct PlainKey(i32);

impl JavaHashed for PlainKey {
    fn java_hash_code(&self) -> i32 {
        self.0
    }

    fn java_equals(&self, other: &Self) -> bool {
        self == other
    }
}

/// The container under test.
enum Container<K> {
    Map(GenericJavaHashMap<K, usize>),
    Set(GenericJavaHashSet<K>),
}

impl<K: JavaHashed + Clone> Container<K> {
    fn fresh(is_map: bool, capacity: Option<usize>) -> Self {
        match (is_map, capacity) {
            (true, None) => Self::Map(GenericJavaHashMap::new()),
            (true, Some(capacity)) => {
                Self::Map(GenericJavaHashMap::with_initial_capacity(capacity))
            }
            (false, None) => Self::Set(GenericJavaHashSet::new()),
            (false, Some(capacity)) => {
                Self::Set(GenericJavaHashSet::with_initial_capacity(capacity))
            }
        }
    }

    fn add(&mut self, key: K, step: usize) {
        match self {
            Self::Map(map) => {
                map.insert(key, step);
            }
            Self::Set(set) => {
                set.insert(key);
            }
        }
    }

    fn remove(&mut self, key: &K) {
        match self {
            Self::Map(map) => {
                map.remove(key);
            }
            Self::Set(set) => {
                set.remove(key);
            }
        }
    }

    fn add_all(&mut self, side: &Self) {
        match (self, side) {
            (Self::Map(map), Self::Map(side)) => map.put_all(side),
            (Self::Set(set), Self::Set(side)) => {
                set.add_all(side.iter().cloned());
            }
            _ => unreachable!("main and side share a kind"),
        }
    }

    fn clear(&mut self) {
        match self {
            Self::Map(map) => map.clear(),
            Self::Set(set) => set.clear(),
        }
    }

    fn copy(&self) -> Self {
        match self {
            Self::Map(map) => Self::Map(map.copy()),
            Self::Set(set) => Self::Set(GenericJavaHashSet::copy_of_collection(
                set.iter().cloned().collect::<Vec<_>>().into_iter(),
            )),
        }
    }

    fn keys(&self) -> Vec<&K> {
        match self {
            Self::Map(map) => map.keys().collect(),
            Self::Set(set) => set.iter().collect(),
        }
    }

    fn order_is_determined(&self) -> bool {
        match self {
            Self::Map(map) => map.order_is_determined(),
            Self::Set(set) => set.order_is_determined(),
        }
    }
}

/// Replays `script` through the generic collections, printing as the
/// probe does; every order printed must be determined.
fn replay<K: JavaHashed + Clone + Hash + Eq>(
    script: &Script,
    make_key: impl Fn(&[u16]) -> K,
) -> String {
    let keys: Vec<K> = script.keys.iter().map(|units| make_key(units)).collect();
    let numbers: HashMap<&K, usize> = keys
        .iter()
        .enumerate()
        .map(|(number, key)| (key, number))
        .collect();
    let mut main = Container::fresh(script.is_map, None);
    let mut side = Container::fresh(script.is_map, None);
    let mut prints: Vec<String> = Vec::new();
    for (index, operation) in script.operations.iter().enumerate() {
        let step = index + 1;
        let key_at = |text: &str| keys[text.parse::<usize>().expect("a key number")].clone();
        if let Some(number) = operation.strip_prefix("s+") {
            side.add(key_at(number), step);
        } else if let Some(number) = operation.strip_prefix('+') {
            main.add(key_at(number), step);
        } else if let Some(number) = operation.strip_prefix('-') {
            main.remove(&key_at(number));
        } else if let Some(capacity) = operation.strip_prefix('N') {
            main = Container::fresh(script.is_map, Some(capacity.parse().expect("a capacity")));
        } else {
            match operation.as_str() {
                "a" => {
                    main.add_all(&side);
                    side = Container::fresh(script.is_map, None);
                }
                "c" => main.clear(),
                "n" => main = Container::fresh(script.is_map, None),
                "C" => main = main.copy(),
                "=" => {
                    assert!(main.order_is_determined(), "an order the image determines");
                    prints.push(
                        main.keys()
                            .into_iter()
                            .map(|key| numbers[key].to_string())
                            .collect::<Vec<_>>()
                            .join(","),
                    );
                }
                other => panic!("unknown operation {other}"),
            }
        }
    }
    prints.join("|")
}

fn split_pair(units: &[u16]) -> (i32, i32) {
    let text = decimal(units);
    let (left, right) = text.split_once('.').expect("two numbers");
    (
        left.parse().expect("a number"),
        right.parse().expect("a number"),
    )
}

/// The Rust side of one probe case, through the generic collections.
fn generic_order(case: &Case) -> Outcome {
    let script = parse_script(case);
    let printed = match u8::try_from(script.key_type).expect("an ASCII key type") {
        b'S' => replay(&script, crate::java_name::name_of_units),
        b'L' => replay(&script, |units| {
            decimal(units).parse::<i64>().expect("a long")
        }),
        b'I' => replay(&script, |units| {
            decimal(units).parse::<i32>().expect("an int")
        }),
        b'K' => replay(&script, |units| {
            let text = decimal(units);
            let (number, generation) = text.split_once('.').expect("number.generation");
            ObjectKey {
                number: number.parse::<i64>().expect("a number") as u64,
                generation: generation.parse::<i32>().expect("a generation") as u32,
            }
        }),
        b'C' => replay(&script, |units| {
            let (hash, id) = split_pair(units);
            ComparableKey { hash, id }
        }),
        b'N' => replay(&script, |units| {
            PlainKey(decimal(units).parse().expect("an int"))
        }),
        other => panic!("unknown key type {other}"),
    };
    Outcome::returned(&printed)
}

#[test]
fn generic_collections_match_the_hand_picked_scripts() {
    clean_room::load(HAND_PICKED)
        .compare(generic_order)
        .assert_conforms();
}

#[test]
fn generic_collections_match_the_seeded_random_scripts() {
    clean_room::load(FUZZ)
        .compare(generic_order)
        .assert_conforms();
}

#[test]
fn colliding_and_treeified_probe_keys_match_the_image() {
    clean_room::load(GENERIC_HAND_PICKED)
        .compare(generic_order)
        .assert_conforms();
}

#[test]
fn seeded_random_probe_keys_match_the_image() {
    clean_room::load(GENERIC_FUZZ)
        .compare(generic_order)
        .assert_conforms();
}

/// Twelve keys of hash 3 that `compareTo` cannot order fill one slot of a
/// 64-slot table: a tree slot whose order the image takes from identity
/// hashes. Lookups and removals still find every key.
#[test]
fn ties_without_compare_to_are_reported_and_still_found() {
    #[derive(Clone, Debug, PartialEq)]
    struct Tied(u32);
    impl JavaHashed for Tied {
        fn java_hash_code(&self) -> i32 {
            3
        }
        fn java_equals(&self, other: &Self) -> bool {
            self == other
        }
    }
    let mut set = GenericJavaHashSet::with_initial_capacity(64);
    for number in 0..8 {
        assert!(set.insert(Tied(number)));
    }
    assert!(
        set.order_is_determined(),
        "plain slots keep insertion order"
    );
    for number in 8..12 {
        assert!(set.insert(Tied(number)));
    }
    assert!(!set.order_is_determined());
    for number in 0..12 {
        assert!(set.contains(&Tied(number)), "{number} is found");
        assert!(!set.insert(Tied(number)), "{number} is not added twice");
    }
    assert!(!set.contains(&Tied(12)));
    for number in [5, 0, 11, 7, 1] {
        assert!(set.remove(&Tied(number)), "{number} is removed");
        assert!(!set.contains(&Tied(number)));
    }
    assert_eq!(set.len(), 7);
    let mut left: Vec<u32> = set.iter().map(|key| key.0).collect();
    left.sort_unstable();
    assert_eq!(left, [2, 3, 4, 6, 8, 9, 10]);
}

#[test]
fn string_keys_iterate_as_the_string_map() {
    let names: Vec<String> = (0..300).map(|index| format!("name{index}")).collect();
    let mut generic = GenericJavaHashMap::new();
    let mut strings = super::JavaHashMap::new();
    for (index, name) in names.iter().enumerate() {
        generic.insert(name.clone(), index);
        strings.insert(name.clone(), index);
    }
    for name in names.iter().step_by(7) {
        assert_eq!(generic.remove(name), strings.remove(name.as_str()));
    }
    let generic: Vec<(&String, &usize)> = generic.iter().collect();
    let strings: Vec<(&str, &usize)> = strings.iter().collect();
    assert_eq!(generic.len(), strings.len());
    for ((left, left_value), (right, right_value)) in generic.into_iter().zip(strings) {
        assert_eq!((left.as_str(), left_value), (right, right_value));
    }
}

#[test]
fn linked_hash_sets_keep_the_first_insertion_order() {
    let mut set: JavaLinkedHashSet<String> = ["c", "a", "b", "a"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    assert_eq!(set.iter().collect::<Vec<_>>(), ["c", "a", "b"]);
    assert!(set.remove(&"c".to_owned()));
    assert!(set.insert("c".to_owned()));
    assert!(!set.insert("a".to_owned()));
    assert_eq!(set.iter().collect::<Vec<_>>(), ["a", "b", "c"]);
    assert!(set.contains(&"b".to_owned()) && !set.contains(&"d".to_owned()));
    for index in 0..100 {
        set.insert(format!("k{index}"));
    }
    for index in (0..100).filter(|index| index % 3 != 0) {
        assert!(set.remove(&format!("k{index}")));
    }
    let kept: Vec<&String> = set.iter().skip(3).collect();
    let expected: Vec<String> = (0..100)
        .step_by(3)
        .map(|index| format!("k{index}"))
        .collect();
    assert_eq!(kept, expected.iter().collect::<Vec<_>>());
    assert_eq!(set.len(), 3 + expected.len());
}

#[test]
fn list_valued_maps_group_values_under_hash_map_keys() {
    let mut map = JavaListValuedHashMap::new();
    let mut keys = super::JavaHashMap::<()>::with_initial_capacity(16);
    for (index, name) in ["width", "height", "duration", "framerate", "a", "b"]
        .into_iter()
        .enumerate()
    {
        map.put(name.to_owned(), index);
        keys.insert(name.to_owned(), ());
    }
    map.put("a".to_owned(), 10);
    map.put("a".to_owned(), 11);
    let order: Vec<&String> = map.keys().collect();
    assert_eq!(
        order,
        ["duration", "a", "b", "framerate", "width", "height"]
    );
    assert!(keys.keys().eq(order.iter().map(|key| key.as_str())));
    assert_eq!(map.get(&"a".to_owned()), [4, 10, 11]);
    assert_eq!(map.len(), 8);
    assert!(map.remove_mapping(&"a".to_owned(), &10));
    assert!(!map.remove_mapping(&"a".to_owned(), &10));
    assert!(map.remove_mapping(&"b".to_owned(), &5));
    assert!(
        !map.contains_key(&"b".to_owned()),
        "an emptied list drops its key"
    );
    assert_eq!(map.remove(&"a".to_owned()), [4, 11]);
    assert_eq!(map.get(&"a".to_owned()), [] as [usize; 0]);
    let entries: Vec<(&String, &usize)> = map.entries().collect();
    assert_eq!(entries.len(), 4);
    assert!(map.order_is_determined());
}
