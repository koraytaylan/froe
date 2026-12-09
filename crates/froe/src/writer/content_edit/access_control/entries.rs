//! A policy's entries as the manager holds them between reading and
//! writing (`write-access-control.md` §2.4, §4.3): `ACL.addEntry` with its
//! merge, `removeAccessControlEntry` and `orderBefore`, and the
//! principal-based list, which never merges.

use super::privileges::PrivilegeBits;
use super::restrictions::Restrictions;

/// One entry of a node-based list: `ACE`, compared as `ACE.equals` does —
/// principal name, allow, bits and restriction set.
#[derive(Clone, PartialEq, Debug)]
pub(crate) struct Entry {
    pub(crate) principal: String,
    pub(crate) allow: bool,
    pub(crate) bits: PrivilegeBits,
    pub(crate) restrictions: Restrictions,
}

/// One entry of a principal-based policy: `EntryImpl`, compared by its
/// effective path and as an ACE (its principal is the policy's).
#[derive(Clone, PartialEq, Debug)]
pub(crate) struct PrincipalPolicyEntry {
    /// The effective path; `None` at the repository level.
    pub(crate) effective_path: Option<String>,
    pub(crate) bits: PrivilegeBits,
    pub(crate) restrictions: Restrictions,
}

/// Why an entry operation failed: the `AccessControlException`'s message.
pub(crate) type EntryResult<T> = Result<T, String>;

/// `ACL.addEntry` after its argument checks: `false` when an equal entry
/// is present or an existing one already grants or denies the bits,
/// otherwise the merge of §2.4 step 5.
pub(crate) fn add_entry(entries: &mut Vec<Entry>, entry: Entry) -> bool {
    if entries.contains(&entry) {
        return false;
    }
    let matching: Vec<Entry> = entries
        .iter()
        .filter(|existing| {
            existing.principal == entry.principal && existing.restrictions == entry.restrictions
        })
        .cloned()
        .collect();
    let mut append = true;
    for existing in matching {
        if existing.allow == entry.allow {
            if existing.bits.includes(&entry.bits) {
                return false;
            }
            replace(
                entries,
                &existing,
                Entry {
                    bits: existing.bits.union(&entry.bits),
                    ..existing.clone()
                },
            );
            append = false;
        } else {
            let updated = existing.bits.difference(&entry.bits);
            if updated.is_empty() {
                remove_first(entries, &existing);
            } else if !updated.includes(&existing.bits) {
                replace(
                    entries,
                    &existing,
                    Entry {
                        bits: updated,
                        ..existing.clone()
                    },
                );
            }
        }
    }
    if append {
        entries.push(entry);
    }
    true
}

/// `entries.remove(existing); entries.add(index, replacement)` at the
/// first equal entry's index.
fn replace(entries: &mut [Entry], existing: &Entry, replacement: Entry) {
    if let Some(slot) = entries.iter_mut().find(|entry| *entry == existing) {
        *slot = replacement;
    }
}

/// `List.remove(object)`: the first equal element; whether one was.
fn remove_first<T: PartialEq>(entries: &mut Vec<T>, entry: &T) -> bool {
    match entries.iter().position(|existing| existing == entry) {
        Some(position) => {
            entries.remove(position);
            true
        }
        None => false,
    }
}

/// `removeAccessControlEntry`: the first equal entry.
pub(crate) fn remove_entry<T: PartialEq>(entries: &mut Vec<T>, entry: &T) -> EntryResult<()> {
    if remove_first(entries, entry) {
        Ok(())
    } else {
        Err("Cannot remove AccessControlEntry: it is not contained in the policy".to_owned())
    }
}

/// `orderBefore(source, destination)`: no change when they are equal;
/// otherwise the index of `destination` (the last index for `None`) is
/// taken before `source` is removed, and `source` inserted there.
pub(crate) fn order_before<T: PartialEq + Clone>(
    entries: &mut Vec<T>,
    source: &T,
    destination: Option<&T>,
) -> EntryResult<()> {
    if Some(source) == destination {
        return Ok(());
    }
    let index = match destination {
        None => entries.len().checked_sub(1),
        Some(destination) => entries.iter().position(|entry| entry == destination),
    }
    .ok_or_else(|| "'destEntry' not contained in this AccessControlList.".to_owned())?;
    if !remove_first(entries, source) {
        return Err("srcEntry not contained in this AccessControlList".to_owned());
    }
    entries.insert(index.min(entries.len()), source.clone());
    Ok(())
}

/// `PrincipalPolicyImpl.addEntry` after its argument checks: appended
/// unless an equal entry exists.
pub(crate) fn add_principal_entry(
    entries: &mut Vec<PrincipalPolicyEntry>,
    entry: PrincipalPolicyEntry,
) -> bool {
    if entries.contains(&entry) {
        return false;
    }
    entries.push(entry);
    true
}

#[cfg(test)]
mod tests {
    use super::{Entry, add_entry, order_before};
    use crate::writer::content_edit::access_control::privileges::PrivilegeBits;
    use crate::writer::content_edit::access_control::restrictions::Restrictions;

    fn entry(principal: &str, allow: bool, bits: i64) -> Entry {
        Entry {
            principal: principal.to_owned(),
            allow,
            bits: PrivilegeBits::from_longs(&[bits]),
            restrictions: Restrictions::new(),
        }
    }

    #[test]
    fn a_new_entry_merges_into_an_entry_of_the_same_principal_and_kind() {
        let mut entries = vec![entry("a", true, 3), entry("b", false, 128)];
        assert!(add_entry(&mut entries, entry("a", true, 2048)));
        assert_eq!(entries, [entry("a", true, 2051), entry("b", false, 128)]);
        // Already granted: nothing changes.
        assert!(!add_entry(&mut entries, entry("a", true, 1)));
        assert_eq!(entries, [entry("a", true, 2051), entry("b", false, 128)]);
    }

    #[test]
    fn an_opposite_entry_narrows_or_removes_and_is_appended() {
        let mut entries = vec![entry("a", true, 255)];
        assert!(add_entry(&mut entries, entry("a", false, 252)));
        assert_eq!(entries, [entry("a", true, 3), entry("a", false, 252)]);
        assert!(add_entry(&mut entries, entry("a", false, 3)));
        assert_eq!(entries, [entry("a", false, 255)]);
    }

    #[test]
    fn order_before_takes_the_destination_index_before_removing() {
        let names = |entries: &[Entry]| -> Vec<String> {
            entries
                .iter()
                .map(|entry| entry.principal.clone())
                .collect()
        };
        let mut entries = vec![
            entry("s", true, 1),
            entry("a", true, 1),
            entry("d", true, 1),
        ];
        order_before(
            &mut entries,
            &entry("d", true, 1),
            Some(&entry("s", true, 1)),
        )
        .unwrap();
        assert_eq!(names(&entries), ["d", "s", "a"]);
        order_before(
            &mut entries,
            &entry("d", true, 1),
            Some(&entry("a", true, 1)),
        )
        .unwrap();
        assert_eq!(names(&entries), ["s", "a", "d"]);
        order_before(&mut entries, &entry("s", true, 1), None).unwrap();
        assert_eq!(names(&entries), ["a", "d", "s"]);
        assert!(order_before(&mut entries, &entry("x", true, 1), None).is_err());
    }
}
