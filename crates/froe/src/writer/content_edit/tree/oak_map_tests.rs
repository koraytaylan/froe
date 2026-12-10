use super::{Children, Entry, Record};
use crate::hashing::map_entry_hash;
use crate::java_name::{name_of_units, stored_form};

/// The Java string `\uDE00abc`: the low surrogate of U+1F600, then `abc`.
fn cut() -> String {
    name_of_units(&[0xDE00, u16::from(b'a'), u16::from(b'b'), u16::from(b'c')])
}

fn leaf(names: &[&str]) -> Children {
    let mut entries: Vec<Entry> = names
        .iter()
        .map(|name| Entry {
            name: (*name).to_owned(),
            hash: map_entry_hash(name),
            child: (*name).to_owned(),
            record: None,
        })
        .collect();
    entries.sort_by_key(|entry| entry.hash);
    Children::Map(Record::Leaf { level: 0, entries })
}

fn owned(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

#[test]
fn an_added_java_string_keeps_its_hash_under_its_decoded_key() {
    let cut = cut();
    let before = leaf(&["a", "b"]);
    let after = before.write(
        std::slice::from_ref(&cut),
        &[owned(&["a", "b"]), vec![cut.clone()]].concat(),
    );
    let entry = after
        .entries()
        .into_iter()
        .find(|e| e.child == cut)
        .unwrap();
    assert_eq!(entry.name, "?abc");
    assert_eq!(entry.hash, map_entry_hash(&cut));
    assert_ne!(entry.hash, map_entry_hash("?abc"));
    assert!(!after.is_found(&entry));
    assert!(after.find(&cut).is_none());
}

#[test]
fn a_later_leaf_rebuild_hashes_the_entry_from_its_decoded_key() {
    let cut = cut();
    let present = [owned(&["a", "b"]), vec![cut.clone()]].concat();
    let flushed = leaf(&["a", "b"]).write(std::slice::from_ref(&cut), &present);
    // One changed child the map holds: a diff record, the entry stays.
    let diff = flushed.write(&owned(&["a"]), &present);
    assert!(matches!(diff, Children::Map(Record::Diff { .. })));
    let stale = diff.entries().into_iter().find(|e| e.child == cut).unwrap();
    assert!(!diff.is_found(&stale));
    // An added child rebuilds the leaf (the diff's key joining the
    // changes): the entry is then found by `?abc`.
    let present = [present, owned(&["x"])].concat();
    let rebuilt = diff.write(&owned(&["x"]), &present);
    let entry = rebuilt
        .entries()
        .into_iter()
        .find(|e| e.child == cut)
        .unwrap();
    assert_eq!(entry.hash, map_entry_hash("?abc"));
    assert!(rebuilt.is_found(&entry));
}

#[test]
fn a_single_child_is_stored_in_the_template_and_found_by_its_stored_form() {
    let cut = cut();
    let after =
        Children::Template(None).write(std::slice::from_ref(&cut), std::slice::from_ref(&cut));
    let entry = after.entries().pop().unwrap();
    assert_eq!(entry.name, stored_form(&cut));
    assert!(after.is_found(&entry));
}

#[test]
fn a_rebuilt_leaf_keeps_one_entry_per_decoded_key() {
    let cut = cut();
    let present = [owned(&["a", "b"]), vec![cut.clone()]].concat();
    let flushed = leaf(&["a", "b"]).write(std::slice::from_ref(&cut), &present);
    // `VersionEditor` adds an empty `?abc`: it replaces the entry.
    let present = [present, owned(&["?abc"])].concat();
    let after = flushed.write(&owned(&["?abc"]), &present);
    let children: Vec<String> = after.entries().into_iter().map(|e| e.child).collect();
    assert_eq!(children.len(), 3);
    assert!(children.contains(&"?abc".to_owned()));
    assert!(!children.contains(&cut));
}

#[test]
fn a_diff_over_namesakes_replaces_only_the_entry_its_key_finds() {
    // `writeMap` writes a diff with the key record of the entry
    // `getEntry` found, and `getEntries` replaces only the entry holding
    // that key record: the other namesake stays (JspRun TIEH, the state
    // after `VersionHook`: a diff over a leaf of two `?abc`, the found one
    // holding the mirrored node, the cut folder unchanged).
    let segment = crate::segment::parsed_segment::tests::data_segment_identifier(7);
    let record = |number| crate::segment::record::RecordIdentifier::new(segment, number);
    let namesake = |child: &str, number| Entry {
        name: "?abc".to_owned(),
        hash: map_entry_hash("?abc"),
        child: child.to_owned(),
        record: Some(record(number)),
    };
    let entries = vec![namesake("?abc", 1), namesake("cut", 2)];
    let before = Children::Map(Record::Leaf { level: 0, entries });
    let present = owned(&["?abc", "cut"]);
    let after = before.write(&owned(&["?abc"]), &present);
    assert!(matches!(after, Children::Map(Record::Diff { .. })));
    let entries = after.entries();
    assert_eq!(entries.len(), 2);
    assert_eq!(
        (entries[0].child.as_str(), entries[0].record),
        ("?abc", None)
    );
    assert_eq!(entries[1], namesake("cut", 2));
}
