//! The `lucene_reindex` phase's control of Oak's async lanes: Oak's rebuild
//! is the last thing its lane does before the store is extracted.
//!
//! Oak's rebuild is not, left alone, the last thing its lane does. The
//! commit that finishes a rebuild clears `reindex` and advances
//! `reindexCount` on the definition node — visible content — so the lane's
//! very next cycle, five seconds later, diffs it and re-adds the
//! definition's own document (and that of any node Sling changed meanwhile)
//! through Oak's index writer as a delete and an add, and rewrites
//! `:status` with that cycle's own `indexedNodes`. An index extracted after
//! it carries deletions and describes the follow-up cycle rather than the
//! rebuild; an index extracted "as soon as the count advances" races it,
//! and lost six runs out of six.
//!
//! `IndexStatsMBean.pause` is Oak's own operation for stopping a lane: it
//! makes every *later* `runWhenPermitted` return at once and does not touch
//! a cycle already running. So the phase flags every definition in one
//! commit, waits — through a probe that reads every `IndexStatsMBean`
//! service — until a lane is running, pauses every lane, and waits for the
//! running cycle to end. If that cycle was the rebuild, nothing runs after
//! it; if it was a cycle that began before the flags, the lanes are resumed
//! and the pause is placed again on the next one.
//!
//! The paused lanes' reference checkpoints are recorded, and the extracted
//! `/:async` must name exactly those: the checkpoint each index describes,
//! which is also the state froe's rebuild reads (a definition whose lane
//! resolves is rebuilt from the lane's checkpoint). Sling keeps writing
//! after the pause — its job consumers unregister on shutdown and rewrite
//! the discovery properties — but those writes are after the checkpoint,
//! outside both rebuilds by construction.

use std::collections::BTreeMap;
use std::process::Command;

use super::*;

/// How long the phase waits for Oak to rebuild once flagged.
const REBUILD_DEADLINE: Duration = Duration::from_secs(600);

/// How often the probe is polled while a cycle is awaited: well inside the
/// lane's five-second period, so a running rebuild is never missed.
const POLL: Duration = Duration::from_millis(200);

/// Where the lane probe's script lives.
const LANE_SCRIPT_FOLDER: &str = "/apps/froe/lane";

/// The resource the lane probe is requested through.
const LANE_RESOURCE: &str = "/content/froe-lane-probe";

/// The probe: one line per `IndexStatsMBean` service, after pausing or
/// resuming every lane when `action` says so.
///
/// The services rather than the platform `MBeanServer`, because Oak
/// registers its management beans as `OSGi` services and their export to
/// `JMX` depends on a whiteboard bundle the image need not carry.
const LANE_PROBE: &str = concat!(
    "<%@page session=\"false\" import=\"org.apache.jackrabbit.oak.api.jmx.IndexStatsMBean\"%>",
    "<%@taglib prefix=\"sling\" uri=\"http://sling.apache.org/taglibs/sling/1.0\"%>",
    "<sling:defineObjects/><%\n",
    "response.setContentType(\"text/plain\");\n",
    "String action = request.getParameter(\"action\");\n",
    "IndexStatsMBean[] lanes = sling.getServices(IndexStatsMBean.class, null);\n",
    "if (lanes != null) {\n",
    "  for (IndexStatsMBean lane : lanes) {\n",
    "    if (\"pause\".equals(action)) { lane.pause(); }\n",
    "    if (\"resume\".equals(action)) { lane.resume(); }\n",
    "    out.println(\"lane\\t\" + lane.getName() + \"\\t\" + lane.getStatus() + \"\\t\"\n",
    "        + lane.isPaused() + \"\\t\" + lane.isFailing() + \"\\t\"\n",
    "        + lane.getReferenceCheckpoint());\n",
    "  }\n",
    "}\n",
    "%>"
);

/// Installs the lane probe. Called before anything is flagged, beside the
/// query probe, so both rebuilds index it.
pub(crate) fn install_lane_probe(port: u16) {
    sling::sling_post_fields(
        port,
        LANE_SCRIPT_FOLDER,
        &[("jcr:primaryType", "sling:Folder")],
    );
    let source = std::env::temp_dir().join(format!("froe-lane-probe-{}.jsp", std::process::id()));
    std::fs::write(&source, LANE_PROBE).expect("write the lane probe source");
    let output = Command::new("curl")
        .args([
            "-s",
            "-u",
            "admin:admin",
            "-w",
            "\nHTTP %{http_code}",
            "-F",
            &format!("html.jsp=@{}", source.display()),
            &format!("http://localhost:{port}{LANE_SCRIPT_FOLDER}"),
        ])
        .output()
        .expect("upload the lane probe");
    let _ = std::fs::remove_file(&source);
    let response = String::from_utf8_lossy(&output.stdout);
    let status = response
        .rsplit_once("HTTP ")
        .map_or("unknown", |(_, code)| code.trim());
    assert!(
        status.starts_with('2'),
        "installing the lane probe returned HTTP {status}:\n{}",
        &response[..response.len().min(2000)]
    );
    sling::sling_post_fields(
        port,
        LANE_RESOURCE,
        &[
            ("jcr:primaryType", "nt:unstructured"),
            ("sling:resourceType", "froe/lane"),
        ],
    );
    assert!(
        !lane_states(port, "status").is_empty(),
        "the lane probe names no IndexStatsMBean, so the lane control would be vacuous"
    );
}

/// One lane as `IndexStatsMBean` reports it.
#[derive(Clone, PartialEq, Eq, Debug)]
struct LaneState {
    status: String,
    paused: bool,
    failing: bool,
    reference: String,
}

impl LaneState {
    fn running(&self) -> bool {
        self.status == "running"
    }
}

/// Every lane's state, by name, after the probe's `action`.
fn lane_states(port: u16, action: &str) -> BTreeMap<String, LaneState> {
    let output = Command::new("curl")
        .args([
            "-s",
            "-u",
            "admin:admin",
            "-w",
            "\nHTTP %{http_code}",
            &format!("http://localhost:{port}{LANE_RESOURCE}.html?action={action}"),
        ])
        .output()
        .expect("run the lane probe");
    let response = String::from_utf8_lossy(&output.stdout);
    let (body, status) = response
        .rsplit_once("\nHTTP ")
        .expect("curl appends the status");
    assert!(
        status.trim().starts_with('2'),
        "the lane probe answered HTTP {}:\n{}",
        status.trim(),
        &body[..body.len().min(2000)]
    );
    body.lines()
        .filter_map(|line| {
            let parts: Vec<&str> = line.trim().split('\t').collect();
            (parts.len() == 6 && parts[0] == "lane").then(|| {
                (
                    parts[1].to_owned(),
                    LaneState {
                        status: parts[2].to_owned(),
                        paused: parts[3] == "true",
                        failing: parts[4] == "true",
                        reference: parts[5].to_owned(),
                    },
                )
            })
        })
        .collect()
}

/// Each lane's reference checkpoint, as `IndexStatsMBean` reports it.
pub(crate) fn reference_checkpoints(port: u16) -> BTreeMap<String, String> {
    lane_states(port, "status")
        .into_iter()
        .map(|(name, lane)| (name, lane.reference))
        .collect()
}

/// Waits until some lane's reference checkpoint differs from `before`,
/// for at most `limit`. Returns whether one did.
pub(crate) fn wait_for_a_later_cycle(
    port: u16,
    before: &BTreeMap<String, String>,
    limit: Duration,
) -> bool {
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        if &reference_checkpoints(port) != before {
            return true;
        }
        std::thread::sleep(POLL);
    }
    false
}

/// Resumes every lane (`IndexStatsMBean.resume`; a running lane is left
/// running).
pub(crate) fn resume_lanes(port: u16) {
    lane_states(port, "resume");
}

/// Pauses every lane and waits until none is running; returns each lane's
/// reference checkpoint as the paused lane reports it.
pub(crate) fn pause_lanes(port: u16) -> BTreeMap<String, String> {
    let deadline = Instant::now() + Duration::from_secs(600);
    let mut states = lane_states(port, "pause");
    while states.values().any(|lane| lane.running() || !lane.paused) {
        assert!(
            Instant::now() < deadline,
            "Oak's lanes did not stop running after the pause: {states:?}"
        );
        std::thread::sleep(POLL);
        states = lane_states(port, "status");
    }
    assert!(
        states.values().all(|lane| !lane.failing),
        "an async lane is failing, so its index describes no checkpoint: {states:?}"
    );
    states
        .into_iter()
        .map(|(name, lane)| (name, lane.reference))
        .collect()
}

/// One definition's path with its `reindexCount` before and after.
pub(crate) type CountChange = (String, i64, i64);

/// Flags every definition in one commit and lets exactly the cycle that
/// rebuilds them run: the lanes are paused while it is running, so it is
/// the lanes' last cycle. Returns each definition's `reindexCount` before
/// and after, and the paused lanes' reference checkpoints.
pub(crate) fn rebuild_as_the_last_cycle(
    port: u16,
    definitions: &[String],
) -> (Vec<CountChange>, BTreeMap<String, String>) {
    let before: Vec<(String, i64)> = definitions
        .iter()
        .map(|path| {
            let rendered = sling::sling_get_json(port, path);
            (
                path.clone(),
                sling::json_number(&rendered, "reindexCount").unwrap_or(0),
            )
        })
        .collect();
    // Relative to the root, so a nested definition is flagged in the same
    // commit as the ones under `/oak:index`.
    let fields: Vec<(String, &str)> = definitions
        .iter()
        .flat_map(|path| {
            let relative = path.trim_start_matches('/');
            [
                (format!("./{relative}/reindex"), "true"),
                (format!("./{relative}/reindex@TypeHint"), "Boolean"),
            ]
        })
        .collect();
    let fields: Vec<(&str, &str)> = fields
        .iter()
        .map(|(name, value)| (name.as_str(), *value))
        .collect();
    eprintln!(
        "  flagging {} for reindex in one commit",
        definitions.join(", ")
    );
    sling::sling_post_fields(port, "/", &fields);

    let deadline = Instant::now() + REBUILD_DEADLINE;
    loop {
        assert!(
            Instant::now() < deadline,
            "Oak's lane never rebuilt {definitions:?} within {REBUILD_DEADLINE:?}"
        );
        if !lane_states(port, "status").values().any(LaneState::running) {
            std::thread::sleep(POLL);
            continue;
        }
        let paused = pause_lanes(port);
        let after: Vec<CountChange> = before
            .iter()
            .map(|(path, count)| {
                let rendered = sling::sling_get_json(port, path);
                let flagged = rendered.contains("\"reindex\":true");
                let now = sling::json_number(&rendered, "reindexCount").unwrap_or(0);
                (path.clone(), *count, if flagged { *count } else { now })
            })
            .collect();
        if after.iter().all(|(_, count, now)| now > count) {
            eprintln!("  the rebuild was the lanes' last cycle; lanes paused at {paused:?}");
            return (after, paused);
        }
        eprintln!("  the paused cycle was not the rebuild; resuming the lanes");
        lane_states(port, "resume");
    }
}

/// Why the extracted store does not hold the paused lanes' state: each lane
/// whose `/:async` checkpoint is not the one the paused lane reported, or
/// that the store does not hold. Empty means each index describes exactly
/// its lane checkpoint, which is what froe rebuilds from.
pub(crate) fn lanes_moved_after_the_pause(
    store: &Path,
    paused: &BTreeMap<String, String>,
) -> Vec<String> {
    let repository = froe::Repository::open(store).expect("open the extracted store");
    let root = repository.content_root().expect("content root");
    let lanes = froe::index::lanes::AsyncLanes::read(&root).expect("read /:async");
    let stored_checkpoints: Vec<String> = repository
        .checkpoints()
        .expect("read the checkpoints")
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    let mut moved = Vec::new();
    for (name, reference) in paused {
        let recorded = lanes.lane(name).and_then(|lane| lane.checkpoint.clone());
        if recorded.as_deref() != Some(reference.as_str()) {
            moved.push(format!(
                "lane {name}: paused at {reference}, /:async names {recorded:?}"
            ));
        } else if !stored_checkpoints.contains(reference) {
            moved.push(format!(
                "lane {name}: checkpoint {reference} is not in the store"
            ));
        }
    }
    moved
}
