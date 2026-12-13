//! The merge policies `LuceneIndexDefinition.createMergePolicy` chooses
//! from, as Lucene 4.7 implements their `findMerges` and
//! `useCompoundFile`.

#![allow(
    clippy::cast_precision_loss,
    reason = "Java's own long-to-double and int-to-float arithmetic, reproduced"
)]

use crate::error::{Error, Result};

/// `TieredMergePolicy`'s defaults.
const TIERED_MAX_MERGE_AT_ONCE: usize = 10;
const TIERED_SEGMENTS_PER_TIER: f64 = 10.0;
const TIERED_MAX_MERGED_SEGMENT_BYTES: i64 = 5 * 1024 * 1024 * 1024;
const TIERED_FLOOR_SEGMENT_BYTES: i64 = 2 * 1024 * 1024;
const TIERED_RECLAIM_DELETES_WEIGHT: f64 = 2.0;

/// `CommitMitigatingTieredMergePolicy`'s own defaults where they differ
/// from `TieredMergePolicy`'s (oak-lucene 1.90.0).
const MITIGATING_RECLAIM_DELETES_WEIGHT: f64 = 1.5;
/// `maxNoOfSegsForMitigation`: below this many segments the policy may
/// skip a merge by the commit rates it measures.
const MITIGATING_MAX_SEGMENTS: usize = 20;

/// `LogMergePolicy`'s defaults.
const LOG_MERGE_FACTOR: usize = 10;
const LOG_LEVEL_SPAN: f64 = 0.75;

/// Every policy's `noCFSRatio` but `NoMergePolicy`'s.
const NO_CFS_RATIO: f64 = 0.1;

/// The definition's `mergePolicy`, resolved as Oak resolves it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum MergePolicyChoice {
    /// `TieredMergePolicy`: absent, `tiered`, `default`, or a name Oak
    /// does not know.
    #[default]
    Tiered,
    /// `NoMergePolicy.COMPOUND_FILES`: `no`.
    No,
    /// `LogByteSizeMergePolicy`: `logbyte`.
    LogByteSize,
    /// `LogDocMergePolicy`: `logdoc`.
    LogDoc,
    /// `CommitMitigatingTieredMergePolicy`: `mitigated`, or the
    /// `oak.lucene.cmmp` system property, which froe cannot see.
    CommitMitigating,
}

impl MergePolicyChoice {
    /// The policy a definition's `mergePolicy` string selects
    /// (`equalsIgnoreCase`, as Oak compares it).
    #[must_use]
    pub fn from_definition(name: Option<&str>) -> Self {
        let Some(name) = name else {
            return Self::Tiered;
        };
        let named = |keyword: &str| {
            crate::index::lucene::analysis::custom::equals_ignore_case(name, keyword)
        };
        // Oak's order: `no`, `mitigated`, `tiered`/`default`, `logbyte`,
        // `logdoc`; anything else is `TieredMergePolicy` too.
        if named("no") {
            Self::No
        } else if named("mitigated") {
            Self::CommitMitigating
        } else if named("logbyte") {
            Self::LogByteSize
        } else if named("logdoc") {
            Self::LogDoc
        } else {
            Self::Tiered
        }
    }
}

/// What a merge policy reads of one segment.
#[derive(Clone, Debug)]
pub(crate) struct PolicySegment {
    /// Its name.
    pub name: String,
    /// `SegmentCommitInfo.sizeInBytes()`, deletions file included.
    pub size_in_bytes: i64,
    /// `maxDoc`.
    pub document_count: i32,
    /// Deleted documents, pending ones included.
    pub deleted_count: i32,
    /// Whether a registered merge holds it (`getMergingSegments()`):
    /// `TieredMergePolicy` leaves it out of the eligible segments and
    /// counts its bytes as merging, `LogMergePolicy` skips every window
    /// holding it.
    pub merging: bool,
}

/// `MergePolicy.size`: the bytes, discounted by the deleted share.
fn byte_size(segment: &PolicySegment) -> i64 {
    if segment.document_count <= 0 {
        return segment.size_in_bytes;
    }
    // `(float) delCount / (float) docCount`, widened.
    let ratio = f64::from(segment.deleted_count as f32 / segment.document_count as f32);
    (segment.size_in_bytes as f64 * (1.0 - ratio)) as i64
}

/// `LogMergePolicy.sizeDocs`.
fn document_size(segment: &PolicySegment) -> i64 {
    i64::from(segment.document_count) - i64::from(segment.deleted_count)
}

/// `findMerges(trigger, infos)`: each merge as the indexes of its segments
/// in `segments`, in the merge's own order.
///
/// `CommitMitigatingTieredMergePolicy` is `TieredMergePolicy`'s selection
/// with `reclaimDeletesWeight` 1.5, preceded by two checks that return no
/// merge: the documents per second since the policy was built (or last
/// asked) above 1 000, and, in the selection loop, the eligible segments'
/// megabytes per second above 5 — each only while the index holds fewer
/// than 20 segments. Both rates divide by the wall-clock time the writer
/// spent, so with 20 segments or more, or when the selection finds no
/// merge anyway, the outcome is the selection's.
///
/// # Errors
///
/// `R-merge-mitigated`: `CommitMitigatingTieredMergePolicy` below 20
/// segments when its selection finds a merge, which the rates measured on
/// the consumer JVM's wall clock decide to run or to skip.
pub(crate) fn find_merges(
    policy: MergePolicyChoice,
    segments: &[PolicySegment],
) -> Result<Vec<Vec<usize>>> {
    match policy {
        MergePolicyChoice::Tiered => Ok(tiered(segments, TIERED_RECLAIM_DELETES_WEIGHT)),
        MergePolicyChoice::No => Ok(Vec::new()),
        MergePolicyChoice::LogByteSize => Ok(log(segments, byte_size, 1.6, 2048.0, true)),
        MergePolicyChoice::LogDoc => Ok(log(segments, document_size, 1000.0, f64::MAX, false)),
        MergePolicyChoice::CommitMitigating => {
            let merges = tiered(segments, MITIGATING_RECLAIM_DELETES_WEIGHT);
            if merges.is_empty() || segments.len() >= MITIGATING_MAX_SEGMENTS {
                return Ok(merges);
            }
            Err(Error::IndexingStopped {
                rule: Some("R-merge-mitigated"),
                exception: None,
                details: format!(
                    "the definition's mergePolicy is \"mitigated\": with {} segments, fewer \
                     than {MITIGATING_MAX_SEGMENTS}, CommitMitigatingTieredMergePolicy runs or \
                     skips the merge it finds by the commit rates it measures on the consumer \
                     JVM's wall clock",
                    segments.len()
                ),
            })
        }
    }
}

/// `useCompoundFile(infos, mergedInfo)`.
#[must_use]
pub(crate) fn use_compound_file(
    policy: MergePolicyChoice,
    segments: &[PolicySegment],
    merged: &PolicySegment,
) -> bool {
    let size: fn(&PolicySegment) -> i64 = match policy {
        MergePolicyChoice::No => return true,
        MergePolicyChoice::LogDoc => document_size,
        _ => byte_size,
    };
    let merged_size = size(merged);
    let total: i64 = segments.iter().map(size).sum();
    merged_size as f64 <= NO_CFS_RATIO * total as f64
}

/// `TieredMergePolicy.floorSize`.
fn floor_size(bytes: i64) -> i64 {
    bytes.max(TIERED_FLOOR_SEGMENT_BYTES)
}

/// `TieredMergePolicy.findMerges`.
fn tiered(segments: &[PolicySegment], reclaim_deletes_weight: f64) -> Vec<Vec<usize>> {
    if segments.is_empty() {
        return Vec::new();
    }
    let mut sorted: Vec<usize> = (0..segments.len()).collect();
    sorted.sort_by(|left, right| {
        let (left_size, right_size) = (byte_size(&segments[*left]), byte_size(&segments[*right]));
        right_size
            .cmp(&left_size)
            .then_with(|| segments[*left].name.cmp(&segments[*right].name))
    });
    let mut total_bytes: i64 = 0;
    let mut minimum: i64 = i64::MAX;
    for at in &sorted {
        let bytes = byte_size(&segments[*at]);
        minimum = minimum.min(bytes);
        total_bytes += bytes;
    }
    let half_max = TIERED_MAX_MERGED_SEGMENT_BYTES as f64 / 2.0;
    let mut too_big = 0;
    while too_big < sorted.len() && byte_size(&segments[sorted[too_big]]) as f64 >= half_max {
        total_bytes -= byte_size(&segments[sorted[too_big]]);
        too_big += 1;
    }
    let mut level_size = floor_size(minimum);
    let mut bytes_left = total_bytes;
    let mut allowed = 0.0f64;
    loop {
        let level_count = bytes_left as f64 / level_size as f64;
        if level_count < TIERED_SEGMENTS_PER_TIER {
            allowed += level_count.ceil();
            break;
        }
        allowed += TIERED_SEGMENTS_PER_TIER;
        bytes_left -= (TIERED_SEGMENTS_PER_TIER as i64) * level_size;
        level_size *= TIERED_MAX_MERGE_AT_ONCE as i64;
    }
    let allowed = allowed as i32;

    let mut merges = Vec::new();
    let mut to_be_merged = vec![false; segments.len()];
    loop {
        let eligible: Vec<usize> = sorted[too_big..]
            .iter()
            .copied()
            .filter(|at| !segments[*at].merging && !to_be_merged[*at])
            .collect();
        // `mergingBytes`: `sizeInBytes()` of the merging segments.
        let merging_bytes: i64 = sorted[too_big..]
            .iter()
            .filter(|at| segments[**at].merging)
            .map(|at| segments[*at].size_in_bytes)
            .sum();
        let max_merge_is_running = merging_bytes >= TIERED_MAX_MERGED_SEGMENT_BYTES;
        if eligible.is_empty() || (eligible.len() as i64) < i64::from(allowed) {
            return merges;
        }
        let mut best: Option<(f64, Vec<usize>)> = None;
        let mut start = 0usize;
        while eligible.len() >= TIERED_MAX_MERGE_AT_ONCE
            && start <= eligible.len() - TIERED_MAX_MERGE_AT_ONCE
        {
            let mut after: i64 = 0;
            let mut candidate = Vec::new();
            let mut hit_too_large = false;
            for at in &eligible[start..] {
                if candidate.len() >= TIERED_MAX_MERGE_AT_ONCE {
                    break;
                }
                let bytes = byte_size(&segments[*at]);
                if after + bytes > TIERED_MAX_MERGED_SEGMENT_BYTES {
                    hit_too_large = true;
                    continue;
                }
                candidate.push(*at);
                after += bytes;
            }
            let score = tiered_score(segments, &candidate, hit_too_large, reclaim_deletes_weight);
            // A running max-sized merge keeps another from starting.
            if best
                .as_ref()
                .is_none_or(|(best_score, _)| score < *best_score)
                && (!hit_too_large || !max_merge_is_running)
            {
                best = Some((score, candidate));
            }
            start += 1;
        }
        match best {
            Some((_, merge)) => {
                for at in &merge {
                    to_be_merged[*at] = true;
                }
                merges.push(merge);
            }
            None => return merges,
        }
    }
}

/// `TieredMergePolicy.score`.
fn tiered_score(
    segments: &[PolicySegment],
    candidate: &[usize],
    hit_too_large: bool,
    reclaim_deletes_weight: f64,
) -> f64 {
    let mut before: i64 = 0;
    let mut after: i64 = 0;
    let mut after_floored: i64 = 0;
    for at in candidate {
        let bytes = byte_size(&segments[*at]);
        after += bytes;
        after_floored += floor_size(bytes);
        before += segments[*at].size_in_bytes;
    }
    let skew = if hit_too_large {
        1.0 / TIERED_MAX_MERGE_AT_ONCE as f64
    } else {
        floor_size(byte_size(&segments[candidate[0]])) as f64 / after_floored as f64
    };
    let mut score = skew;
    score *= (after as f64).powf(0.05);
    let non_deleted = after as f64 / before as f64;
    score *= non_deleted.powf(reclaim_deletes_weight);
    score
}

/// `LogMergePolicy.findMerges`, with the subclass's `size` and its
/// `minMergeSize`/`maxMergeSize` (megabytes for the byte policy, documents
/// for the document one).
fn log(
    segments: &[PolicySegment],
    size: fn(&PolicySegment) -> i64,
    minimum: f64,
    maximum: f64,
    in_megabytes: bool,
) -> Vec<Vec<usize>> {
    let (minimum_size, maximum_size) = if in_megabytes {
        (
            (minimum * 1024.0 * 1024.0) as i64,
            (maximum * 1024.0 * 1024.0) as i64,
        )
    } else {
        (minimum as i64, i64::MAX)
    };
    let norm = (LOG_MERGE_FACTOR as f64).ln() as f32;
    let levels: Vec<f32> = segments
        .iter()
        .map(|segment| ((size(segment).max(1) as f64).ln() as f32) / norm)
        .collect();
    let level_floor = if minimum_size <= 0 {
        0.0f32
    } else {
        ((minimum_size as f64).ln() / f64::from(norm)) as f32
    };
    let mut merges = Vec::new();
    let count = levels.len();
    let mut start = 0usize;
    while start < count {
        let mut max_level = levels[start];
        for level in &levels[start + 1..] {
            if *level > max_level {
                max_level = *level;
            }
        }
        let level_bottom = if max_level <= level_floor {
            -1.0f32
        } else {
            let bottom = (f64::from(max_level) - LOG_LEVEL_SPAN) as f32;
            if bottom < level_floor && max_level >= level_floor {
                level_floor
            } else {
                bottom
            }
        };
        let mut upto = count as isize - 1;
        while upto >= start as isize {
            if levels[upto as usize] >= level_bottom {
                break;
            }
            upto -= 1;
        }
        let mut end = start + LOG_MERGE_FACTOR;
        while end as isize <= 1 + upto {
            let too_large = (start..end).any(|at| {
                size(&segments[at]) >= maximum_size
                    || document_size(&segments[at]) >= i64::from(i32::MAX)
            });
            let any_merging = (start..end).any(|at| segments[at].merging);
            if !any_merging && !too_large {
                merges.push((start..end).collect());
            }
            start = end;
            end = start + LOG_MERGE_FACTOR;
        }
        start = usize::try_from(1 + upto).unwrap_or(count);
    }
    merges
}

#[cfg(test)]
mod tests {
    use super::{MergePolicyChoice, PolicySegment, find_merges, use_compound_file};

    fn segment(name: &str, size: i64, documents: i32, deleted: i32) -> PolicySegment {
        PolicySegment {
            merging: false,
            name: name.to_owned(),
            size_in_bytes: size,
            document_count: documents,
            deleted_count: deleted,
        }
    }

    /// The pinned image's `merge` probe, close 12: ten small segments
    /// merge into one, and nine never do.
    #[test]
    fn ten_small_segments_merge_whole_and_nine_wait() {
        let mut segments = vec![segment("_0", 1117, 1, 0), segment("_3", 1165, 2, 0)];
        for name in ["_4", "_5", "_6", "_7", "_8", "_9"] {
            segments.push(segment(name, 1117, 1, 0));
        }
        segments.push(segment("_a", 1122, 1, 0));
        let merges = find_merges(MergePolicyChoice::Tiered, &segments).expect("tiered");
        assert_eq!(merges, Vec::<Vec<usize>>::new());
        segments.push(segment("_b", 1122, 1, 0));
        let merges = find_merges(MergePolicyChoice::Tiered, &segments).expect("tiered");
        assert_eq!(merges.len(), 1);
        let mut names: Vec<&str> = merges[0]
            .iter()
            .map(|at| segments[*at].name.as_str())
            .collect();
        names.sort_unstable();
        assert_eq!(
            names,
            ["_0", "_3", "_4", "_5", "_6", "_7", "_8", "_9", "_a", "_b"]
        );
    }

    /// `mitigated`: the pinned image ran one script twice
    /// (`tests/fixtures/lucene-incremental/mitigated`, 200 documents a
    /// commit), and its tenth close merged when each commit slept three
    /// seconds and did not when it ran at once: the commit rate read on the
    /// wall clock decided. froe follows the selection when it finds nothing
    /// or the index holds 20 segments, and refuses the merge it would find
    /// below that.
    #[test]
    fn the_mitigated_policy_refuses_only_the_merges_the_clock_decides() {
        let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/lucene-incremental/mitigated");
        let fast = std::fs::read_to_string(fixtures.join("fast/STATE-10.txt")).expect("fast");
        let slow = std::fs::read_to_string(fixtures.join("slow/STATE-10.txt")).expect("slow");
        assert!(!fast.contains("source=merge") && slow.contains("source=merge"));

        let nine: Vec<PolicySegment> = (0..9)
            .map(|at| segment(&format!("_{at}"), 5932, 200, 0))
            .collect();
        let merges = find_merges(MergePolicyChoice::CommitMitigating, &nine).expect("no merge");
        assert_eq!(merges, Vec::<Vec<usize>>::new());
        let mut ten = nine.clone();
        ten.push(segment("_9", 5932, 200, 0));
        let refused =
            find_merges(MergePolicyChoice::CommitMitigating, &ten).expect_err("the clock decides");
        assert!(format!("{refused:?}").contains("R-merge-mitigated"));
        // Twenty segments: no rate is consulted, and the selection is
        // `TieredMergePolicy`'s but for `reclaimDeletesWeight`.
        let twenty: Vec<PolicySegment> = (0..20)
            .map(|at| segment(&format!("_{at}"), 5932, 200, 0))
            .collect();
        assert_eq!(
            find_merges(MergePolicyChoice::CommitMitigating, &twenty).expect("selection"),
            find_merges(MergePolicyChoice::Tiered, &twenty).expect("tiered")
        );
    }

    #[test]
    fn a_merge_under_a_tenth_of_the_index_is_compound() {
        let segments = vec![segment("_0", 10_000, 10, 0), segment("_1", 500, 1, 0)];
        assert!(use_compound_file(
            MergePolicyChoice::Tiered,
            &segments,
            &segment("_2", 1000, 1, 0)
        ));
        assert!(!use_compound_file(
            MergePolicyChoice::Tiered,
            &segments,
            &segment("_2", 1100, 1, 0)
        ));
        assert!(use_compound_file(
            MergePolicyChoice::No,
            &segments,
            &segment("_2", 1100, 1, 0)
        ));
    }

    #[test]
    fn oak_reads_the_policy_name_case_blind() {
        assert_eq!(
            MergePolicyChoice::from_definition(Some("LogDoc")),
            MergePolicyChoice::LogDoc
        );
        assert_eq!(
            MergePolicyChoice::from_definition(Some("NO")),
            MergePolicyChoice::No
        );
        assert_eq!(
            MergePolicyChoice::from_definition(Some("whatever")),
            MergePolicyChoice::Tiered
        );
        assert_eq!(
            MergePolicyChoice::from_definition(None),
            MergePolicyChoice::Tiered
        );
    }

    #[test]
    fn the_policy_name_is_compared_as_java_equals_ignore_case_does() {
        // `String.equalsIgnoreCase` per UTF-16 unit: equal, equal upper,
        // or equal lower of the upper (JDK 21 in the pinned image:
        // `"mıtigated".equalsIgnoreCase("mitigated")` and the others are
        // true, `"mi̇tigated"` — two units more — is false).
        for (name, choice) in [
            ("m\u{131}tigated", MergePolicyChoice::CommitMitigating),
            ("m\u{130}TIGATED", MergePolicyChoice::CommitMitigating),
            ("LogDOC", MergePolicyChoice::LogDoc),
            ("LOGBYTE", MergePolicyChoice::LogByteSize),
            ("mi\u{307}tigated", MergePolicyChoice::Tiered),
            ("n\u{2134}", MergePolicyChoice::Tiered),
        ] {
            assert_eq!(
                MergePolicyChoice::from_definition(Some(name)),
                choice,
                "{name}"
            );
        }
    }

    #[test]
    fn the_log_policies_merge_ten_at_a_level() {
        let segments: Vec<PolicySegment> = (0..10)
            .map(|at| segment(&format!("_{at}"), 1000, 1, 0))
            .collect();
        let merges = find_merges(MergePolicyChoice::LogDoc, &segments).expect("logdoc");
        assert_eq!(merges, vec![(0..10).collect::<Vec<_>>()]);
        let merges = find_merges(MergePolicyChoice::LogByteSize, &segments[..9]).expect("logbyte");
        assert_eq!(merges, Vec::<Vec<usize>>::new());
    }

    #[test]
    fn merging_segments_are_left_out_as_lucene_leaves_them() {
        // `updatePendingMerges(MERGE_FINISHED)` with a merge still queued:
        // Lucene 4.7.2's `TieredMergePolicy` drops its segments from the
        // eligible ones, `LogMergePolicy` skips every window holding one.
        let mut segments: Vec<PolicySegment> = (0..20)
            .map(|at| segment(&format!("_{at}"), 1000, 1, 0))
            .collect();
        for segment in &mut segments[..10] {
            segment.merging = true;
        }
        let tiered = find_merges(MergePolicyChoice::Tiered, &segments).expect("tiered");
        assert_eq!(tiered.len(), 1);
        assert!(tiered[0].iter().all(|at| *at >= 10));
        let log = find_merges(MergePolicyChoice::LogDoc, &segments).expect("logdoc");
        assert_eq!(log, vec![(10..20).collect::<Vec<_>>()]);
        segments[15].merging = true;
        assert_eq!(
            find_merges(MergePolicyChoice::Tiered, &segments).expect("tiered"),
            Vec::<Vec<usize>>::new()
        );
        assert_eq!(
            find_merges(MergePolicyChoice::LogDoc, &segments).expect("logdoc"),
            Vec::<Vec<usize>>::new()
        );
    }
}
