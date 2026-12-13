//! `write-registration-and-blobs.md` §9's external blob store: Sling booted
//! with `SegmentNodeStoreService` `customBlobStore` and a `FileDataStore`,
//! and one batch of binaries on both sides of the 16 512-byte boundary,
//! one already in the data store. Both sides' content and data store trees
//! must agree.

use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::*;

/// The data store's directory inside the container's launcher volume.
const DATA_STORE: &str = "/opt/sling/launcher/repository/datastore";

/// The extra feature: the segment store waits for a blob store, and the
/// `FileDataStore` service provides one; Oak's property index cleaner is
/// off, as on every compared Sling ([`NO_PROPERTY_INDEX_CLEANER`]).
const FEATURE: &str = r#"{
  "id":"org.apache.sling:froe-interop-datastore:slingosgifeature:fds:1",
  "configurations":{
    "org.apache.jackrabbit.oak.segment.SegmentNodeStoreService":{
      "name":"Default NodeStore",
      "customBlobStore":true
    },
    "org.apache.jackrabbit.oak.plugins.blob.datastore.FileDataStore":{
      "path":"/opt/sling/launcher/repository/datastore",
      "minRecordLength":4096
    },
    "org.apache.jackrabbit.oak.plugins.index.lucene.LuceneIndexProviderService":{
      "propIndexCleanerIntervalInSecs":0
    }
  }
}"#;

/// The image's launch, with [`FEATURE`] appended and allowed to override
/// the starter's segment store configuration.
const LAUNCH: &str = r#"cd /opt/sling && \
features="$(find artifacts -name '*oak_tar.slingosgifeature'),$(find artifacts -name '*docker.slingosgifeature'),/opt/froe/fds.slingosgifeature" && \
export JAVA_OPTS="--add-opens java.base/java.lang=ALL-UNNAMED" && \
exec org.apache.sling.feature.launcher/bin/launcher -c artifacts \
  -CC "org.apache.sling.commons.log.LogManager=MERGE_LATEST" \
  -CC "org.apache.jackrabbit.oak.segment.SegmentNodeStoreService=MERGE_LATEST" \
  -f "$features""#;

fn root() -> String {
    format!("{EDITED}/fds")
}

/// The synchronous Lucene definition `FDS-2` adds: its files go to the data
/// store at every size. Its `:data` is compared by [`lucene_files_agree`],
/// not by the scoped digest.
pub(crate) const LUCENE: &str = "/oak:index/froe-edits-fds-lucene";

/// `FDS-2`: a synchronous Lucene definition over three titled nodes, added
/// with them, so the commit's reindex writes its files through the data
/// store — every file small enough to stay within `minRecordLength`
/// whenever Lucene deletes it before the commit.
fn lucene_batch() -> Vec<String> {
    let included = format!("{}/lucene", root());
    let titled = |name: &str, title: &str| {
        format!(
            r#""{name}":{{"primaryType":"nt:unstructured","properties":{{"jcr:title":{}}}}}"#,
            string(title)
        )
    };
    let rules = concat!(
        r#""indexRules":{"primaryType":"nt:unstructured","children":{"nt:unstructured":{"primaryType":"nt:unstructured","children":{"properties":{"primaryType":"nt:unstructured","children":{"#,
        r#""title":{"primaryType":"nt:unstructured","properties":{"name":{"type":"String","value":"jcr:title"},"propertyIndex":{"type":"Boolean","value":true},"analyzed":{"type":"Boolean","value":true}}}"#,
        r#"}}}}}}"#
    );
    vec![
        add_with(
            &included,
            &format!(
                r#""primaryType":"nt:unstructured","children":{{{},{},{}}}"#,
                titled("a", "zebra crossing"),
                titled("b", "okapi plains"),
                titled("c", "zebra okapi")
            ),
        ),
        add_with(
            LUCENE,
            &format!(
                r#""primaryType":"oak:QueryIndexDefinition","properties":{{"type":{},"compatVersion":{},"includedPaths":{}}},"children":{{{rules}}}"#,
                string("lucene"),
                typed("Long", "2"),
                typed_values("String", &format!("\"{included}\""))
            ),
        ),
    ]
}

/// Each `:data` file of [`LUCENE`] by name, with the external id its
/// `jcr:data` holds.
fn lucene_identifiers(store: &Path) -> BTreeMap<String, String> {
    let repository = froe::Repository::open(store).expect("open the store");
    let data = repository
        .node_at_path(&format!("{LUCENE}/:data"))
        .expect("resolve :data")
        .unwrap_or_else(|| panic!("{LUCENE} has no :data"));
    let mut identifiers = BTreeMap::new();
    for (name, file) in data.child_node_entries().expect("list :data") {
        let property = file
            .property("jcr:data")
            .expect("read jcr:data")
            .unwrap_or_else(|| panic!("{name} has no jcr:data"));
        let identifier = match &property.values {
            froe::content::node::PropertyValues::Single(froe::PropertyValue::Binary(
                froe::BinaryValue::External { blob_identifier },
            )) => blob_identifier.clone(),
            other => panic!("{LUCENE}/:data/{name} is not in the data store: {other:?}"),
        };
        identifiers.insert(name, identifier);
    }
    identifiers
}

/// A record id's file below a data store root.
fn record_path(identifier: &str) -> String {
    let hash = identifier.split('#').next().unwrap_or_default();
    format!("{}/{}/{}/{hash}", &hash[0..2], &hash[2..4], &hash[4..6])
}

/// `FDS-2`'s files on both sides: the same names; each an in-memory `0x`
/// id or a record on both sides, of the same length (a `.si` descriptor
/// aside, whose `os.version` host diagnostic length can vary); the same id —
/// a descriptor (`.si`) aside, whose bytes agree once variable clock and host
/// JVM diagnostics are normalized
/// ([`crate::content_edit_lucene_incremental::comparable`]); and each of
/// froe's records in froe's data store. Returns froe's record paths of
/// descriptors, which Oak's data store need not hold.
fn lucene_files_agree(froe_store: &Path, oak_store: &Path, froe_data_store: &Path) -> Vec<String> {
    let ours = lucene_identifiers(froe_store);
    let theirs = lucene_identifiers(oak_store);
    assert_eq!(
        ours.keys().collect::<Vec<_>>(),
        theirs.keys().collect::<Vec<_>>(),
        "{LUCENE}/:data: froe's files (left) are not Oak's (right)"
    );
    let mut varying = Vec::new();
    for (name, identifier) in &ours {
        let oak = &theirs[name];
        let in_memory = |id: &str| id.starts_with("0x");
        let length = |id: &str| id.rsplit_once('#').map(|(_, length)| length.to_owned());
        let is_descriptor = std::path::Path::new(name)
            .extension()
            .is_some_and(|extension| extension == "si");
        assert_eq!(
            in_memory(identifier),
            in_memory(oak),
            "{LUCENE}/:data/{name}: froe stored {identifier}, Oak {oak}"
        );
        if !is_descriptor {
            assert_eq!(
                length(identifier),
                length(oak),
                "{LUCENE}/:data/{name}: froe stored {identifier}, Oak {oak}"
            );
        }
        if is_descriptor && in_memory(identifier) {
            // An in-memory id carries the bytes before its `#length`.
            let content = |id: &str| -> Vec<u8> {
                let (hex, length) = id[2..].rsplit_once('#').expect("an id with its length");
                let length: usize = length.parse().expect("a length");
                (0..length)
                    .map(|at| u8::from_str_radix(&hex[2 * at..2 * at + 2], 16).expect("hex"))
                    .collect()
            };
            let comparable = crate::content_edit_lucene_incremental::comparable;
            assert!(
                comparable(name, &content(identifier)) == comparable(name, &content(oak)),
                "{LUCENE}/:data/{name}: froe's bytes differ from Oak's beyond host/clock diagnostics"
            );
        } else if is_descriptor {
            // A record named by its digest: its variable diagnostics make it froe's.
            varying.push(record_path(identifier));
        } else {
            assert_eq!(identifier, oak, "{LUCENE}/:data/{name}: the ids differ");
        }
        if !in_memory(identifier) {
            assert!(
                froe_data_store.join(record_path(identifier)).is_file(),
                "{LUCENE}/:data/{name}: froe's record {identifier} is not in its data store"
            );
        }
    }
    assert!(
        ours.values().all(|identifier| identifier.contains('#')),
        "{LUCENE}/:data: an id without its length"
    );
    varying
}

/// `length` bytes no compressor shortens, the same on every run.
fn bytes(length: usize, seed: u64) -> Vec<u8> {
    let mut state = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
    (0..length)
        .map(|_| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (state >> 33) as u8
        })
        .collect()
}

fn binary(content: &[u8]) -> String {
    typed("Binary", &format!(r#"{{"base64":"{}"}}"#, base64(content)))
}

/// The record already in the data store before the batch.
fn present() -> Vec<u8> {
    bytes(20_000, 7)
}

/// Sling with the data store, on `volume`.
fn run_with_data_store(name: &str, port: u16, volume: &str, feature: &Path) -> PodmanContainer {
    let _ = std::process::Command::new("podman")
        .args(["rm", "-f", name])
        .output();
    podman(&[
        "run",
        PULL_NEVER,
        "-d",
        "--name",
        name,
        "-p",
        &format!("{port}:8080"),
        "-v",
        &format!("{volume}:/opt/sling/launcher"),
        "-v",
        &format!("{}:/opt/froe/fds.slingosgifeature:ro", feature.display()),
        "--entrypoint",
        "/bin/bash",
        &sling_image(),
        "-c",
        LAUNCH,
    ]);
    PodmanContainer {
        name: name.to_owned(),
    }
}

/// Copies `data_store` (a host directory) into the volume's data store.
fn data_store_into_volume(data_store: &Path, volume: &str) {
    podman(&[
        "run",
        "--rm",
        "-v",
        &format!("{volume}:/opt/sling/launcher"),
        "-v",
        &format!("{}:/src:ro", data_store.display()),
        "alpine:latest",
        "sh",
        "-c",
        &format!(
            "rm -rf {DATA_STORE} && mkdir -p {DATA_STORE} && cp -r /src/. {DATA_STORE}/ && chown -R 999:999 {DATA_STORE}"
        ),
    ]);
}

/// Copies the volume's data store to `destination`.
fn data_store_from_volume(volume: &str, destination: &Path) {
    let _ = std::fs::remove_dir_all(destination);
    std::fs::create_dir_all(destination).expect("create the data store copy");
    podman(&[
        "run",
        "--rm",
        "-v",
        &format!("{volume}:/opt/sling/launcher"),
        "-v",
        &format!("{}:/out", destination.display()),
        "alpine:latest",
        "sh",
        "-c",
        &format!("mkdir -p {DATA_STORE} && cp -r {DATA_STORE}/. /out/"),
    ]);
}

/// Boots Sling with the data store on `store` and `data_store`, runs
/// `act`, and extracts both into `extract` (`segmentstore`, `datastore`).
fn with_data_store<T>(
    store: &Path,
    data_store: &Path,
    feature: &Path,
    container: &str,
    port: u16,
    extract: &Path,
    act: impl FnOnce(u16) -> T,
) -> T {
    let volume = PodmanVolume::new(&format!("{container}-volume"));
    let bootstrap_name = format!("{container}-bootstrap");
    let bootstrap = PodmanContainer::run_detached(&bootstrap_name, port, &volume.name);
    let deadline = std::time::Instant::now() + Duration::from_secs(180);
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
            std::time::Instant::now() < deadline,
            "the bootstrap Sling never created its segment store"
        );
        std::thread::sleep(Duration::from_secs(2));
    }
    std::thread::sleep(Duration::from_secs(5));
    drop(bootstrap);
    store_into_volume(store, &volume.name);
    data_store_into_volume(data_store, &volume.name);
    let sling = run_with_data_store(container, port, &volume.name, feature);
    wait_for_sling(port, container);
    let result = act(port);
    sling.stop();
    store_from_volume(&volume.name, &extract.join("segmentstore"));
    data_store_from_volume(&volume.name, &extract.join("datastore"));
    drop(sling);
    result
}

/// Every data store file: its relative path, length and a content hash.
fn tree(data_store: &Path) -> BTreeMap<String, (u64, u64)> {
    let mut files = BTreeMap::new();
    let mut pending = vec![data_store.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in std::fs::read_dir(&directory).expect("read the data store") {
            let path = entry.expect("read a data store entry").path();
            if path.is_dir() {
                pending.push(path);
                continue;
            }
            let content = std::fs::read(&path).expect("read a data store record");
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            content.hash(&mut hasher);
            let relative = path
                .strip_prefix(data_store)
                .expect("below the data store")
                .display()
                .to_string();
            files.insert(relative, (content.len() as u64, hasher.finish()));
        }
    }
    files
}

/// The external blob store case, from `start` (an extracted segment store
/// whose Sling has both probes installed). Returns the in-scope digest
/// lines compared and the data store records the batch added.
pub(crate) fn run(start: &Path, work: &Path) -> (usize, usize) {
    let work = work.join("datastore");
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).expect("create the data store work directory");
    let feature = work.join("fds.slingosgifeature");
    std::fs::write(&feature, FEATURE).expect("write the data store feature");
    let empty = work.join("empty");
    std::fs::create_dir_all(&empty).expect("create an empty data store");

    // Oak puts one record in the data store first.
    let seeded = work.join("seeded");
    with_data_store(
        start,
        &empty,
        &feature,
        "froe-content-edit-fds-setup",
        8098,
        &seeded,
        |port| {
            oak_apply(
                port,
                &add_with(
                    &root(),
                    &format!(
                        r#""primaryType":"nt:unstructured","properties":{{"present":{}}}"#,
                        binary(&present())
                    ),
                ),
            );
        },
    );
    let seeded_records = tree(&seeded.join("datastore"));
    assert!(
        !seeded_records.is_empty(),
        "Oak wrote no data store record for a 20 000-byte binary"
    );

    let froe = work.join("froe");
    copy_store(&seeded.join("segmentstore"), &froe.join("segmentstore"));
    copy_tree(&seeded.join("datastore"), &froe.join("datastore"));
    let data_store_flag: &'static str = Box::leak(
        froe.join("datastore")
            .display()
            .to_string()
            .into_boxed_str(),
    );
    let batch = [
        set(&root(), "below", &binary(&bytes(16_511, 1))),
        set(&root(), "at", &binary(&bytes(16_512, 2))),
        set(&root(), "large", &binary(&bytes(300_000, 3))),
        set(&root(), "again", &binary(&present())),
        // `createBinary` writes the record of a value the same save then
        // replaces: both sides keep it.
        set(&root(), "replaced", &binary(&bytes(18_000, 4))),
        set(&root(), "replaced", &binary(&bytes(19_000, 5))),
    ];
    let oak = work.join("oak");
    with_data_store(
        &seeded.join("segmentstore"),
        &seeded.join("datastore"),
        &feature,
        "froe-content-edit-fds",
        8098,
        &oak,
        |port| {
            let mut runner = Runner {
                port,
                store: froe.join("segmentstore"),
                work: work.clone(),
                log: Vec::new(),
                versionables: Vec::new(),
                authorizables: BTreeMap::new(),
                findings: Vec::new(),
            };
            runner.run(
                &Case::saved("FDS-1", &batch)
                    .flag("--data-store")
                    .flag(data_store_flag),
            );
            runner.run(
                &Case::saved("FDS-2", &lucene_batch())
                    .flag("--data-store")
                    .flag(data_store_flag),
            );
            // `ReindexOperations.apply` clones the definition's base state,
            // so FDS-2's commit leaves `:index-definition` without the
            // `seed` it drew; the next commit's `createIndexDefinition`
            // copies it there. Oak's booted repository commits on its own
            // (Sling's discovery heartbeat) before the store is read, so
            // froe's side makes one more commit too.
            runner.run(
                &Case::saved("FDS-3", &[set(&root(), "settled", &string("yes"))])
                    .flag("--data-store")
                    .flag(data_store_flag),
            );
            assert!(runner.findings.is_empty(), "{}", runner.findings.join("\n"));
        },
    );
    let compared =
        assert_scoped_digests_equal(&froe.join("segmentstore"), &oak.join("segmentstore"));
    let varying = lucene_files_agree(
        &froe.join("segmentstore"),
        &oak.join("segmentstore"),
        &froe.join("datastore"),
    );
    let added = records_agree(
        &froe.join("datastore"),
        &oak.join("datastore"),
        seeded_records.len(),
        &varying,
    );
    (compared, added)
}

/// Every record froe's data store holds is Oak's, byte for byte — but the
/// records of `varying` Lucene files — and the batch added some. Returns
/// how many.
///
/// A subset, not equality: besides its boot records, Oak's data store may
/// hold a record for a Lucene file the writer deleted before the commit
/// (a compound segment's per-format files), uploaded or not as its
/// copy-on-write copier's thread happened to reach the file first. froe
/// writes the schedule that uploads none of them
/// (`writer::index::lucene_data_store`, "the copier's schedule"), so
/// every run of Oak's holds at least froe's records and the comparison
/// cannot flake on the copier's timing.
fn records_agree(froe: &Path, oak: &Path, seeded: usize, varying: &[String]) -> usize {
    let ours = tree(froe);
    let theirs = tree(oak);
    // Oak's boot puts records of its own (Sling's installer and content
    // loader) in the data store on every start; the content compared above
    // references none of them.
    let missing: Vec<&String> = ours
        .iter()
        .filter(|(path, record)| theirs.get(*path) != Some(*record))
        .filter(|(path, _)| !varying.contains(path))
        .map(|(path, _)| path)
        .collect();
    assert!(
        missing.is_empty(),
        "froe's data store records Oak lacks: {missing:?}"
    );
    let added = ours.len() - seeded;
    assert!(added > 0, "the batch put no record in the data store");
    replaced_record_kept(&ours, &theirs);
    added
}

/// `createBinary` wrote the record of the value the same save replaced:
/// both data stores keep it.
fn replaced_record_kept(
    ours: &BTreeMap<String, (u64, u64)>,
    theirs: &BTreeMap<String, (u64, u64)>,
) {
    let content = bytes(18_000, 4);
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    content.hash(&mut hasher);
    let replaced = (content.len() as u64, hasher.finish());
    for (side, records) in [("froe", ours), ("Oak", theirs)] {
        assert!(
            records.values().any(|record| *record == replaced),
            "{side} kept no record of the binary the save replaced"
        );
    }
}

/// Copies a directory tree.
fn copy_tree(source: &Path, destination: &Path) {
    let _ = std::fs::remove_dir_all(destination);
    std::fs::create_dir_all(destination).expect("create the copy");
    let mut pending: Vec<PathBuf> = vec![source.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in std::fs::read_dir(&directory).expect("read the tree") {
            let path = entry.expect("read an entry").path();
            let target = destination.join(path.strip_prefix(source).expect("below the source"));
            if path.is_dir() {
                std::fs::create_dir_all(&target).expect("create a directory");
                pending.push(path);
            } else {
                std::fs::copy(&path, &target).expect("copy a file");
            }
        }
    }
}
