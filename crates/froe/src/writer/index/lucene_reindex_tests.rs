use super::write_facet_configuration;
use crate::PropertyValues;
use crate::content::node::NodeState;
use crate::index::lucene::documents::facets::FacetDimension;
use crate::writer::memory_segments::MemorySegments;
use crate::writer::record_writer::RecordWriter;
use crate::writer::segment_builder::GarbageCollectionGeneration;

fn assert_multivalued_node(node: &NodeState<'_>) {
    assert_eq!(
        node.template().expect("template").primary_type.as_deref(),
        Some("nt:unstructured")
    );
    let property = node
        .property("multivalued")
        .expect("read multivalued")
        .expect("multivalued property exists");
    assert_eq!(property.property_type, crate::PropertyType::Boolean);
    let PropertyValues::Single(value) = property.values else {
        panic!("expected single boolean value for multivalued");
    };
    assert_eq!(value, crate::PropertyValue::Boolean(true));
}

fn child_names(node: &NodeState<'_>) -> Vec<String> {
    let mut names: Vec<String> = node
        .child_node_entries()
        .expect("child entries")
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    names.sort();
    names
}

#[test]
fn write_facet_configuration_merges_shared_multi_valued_prefixes() {
    let dimensions = vec![
        FacetDimension {
            name: "jcr:content/cq:tags".to_owned(),
            multi_valued: true,
        },
        FacetDimension {
            name: "jcr:content/categories".to_owned(),
            multi_valued: true,
        },
        FacetDimension {
            name: "a/b/c".to_owned(),
            multi_valued: true,
        },
        FacetDimension {
            name: "a/b/d".to_owned(),
            multi_valued: true,
        },
        FacetDimension {
            name: "single/ignored".to_owned(),
            multi_valued: false,
        },
    ];

    let mut writer = RecordWriter::new(
        MemorySegments::default(),
        GarbageCollectionGeneration {
            generation: 1,
            full_generation: 1,
            is_compacted: false,
        },
    );
    let facets_id = write_facet_configuration(&mut writer, &dimensions).expect("write facets");
    let segments = writer.finish().expect("finish segment");
    let facets = NodeState::new(&segments, facets_id);

    assert_eq!(
        facets
            .template()
            .expect("facets template")
            .primary_type
            .as_deref(),
        Some("nt:unstructured")
    );
    assert_eq!(child_names(&facets), vec!["a", "jcr:content"]);

    let jcr_content = facets
        .child_node("jcr:content")
        .expect("lookup jcr:content")
        .expect("jcr:content exists");
    assert_multivalued_node(&jcr_content);
    assert_eq!(child_names(&jcr_content), vec!["categories", "cq:tags"]);
    for leaf_name in ["categories", "cq:tags"] {
        let leaf = jcr_content
            .child_node(leaf_name)
            .expect("lookup leaf")
            .expect("leaf exists");
        assert_multivalued_node(&leaf);
        assert_eq!(child_names(&leaf), Vec::<String>::new());
    }

    let a = facets.child_node("a").expect("lookup a").expect("a exists");
    assert_multivalued_node(&a);
    assert_eq!(child_names(&a), vec!["b"]);

    let b = a.child_node("b").expect("lookup b").expect("b exists");
    assert_multivalued_node(&b);
    assert_eq!(child_names(&b), vec!["c", "d"]);
    for leaf_name in ["c", "d"] {
        let leaf = b
            .child_node(leaf_name)
            .expect("lookup leaf")
            .expect("leaf exists");
        assert_multivalued_node(&leaf);
        assert_eq!(child_names(&leaf), Vec::<String>::new());
    }
}

// The fixture this test builds on lives in the fault-injection harness,
// which forks a child and is therefore Unix-only.
#[cfg(unix)]
mod unix_tests {
    use crate::index::lucene::documents::binaries::{BinaryTextFallback, BinaryTextPolicy};
    use crate::writer::fault_injection::lucene_fixture::write_lucene_reindex_fixture;
    use crate::writer::fault_injection::test_support::{TestDirectory, reindex_work_directory};
    use crate::writer::index::{ReindexOptions, WorkDirectory, reindex};

    /// A file no segment names, left in the segment directory, never
    /// reaches `:data`: the copy takes the set `finish` returned.
    #[test]
    fn a_stray_file_in_the_segment_directory_is_not_copied() {
        let directory = TestDirectory::new("lucene-stray-file");
        let store = write_lucene_reindex_fixture(&directory.path);
        super::super::plant_stray_file(Some("stray-run-0.tmp".to_owned()));
        let options = ReindexOptions::new()
            .with_work_directory(WorkDirectory::OperatorNamed(reindex_work_directory(&store)))
            .with_binary_text_policy(BinaryTextPolicy::new(BinaryTextFallback::Marker));
        let outcome = reindex(&store, options);
        super::super::plant_stray_file(None);
        outcome.expect("the rebuild runs");

        let repository = crate::store::Repository::open(&store).expect("open the repository");
        let data = repository
            .node_at_path("/oak:index/lucene/:data")
            .expect("resolve :data")
            .expect(":data exists");
        let names: Vec<String> = data
            .child_node_entries()
            .expect("the files")
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        assert!(
            !names.iter().any(|name| name.starts_with("stray")),
            "a file no segment names reached the store: {names:?}"
        );
        assert_eq!(names.len(), 5, "{names:?}");
    }

    #[test]
    fn copy_segment_into_store_refuses_symlinked_segment_file() {
        use crate::index::definitions_json_reader::ParsedNode;
        use crate::index::lucene::writer::IndexWriterStatistics;
        use crate::index::lucene::writer::WrittenIndex;
        use crate::progress::DiscardedProgress;
        use crate::writer::index::lucene_import::materialize::materialize;
        use crate::writer::memory_segments::MemorySegments;
        use crate::writer::record_writer::RecordWriter;
        use crate::writer::segment_builder::GarbageCollectionGeneration;

        let root =
            std::env::temp_dir().join(format!("froe-reindex-copy-symlink-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let seg_dir = root.join("seg");
        std::fs::create_dir_all(&seg_dir).expect("create seg dir");
        let outside = root.join("secret.txt");
        std::fs::write(&outside, b"secret").expect("write outside");
        std::os::unix::fs::symlink(&outside, seg_dir.join("_0.cfs")).expect("symlink");

        let parsed = ParsedNode {
            properties: std::collections::BTreeMap::new(),
            children: std::collections::BTreeMap::new(),
        };
        let mat = materialize(&parsed).expect("materialize");
        let definition =
            crate::index::IndexDefinition::read(&mat.node(), "/oak:index/lucene").expect("def");
        let segment = super::super::WrittenSegment {
            index: WrittenIndex {
                files: vec!["_0.cfs".to_owned()],
                document_count: 1,
                deleted_count: 0,
                statistics: IndexWriterStatistics {
                    skipped_over_long_terms: 0,
                },
            },
            nodes_visited: 1,
            facet_dimensions: Vec::new(),
            closed: vec!["_0.cfs".to_owned()],
        };
        let mut writer = RecordWriter::new(
            MemorySegments::default(),
            GarbageCollectionGeneration {
                generation: 1,
                full_generation: 1,
                is_compacted: false,
            },
        );
        super::super::copy_segment_into_store(
            &definition,
            &seg_dir,
            &segment,
            None,
            &mut writer,
            &mut DiscardedProgress,
        )
        .expect_err("O_NOFOLLOW must reject symlinked segment file");

        let _ = std::fs::remove_dir_all(&root);
    }
}
