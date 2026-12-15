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
    (sibling_name, sibling): (&str, RecordIdentifier),
    java: Option<RecordIdentifier>,
    title: &str,
) -> RecordIdentifier {
    let mut children = vec![(sibling_name.to_owned(), sibling)];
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
        content(writer, ("?abc", normal), None, "original")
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
            content(writer, ("?abc", normal), java, title)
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

#[test]
fn a_refresh_resolves_a_unique_java_child_and_its_descendants() {
    let directory = TestDirectory::new("unique-java-child");
    let store = directory.store();
    let output = directory.export();
    let reference = directory.path.join("reference");
    let root = "/content";
    let write_revision = |values: Option<(&str, &str)>| {
        revise(&store, |writer| {
            let other = writer.leaf(&[]);
            let java = values.map(|(label, value)| {
                let value = writer.property("value", PropertyType::String, value);
                let nested = writer.leaf(&[value]);
                let label = writer.property("label", PropertyType::String, label);
                writer.child("nested", nested, &[label])
            });
            content(writer, ("other", other), java, "parent")
        });
    };
    write_revision(None);
    full_export(&store, root, None, &output, None);

    for (label, value, replaced_nodes) in [
        ("first", "original", 2),
        ("second", "original", 1),
        ("second", "updated", 1),
    ] {
        write_revision(Some((label, value)));
        let revision = full_export(&store, root, None, &reference, None);
        let outcome = refresh(&store, root, None, &output);
        assert_eq!(node_rows(&output), node_rows(&reference));
        assert_eq!(property_rows(&output), property_rows(&reference));
        assert_eq!(
            outcome,
            ParquetRefresh::Refreshed {
                revision,
                ranges: 1,
                nodes: replaced_nodes,
            }
        );
    }
    let repository = froe::store::Repository::open(&store).expect("open");
    assert!(
        repository
            .node_at_path("/content/parent/?abc")
            .expect("hashed lookup")
            .is_none(),
        "the stored spelling must miss the Java key in this fixture"
    );
}
