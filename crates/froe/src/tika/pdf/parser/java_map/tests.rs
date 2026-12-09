//! The map against JDK 21's `HashMap` over the recorded operation
//! sequences in `tests/fixtures/tika/pdf-parser/hashmap.txt` (made by
//! `GenPdfParser.java hashmap`; packed in `pdf-parser.pack.zip`).

use super::{JavaHashMap, JavaKey};
use crate::tika::pdf::cos::ObjectKey;

/// A key as the fixture writes it.
trait FixtureKey: JavaKey + std::fmt::Debug {
    /// Parses `text`.
    fn read(text: &str) -> Self;
}

impl FixtureKey for i64 {
    fn read(text: &str) -> Self {
        text.parse().unwrap()
    }
}

impl FixtureKey for ObjectKey {
    fn read(text: &str) -> Self {
        let (number, generation) = text.split_once('.').unwrap();
        ObjectKey {
            number: number.parse::<i64>().unwrap() as u64,
            generation: generation.parse::<i32>().unwrap() as u32,
        }
    }
}

/// Runs one scenario's operations, then compares the iteration order.
fn run<K: FixtureKey>(operations: &str, expected: &str) -> bool {
    let mut map: JavaHashMap<K, i64> = JavaHashMap::new();
    let mut source: JavaHashMap<K, i64> = JavaHashMap::new();
    let mut counter = 0;
    for operation in operations.split_whitespace() {
        counter += 1;
        let (code, rest) = operation.split_at(1);
        match code {
            "p" => {
                map.put(K::read(rest), counter);
            }
            "r" => {
                map.remove(&K::read(rest));
            }
            "s" => {
                source.put(K::read(rest), counter);
            }
            "c" => map.clear(),
            "a" => {
                map.put_all(&source);
                source = JavaHashMap::new();
            }
            "n" => map = JavaHashMap::new(),
            _ => panic!("unknown operation {operation}"),
        }
    }
    let actual: Vec<K> = map.keys();
    let wanted: Vec<K> = expected.split_whitespace().map(K::read).collect();
    actual == wanted
}

#[test]
fn iterates_as_the_jdk() {
    let text = crate::tika::test_fixtures::text("pdf-parser", "hashmap.txt");
    let mut lines = text.lines();
    let mut failures = Vec::new();
    let mut count = 0;
    while let (Some(operations), Some(expected)) = (lines.next(), lines.next()) {
        let (kind, operations) = operations.split_at(1);
        let expected = expected.strip_prefix('=').unwrap();
        let matched = match kind {
            "L" => run::<i64>(operations, expected),
            _ => run::<ObjectKey>(operations, expected),
        };
        if !matched {
            failures.push(count);
        }
        count += 1;
    }
    assert!(count > 0);
    assert!(
        failures.is_empty(),
        "scenarios differing from the JDK: {failures:?}"
    );
}
