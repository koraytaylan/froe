//! The order Oak stores `dirListing` in.
//!
//! `OakDirectory` keeps its file names in `SetUtils.newConcurrentHashSet()`
//! — a JDK 21 `ConcurrentHashMap` key set — and `close` stores that set's
//! iteration order, and only when the set differs from the one it opened
//! with. The order is therefore a function of the set's history, which
//! [`ConcurrentHashSet`] replays:
//!
//! * the set opens with `addAll` of the stored listing, in its order (or of
//!   the directory's child names when there is none);
//! * a directory opened fresh — an import's `OakDirectory`, a reindex's,
//!   whose hidden children `IndexUpdate` removed — starts empty;
//! * `BufferedOakDirectory.close` copies each file of its buffer into that
//!   set in the *buffer's* iteration order — a second, fresh concurrent
//!   set the copy-on-write directory's copier filled in Lucene's close
//!   order — and then deletes the files it marked;
//! * a set equal to the one it opened with is not stored: the listing
//!   keeps its old order.
//!
//! The buffer's history depends on one thing Oak leaves to thread
//! scheduling: the copier uploads a file Lucene deletes before the commit
//! (a compound segment's per-format files) into the buffer only if it
//! reaches the file before Lucene deletes it, and twelve live names
//! double the buffer's table, which reorders it. froe writes the
//! interleaving in which the copier reaches each such file after Lucene
//! deleted it — the schedule its data store writes follow too (the
//! [`lucene_data_store`](crate::writer::index::lucene_data_store) module's
//! "copier's schedule"; the pinned image's own copier uploads exactly
//! the kept files that way) — so [`buffered_order`] replays a buffer
//! that only ever held the commit's files.

use std::collections::BTreeSet;

use crate::java_hash::concurrent_set::ConcurrentHashSet;

/// The names a fresh set holds after `added`, in its iteration order: an
/// `OakDirectory` whose files were each created once, in that order.
pub(crate) fn fresh_order<'name>(added: impl IntoIterator<Item = &'name str>) -> Vec<String> {
    let mut set = ConcurrentHashSet::new();
    for name in added {
        set.add(name);
    }
    set.iter().map(str::to_owned).collect()
}

/// The buffer `BufferedOakDirectory.close` copies from, in its iteration
/// order: the files of the commit, uploaded in Lucene's close order.
pub(crate) fn buffered_order(close_order: &[String]) -> Vec<String> {
    fresh_order(close_order.iter().map(String::as_str))
}

/// The listing an `OakDirectory` that opened on `previous` stores after
/// the buffer's files (`buffered`, in the buffer's iteration order) were
/// copied into it and `removed` deleted.
///
/// `previous` is the stored listing, or the child names when there is none;
/// an empty one is a fresh directory. When the set ends where it started,
/// `OakDirectory.close` writes nothing and `previous` stays as it was.
pub(crate) fn updated_order(
    previous: &[String],
    buffered: &[String],
    removed: &BTreeSet<String>,
) -> Vec<String> {
    let mut set = ConcurrentHashSet::new();
    for name in previous {
        set.add(name);
    }
    for name in buffered {
        set.add(name);
    }
    for name in removed {
        set.remove(name);
    }
    let at_start: BTreeSet<&str> = previous.iter().map(String::as_str).collect();
    let at_end: BTreeSet<&str> = set.iter().collect();
    if at_start == at_end {
        return previous.to_vec();
    }
    set.iter().map(str::to_owned).collect()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::{buffered_order, fresh_order, updated_order};

    fn names(listing: &[&str]) -> Vec<String> {
        listing.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn a_fresh_directory_lists_its_files_in_hash_order() {
        // oak-lucene 1.90.0's own OakDirectory, in the pinned image
        // (`SugProbe`, sugout/s1/5): a reindex's directory, its five files
        // in a 16-bin table; `_0.cfe` and `_0.si` share bin 2 and keep
        // their creation order.
        assert_eq!(
            fresh_order(["_0.cfs", "_0.cfe", "_0.si", "segments_1", "segments.gen"]),
            names(&["_0.cfe", "_0.si", "_0.cfs", "segments_1", "segments.gen"])
        );
    }

    #[test]
    fn an_unchanged_set_keeps_the_stored_order() {
        // Not the set's own order: `close` stores nothing.
        let previous = names(&["segments.gen", "_0.si", "_0.cfs", "segments_1", "_0.cfe"]);
        let buffered = buffered_order(&names(&["segments.gen"]));
        assert_eq!(
            updated_order(&previous, &buffered, &BTreeSet::new()),
            previous
        );
    }

    #[test]
    fn new_files_join_the_reopened_set_and_deleted_ones_leave_it() {
        let previous = names(&["_0.cfe", "_0.si", "_0.cfs", "segments_1", "segments.gen"]);
        let buffered = buffered_order(&names(&[
            "_1.cfs",
            "_1.cfe",
            "_1.si",
            "segments_2",
            "segments.gen",
        ]));
        let removed: BTreeSet<String> = ["segments_1".to_owned()].into();
        let listing = updated_order(&previous, &buffered, &removed);
        // Nine names stay under the 16-bin table's twelve: no resize, so
        // the order is the hash order with each bin in insertion order.
        assert_eq!(
            listing,
            fresh_order(
                previous
                    .iter()
                    .chain(&buffered)
                    .filter(|name| !removed.contains(*name))
                    .map(String::as_str)
            )
        );
        assert!(!listing.contains(&"segments_1".to_owned()));
        assert_eq!(listing.len(), 8);
    }
}
