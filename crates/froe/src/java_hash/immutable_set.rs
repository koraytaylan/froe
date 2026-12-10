//! `Set.of` and `Set.copyOf` (spec §6): the order of the image JDK's
//! immutable sets, for the JVM whose per-launch salt is 0.
//!
//! A real JVM draws the salt from the clock at start-up, so Oak's own
//! output here differs between launches. froe reproduces one order a real
//! JVM produces: start position 0, walking ascending.
//!
//! Spec: docs/clean-room/spec-java-hash-collections.md §6.
//! References: Javadoc of `java.util.Set.of` and `Set.copyOf` ("iteration
//! order is unspecified and is subject to change").
//! Probe corpus: tests/fixtures/clean-room/wp3-hash-collections/
//! (`ImmutableSetProbe.java`).
//! Written clean-room; no JDK or prior-port source consulted.

use super::{JavaHashSet, JavaKey, StoredKey};

/// `Set.of(elements...)` iterated, for distinct `elements`, in the JVM
/// whose start-up value is 0.
#[cfg(test)]
pub(crate) fn set_of<K: StoredKey>(elements: Vec<K>) -> Vec<K> {
    set_of_in_launch(elements, 0)
}

/// `Set.of(elements...)` iterated in the JVM whose start-up value is
/// `salt`: two elements come reversed when it is even; more are laid out
/// in a table of twice their count by `hashCode`, each moving up past
/// taken positions, and the walk starts at the position the salt scales
/// to, ascending for an even salt and descending for an odd one, stepping
/// before each read.
fn set_of_in_launch<K: StoredKey>(mut elements: Vec<K>, salt: u32) -> Vec<K> {
    let ascending = salt.is_multiple_of(2);
    match elements.len() {
        0 | 1 => elements,
        2 => {
            if ascending {
                elements.reverse();
            }
            elements
        }
        count => {
            let positions = 2 * count;
            let mut table: Vec<Option<K>> =
                std::iter::repeat_with(|| None).take(positions).collect();
            for element in elements {
                let hash = i64::from(element.view().hash_code());
                let mut position = hash.rem_euclid(positions as i64) as usize;
                while table[position].is_some() {
                    position = (position + 1) % positions;
                }
                table[position] = Some(element);
            }
            let start = ((u64::from(salt) * positions as u64) >> 32) as usize;
            if ascending {
                table.rotate_left((start + 1) % positions);
            } else {
                table.rotate_left(start % positions);
                table.reverse();
            }
            table.into_iter().flatten().collect()
        }
    }
}

/// `Set.copyOf(set)` iterated: `Set.of` over the elements of
/// `new HashSet<>(set)` in that copy's order.
pub(crate) fn copy_of<K: StoredKey + Clone>(set: &JavaHashSet<K>) -> Vec<K> {
    copy_of_in_launch(set, 0)
}

fn copy_of_in_launch<K: StoredKey + Clone>(set: &JavaHashSet<K>, salt: u32) -> Vec<K> {
    let copy = JavaHashSet::copy_of_collection(set.stored_keys().cloned());
    set_of_in_launch(copy.into_keys().collect(), salt)
}

#[cfg(test)]
mod tests {
    use super::{copy_of_in_launch, set_of, set_of_in_launch};
    use crate::java_hash::JavaHashSet;
    use crate::java_hash::probe_tests::clean_room;

    /// One recorded row: `Set.of` or `Set.copyOf`, its keys, its order.
    struct Row {
        copy: bool,
        keys: Vec<String>,
        order: String,
    }

    fn rows(path: &str) -> Vec<Row> {
        clean_room::load(path)
            .cases
            .iter()
            .map(|case| {
                let input = case.input_text().expect("an escaped input");
                let (kind, keys) = input.split_once(';').expect("kind;keys");
                let clean_room::Outcome::Returned { result } = &case.expected else {
                    panic!("{}: no order", case.identifier)
                };
                Row {
                    copy: kind == "copyOf",
                    keys: keys
                        .split(' ')
                        .filter(|key| !key.is_empty())
                        .map(str::to_owned)
                        .collect(),
                    order: result.clone(),
                }
            })
            .collect()
    }

    fn order_in_launch(row: &Row, salt: u32) -> String {
        let ordered = if row.copy {
            // The probe copies `new HashSet<>(keys)`.
            let set = JavaHashSet::copy_of_collection(row.keys.iter().cloned());
            copy_of_in_launch(&set, salt)
        } else {
            set_of_in_launch(row.keys.clone(), salt)
        };
        ordered
            .iter()
            .map(|key| {
                let number = row.keys.iter().position(|candidate| candidate == key);
                number.expect("a recorded key").to_string()
            })
            .collect::<Vec<_>>()
            .join(",")
    }

    /// Every start-up value at which some table's walk changes, and the
    /// value after it: the model's start positions are constant between
    /// them, so these try both parities of every piece.
    fn candidate_salts(rows: &[Row]) -> Vec<u32> {
        let mut salts = vec![0, 1];
        for row in rows.iter().filter(|row| row.keys.len() >= 3) {
            let positions = 2 * row.keys.len() as u64;
            for position in 0..positions {
                let boundary = (position << 32).div_ceil(positions);
                salts.push(boundary as u32);
                salts.push(boundary.wrapping_add(1) as u32);
            }
        }
        salts.sort_unstable();
        salts.dedup();
        salts
    }

    /// Each launch's orders, `Set.of` and `Set.copyOf` alike, are the
    /// model's for one start-up value.
    #[test]
    fn one_start_up_value_explains_every_order_of_a_launch() {
        for launch in [
            "wp3-hash-collections/immutable-set-launch-1.tsv.gz",
            "wp3-hash-collections/immutable-set-launch-2.tsv.gz",
        ] {
            assert!(
                explaining_salt(launch).is_some(),
                "{launch}: no start-up value explains every order"
            );
        }
    }

    /// A start-up value under which the model gives every order of the
    /// launch recorded in `path`.
    fn explaining_salt(path: &str) -> Option<u32> {
        let rows = rows(path);
        candidate_salts(&rows).into_iter().find(|salt| {
            rows.iter()
                .all(|row| order_in_launch(row, *salt) == row.order)
        })
    }

    /// The local launch corpus (spec §9.3 asks for 50 or more): every
    /// `*.tsv.gz` in `FROE_WP3_LAUNCH_DIRECTORY`, each explained by one
    /// start-up value, both parities seen.
    #[test]
    #[ignore = "reads uncommitted launches; set FROE_WP3_LAUNCH_DIRECTORY"]
    fn every_local_launch_is_explained_by_one_start_up_value() {
        let directory =
            std::env::var("FROE_WP3_LAUNCH_DIRECTORY").expect("FROE_WP3_LAUNCH_DIRECTORY");
        let mut parities = [0usize; 2];
        for entry in std::fs::read_dir(&directory).expect("read the launch directory") {
            let path = entry.expect("a directory entry").path();
            let path = path.to_str().expect("a UTF-8 path");
            if path.ends_with(".tsv.gz") {
                let salt = explaining_salt(path);
                assert!(salt.is_some(), "{path}: no start-up value explains it");
                parities[salt.unwrap_or_default() as usize % 2] += 1;
            }
        }
        eprintln!(
            "launches explained: {} even, {} odd",
            parities[0], parities[1]
        );
        assert!(
            parities.iter().all(|count| *count > 0),
            "both parities seen"
        );
    }

    fn strings(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn two_elements_iterate_reversed() {
        assert_eq!(set_of(strings(&["a", "b"])), strings(&["b", "a"]));
    }

    #[test]
    fn larger_sets_walk_the_probe_table_from_position_one() {
        assert_eq!(
            set_of(strings(&["a", "b", "c", "f", "`"])),
            strings(&["f", "`", "a", "b", "c"])
        );
    }
}
