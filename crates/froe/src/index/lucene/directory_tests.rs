//! `OakDirectory::open_with_data_store`: external index-file chunks read
//! from the `FileDataStore` `froe query --data-store` names, and the
//! `R-query-external-blob` refusal of a blob in any other store.

use super::*;
use crate::content::property::PropertyType;
use crate::writer::memory_segments::MemorySegments;
use crate::writer::record_writer::{
    ChildNodesToWrite, PropertyToWrite, PropertyValuesToWrite, RecordWriter,
    sort_properties_for_template,
};

/// The sixteen key bytes every stored chunk ends in, and their hex.
const KEY: [u8; 16] = [0xA5; 16];
const KEY_HEX: &str = "a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5";

/// A file's bytes: long enough that Oak would keep it as a record.
fn payload() -> Vec<u8> {
    (0..5000u32).map(|at| (at * 31 % 251) as u8).collect()
}

/// `content` with the key appended, as `OakDirectory` stores a blob.
fn keyed(content: &[u8]) -> Vec<u8> {
    [content, &KEY].concat()
}

/// A scratch data store root, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("froe-oak-directory-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Scratch(root)
    }

    /// Places `content` as plan 0012's data store does
    /// (`root/id[0..2]/id[2..4]/id[4..6]/id`) and returns its id
    /// (`sha256#length`) and record path.
    fn add_record(&self, content: &[u8]) -> (String, PathBuf) {
        let mut sha = crate::sha256::Sha256::new();
        sha.update(content);
        let name = crate::sha256::lower_hex(&sha.finish());
        let directory = self.0.join(&name[0..2]).join(&name[2..4]).join(&name[4..6]);
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join(&name);
        std::fs::write(&path, content).unwrap();
        (format!("{name}#{}", content.len()), path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// How a file node's `jcr:data` is written.
enum Data<'a> {
    Inline(&'a [u8]),
    External(&'a str),
    ExternalChunks(&'a [&'a str], i64),
}

fn string(writer: &mut RecordWriter<MemorySegments>, name: &str, value: &str) -> PropertyToWrite {
    PropertyToWrite {
        name: name.to_owned(),
        property_type: PropertyType::String,
        values: PropertyValuesToWrite::Single(writer.write_string(value).unwrap()),
    }
}

fn node(
    writer: &mut RecordWriter<MemorySegments>,
    mut properties: Vec<PropertyToWrite>,
    children: Vec<(String, RecordIdentifier)>,
) -> RecordIdentifier {
    sort_properties_for_template(&mut properties);
    let children = match children.len() {
        0 => ChildNodesToWrite::Zero,
        1 => {
            let (name, node) = children.into_iter().next().unwrap();
            ChildNodesToWrite::One { name, node }
        }
        _ => ChildNodesToWrite::Many(children),
    };
    writer
        .write_node(Some("nt:unstructured"), &[], &children, &properties)
        .unwrap()
}

/// A super-root holding `/lucene` with `:data` holding `files`.
fn store(files: &[(&str, Data<'_>)]) -> (MemorySegments, RecordIdentifier) {
    let mut writer = crate::writer::content_edit::fixture::writer();
    let mut file_nodes = Vec::new();
    for (name, data) in files {
        let mut properties = vec![string(&mut writer, UNIQUE_KEY_PROPERTY, KEY_HEX)];
        let values = match data {
            Data::Inline(content) => {
                PropertyValuesToWrite::Single(writer.write_binary_content(&keyed(content)).unwrap())
            }
            Data::External(identifier) => PropertyValuesToWrite::Single(
                writer.write_external_binary_identifier(identifier).unwrap(),
            ),
            Data::ExternalChunks(identifiers, blob_size) => {
                let blob_size = writer.write_string(&blob_size.to_string()).unwrap();
                properties.push(PropertyToWrite {
                    name: BLOB_SIZE_PROPERTY.to_owned(),
                    property_type: PropertyType::Long,
                    values: PropertyValuesToWrite::Single(blob_size),
                });
                PropertyValuesToWrite::Multiple(
                    identifiers
                        .iter()
                        .map(|identifier| {
                            writer.write_external_binary_identifier(identifier).unwrap()
                        })
                        .collect(),
                )
            }
        };
        properties.push(PropertyToWrite {
            name: DATA_PROPERTY.to_owned(),
            property_type: PropertyType::Binary,
            values,
        });
        file_nodes.push((
            (*name).to_owned(),
            node(&mut writer, properties, Vec::new()),
        ));
    }
    let data = node(&mut writer, Vec::new(), file_nodes);
    let type_property = vec![string(&mut writer, "type", "lucene")];
    let definition = node(&mut writer, type_property, vec![(":data".to_owned(), data)]);
    let head = node(
        &mut writer,
        Vec::new(),
        vec![("lucene".to_owned(), definition)],
    );
    (writer.finish().unwrap(), head)
}

/// Opens `/lucene/:data` reading external chunks from `data_store` and
/// reads `file` whole.
fn read(
    segments: &MemorySegments,
    head: RecordIdentifier,
    data_store: Option<&Path>,
    file: &str,
) -> IndexResult<Vec<u8>> {
    let node = NodeState::new(segments, head)
        .child_node("lucene")
        .unwrap()
        .unwrap();
    let definition = IndexDefinition::read(&node, "/lucene").unwrap();
    let directory =
        OakDirectory::open_with_data_store(segments, &node, &definition, ":data", data_store)?
            .unwrap();
    let file = directory.file(file)?;
    let mut bytes = Vec::new();
    file.reader().read_to_end(&mut bytes).map_err(io_to_index)?;
    assert_eq!(bytes.len() as u64, file.length());
    Ok(bytes)
}

#[test]
fn an_external_index_file_reads_from_the_named_file_data_store_as_inline_does() {
    let scratch = Scratch::new("reads");
    let content = payload();
    let (identifier, _) = scratch.add_record(&keyed(&content));
    let (first, _) = scratch.add_record(&keyed(&content[..4096]));
    let (last, _) = scratch.add_record(&keyed(&content[4096..]));
    let (segments, head) = store(&[
        ("inline.cfs", Data::Inline(&content)),
        ("external.cfs", Data::External(&identifier)),
        ("buffered.cfs", Data::ExternalChunks(&[&first, &last], 4096)),
    ]);
    let root = Some(scratch.0.as_path());
    let inline = read(&segments, head, root, "inline.cfs").unwrap();
    assert_eq!(inline, content);
    assert_eq!(read(&segments, head, root, "external.cfs").unwrap(), inline);
    assert_eq!(read(&segments, head, root, "buffered.cfs").unwrap(), inline);
}

#[test]
fn an_s3_or_azure_index_file_is_refused_by_name() {
    let scratch = Scratch::new("refused");
    let elsewhere = Scratch::new("refused-elsewhere");
    let (identifier, _) = elsewhere.add_record(&keyed(&payload()));
    let (segments, head) = store(&[("_0.cfs", Data::External(&identifier))]);
    // No data store named, and a named one without the record: both are a
    // blob store froe cannot read, whatever the thread's batch names.
    let _scope = crate::index::lucene::documents::custom_analyzers::with_data_store(None);
    for data_store in [None, Some(scratch.0.as_path())] {
        match read(&segments, head, data_store, "_0.cfs") {
            Err(IndexError::Refused { path, rule, reason }) => {
                assert_eq!(rule, QUERY_EXTERNAL_BLOB_RULE);
                assert_eq!(path, "/lucene");
                assert!(reason.contains(&identifier), "{reason}");
            }
            other => panic!("expected the named refusal, got {other:?}"),
        }
    }
    assert_eq!(
        read(&segments, head, Some(elsewhere.0.as_path()), "_0.cfs").unwrap(),
        payload()
    );
}

#[cfg(unix)]
#[test]
fn a_record_linked_outside_the_data_store_is_refused() {
    let scratch = Scratch::new("linked");
    let outside = Scratch::new("linked-outside");
    let content = keyed(&payload());
    let (identifier, record) = scratch.add_record(&content);
    let target = outside.0.join("record");
    std::fs::write(&target, &content).unwrap();
    std::fs::remove_file(&record).unwrap();
    std::os::unix::fs::symlink(&target, &record).unwrap();
    let (segments, head) = store(&[("_0.cfs", Data::External(&identifier))]);
    match read(&segments, head, Some(scratch.0.as_path()), "_0.cfs") {
        Err(IndexError::Record(crate::Error::InvalidFormat { details })) => {
            assert!(details.contains("outside the data store"), "{details}");
        }
        other => panic!("expected a malformed record, got {other:?}"),
    }
}

#[test]
fn a_missing_data_store_directory_is_an_error() {
    let scratch = Scratch::new("missing");
    let (segments, head) = store(&[("_0.cfs", Data::Inline(b"x"))]);
    let absent = scratch.0.join("absent");
    assert!(read(&segments, head, Some(&absent), "_0.cfs").is_err());
}
