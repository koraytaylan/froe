//! Differential tests of the `HashMap` / `HashSet` model against the
//! operation scripts `HashOrderProbe.java` replayed in the pinned image
//! (spec §9.1), and of the other collections against their own probes.
//!
//! Spec: docs/clean-room/spec-java-hash-collections.md §9.
//! Probe corpus: tests/fixtures/clean-room/wp3-hash-collections/.
//! Written clean-room; no JDK or prior-port source consulted.

use std::collections::HashMap;
use std::hash::Hash;

use super::concurrent_set::ConcurrentHashSet;
use super::{JavaHashMap, JavaHashSet, StoredKey};
use crate::tika::pdf::cos::ObjectKey;

#[path = "../../tests/clean_room/mod.rs"]
#[allow(
    unreachable_pub,
    reason = "the harness is shared with the integration tests"
)]
pub(super) mod clean_room;

use clean_room::{Case, Outcome, VectorFile};

const HAND_PICKED: &str = "wp3-hash-collections/hash-order.tsv.gz";
const FUZZ: &str = "wp3-hash-collections/hash-order-fuzz-seed-20261210.tsv.gz";

/// A probe script: key type, container, keys, operations.
struct Script {
    key_type: u16,
    is_map: bool,
    keys: Vec<Vec<u16>>,
    operations: Vec<String>,
}

fn split_units(units: &[u16], separator: u8) -> Vec<&[u16]> {
    units.split(|unit| *unit == u16::from(separator)).collect()
}

fn ascii(units: &[u16]) -> String {
    String::from_utf16(units).expect("ASCII operations")
}

fn parse_script(case: &Case) -> Script {
    let units = case.input_utf16().expect("an escaped script");
    let parts = split_units(&units, b';');
    assert_eq!(parts.len(), 3, "{}: three script parts", case.identifier);
    let header = ascii(parts[0]);
    let keys = if parts[1].is_empty() {
        Vec::new()
    } else {
        split_units(parts[1], b' ')
            .into_iter()
            .map(<[u16]>::to_vec)
            .collect()
    };
    Script {
        key_type: parts[0][0],
        is_map: header.ends_with("map"),
        keys,
        operations: ascii(parts[2]).split(' ').map(str::to_owned).collect(),
    }
}

/// The container under test.
enum Container<K> {
    Map(JavaHashMap<usize, K>),
    Set(JavaHashSet<K>),
}

impl<K: StoredKey + Clone> Container<K> {
    fn fresh(is_map: bool, capacity: Option<usize>) -> Self {
        match (is_map, capacity) {
            (true, None) => Self::Map(JavaHashMap::new()),
            (true, Some(capacity)) => Self::Map(JavaHashMap::with_initial_capacity(capacity)),
            (false, None) => Self::Set(JavaHashSet::new()),
            (false, Some(capacity)) => Self::Set(JavaHashSet::with_initial_capacity(capacity)),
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
                map.remove(key.view());
            }
            Self::Set(set) => {
                set.remove(key.view());
            }
        }
    }

    /// `putAll` / `addAll`: a set adds the side set's keys one by one.
    fn add_all(&mut self, side: &Self) {
        match (self, side) {
            (Self::Map(map), Self::Map(side)) => map.put_all(side),
            (Self::Set(set), Self::Set(side)) => {
                for key in side.stored_keys() {
                    set.insert(key.clone());
                }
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

    /// `new HashMap<>(main)` / `new HashSet<>(main)`.
    fn copy(&self) -> Self {
        match self {
            Self::Map(map) => Self::Map(map.copy_with(|value| *value)),
            Self::Set(set) => {
                Self::Set(JavaHashSet::copy_of_collection(set.stored_keys().cloned()))
            }
        }
    }

    fn stored_keys(&self) -> Vec<&K> {
        match self {
            Self::Map(map) => map.stored_keys().collect(),
            Self::Set(set) => set.stored_keys().collect(),
        }
    }
}

/// Replays `script` with keys made by `make_key`, printing as the probe
/// does.
fn replay<K: StoredKey + Clone + Hash + Eq>(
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
                "=" => prints.push(
                    main.stored_keys()
                        .into_iter()
                        .map(|key| numbers[key].to_string())
                        .collect::<Vec<_>>()
                        .join(","),
                ),
                other => panic!("unknown operation {other}"),
            }
        }
    }
    prints.join("|")
}

fn decimal(units: &[u16]) -> String {
    String::from_utf16(units).expect("a decimal key")
}

/// The Rust side of one probe case.
fn hash_order(case: &Case) -> Outcome {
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
        other => panic!("unknown key type {other}"),
    };
    Outcome::returned(&printed)
}

#[test]
fn hand_picked_scripts_match_the_image() {
    clean_room::load(HAND_PICKED)
        .compare(hash_order)
        .assert_conforms();
}

#[test]
fn seeded_random_scripts_match_the_image() {
    clean_room::load(FUZZ).compare(hash_order).assert_conforms();
}

/// Checks every `*.tsv.gz` in the directory the environment variable
/// `variable` names against `implementation`: the full local parity
/// corpus (process.md §4.5), which is not committed.
fn check_local_corpus(variable: &str, implementation: fn(&Case) -> Outcome) {
    let directory = std::env::var(variable).unwrap_or_else(|_| panic!("set {variable}"));
    let mut files: Vec<_> = std::fs::read_dir(&directory)
        .expect("read the corpus directory")
        .map(|entry| entry.expect("a directory entry").path())
        .filter(|path| path.to_string_lossy().ends_with(".tsv.gz"))
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no corpus files in {directory}");
    let mut cases = 0;
    for path in files {
        let file: VectorFile = clean_room::load(path.to_str().expect("a UTF-8 path"));
        cases += file.cases.len();
        file.compare(implementation).assert_conforms();
    }
    eprintln!("{cases} cases conform");
}

#[test]
#[ignore = "runs the uncommitted 10^6-case corpus; set FROE_WP3_FUZZ_DIRECTORY"]
fn full_parity_corpus_matches_the_image() {
    check_local_corpus("FROE_WP3_FUZZ_DIRECTORY", hash_order);
}

#[test]
#[ignore = "runs the uncommitted 10^6-case corpus; set FROE_WP3_CONCURRENT_FUZZ_DIRECTORY"]
fn full_concurrent_set_parity_corpus_matches_the_image() {
    check_local_corpus("FROE_WP3_CONCURRENT_FUZZ_DIRECTORY", concurrent_order);
}

/// One `hashmap.txt` scenario: `L` (`Long` keys) or `K` (`COSObjectKey`
/// keys) and its operations `p` put, `r` remove, `s` put into the side
/// map, `a` putAll the side map then start a new one, `c` clear, `n` new
/// map; the next line, `= keys...`, is the final order.
fn pdf_scenario_order<K: StoredKey + Clone>(
    operations: &str,
    parse: impl Fn(&str) -> K,
    print: impl Fn(&K) -> String,
) -> String {
    let mut main: JavaHashMap<usize, K> = JavaHashMap::new();
    let mut side: JavaHashMap<usize, K> = JavaHashMap::new();
    for (step, operation) in operations.split(' ').skip(1).enumerate() {
        let (code, argument) = operation.split_at(1);
        match code {
            "p" => {
                main.insert(parse(argument), step);
            }
            "r" => {
                main.remove(parse(argument).view());
            }
            "s" => {
                side.insert(parse(argument), step);
            }
            "a" => {
                main.put_all(&side);
                side = JavaHashMap::new();
            }
            "c" => main.clear(),
            "n" => main = JavaHashMap::new(),
            other => panic!("unknown operation {other}"),
        }
    }
    let keys: Vec<String> = main.stored_keys().map(print).collect();
    format!("= {}", keys.join(" "))
}

fn object_key(text: &str) -> ObjectKey {
    let (number, generation) = text.split_once('.').expect("number.generation");
    ObjectKey {
        number: number.parse::<i64>().expect("a number") as u64,
        generation: generation.parse::<i32>().expect("a generation") as u32,
    }
}

/// The PDF parser's `HashMap<Long, …>` and `HashMap<COSObjectKey, …>`
/// scenarios the image printed (`pdf-parser.pack.zip`, `hashmap.txt`).
#[test]
fn pdf_parser_maps_match_the_recorded_scenarios() {
    let files = crate::tika::test_fixtures::files("pdf-parser");
    let text = std::str::from_utf8(&files["hashmap.txt"]).expect("UTF-8");
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len() % 2, 0, "scenario and order lines alternate");
    for (index, pair) in lines.chunks(2).enumerate() {
        let actual = match &pair[0][..1] {
            "L" => pdf_scenario_order(
                pair[0],
                |text| text.parse::<i64>().expect("a long"),
                i64::to_string,
            ),
            "K" => pdf_scenario_order(pair[0], object_key, |key| {
                format!("{}.{}", key.number as i64, key.generation as i32)
            }),
            other => panic!("unknown scenario kind {other}"),
        };
        assert_eq!(actual.trim_end(), pair[1].trim_end(), "scenario {index}");
    }
}

const CONCURRENT_HAND_PICKED: &str = "wp3-hash-collections/concurrent-set.tsv.gz";
const CONCURRENT_FUZZ: &str = "wp3-hash-collections/concurrent-set-fuzz-seed-20261210.tsv.gz";

/// The Rust side of one `ConcurrentSetProbe` case.
fn concurrent_order(case: &Case) -> Outcome {
    let units = case.input_utf16().expect("an escaped script");
    let parts = split_units(&units, b';');
    let keys: Vec<String> = if parts[0].is_empty() {
        Vec::new()
    } else {
        split_units(parts[0], b' ')
            .into_iter()
            .map(crate::java_name::name_of_units)
            .collect()
    };
    let numbers: HashMap<&str, usize> = keys
        .iter()
        .enumerate()
        .map(|(number, key)| (key.as_str(), number))
        .collect();
    let mut set = ConcurrentHashSet::new();
    let mut side: Vec<&str> = Vec::new();
    let mut prints: Vec<String> = Vec::new();
    for operation in ascii(parts[1]).split(' ') {
        let key_at = |text: &str| keys[text.parse::<usize>().expect("a key number")].as_str();
        if let Some(number) = operation.strip_prefix("s+") {
            side.push(key_at(number));
        } else if let Some(number) = operation.strip_prefix('+') {
            set.add(key_at(number));
        } else if let Some(number) = operation.strip_prefix('-') {
            set.remove(key_at(number));
        } else {
            match operation {
                "a" => {
                    for key in side.drain(..) {
                        set.add(key);
                    }
                }
                "n" => set = ConcurrentHashSet::new(),
                "=" => prints.push(
                    set.iter()
                        .map(|key| numbers[key].to_string())
                        .collect::<Vec<_>>()
                        .join(","),
                ),
                other => panic!("unknown operation {other}"),
            }
        }
    }
    Outcome::returned(&prints.join("|"))
}

#[test]
fn concurrent_set_hand_picked_scripts_match_the_image() {
    clean_room::load(CONCURRENT_HAND_PICKED)
        .compare(concurrent_order)
        .assert_conforms();
}

#[test]
fn concurrent_set_seeded_random_scripts_match_the_image() {
    clean_room::load(CONCURRENT_FUZZ)
        .compare(concurrent_order)
        .assert_conforms();
}

/// Cases of the full local corpus a model once got wrong.
#[test]
fn concurrent_set_regressions_match_the_image() {
    clean_room::load("wp3-hash-collections/concurrent-set-regressions.tsv.gz")
        .compare(concurrent_order)
        .assert_conforms();
}

/// The `dirListing` corpora recorded before the clean-room rewrite: one
/// add/remove history per file, printed at every `=`.
#[test]
fn concurrent_set_matches_the_recorded_listing_corpora() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/java-concurrent-hash-set");
    for corpus in ["lucene", "growing", "colliding"] {
        let operations = std::fs::read_to_string(root.join(format!("{corpus}.ops"))).expect("ops");
        let orders =
            std::fs::read_to_string(root.join(format!("{corpus}.orders"))).expect("orders");
        let mut expected = orders.lines();
        let mut set = ConcurrentHashSet::new();
        for (line, operation) in operations.lines().enumerate() {
            if let Some(name) = operation.strip_prefix('+') {
                set.add(name);
            } else if let Some(name) = operation.strip_prefix('-') {
                set.remove(name);
            } else if operation == "=" {
                let actual = set.iter().collect::<Vec<_>>().join(",");
                assert_eq!(
                    Some(actual.as_str()),
                    expected.next(),
                    "{corpus}.ops line {}",
                    line + 1
                );
            }
        }
        assert_eq!(expected.next(), None, "{corpus}: every order checked");
    }
}
