use super::{
    DataStoreOptions, EditOptions, PreparedEdit, Scratch, apply_edit,
    assert_changed_binary_refused, content, files_below, set_binary_file, tracked_lines,
    tracked_store,
};
use crate::content::PropertyType;
use crate::writer::content_edit::{
    BinarySource, ContentPath, Operation, TypedProperty, TypedValue,
};

#[test]
fn a_file_retry_keeps_the_head_and_archive_set_but_still_tracks_the_record() {
    let scratch = Scratch::new("retry-record");
    let (store, tracker, data) = tracked_store(&scratch);
    let file = scratch.0.join("in");
    std::fs::write(&file, content(40_000)).unwrap();
    let options = EditOptions {
        data_store: Some(DataStoreOptions::new(&data)),
        ..EditOptions::default()
    };
    let batch = || vec![set_binary_file("/content/page", "b", &file)];
    let initial = apply_edit(&store, batch(), options.clone()).unwrap();
    let before = files_below(&store);
    let journal = std::fs::read(store.join("journal.log")).unwrap();
    let retry = apply_edit(&store, batch(), options.clone()).unwrap();
    assert_eq!(initial.head_after, retry.head_after);
    assert_eq!(retry.staged.changes, []);
    assert_eq!(files_below(&store), before);
    assert_eq!(std::fs::read(store.join("journal.log")).unwrap(), journal);
    let id = &initial.staged.created_binaries[0];
    assert_eq!(tracked_lines(&tracker), [id.clone(), id.clone()]);
    let prepared = PreparedEdit::prepare(&store, batch(), options).unwrap();
    assert!(prepared.plan().is_empty());
    std::fs::write(&file, vec![99; 40_000]).unwrap();
    assert_changed_binary_refused(prepared, &file);
}

#[test]
fn mixed_array_retry_respects_order_and_storage_policy() {
    let scratch = Scratch::new("retry-array");
    let (store, _, data) = tracked_store(&scratch);
    let options = |minimum| EditOptions {
        data_store: Some(DataStoreOptions {
            min_record_length: minimum,
            ..DataStoreOptions::new(&data)
        }),
        ..EditOptions::default()
    };
    let set = |order: [usize; 2]| {
        vec![Operation::Set {
            path: ContentPath::parse("/content/page").unwrap(),
            name: "data".to_owned(),
            property: TypedProperty::multiple(
                PropertyType::Binary,
                order
                    .into_iter()
                    .map(|n| TypedValue::Binary(BinarySource::Inline(content(n))))
                    .collect(),
            )
            .unwrap(),
        }]
    };
    let batch = || set([20000, 3]);
    assert!(
        apply_edit(&store, batch(), options(30000))
            .unwrap()
            .moved_the_head()
    );
    assert!(
        !apply_edit(&store, batch(), options(30000))
            .unwrap()
            .moved_the_head()
    );
    assert!(
        apply_edit(&store, batch(), options(4096))
            .unwrap()
            .moved_the_head()
    );
    assert!(
        !apply_edit(&store, batch(), options(4096))
            .unwrap()
            .moved_the_head()
    );
    assert!(
        apply_edit(&store, set([3, 20000]), options(4096))
            .unwrap()
            .moved_the_head()
    );
}
