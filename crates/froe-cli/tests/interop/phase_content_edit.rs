//! The `content_edit` phase: `froe apply` against Oak's own JCR commit of
//! the same batches (plans 0011 and 0012).
//!
//! A booted Sling first builds every area's starting state through Oak's
//! JCR session — so every index, history and permission entry is Oak's
//! own — and installs the *edit probe* (`edit_probe.rs`), a JSP that runs
//! a batch as the JCR and Jackrabbit API calls froe's semantics are
//! specified from. That store is extracted: both sides start from it.
//!
//! Sling then boots on one copy and runs every case's batch through the
//! probe, Oak first; after each, froe applies the same batch to the other
//! copy with every value Oak drew passed in (`edit_replay.rs`), or must
//! refuse it with the head unmoved when Oak refused. The stopped stores
//! are compared line for line over content, version storage, the
//! permission store, `/home`, the registries and every index entry naming
//! them; then Oak boots on froe's result and must answer as it did over
//! its own.

use super::*;

/// The word the edited title carries, which the async lane must find.
const FULLTEXT_WORD: &str = "froeinteropword";

/// The subtree both sides start from, built by Oak.
fn setup_batch() -> String {
    format!(
        concat!(
            r#"{{"op":"add-node","path":"{e}","primaryType":"nt:unstructured","children":{{"#,
            r#""page":{{"primaryType":"nt:unstructured","properties":{{"jcr:title":{{"type":"String","value":"Original"}},"obsolete":{{"type":"String","value":"gone soon"}},"tags":{{"type":"String","values":["a","b"]}}}}}},"#,
            r#""a":{{"primaryType":"nt:unstructured"}},"b":{{"primaryType":"nt:unstructured"}},"c":{{"primaryType":"nt:unstructured"}},"#,
            r#""target":{{"primaryType":"nt:unstructured","mixins":["mix:referenceable"]}},"#,
            r#""src":{{"primaryType":"nt:unstructured","mixins":["mix:referenceable"],"properties":{{"jcr:title":{{"type":"String","value":"source"}}}},"children":{{"inner":{{"primaryType":"nt:unstructured","properties":{{"note":{{"type":"String","value":"inside"}}}}}}}}}},"#,
            r#""old":{{"primaryType":"nt:unstructured","children":{{"kept":{{"primaryType":"nt:unstructured","properties":{{"jcr:title":{{"type":"String","value":"moved along"}}}}}}}}}},"#,
            r#""doomed":{{"primaryType":"nt:folder","children":{{"leaf":{{"primaryType":"nt:folder"}}}}}}"#,
            r#"}}}}"#,
        ),
        e = EDITED
    )
}

/// Plan 0011's batch: every operation and every value type. The copy
/// comes first — Oak commits a workspace copy on its own — and its source
/// points a reference at itself, so the remap is exercised.
fn edit_batch(target: &str, source: &str) -> Vec<String> {
    let e = EDITED;
    let mut batch = vec![
        copy(&format!("{e}/src"), &format!("{e}/src-copy")),
        format!(
            r#"{{"op":"test","path":"{e}/page","property":"jcr:title","equals":{{"type":"String","value":"Original"}}}}"#
        ),
    ];
    let page = format!("{e}/page");
    for (name, value) in [
        ("jcr:title", string(&format!("Edited {FULLTEXT_WORD}"))),
        ("count", typed("Long", "42")),
        ("ratio", typed("Double", "2.5")),
        ("flag", typed("Boolean", "true")),
        ("when", typed("Date", "\"2024-01-02T03:04:05.006Z\"")),
        ("kind", typed("Name", "\"nt:unstructured\"")),
        ("where", typed("Path", &format!("\"{e}/a\""))),
        ("site", typed("URI", "\"https://example.com/x\"")),
        ("amount", typed("Decimal", "\"1.50\"")),
        ("tags", typed_values("String", "\"x\",\"y\"")),
        ("jcr:lockOwner", string("me")),
        ("data", typed("Binary", r#"{"base64":"ZnJvZSBpbnRlcm9w"}"#)),
        ("link", typed("Reference", &format!("\"{target}\""))),
        ("soft", typed("WeakReference", &format!("\"{target}\""))),
    ] {
        batch.push(set(&page, name, &value));
    }
    batch.extend([
        set(
            &format!("{e}/src/inner"),
            "self",
            &typed("Reference", &format!("\"{source}\"")),
        ),
        remove_property(&page, "obsolete"),
        set_mixins(&page, &["mix:title"]),
        add_with(
            &format!("{e}/new"),
            r#""primaryType":"nt:unstructured","mixins":["mix:title"],"properties":{"jcr:title":{"type":"String","value":"brand new"}},"children":{"child":{"primaryType":"nt:unstructured"}}"#,
        ),
        remove(&format!("{e}/doomed")),
        move_to(&format!("{e}/old"), &format!("{e}/moved-old")),
        rename(&format!("{e}/c"), "z"),
        order_before(&format!("{e}/z"), Some("a")),
    ]);
    batch
}

fn property_text(store: &Path, path: &str) -> String {
    let output = froe(&["get", store.to_str().unwrap(), path]);
    let value = output.trim();
    value
        .split("\"value\":\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .unwrap_or_else(|| panic!("no string value in {value}"))
        .to_owned()
}

/// The JCR-SQL2 statements both stores must answer alike, each through a
/// synchronous index the batches changed.
fn statements(target: &str) -> Vec<String> {
    vec![
        format!("SELECT * FROM [nt:base] WHERE [jcr:title] = 'Edited {FULLTEXT_WORD}'"),
        format!("SELECT * FROM [nt:base] WHERE [jcr:uuid] = '{target}'"),
        format!("SELECT * FROM [mix:title] WHERE ISDESCENDANTNODE('{EDITED}')"),
        format!("SELECT * FROM [mix:referenceable] WHERE ISDESCENDANTNODE('{EDITED}')"),
        "SELECT * FROM [nt:frozenNode] WHERE ISDESCENDANTNODE('/jcr:system/jcr:versionStorage')"
            .to_owned(),
        "SELECT * FROM [nt:base] WHERE [froeLifecycleMarker] IS NOT NULL".to_owned(),
        "SELECT * FROM [rep:Authorizable] WHERE [rep:authorizableId] LIKE 'froe-um-%'".to_owned(),
        format!("SELECT * FROM [rep:ACL] WHERE ISDESCENDANTNODE('{EDITED}')"),
    ]
}

fn answers(port: u16, target: &str) -> Vec<Vec<String>> {
    statements(target)
        .iter()
        .map(|statement| {
            let mut rows = sling_query(port, statement);
            rows.sort();
            rows
        })
        .collect()
}

/// What Oak's logs may say about reindexing on a boot.
#[derive(Clone, Copy, PartialEq)]
enum Reindexing {
    /// Oak itself runs batches that rebuild definitions: anything goes.
    Allowed,
    /// Only the async lane catching up on asynchronous definitions the
    /// batches added, which froe leaves to the lane.
    LaneOnly,
}

/// Asynchronous definitions the batches add, which the lane indexes.
pub(crate) const LANE_DEFINITIONS: &[&str] =
    &["/oak:index/froe-edits-hybrid", content_edit_lucene::HYBRID];

/// Boots Sling over `store` in a fresh volume and runs `act` against it.
fn with_booted<T>(
    store: &Path,
    container: &str,
    port: u16,
    reindexing: Reindexing,
    act: impl FnOnce(u16) -> T,
    extract_to: Option<&Path>,
) -> T {
    let volume = PodmanVolume::new(&format!("{container}-volume"));
    let bootstrap_name = format!("{container}-bootstrap");
    let bootstrap = PodmanContainer::run_detached(&bootstrap_name, port, &volume.name);
    // Until Sling has laid out the segment store the volume is replaced
    // into (mounted at /opt/sling/launcher) — a fixed sleep is too short
    // on a slow machine.
    let deadline = Instant::now() + Duration::from_secs(180);
    while !podman_attempt(&[
        "exec",
        &bootstrap_name,
        "sh",
        "-c",
        "ls /opt/sling/launcher/repository/segmentstore/data*.tar",
    ])
    .0
    {
        assert!(
            Instant::now() < deadline,
            "the bootstrap Sling never created its segment store"
        );
        std::thread::sleep(Duration::from_secs(2));
    }
    std::thread::sleep(Duration::from_secs(5));
    drop(bootstrap);
    store_into_volume(store, &volume.name);
    // Without Oak's property index cleaner: its timer would switch the
    // hybrid definition's bucket in the stores compared, or not, by how
    // long this Sling has been up ([`NO_PROPERTY_INDEX_CLEANER`]).
    let feature = work_root().join(format!("{container}.slingosgifeature"));
    write_feature(&feature, NO_PROPERTY_INDEX_CLEANER);
    let sling = PodmanContainer::run_detached_with_feature(container, port, &volume.name, &feature);
    wait_for_sling(port, container);
    assert_no_property_index_cleaner(port, container);
    assert_oak_consumed_store_as_written(container, "content_edit");
    let result = act(port);
    if reindexing == Reindexing::LaneOnly {
        assert_only_the_lane_reindexed(container);
    }
    assert_oak_reported_no_index_failure(container, "content_edit");
    if let Some(destination) = extract_to {
        sling.stop();
        store_from_volume(&volume.name, destination);
    }
    drop(sling);
    result
}

/// The Sling on `port` runs without Oak's property index cleaner: the
/// configuration admin holds `propIndexCleanerIntervalInSecs = 0` for
/// `LuceneIndexProviderService`, and Sling's scheduler has no
/// `PropertyIndexCleaner` job. Read from the web console, not the log: a
/// boot's console output is not a reliable record of every line.
fn assert_no_property_index_cleaner(port: u16, container: &str) {
    let console = |page: &str| {
        let output = Command::new("curl")
            .args([
                "-s",
                "-m",
                "60",
                "-u",
                "admin:admin",
                &format!("http://localhost:{port}/system/console/{page}"),
            ])
            .output()
            .expect("curl the web console");
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    let configurations = console("status-Configurations.txt");
    let lucene = configurations
        .split("PID = ")
        .find(|block| {
            block.starts_with(
                "org.apache.jackrabbit.oak.plugins.index.lucene.LuceneIndexProviderService",
            )
        })
        .unwrap_or_default();
    assert!(
        lucene.contains("propIndexCleanerIntervalInSecs = 0"),
        "{container}: LuceneIndexProviderService is not configured without the cleaner:\n{lucene}"
    );
    let scheduler = console("status-slingscheduler.txt");
    assert!(
        !scheduler.is_empty() && !scheduler.contains("PropertyIndexCleaner"),
        "{container}: Sling's scheduler lists Oak's property index cleaner (or answered nothing)"
    );
}

/// Oak rebuilt nothing on boot but the asynchronous definitions the
/// batches added, which its lane indexes for the first time.
fn assert_only_the_lane_reindexed(container: &str) {
    let logs = container_logs(container);
    let rebuilds: Vec<&str> = logs
        .lines()
        .filter(|line| {
            OAK_REINDEX_MARKERS
                .iter()
                .any(|marker| line.contains(marker))
        })
        .filter(|line| {
            let listed = line.rsplit_once('[').map_or("", |(_, rest)| rest);
            !listed
                .trim_end_matches(']')
                .split(',')
                .map(str::trim)
                .all(|path| LANE_DEFINITIONS.contains(&path))
        })
        .collect();
    assert!(
        rebuilds.is_empty(),
        "content_edit: Oak rebuilt an index froe wrote:\n{}",
        rebuilds.join("\n")
    );
}

/// One area's cases, by name.
type Area = (&'static str, fn(&mut Runner));

/// Whether the run includes `area`: the debugging loop may run some areas
/// only (`FROE_INTEROP_CONTENT_EDIT_AREAS`); both sides skip the same
/// batches, so the comparison still holds.
fn runs(area: &str) -> bool {
    std::env::var("FROE_INTEROP_CONTENT_EDIT_AREAS")
        .map_or(true, |only| only.split(',').any(|listed| listed == area))
}

/// Every area's cases, on both sides.
fn run_areas(runner: &mut Runner, target: &str, source: &str) {
    if runs("plan-0011") {
        runner.run(&Case::saved("B-0011", &edit_batch(target, source)));
    }
    let areas: [Area; 7] = [
        ("session", content_edit_session::run),
        ("indexes", content_edit_indexes::run),
        ("lucene", content_edit_lucene::run),
        ("registration", content_edit_registration::run),
        ("versions", content_edit_versions::run),
        ("access", content_edit_access::run),
        ("users", content_edit_users::run),
    ];
    for (area, run) in areas {
        if runs(area) {
            run(runner);
        }
    }
}

/// Oak builds every area's starting state and installs both probes.
fn setup_start(start: &Path) {
    with_booted(
        &oak_store(),
        "froe-content-edit-setup",
        8095,
        Reindexing::Allowed,
        |port| {
            sling_install_query_probe(port);
            install_edit_probe(port);
            assert_the_environment(port);
            oak_apply(port, &setup_batch());
            content_edit_session::setup(port);
            content_edit_indexes::setup(port);
            content_edit_lucene::setup(port);
            content_edit_registration::setup(port);
            content_edit_versions::setup(port);
            content_edit_access::setup(port);
            content_edit_users::setup(port);
        },
        Some(start),
    );
}

/// Phase: froe's edits against Oak's own commits of the same batches.
#[test]
#[ignore = "requires podman and the apache/sling:14 image; run `generate` first"]
pub(crate) fn content_edit() {
    let started = Instant::now();
    let work = work_root().join("content-edit");
    // The debugging loop: keep the start an earlier run's setup built.
    let reuse = std::env::var_os("FROE_INTEROP_CONTENT_EDIT_REUSE_START").is_some()
        && work.join("start").is_dir();
    if reuse {
        for stale in ["froe", "oak", "cases"] {
            let _ = std::fs::remove_dir_all(work.join(stale));
        }
    } else {
        let _ = std::fs::remove_dir_all(&work);
    }
    std::fs::create_dir_all(&work).expect("create the phase's work directory");

    // The common start: Oak builds every area's state and installs both
    // probes.
    let start = work.join("start");
    if !reuse {
        setup_start(&start);
    }
    let target = property_text(&start, &format!("{EDITED}/target/@jcr:uuid"));
    let source = property_text(&start, &format!("{EDITED}/src/@jcr:uuid"));

    // froe's copy, edited case by case after Oak.
    let froe_store = work.join("froe");
    copy_store(&start, &froe_store);
    let oak_store_edited = work.join("oak");
    let (oak_answers, oak_histories, runner) = with_booted(
        &start,
        "froe-content-edit-oak",
        8096,
        Reindexing::Allowed,
        |port| {
            // Again, so a reused start runs the probe as it is now.
            install_edit_probe(port);
            let mut runner = Runner {
                port,
                store: froe_store.clone(),
                work: work.clone(),
                log: Vec::new(),
                versionables: Vec::new(),
                authorizables: std::collections::BTreeMap::new(),
                findings: Vec::new(),
            };
            run_areas(&mut runner, &target, &source);
            (
                answers(port, &target),
                oak_versions(port, &runner.versionables),
                runner,
            )
        },
        Some(&oak_store_edited),
    );
    assert_check_passes_at_head(&froe_store, "content_edit");
    let compared = assert_scoped_digests_equal(&froe_store, &oak_store_edited);
    eprintln!(
        "  {} cases; {compared} in-scope digest lines identical",
        runner.log.len()
    );
    assert!(
        runner.findings.is_empty(),
        "refusals worded otherwise than expected:\n{}",
        runner.findings.join("\n")
    );
    if runs("lucene") {
        content_edit_lucene::report_synchronous_indexes(&froe_store, &oak_store_edited, &work);
    }

    // Oak booted on froe's result: no rebuild of what froe wrote, no index
    // failure, the same answers and version histories, and the async lane
    // indexing the edited text by itself.
    let (froe_answers, froe_versions) = with_booted(
        &froe_store,
        "froe-content-edit-froe",
        8097,
        Reindexing::LaneOnly,
        |port| {
            let answers = answers(port, &target);
            // The probe as it is now (a reused start holds an older one);
            // a commit after the boot, outside what is compared.
            install_edit_probe(port);
            let versions = oak_versions(port, &runner.versionables);
            if runs("plan-0011") {
                assert_the_lane_finds(port, &format!("{EDITED}/page"));
            }
            (answers, versions)
        },
        None,
    );
    assert_eq!(
        froe_answers, oak_answers,
        "Oak answers differently over froe's edits than over its own"
    );
    assert_eq!(
        froe_versions, oak_histories,
        "Oak's version API answers differently over froe's edits than over its own"
    );
    assert!(
        !runs("plan-0011") || froe_answers.iter().all(|rows| !rows.is_empty()),
        "a statement found nothing: {froe_answers:?}"
    );

    if runs("plan-0011") {
        assert_refusals_leave_the_head(&froe_store, &work, &target);
    }

    // The external blob store: its own Sling configuration over the start.
    if runs("datastore") {
        let (lines, records) = content_edit_datastore::run(&start, &work);
        eprintln!(
            "  data store: {lines} in-scope digest lines identical; the {records} record(s) the batch added are Oak's"
        );
    }
    eprintln!("  content_edit phase passed in {:?}", started.elapsed());
}

/// The environment the specifications assume, settled in the image's own
/// JVM: the default time zone (generated dates), the default locale
/// (`toLowerCase` of authorizable IDs), JDK 21's `HashMap` iteration (the
/// session's child order) and the Tika type table of the synchronous
/// Lucene path.
fn assert_the_environment(port: u16) {
    let names = content_edit_session::colliding_names();
    let mut probe: Vec<&str> = names.iter().map(String::as_str).collect();
    probe.extend(["Ünïcødé-ΣΑΣ", "İd", "froe-um-Ünïcødé-ΣΑΣ"]);
    let facts = oak_environment(port, &probe.join(","));
    let fact = |key: &str| {
        facts
            .iter()
            .find_map(|line| line.strip_prefix(&format!("{key}=")))
            .unwrap_or_else(|| panic!("the probe did not report {key}: {facts:?}"))
            .to_owned()
    };
    for line in facts.iter().filter(|line| !line.starts_with("tika\t")) {
        eprintln!("  environment: {line}");
    }
    let zone = fact("timezone");
    assert!(
        zone.ends_with(" offset=0")
            && ["UTC", "GMT", "Etc/UTC"]
                .iter()
                .any(|id| zone.starts_with(id)),
        "the image's default time zone is not UTC: {zone}"
    );
    assert!(
        fact("calendar").ends_with('Z'),
        "Calendar.getInstance() is not in UTC"
    );
    assert!(
        fact("java.version").starts_with("21."),
        "the image's JVM is not JDK 21"
    );
    let locale = fact("locale");
    assert!(
        !locale.starts_with("tr") && !locale.starts_with("az") && !locale.starts_with("lt"),
        "the image's locale lower-cases specially: {locale}"
    );
    assert_eq!(
        unbase64(&fact("lowercase")),
        probe.join(",").to_lowercase(),
        "Java's toLowerCase in the image differs from the Unicode default froe assumes"
    );
    let mut keys: Vec<&str> = probe.clone();
    keys.dedup();
    assert_eq!(
        unbase64(&fact("hashmap")),
        java_hash_map_order(&keys).join(","),
        "the image's HashMap iterates differently from the JDK source froe emulates"
    );
    let tika: std::collections::BTreeSet<String> = facts
        .iter()
        .filter_map(|line| line.strip_prefix("tika\t"))
        .map(str::to_owned)
        .collect();
    let expected: std::collections::BTreeSet<String> =
        froe::index::lucene::documents::image_tika::SUPPORTED
            .iter()
            .map(|(media_type, parser)| format!("{media_type}={parser}"))
            .collect();
    std::fs::write(
        work_root().join("content-edit-tika.txt"),
        tika.iter().cloned().collect::<Vec<_>>().join("\n"),
    )
    .expect("keep the image's Tika table");
    assert_eq!(
        tika.iter()
            .map(|line| line.rsplit_once('=').map_or("", |(kind, _)| kind))
            .collect::<Vec<_>>(),
        expected
            .iter()
            .map(|line| line.rsplit_once('=').map_or("", |(kind, _)| kind))
            .collect::<Vec<_>>(),
        "the image's Tika supports other types than froe's table"
    );
    if tika != expected {
        eprintln!(
            "  environment: Tika's leaf parsers differ from the table's names:\n    {}",
            tika.symmetric_difference(&expected)
                .cloned()
                .collect::<Vec<_>>()
                .join("\n    ")
        );
    }
}

/// The async lane indexes the edited title within a few cycles.
fn assert_the_lane_finds(port: u16, path: &str) {
    let statement = format!("SELECT * FROM [nt:base] WHERE CONTAINS(*, '{FULLTEXT_WORD}')");
    for _ in 0..60 {
        if sling_query(port, &statement).iter().any(|row| row == path) {
            return;
        }
        std::thread::sleep(Duration::from_secs(2));
    }
    panic!("the async lane never indexed the edited text: {statement}");
}

/// Each refusal class refuses with the head unmoved. A multi-valued
/// `reindex` over the stored single-valued one is refused by the session
/// as Oak's `NodeDelegate.setProperty` refuses it (`ValueFormatException`),
/// before `IndexUpdate` could read it.
fn assert_refusals_leave_the_head(store: &Path, work: &Path, target: &str) {
    let cases = [
        // The session refuses a property the store's type does not define
        // first; a change to the store's own type reaches Constraint 41.
        (r#"{"op":"set","path":"/jcr:system/rep:permissionStore","property":"p","value":{"type":"String","value":"v"}}"#.to_owned(), "no matching property definition for p"),
        (r#"{"op":"set-primary-type","path":"/jcr:system/rep:permissionStore","primaryType":"nt:unstructured"}"#.to_owned(), "R-permission-store"),
        (format!(r#"{{"op":"remove-node","path":"{EDITED}/target"}}"#), "ReferenceEditor"),
        (
            format!(r#"{{"op":"add-node","path":"{EDITED}/dup","primaryType":"nt:unstructured","mixins":["mix:referenceable"],"properties":{{"jcr:uuid":{{"type":"String","value":"{target}"}}}}}}"#),
            "is protected",
        ),
        (r#"{"op":"set","path":"/oak:index/uuid","property":"reindex","value":{"type":"Boolean","values":[true]}}"#.to_owned(), "can not assign multiple values to single valued property"),
    ];
    for (index, (line, expected)) in cases.iter().enumerate() {
        let head = froe_head(store);
        let file = work.join(format!("refused-{index}.jsonl"));
        std::fs::write(&file, format!("{line}\n")).expect("write the refused batch");
        let output = Command::new(froe_bin())
            .args([
                "apply",
                store.to_str().unwrap(),
                file.to_str().unwrap(),
                "--yes",
            ])
            .output()
            .expect("run froe apply");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{line} was applied");
        assert!(
            stderr.contains(expected),
            "{line}: expected {expected}, got {stderr}"
        );
        assert_eq!(froe_head(store), head, "{line} moved the head");
    }
}
