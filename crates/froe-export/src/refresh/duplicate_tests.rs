use super::{
    ParquetRefresh, RevisionWriter, TestDirectory, full_export, node_rows, property_rows, refresh,
    revise,
};
use froe::RecordIdentifier;
use froe::content::PropertyType;
use froe::writer::record_writer::ChildNodesToWrite;

// Oak encodes the lone UTF-16 surrogate as '?' in the stored string,
// but hashes the original UTF-16 name. A map can contain both this key
// and the ordinary "?abc" key. Traversal sees both as "?abc".
const JAVA_NAME: &str = "\u{1}Jde00006100620063";

fn namesake(writer: &mut RevisionWriter<'_>, value: &str) -> RecordIdentifier {
    let value = writer.property("value", PropertyType::String, value);
    let beyond_limit = writer.leaf(&[]);
    let nested = writer.child("beyond-limit", beyond_limit, &[value]);
    writer.child("nested", nested, &[])
}

fn content(
    writer: &mut RevisionWriter<'_>,
    normal: RecordIdentifier,
    java: Option<RecordIdentifier>,
    title: &str,
) -> RecordIdentifier {
    let mut children = vec![("?abc".to_owned(), normal)];
    if let Some(java) = java {
        children.push((JAVA_NAME.to_owned(), java));
    }
    let title = writer.property("title", PropertyType::String, title);
    let parent = writer.node(&[title], &ChildNodesToWrite::Many(children));
    let outside = writer.leaf(&[]);
    let content = writer.node(
        &[],
        &ChildNodesToWrite::Many(vec![
            ("parent".to_owned(), parent),
            ("outside".to_owned(), outside),
        ]),
    );
    writer.child("content", content, &[])
}

#[test]
fn a_refresh_preserves_duplicate_rows_as_namesakes_are_added_changed_and_removed() {
    let directory = TestDirectory::new("namesakes");
    let store = directory.store();
    let output = directory.export();
    let reference = directory.path.join("reference");
    let shallow = directory.path.join("shallow");
    let root = "/content";
    let depth = Some(3);
    let shallow_depth = Some(1);
    let mut original = None;
    revise(&store, |writer| {
        let normal = namesake(writer, "normal");
        original = Some(normal);
        content(writer, normal, None, "original")
    });
    let normal = original.expect("normal namesake was written");
    full_export(&store, root, depth, &output, None);
    full_export(&store, root, shallow_depth, &shallow, None);

    for (java_value, title, namesakes, title_changed) in [
        (Some("added"), "original", 2, false),
        (Some("changed"), "updated", 2, true),
        (None, "updated", 1, false),
    ] {
        revise(&store, |writer| {
            let java = java_value.map(|value| namesake(writer, value));
            content(writer, normal, java, title)
        });
        let revision = full_export(&store, root, depth, &reference, None);
        let outcome = refresh(&store, root, depth, &output);
        let expected_nodes = node_rows(&reference);
        assert_eq!(
            expected_nodes
                .iter()
                .filter(|row| row.path == "/content/parent/?abc/nested")
                .count(),
            namesakes
        );
        assert_eq!(node_rows(&output), expected_nodes, "{java_value:?}");
        assert_eq!(
            property_rows(&output),
            property_rows(&reference),
            "{java_value:?}"
        );
        assert_eq!(
            outcome,
            ParquetRefresh::Refreshed {
                revision: revision.clone(),
                ranges: 1,
                nodes: 1 + 2 * namesakes as u64,
            }
        );

        let shallow_outcome = refresh(&store, root, shallow_depth, &shallow);
        let expected = if title_changed {
            ParquetRefresh::Refreshed {
                revision,
                ranges: 1,
                nodes: 1,
            }
        } else {
            ParquetRefresh::Current { revision }
        };
        assert_eq!(shallow_outcome, expected);
    }
}
