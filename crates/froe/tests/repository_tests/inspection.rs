//! Inspection distinguishes a reclaimed journal segment from an indexed segment
//! whose bytes cannot be read.

use super::{
    ArchiveBuilder, TestDirectory, data_segment_uuid, format_uuid, write_single_archive_repository,
};
use froe::tooling::{SearchQuery, diff_revisions, node_history, search_nodes};

fn write_history_with_missing_head(directory: &TestDirectory) -> (String, String) {
    let repository = write_single_archive_repository(directory);
    let previous = repository
        .journal_line
        .split_whitespace()
        .next()
        .unwrap()
        .to_owned();
    let newest = format!("{}:0", format_uuid(data_segment_uuid(3)));
    std::fs::write(
        directory.path.join("journal.log"),
        format!("{}\n{newest} root 1700000000001\n", repository.journal_line),
    )
    .expect("write journal");
    (previous, newest)
}

fn add_unreadable_head_segment(directory: &TestDirectory) {
    let mut archive = ArchiveBuilder::new();
    archive.add_segment(data_segment_uuid(3), vec![0; 32]);
    let name = "data00001a.tar";
    std::fs::write(directory.path.join(name), archive.build(name)).expect("write archive");
}

fn assert_invalid_head(error: &froe::Error) {
    assert!(
        matches!(error, froe::Error::InvalidFormat { details }
            if details.contains(&format_uuid(data_segment_uuid(3))) && details.contains("magic bytes")),
        "unexpected diagnostic: {error}"
    );
}

#[test]
fn difference_surfaces_the_same_corrupt_segment_for_head_and_explicit_revision() {
    let directory = TestDirectory::new("diff-indexed-corrupt-head");
    let (previous, newest) = write_history_with_missing_head(&directory);
    add_unreadable_head_segment(&directory);
    for after in ["head", &newest] {
        assert_invalid_head(&diff_revisions(&directory.path, &previous, after, "/").unwrap_err());
    }
}

#[test]
fn history_surfaces_an_indexed_corrupt_head() {
    let directory = TestDirectory::new("history-indexed-corrupt-head");
    write_history_with_missing_head(&directory);
    add_unreadable_head_segment(&directory);
    assert_invalid_head(&node_history(&directory.path, "/content").unwrap_err());
}

#[test]
fn search_surfaces_an_unreadable_data_segment() {
    let directory = TestDirectory::new("search-indexed-corrupt-segment");
    write_single_archive_repository(&directory);
    add_unreadable_head_segment(&directory);
    let query = SearchQuery {
        has_properties: vec!["marker".to_owned()],
        ..SearchQuery::default()
    };
    assert_invalid_head(&search_nodes(&directory.path, &query, 0).unwrap_err());
}

#[test]
fn inspection_rewinds_past_a_genuinely_missing_head_segment() {
    let directory = TestDirectory::new("inspection-missing-head");
    let (previous, _) = write_history_with_missing_head(&directory);
    let history = node_history(&directory.path, "/content").expect("history");
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].revision, previous);
    assert_eq!(
        diff_revisions(&directory.path, &previous, "head", "/content").expect("diff"),
        Vec::<froe::tooling::NodeDifference>::new()
    );
}
