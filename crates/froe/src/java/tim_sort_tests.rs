//! The `TimSort` port against every comparator call the image's
//! `Collections.sort` made (`TimSortProbe.java`, see the module header).
//!
//! Written clean-room; no JDK or prior-port source consulted.

use std::cmp::Ordering;
use std::convert::Infallible;

use super::{CONTRACT_VIOLATION, SortError, sort};
use crate::clean_room::{self, Case, Outcome};

const CORPUS: &str = "q13-tim-sort/tim-sort-seed-20261212.tsv.gz";

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0100_0000_01b3;

/// `h ^= v; h *= prime` over a Java `int` (sign-extended, as the probe's
/// `long ^ int` does).
fn fnv(hash: u64, value: usize) -> u64 {
    (hash ^ value as u64).wrapping_mul(FNV_PRIME)
}

/// The probe's tournament answer for positions `first` and `second`.
fn tournament(first: usize, second: usize) -> Ordering {
    if first == second {
        return Ordering::Equal;
    }
    let (low, high) = (first.min(second) as u64, first.max(second) as u64);
    let mixed = ((low * 2_654_435_761 + high * 2_246_822_519) >> 13) % 3;
    let order = match mixed {
        0 => Ordering::Less,
        1 => Ordering::Equal,
        _ => Ordering::Greater,
    };
    if first < second {
        order
    } else {
        order.reverse()
    }
}

/// Sorts the case's positions as the probe did and renders its result.
fn replay(case: &Case) -> Outcome {
    let input = case.input_text().expect("an ASCII input");
    let (length, keys): (usize, Option<Vec<i64>>) =
        if let Some(count) = input.strip_prefix("tournament:") {
            (count.parse().expect("a size"), None)
        } else {
            let list = input.strip_prefix("key:").expect("a key list");
            let keys: Vec<i64> = if list.is_empty() {
                Vec::new()
            } else {
                list.split(',')
                    .map(|key| key.parse().expect("a key"))
                    .collect()
            };
            (keys.len(), Some(keys))
        };
    let mut positions: Vec<usize> = (0..length).collect();
    let mut calls: Vec<(usize, usize)> = Vec::new();
    let result = sort(&mut positions, |&a, &b| {
        calls.push((a, b));
        Ok::<_, Infallible>(match &keys {
            Some(keys) => keys[a].cmp(&keys[b]),
            None => tournament(a, b),
        })
    });
    let hash = calls
        .iter()
        .fold(FNV_OFFSET, |hash, &(a, b)| fnv(fnv(hash, a), b));
    let outcome = match result {
        Ok(()) => format!(
            "sorted:{:016x}",
            positions.iter().fold(FNV_OFFSET, |hash, &p| fnv(hash, p))
        ),
        Err(SortError::ContractViolation) => {
            format!("threw:java.lang.IllegalArgumentException:{CONTRACT_VIOLATION}")
        }
        Err(SortError::Compare(never)) => match never {},
    };
    let mut text = format!("count={};hash={hash:016x};outcome={outcome}", calls.len());
    if length <= 40 {
        let log: Vec<String> = calls.iter().map(|(a, b)| format!("{a}.{b}")).collect();
        text.push_str(";log=");
        text.push_str(&log.join(","));
        if result.is_ok() {
            let order: Vec<String> = positions.iter().map(ToString::to_string).collect();
            text.push_str(";order=");
            text.push_str(&order.join(","));
        }
    }
    Outcome::returned(&text)
}

/// Every sort of the corpus: the same calls, in the same order, with the
/// same arguments first, and the same order or the same exception.
#[test]
fn comparator_calls_match_the_image() {
    clean_room::load(CORPUS).compare(replay).assert_conforms();
}

/// The corpus reaches every part of the algorithm the header names: the
/// broken-contract report, and sorts long enough to merge and gallop.
#[test]
fn corpus_covers_merges_and_the_broken_contract() {
    let file = clean_room::load(CORPUS);
    let threw = file
        .cases
        .iter()
        .filter(|case| {
            matches!(&case.expected, Outcome::Returned { result } if result.contains("outcome=threw:"))
        })
        .count();
    assert!(threw > 0, "no sort reported a broken contract");
    assert!(
        file.cases
            .iter()
            .any(|case| case.identifier == "blocks/2000/1")
    );
}

/// The first failing comparison ends the sort: no further call is made.
#[test]
fn a_failing_comparison_stops_the_sort() {
    let mut items: Vec<u32> = (0..100).rev().collect();
    let mut calls = 0;
    let result = sort(&mut items, |a, b| {
        calls += 1;
        if calls == 50 {
            Err("boom")
        } else {
            Ok(a.cmp(b))
        }
    });
    assert_eq!(result, Err(SortError::Compare("boom")));
    assert_eq!(calls, 50);
}

/// Equal elements keep their order (stability) across merges.
#[test]
fn equal_elements_keep_their_order() {
    let mut items: Vec<(u32, usize)> = (0..1000).map(|i| ((i * 7919 % 13) as u32, i)).collect();
    sort(&mut items, |a, b| Ok::<_, Infallible>(a.0.cmp(&b.0))).expect("sorted");
    assert!(items.windows(2).all(|pair| pair[0] <= pair[1]));
}
