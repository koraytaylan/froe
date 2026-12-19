//! `froe get`: surgical reads in the edit format, against the head, a
//! checkpoint and an earlier revision.

use froe::content::property::PropertyType;
use froe::writer::commit::{create_checkpoint, replace_content_root};
use froe::writer::content_edit::{BinarySource, TypedValue, parse_node_spec, parse_property};
use froe::writer::record_writer::{
    PropertyToWrite, PropertyValuesToWrite, sort_properties_for_template,
};

use super::*;

/// Writes a content root holding `/content/page` (title, tags, count, a
/// binary, a hidden property) with one child, and returns its record.
fn write_content_root(
    store: &WritableRepository,
    title: &str,
) -> froe::segment::record::RecordIdentifier {
    let generation = store.writing_generation().expect("generation");
    let mut writer = store.record_writer(generation);
    let title = writer.write_string(title).expect("title");
    let first = writer.write_string("a").expect("tag");
    let second = writer.write_string("b").expect("tag");
    let count = writer.write_string("42").expect("count");
    let data = writer.write_binary_content(b"binary!").expect("binary");
    let hidden = writer.write_string("x").expect("hidden");
    let mut properties = vec![
        PropertyToWrite {
            name: "jcr:title".to_owned(),
            property_type: PropertyType::String,
            values: PropertyValuesToWrite::Single(title),
        },
        PropertyToWrite {
            name: "tags".to_owned(),
            property_type: PropertyType::String,
            values: PropertyValuesToWrite::Multiple(vec![first, second]),
        },
        PropertyToWrite {
            name: "count".to_owned(),
            property_type: PropertyType::Long,
            values: PropertyValuesToWrite::Single(count),
        },
        PropertyToWrite {
            name: "data".to_owned(),
            property_type: PropertyType::Binary,
            values: PropertyValuesToWrite::Single(data),
        },
        PropertyToWrite {
            name: ":hidden".to_owned(),
            property_type: PropertyType::String,
            values: PropertyValuesToWrite::Single(hidden),
        },
    ];
    sort_properties_for_template(&mut properties);
    let child = writer
        .write_node(Some("nt:unstructured"), &[], &ChildNodesToWrite::Zero, &[])
        .expect("child");
    let page = writer
        .write_node(
            Some("nt:unstructured"),
            &["mix:title".to_owned()],
            &ChildNodesToWrite::One {
                name: "child".to_owned(),
                node: child,
            },
            &properties,
        )
        .expect("page");
    let content = writer
        .write_node(
            Some("nt:folder"),
            &[],
            &ChildNodesToWrite::One {
                name: "page".to_owned(),
                node: page,
            },
            &[],
        )
        .expect("content");
    let root = writer
        .write_node(
            None,
            &[],
            &ChildNodesToWrite::One {
                name: "content".to_owned(),
                node: content,
            },
            &[],
        )
        .expect("root");
    writer.finish().expect("finish");
    root
}

/// Publishes a first head whose content root is `root`, and returns it.
fn write_first_head(
    store: &WritableRepository,
    root: froe::segment::record::RecordIdentifier,
) -> String {
    let generation = store.writing_generation().expect("generation");
    let mut writer = store.record_writer(generation);
    let head = writer
        .write_node(
            None,
            &[],
            &ChildNodesToWrite::One {
                name: "root".to_owned(),
                node: root,
            },
            &[],
        )
        .expect("super root");
    writer.finish().expect("finish");
    let previous = store.head();
    assert!(store.compare_and_set_head(previous, head));
    store.flush().expect("flush");
    head.to_string()
}

struct Store {
    _directory: TestDirectory,
    path: std::path::PathBuf,
    checkpoint: String,
    first_revision: String,
}

/// A store whose first revision titles the page "First", checkpointed,
/// and whose head titles it "Second".
fn store(name: &str) -> Store {
    let directory = TestDirectory::new(name);
    let path = directory.path.join("segmentstore");
    std::fs::create_dir_all(&path).expect("create store directory");
    let store = WritableRepository::open(&path).expect("open");
    let first = write_content_root(&store, "First");
    let first_revision = write_first_head(&store, first);
    let checkpoint = create_checkpoint(&store, 3_600_000, &[]).expect("checkpoint");
    let second = write_content_root(&store, "Second");
    replace_content_root(&store, second).expect("replace the content root");
    store.close().expect("close");
    Store {
        _directory: directory,
        path,
        checkpoint,
        first_revision,
    }
}

fn get(store: &Store, arguments: &[&str]) -> (bool, String, String) {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_froe"))
        .arg("get")
        .arg(&store.path)
        .args(arguments)
        .output()
        .expect("run froe get");
    (
        output.status.success(),
        String::from_utf8(output.stdout).expect("utf-8 stdout"),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn title_of(line: &str) -> TypedValue {
    let node = parse_node_spec(line.trim_end()).expect("get output parses as a node");
    node.properties
        .iter()
        .find(|(name, _)| name == "jcr:title")
        .expect("title")
        .1
        .values()[0]
        .clone()
}

#[test]
pub(crate) fn get_prints_a_node_that_parses_back_in_the_edit_format() {
    let store = store("get-node");
    let (success, stdout, stderr) = get(&store, &["/content/page"]);
    assert!(success, "{stderr}");
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    let node = parse_node_spec(stdout.trim_end()).expect("parses");
    assert_eq!(node.primary_type.as_deref(), Some("nt:unstructured"));
    assert_eq!(node.mixins, ["mix:title"]);
    assert!(node.children.is_empty(), "depth 0 prints no children");
    let names: Vec<&str> = node
        .properties
        .iter()
        .map(|(name, _)| name.as_str())
        .collect();
    assert!(!names.contains(&":hidden"), "{names:?}");
    assert_eq!(title_of(&stdout), TypedValue::String("Second".to_owned()));
    let data = &node
        .properties
        .iter()
        .find(|(name, _)| name == "data")
        .expect("data")
        .1;
    assert!(matches!(
        data.values(),
        [TypedValue::Binary(BinarySource::Preserved {
            length: 7,
            ..
        })]
    ));

    let (success, stdout, _) = get(&store, &["/content/page", "--depth", "1"]);
    assert!(success);
    let node = parse_node_spec(stdout.trim_end()).expect("parses");
    assert_eq!(node.children.len(), 1);
    assert_eq!(node.children[0].0, "child");
}

#[test]
pub(crate) fn get_prints_one_property() {
    let store = store("get-property");
    let (success, stdout, stderr) = get(&store, &["/content/page/@tags"]);
    assert!(success, "{stderr}");
    let property = parse_property(stdout.trim_end()).expect("parses");
    assert!(property.is_multiple());
    assert_eq!(property.property_type(), PropertyType::String);
    assert_eq!(
        property.values(),
        [
            TypedValue::String("a".to_owned()),
            TypedValue::String("b".to_owned())
        ]
    );
    let (success, stdout, _) = get(&store, &["/content/page/@count"]);
    assert!(success);
    assert_eq!(stdout, "{\"type\":\"Long\",\"value\":42}\n");
}

#[test]
pub(crate) fn get_reads_a_checkpoint_and_an_earlier_revision() {
    let store = store("get-retained");
    let (success, stdout, stderr) = get(
        &store,
        &["/content/page", "--checkpoint", &store.checkpoint],
    );
    assert!(success, "{stderr}");
    assert_eq!(title_of(&stdout), TypedValue::String("First".to_owned()));
    let (success, stdout, stderr) = get(
        &store,
        &["/content/page", "--revision", &store.first_revision],
    );
    assert!(success, "{stderr}");
    assert_eq!(title_of(&stdout), TypedValue::String("First".to_owned()));
}

#[test]
pub(crate) fn get_fails_with_a_message_for_what_is_not_there() {
    let store = store("get-missing");
    for arguments in [
        &["/content/absent"][..],
        &["/content/page/@absent"],
        &["/content/page/@:hidden"],
        &["content/page"],
        &["/content/page", "--checkpoint", "no-such-checkpoint"],
        &["/content/page", "--revision", "not-a-record"],
    ] {
        let (success, stdout, stderr) = get(&store, arguments);
        assert!(!success, "{arguments:?} must fail");
        assert!(stdout.is_empty(), "{arguments:?} printed {stdout}");
        assert!(stderr.starts_with("froe: "), "{arguments:?}: {stderr}");
    }
}

fn independent_crc32(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let low_bit_mask = 0u32.wrapping_sub(crc & 1);
            crc = (crc >> 1) ^ (0xedb8_8320 & low_bit_mask);
        }
    }
    !crc
}

fn patch_node_child_to_self(
    entry_data: &mut [u8],
    content_id: froe::segment::record::RecordIdentifier,
    child_id: froe::segment::record::RecordIdentifier,
) {
    let seg_ref_count = i32::from_be_bytes(entry_data[10..14].try_into().unwrap()) as usize;
    let record_count = i32::from_be_bytes(entry_data[18..22].try_into().unwrap()) as usize;
    let table_start = 32 + seg_ref_count * 16;
    let mut content_pos = None;
    for index in 0..record_count {
        let base = table_start + index * 9;
        let rec_num = u32::from_be_bytes(entry_data[base..base + 4].try_into().unwrap());
        if rec_num == content_id.record_number {
            let offset =
                u32::from_be_bytes(entry_data[base + 5..base + 9].try_into().unwrap()) as usize;
            content_pos = Some(entry_data.len() - (262_144 - offset));
            break;
        }
    }
    let pos = content_pos.expect("content record in table");
    let expected_child_slot = [0u8, 0u8]
        .into_iter()
        .chain(child_id.record_number.to_be_bytes())
        .collect::<Vec<_>>();
    assert_eq!(
        &entry_data[pos + 12..pos + 18],
        expected_child_slot.as_slice(),
        "child slot mismatch"
    );
    entry_data[pos + 14..pos + 18].copy_from_slice(&content_id.record_number.to_be_bytes());
}

fn patch_tar_segment_to_self_cycle(
    tar_path: &std::path::Path,
    content_id: froe::segment::record::RecordIdentifier,
    child_id: froe::segment::record::RecordIdentifier,
) {
    let tar_bytes = std::fs::read(tar_path).expect("read tar");
    let target_prefix = content_id.segment.to_string();
    let mut new_tar = Vec::new();
    let mut cursor = 0usize;
    let mut patched_target = false;
    while cursor + 512 <= tar_bytes.len() {
        let header_slice = &tar_bytes[cursor..cursor + 512];
        if header_slice.iter().all(|&b| b == 0) {
            break;
        }
        let raw_name = &header_slice[..100];
        let name_end = raw_name.iter().position(|&b| b == 0).unwrap_or(100);
        let entry_name = std::str::from_utf8(&raw_name[..name_end]).expect("tar entry name");
        let size_octal = std::str::from_utf8(&header_slice[124..135])
            .expect("octal size")
            .trim_matches(['\0', ' ']);
        let entry_size = usize::from_str_radix(size_octal, 8).expect("parse tar entry size");
        let padded_size = entry_size.div_ceil(512) * 512;
        let data_start = cursor + 512;
        let mut entry_data = tar_bytes[data_start..data_start + entry_size].to_vec();
        cursor = data_start + padded_size;

        // Skip tar metadata files (.idx, .gph, .cfa) so the patched segment CRC is read cleanly.
        if std::path::Path::new(entry_name)
            .extension()
            .is_some_and(|ext| {
                ext.eq_ignore_ascii_case("idx")
                    || ext.eq_ignore_ascii_case("gph")
                    || ext.eq_ignore_ascii_case("cfa")
            })
        {
            continue;
        }

        let mut header = header_slice.to_vec();
        if entry_name.starts_with(&target_prefix) {
            patch_node_child_to_self(&mut entry_data, content_id, child_id);
            let updated_name = format!(
                "{}.{:08x}",
                content_id.segment,
                independent_crc32(&entry_data)
            );
            header[..100].fill(0);
            header[..updated_name.len()].copy_from_slice(updated_name.as_bytes());
            header[148..156].copy_from_slice(b"        ");
            let header_checksum: u32 = header.iter().map(|&byte| u32::from(byte)).sum();
            header[148..156].copy_from_slice(format!("{header_checksum:06o}\0 ").as_bytes());
            patched_target = true;
        }

        new_tar.extend_from_slice(&header);
        new_tar.extend_from_slice(&entry_data);
        new_tar.resize(new_tar.len() + (padded_size - entry_size), 0);
    }
    assert!(patched_target, "target segment entry must exist in tar");
    new_tar.extend_from_slice(&[0u8; 1024]);
    std::fs::write(tar_path, new_tar).expect("write cyclic tar");
}

#[test]
pub(crate) fn tree_refuses_cyclic_content() {
    let directory = TestDirectory::new("tree-cycle");
    let store_path = directory.path.join("segmentstore");
    std::fs::create_dir_all(&store_path).expect("create store directory");

    let (content_id, child_id) = {
        let store = WritableRepository::open(&store_path).expect("open");
        let generation = store.writing_generation().expect("generation");
        let mut writer = store.record_writer(generation);
        let child = writer
            .write_node(None, &[], &ChildNodesToWrite::Zero, &[])
            .expect("child");
        let content = writer
            .write_node(
                None,
                &[],
                &ChildNodesToWrite::One {
                    name: "loop".to_owned(),
                    node: child,
                },
                &[],
            )
            .expect("content");
        let root = writer
            .write_node(
                None,
                &[],
                &ChildNodesToWrite::One {
                    name: "content".to_owned(),
                    node: content,
                },
                &[],
            )
            .expect("root");
        let head = writer
            .write_node(
                None,
                &[],
                &ChildNodesToWrite::One {
                    name: "root".to_owned(),
                    node: root,
                },
                &[],
            )
            .expect("super root");
        writer.finish().expect("finish");
        let prev = store.head();
        assert!(store.compare_and_set_head(prev, head));
        store.flush().expect("flush");
        store.close().expect("close");
        (content, child)
    };

    assert_eq!(content_id.segment, child_id.segment);
    patch_tar_segment_to_self_cycle(&store_path.join("data00000a.tar"), content_id, child_id);

    let run = std::process::Command::new(env!("CARGO_BIN_EXE_froe"))
        .args([
            "tree",
            store_path.to_str().expect("store path"),
            "/content",
            "--depth",
            "5",
        ])
        .output()
        .expect("run froe tree");

    assert!(
        !run.status.success(),
        "cyclic tree must fail instead of looping, stdout:\n{}",
        String::from_utf8_lossy(&run.stdout)
    );
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(
        stderr.contains("own ancestor"),
        "expected cycle error, got stderr: {stderr}"
    );
}

#[test]
fn inspection_limits_stop_in_document_order() {
    let store = store("inspection-limits");
    let inspect = |command: &str, limit: &str| {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_froe"))
            .arg(command)
            .arg(&store.path)
            .args(["/content", "--limit", limit])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    assert_eq!(inspect("tree", "0"), "");
    assert_eq!(
        inspect("tree", "2"),
        "/content  [nt:folder]\n  page  [nt:unstructured]\n"
    );
    let properties = inspect("node", "0");
    assert!(properties.contains("nt:folder"));
    assert!(!properties.contains("child "));
    assert!(inspect("node", "1").starts_with(&format!("{properties}child             page  ")));
}

#[test]
pub(crate) fn get_refuses_oversized_escaped_snapshots_without_partial_stdout() {
    let directory = TestDirectory::new("get-line-budget");
    let path = directory.path.join("segmentstore");
    std::fs::create_dir_all(&path).expect("create store directory");
    let writable = WritableRepository::open(&path).expect("open");
    let generation = writable.writing_generation().expect("generation");
    let mut writer = writable.record_writer(generation);
    // Each control character occupies six bytes in the edit format. Use a
    // shared value record so the fixture stays small even after expansion.
    let value = writer.write_string(&"\0".repeat(64 * 1024)).expect("value");
    let root = writer
        .write_node(
            None,
            &[],
            &ChildNodesToWrite::Zero,
            &[PropertyToWrite {
                name: "value".to_owned(),
                property_type: PropertyType::String,
                values: PropertyValuesToWrite::Multiple(vec![value; 180]),
            }],
        )
        .expect("root");
    writer.finish().expect("finish");
    let first_revision = write_first_head(&writable, root);
    writable.close().expect("close");
    let store = Store {
        _directory: directory,
        path,
        checkpoint: String::new(),
        first_revision,
    };
    for target in ["/", "/@value"] {
        let (success, stdout, stderr) = get(&store, &[target]);
        assert!(!success, "accepted oversized {target}");
        assert!(stdout.is_empty(), "wrote partial snapshot for {target}");
        assert!(
            stderr.contains("snapshot exceeds the edit format limit"),
            "{stderr}"
        );
    }
}

#[test]
fn get_batches_preserve_order_repetitions_and_selected_revision() {
    let store = store("get-batch");
    let page = "/content/page";
    let title = "/content/page/@jcr:title";
    for flags in [
        &[][..],
        &["--checkpoint", store.checkpoint.as_str()],
        &["--revision", store.first_revision.as_str()],
    ] {
        let (ok, node, err) = get(&store, &[&[page], flags].concat());
        assert!(ok, "{err}");
        let (ok, property, err) = get(&store, &[&[title], flags].concat());
        assert!(ok, "{err}");
        let (ok, batch, err) = get(&store, &[&[title, page, title], flags].concat());
        assert!(ok, "{err}");
        assert_eq!(batch, format!("{property}{node}{property}"));
        let (ok, batch, err) = get(
            &store,
            &[&[page, page, "--property", "jcr:title"], flags].concat(),
        );
        assert!(ok, "{err}");
        assert_eq!(batch, property.repeat(2));
    }
    let (ok, prefix, err) = get(&store, &[title, "/missing", page]);
    assert!(!ok);
    assert!(err.contains("/missing"), "{err}");
    assert_eq!(prefix, get(&store, &[title]).1);
}
