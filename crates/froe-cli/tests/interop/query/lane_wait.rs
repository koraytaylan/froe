//! Waiting for Oak's `async` lane to index a fixture (QE §14), and keeping
//! it from indexing anything else while Oak answers.

use super::fixtures::Batch;
use super::*;

/// The lane QE §14 waits for.
pub(crate) const LANE: &str = "async";

/// How long one lane cycle may take on a loaded host.
const LANE_WAIT: Duration = Duration::from_secs(900);

fn lane_reference(port: u16) -> String {
    let mut lanes = lucene_reindex_lanes::reference_checkpoints(port);
    lanes
        .remove(LANE)
        .unwrap_or_else(|| panic!("no {LANE:?} lane among {lanes:?}"))
}

fn await_reference_change(port: u16, from: &str) -> String {
    let deadline = Instant::now() + LANE_WAIT;
    loop {
        let now = lane_reference(port);
        if now != from {
            return now;
        }
        assert!(
            Instant::now() < deadline,
            "the {LANE} lane stayed at {from} for {LANE_WAIT:?}"
        );
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// Waits until the `async` lane has indexed every commit made before the
/// call (QE §14), then pauses every lane until Sling stops or the next
/// wait.
///
/// Oak skips a cycle with no visible change
/// (`AsyncIndexUpdate.noVisibleChanges`), and a re-run builds nothing, so
/// each wait follows a visible write. The first cycle to complete may have
/// taken its checkpoint before the fixture's commit; the second began after
/// the first completed, so after the commit.
///
/// That second cycle may have begun before the second nudge, which a later
/// cycle would then index while Oak answers, adding a document to
/// `/oak:index/lucene` and so changing `maxDoc` (and scores) between Oak's
/// answer and the store froe reads (observed in the languages phase: #20
/// scored with `maxDocs` 8279 in Oak, 8280 in the copy). Paused, no cycle
/// runs, so the store Oak answers from is the store copied. A lane an
/// earlier wait paused on the same Sling is resumed first.
pub(crate) fn wait_for_the_async_lane(port: u16) {
    lucene_reindex_lanes::resume_lanes(port);
    let mut reference = lane_reference(port);
    for _ in 0..2 {
        Batch::default()
            .add(&format!("~{QUERY_RESOURCE}; froeNudge={reference}"))
            .apply(port);
        reference = await_reference_change(port, &reference);
    }
    eprintln!("  the {LANE} lane moved past the fixture to {reference}");
    let paused = lucene_reindex_lanes::pause_lanes(port);
    eprintln!("  lanes paused at {paused:?}");
}
