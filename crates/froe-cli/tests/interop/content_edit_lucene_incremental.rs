//! Synchronous Lucene definitions updated batch by batch
//! (`write-index-lifecycle.md` §6.6): Oak's `DefaultIndexWriter` appends
//! a segment per commit, marks older segments' documents in `.del` files,
//! merges under `TieredMergePolicy`, drops a segment its deletes empty and
//! writes nothing when its editor makes no call; a definition with
//! `useInSuggest` rebuilds `:suggest-data` as `AnalyzingInfixSuggester`
//! does, from the near-real-time reader the commit opens.
//!
//! Both definitions cover one subtree, so every batch updates both. The
//! suggester's definition sets `suggestUpdateFrequencyMinutes` to 0, so
//! each commit that opens its writer rebuilds the suggester (the default
//! ten minutes would make every later batch of the run skip it).
//!
//! [`assert_directories_agree`] compares what the enumeration cannot see:
//! the directory's file names and canonicalized lengths — which segments,
//! `.del` generations and `segments_N` the commits left — and every file's
//! bytes, a `.si`'s clock and host JVM diagnostics aside ([`comparable`]).
//!
//! Oak's writer merges on a concurrent merge thread, so a merge that runs
//! before `close` — the suggester's near-real-time reader's, or one found
//! after a mid-session flush — can write different bytes as that thread
//! and Oak's interleave. froe writes the merge thread running ahead
//! (`index::lucene::incremental::merge`, "the merge thread's schedule").
//! The batches here are small, so no session flushes before `close`, and
//! every near-real-time merge they reach is of a kind whose two orders
//! write the same bytes (`Race.java`'s `pairmerge`/`mergeonly`) — they
//! passed while froe still refused the other kinds — so the byte
//! comparison holds for every schedule Oak runs. `dirListing`, whose
//! order the copier's timing can change, enters only as the set of names
//! the directory opens.

use std::collections::BTreeMap;

use super::*;

/// The definitions the cases add, by name (each a synchronous definition
/// [`crate::content_edit_lucene::SYNCHRONOUS`] enumerates).
pub(crate) const DEFINITIONS: &[&str] = &["incremental", "suggest"];

/// The definition with `useInSuggest`.
const SUGGEST: &str = "suggest";

fn root() -> String {
    format!("{EDITED}/lucene/incremental")
}

fn titled(name: &str, title: &str) -> String {
    format!(
        r#""{name}":{{"primaryType":"nt:unstructured","properties":{{"jcr:title":{}}}}}"#,
        string(title)
    )
}

/// A definition over [`root`] with `jcr:title` analyzed and
/// property-indexed, `suggest` adding `useInSuggest` and a zero update
/// interval.
fn definition(suggest: bool) -> String {
    let (property_extra, definition_extra) = if suggest {
        (
            r#","useInSuggest":{"type":"Boolean","value":true}"#,
            format!(r#","suggestUpdateFrequencyMinutes":{}"#, typed("Long", "0")),
        )
    } else {
        ("", String::new())
    };
    let rules = format!(
        concat!(
            r#""indexRules":{{"primaryType":"nt:unstructured","children":{{"nt:unstructured":{{"primaryType":"nt:unstructured","children":{{"properties":{{"primaryType":"nt:unstructured","children":{{"#,
            r#""title":{{"primaryType":"nt:unstructured","properties":{{"name":{{"type":"String","value":"jcr:title"}},"propertyIndex":{{"type":"Boolean","value":true}},"analyzed":{{"type":"Boolean","value":true}}{}}}}}"#,
            r#"}}}}}}}}}}}}"#
        ),
        property_extra
    );
    format!(
        r#""primaryType":"oak:QueryIndexDefinition","properties":{{"type":{},"compatVersion":{},"includedPaths":{}{definition_extra}}},"children":{{{rules}}}"#,
        string("lucene"),
        typed("Long", "2"),
        typed_values("String", &format!("\"{}\"", root()))
    )
}

/// The cases, in order: each depends on the segments the earlier ones
/// left.
pub(crate) fn run(r: &mut Runner) {
    let starting: Vec<String> = ["a", "b", "c"]
        .iter()
        .map(|name| titled(name, &format!("hello {name} world")))
        .collect();
    let mut start = vec![add_with(
        &root(),
        &format!(
            r#""primaryType":"nt:unstructured","children":{{{}}}"#,
            starting.join(",")
        ),
    )];
    for name in DEFINITIONS {
        start.push(add_with(
            &crate::content_edit_lucene::synchronous_path(name),
            &definition(*name == SUGGEST),
        ));
    }
    r.run(&Case::saved("LI-start", &start));
    // An update: a segment for the new document, `_0_1.del` for the old.
    r.run(&Case::saved(
        "LI-update",
        &[set(
            &format!("{}/a", root()),
            "jcr:title",
            &string("brave new world"),
        )],
    ));
    // A delete alone: no segment, the next `.del` generation.
    r.run(&Case::saved(
        "LI-delete",
        &[remove(&format!("{}/b", root()))],
    ));
    // A node no rule indexes: the editor makes no call, so neither writer
    // opens and nothing under the definitions moves.
    r.run(&Case::saved(
        "LI-no-write",
        &[add(&format!("{}/unindexed", root()), "oak:Unstructured")],
    ));
    // A segment a commit at a time, until `TieredMergePolicy` merges.
    for index in 0..11 {
        r.run(&Case::saved(
            &format!("LI-append-{index}"),
            &[add_with(
                &format!("{}/n{index}", root()),
                &format!(
                    r#""primaryType":"nt:unstructured","properties":{{"jcr:title":{}}}"#,
                    string(&format!("zebra number {index} hello"))
                ),
            )],
        ));
    }
    // The last append's segment holds one document: deleting it empties
    // the segment, which the commit drops; with the update below, the
    // suggester's reader opens over segments the merge has not reached.
    r.run(&Case::saved(
        "LI-delete-empties",
        &[
            remove(&format!("{}/n10", root())),
            set(
                &format!("{}/n3", root()),
                "jcr:title",
                &string("okapi replaced"),
            ),
        ],
    ));
    // Deletes across the merged segment.
    r.run(&Case::saved(
        "LI-delete-many",
        &[
            remove(&format!("{}/n0", root())),
            remove(&format!("{}/n1", root())),
            remove(&format!("{}/n2", root())),
            remove(&format!("{}/c", root())),
        ],
    ));
    r.run(&Case::saved("LI-large-segment", &large_segment()));
    // The session's settings read as `ConfigUtil` reads them: a STRING
    // interval converts (`Math.toIntExact(getValue(LONG))`), and the
    // policy's name matches `equalsIgnoreCase` — `ı` upper-cases to `I`,
    // so this is `CommitMitigatingTieredMergePolicy`. The commits after
    // write under both.
    let suggest = crate::content_edit_lucene::synchronous_path(SUGGEST);
    r.run(&Case::saved(
        "LI-settings-as-config-util-reads-them",
        &[
            set(&suggest, "mergePolicy", &string("Mıtigated")),
            set(&suggest, "suggestUpdateFrequencyMinutes", &string("0")),
        ],
    ));
    for index in 0..3 {
        r.run(&Case::saved(
            &format!("LI-after-settings-{index}"),
            &[
                add_with(
                    &format!("{}/s{index}", root()),
                    &format!(
                        r#""primaryType":"nt:unstructured","properties":{{"jcr:title":{}}}"#,
                        string(&format!("quagga {index} hello"))
                    ),
                ),
                remove(&format!("{}/n{}", root(), 4 + index)),
            ],
        ));
    }
}

/// A first commit whose segment file outgrows one 256 KiB bulk segment, a
/// save boundary, and a commit whose incremental session reads that file
/// back: 100 000 distinct terms over 400 nodes, each title short.
fn large_segment() -> Vec<String> {
    let mut batch: Vec<String> = (0..400_u32)
        .map(|node| {
            let words: Vec<String> = (node * 250..(node + 1) * 250)
                .map(|word| {
                    let mut value = word.wrapping_mul(2_654_435_761);
                    (0..7)
                        .map(|_| {
                            let letter = char::from(b'a' + (value % 26) as u8);
                            value /= 26;
                            letter
                        })
                        .collect()
                })
                .collect();
            add_with(
                &format!("{}/large{node}", root()),
                &format!(
                    r#""primaryType":"nt:unstructured","properties":{{"jcr:title":{}}}"#,
                    string(&words.join(" "))
                ),
            )
        })
        .collect();
    batch.push(copy(
        &format!("{}/large0", root()),
        &format!("{}/copied", root()),
    ));
    batch.push(add_with(
        &format!("{}/later", root()),
        &format!(
            r#""primaryType":"nt:unstructured","properties":{{"jcr:title":{}}}"#,
            string("okapi after the boundary")
        ),
    ));
    batch
}

/// One directory of a definition, read through `OakDirectory`: each file
/// by name, with its bytes.
pub(crate) fn read_directory(
    store: &Path,
    definition_path: &str,
    child: &str,
) -> BTreeMap<String, Vec<u8>> {
    use std::io::Read as _;

    let repository = froe::Repository::open(store).expect("open the store");
    let node = repository
        .node_at_path(definition_path)
        .expect("resolve the definition")
        .unwrap_or_else(|| panic!("{definition_path} is not in the store"));
    let definition =
        froe::index::IndexDefinition::read(&node, definition_path).expect("model the definition");
    let Some(directory) =
        froe::index::lucene::OakDirectory::open(&repository, &node, &definition, child)
            .expect("open the directory")
    else {
        return BTreeMap::new();
    };
    directory
        .file_names()
        .iter()
        .map(|name| {
            let mut bytes = Vec::new();
            directory
                .file(name)
                .expect("open a file")
                .reader()
                .read_to_end(&mut bytes)
                .expect("read a file");
            (name.clone(), bytes)
        })
        .collect()
}

/// `bytes` of the file `name` as froe's and Oak's must agree: a segment
/// descriptor (`.si`) with its variable clock and host JVM diagnostics
/// (`timestamp`, `os.version`, `os.arch`) normalized to a canonical empty
/// string. `timestamp` is `System.currentTimeMillis()` when Oak's
/// `IndexWriter` flushed the segment (`IndexWriter.setDiagnostics`), and
/// `os.version` / `os.arch` come from the container host kernel (`uname -r`)
/// and architecture, whose lengths vary across Linux hosts (e.g. macOS Podman
/// VM vs CI runners). Every other byte — of the `.si`, `.cfs`, `.cfe` and
/// `segments_N` included — is Oak's.
pub(crate) fn comparable(name: &str, bytes: &[u8]) -> Vec<u8> {
    let mut bytes = bytes.to_vec();
    if std::path::Path::new(name)
        .extension()
        .is_some_and(|extension| extension == "si")
    {
        // `writeStringStringMap`: the key, then the value, each a `VInt`
        // length (below 128 here) and its UTF-8.
        let keys: [&[u8]; 3] = [b"\x09timestamp", b"\x0aos.version", b"\x07os.arch"];
        for key in keys {
            if let Some(at) = bytes.windows(key.len()).position(|window| window == key) {
                let len_at = at + key.len();
                let length = usize::from(bytes[len_at]);
                bytes.splice(len_at..=len_at + length, [0]);
            }
        }
    }
    bytes
}

/// `definition_path`'s `:data` holds the files Oak's holds: the same names
/// and canonicalized lengths, and the same bytes, a `.si`'s variable clock
/// and host JVM diagnostics aside. Returns how many files were compared.
pub(crate) fn assert_data_agrees(
    froe_store: &Path,
    oak_store: &Path,
    definition_path: &str,
) -> usize {
    let theirs = read_directory(oak_store, definition_path, ":data");
    let ours = read_directory(froe_store, definition_path, ":data");
    let shape = |files: &BTreeMap<String, Vec<u8>>| -> Vec<(String, usize)> {
        files
            .iter()
            .map(|(file, bytes)| (file.clone(), comparable(file, bytes).len()))
            .collect()
    };
    assert!(!theirs.is_empty(), "{definition_path}: Oak wrote no :data");
    assert_eq!(
        shape(&ours),
        shape(&theirs),
        "{definition_path}/:data: froe's files (left) are not Oak's (right)"
    );
    for (file, bytes) in &ours {
        assert!(
            comparable(file, bytes) == comparable(file, &theirs[file]),
            "{definition_path}/:data/{file}: froe's bytes differ from Oak's"
        );
    }
    ours.len()
}

/// `:suggest-data/lastUpdated` of `definition_path`, as its value reads.
fn suggest_updated(store: &Path, definition_path: &str) -> Option<String> {
    let repository = froe::Repository::open(store).expect("open the store");
    let node = repository
        .node_at_path(&format!("{definition_path}/:suggest-data"))
        .expect("resolve :suggest-data")?;
    let property = node.property("lastUpdated").expect("read lastUpdated")?;
    Some(format!("{:?}", property.values))
}

/// Each definition's `:data` and `:suggest-data` hold the files Oak's hold:
/// the same names and canonicalized lengths, and the same bytes where no
/// clock or host JVM diagnostic enters. Returns how many files were compared.
pub(crate) fn assert_directories_agree(froe_store: &Path, oak_store: &Path) -> usize {
    let mut compared = 0;
    for name in DEFINITIONS {
        let path = crate::content_edit_lucene::synchronous_path(name);
        for child in [":data", ":suggest-data"] {
            let theirs = read_directory(oak_store, &path, child);
            let ours = read_directory(froe_store, &path, child);
            let shape = |files: &BTreeMap<String, Vec<u8>>| -> Vec<(String, usize)> {
                files
                    .iter()
                    .map(|(file, bytes)| (file.clone(), comparable(file, bytes).len()))
                    .collect()
            };
            assert_eq!(
                shape(&ours),
                shape(&theirs),
                "{path}/{child}: froe's files (left) are not Oak's (right)"
            );
            for (file, bytes) in &ours {
                assert!(
                    comparable(file, bytes) == comparable(file, &theirs[file]),
                    "{path}/{child}/{file}: froe's bytes differ from Oak's"
                );
            }
            compared += ours.len();
        }
        assert_eq!(
            suggest_updated(froe_store, &path),
            suggest_updated(oak_store, &path),
            "{path}: :suggest-data/lastUpdated differs"
        );
    }
    let suggest = crate::content_edit_lucene::synchronous_path(SUGGEST);
    assert!(
        !read_directory(oak_store, &suggest, ":suggest-data").is_empty(),
        "{suggest}: Oak built no suggester, so the cases say nothing about it"
    );
    compared
}
