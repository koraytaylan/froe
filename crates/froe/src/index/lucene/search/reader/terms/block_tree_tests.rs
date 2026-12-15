use std::collections::BTreeMap;
use std::io::Write;

use super::SearchError;
use crate::external_sort::{RunLocation, SortBudget};
use crate::index::lucene::SegmentEntry;
use crate::index::lucene::codec::data_output::CodecOutput;
use crate::index::lucene::codec::postings::IndexOptions;
use crate::index::lucene::codec::segment_info::SegmentDirectory;
use crate::index::lucene::compound::read_table_of_contents;
use crate::index::lucene::read::Reader;
use crate::index::lucene::search::api::TermsEnum;
use crate::index::lucene::search::reader::segment::{
    CompositeSegments, MemoryDirectory, SegmentReader,
};
use crate::index::lucene::search::reader::terms::SegmentTerms;
use crate::index::lucene::writer::{Document, Field, LuceneIndexWriter, SegmentCodec, Token};

#[derive(Default)]
struct Collected(BTreeMap<String, Vec<u8>>);

impl SegmentDirectory for Collected {
    fn write_file(
        &mut self,
        name: &str,
        write: &mut dyn FnMut(&mut dyn Write) -> crate::error::Result<()>,
    ) -> crate::error::Result<()> {
        let mut bytes = Vec::new();
        write(&mut bytes)?;
        self.0.insert(name.to_owned(), bytes);
        Ok(())
    }
}

fn segment_with_crafted_tim(label: &str, tim_bytes: &[u8]) -> (MemoryDirectory, SegmentEntry) {
    let runs = std::env::temp_dir().join(format!(
        "froe-block-tree-{label}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    std::fs::create_dir_all(&runs).expect("scratch dir");
    let mut writer = LuceneIndexWriter::new(
        Collected::default(),
        RunLocation::new(&runs, label),
        SortBudget::of_bytes(1 << 20),
    )
    .with_codec(SegmentCodec::Oak);
    let mut field = Field::indexed(
        "f",
        IndexOptions::Documents,
        vec![Token::new(b"a".to_vec(), 1, 0, 1)],
    );
    field.omit_norms = true;
    writer
        .add_document(&Document::new().with(field))
        .expect("add");
    let (collected, _) = writer.finish().expect("finish");
    let _ = std::fs::remove_dir_all(&runs);

    let dir = MemoryDirectory { files: collected.0 };
    let composite = CompositeSegments::open(&dir)
        .expect("commit")
        .expect("some commit");
    let mut entry = composite.leaves()[0].entry().clone();
    let entries_bytes = dir.files.get("_0.cfe").expect(".cfe");
    let compound_bytes = dir.files.get("_0.cfs").expect(".cfs");
    let toc = read_table_of_contents(
        &mut Reader::new(
            std::io::Cursor::new(entries_bytes),
            "_0.cfe",
            entries_bytes.len() as u64,
        ),
        compound_bytes.len() as i64,
    )
    .expect("toc");

    let mut loose_files = BTreeMap::new();
    let mut si_files = Vec::new();
    for toc_entry in &toc.entries {
        let full_name = format!("_0{}", toc_entry.name);
        let bytes = if toc_entry.name.strip_suffix(".tim").is_some() {
            tim_bytes.to_vec()
        } else {
            let start = usize::try_from(toc_entry.offset).expect("offset");
            let len = usize::try_from(toc_entry.length).expect("len");
            compound_bytes[start..start + len].to_vec()
        };
        si_files.push(full_name.clone());
        loose_files.insert(full_name, bytes);
    }
    entry.info.compound = false;
    entry.info.files = si_files;

    (MemoryDirectory { files: loose_files }, entry)
}

fn write_tim_headers(out: &mut CodecOutput<Vec<u8>>) {
    out.write_header("BLOCK_TREE_TERMS_DICT", 2)
        .expect("tim header");
    out.write_header("Lucene41PostingsWriterTerms", 1)
        .expect("postings header");
    out.write_vint(128).expect("block_size");
}

fn write_leaf_block(out: &mut CodecOutput<Vec<u8>>, suffix: &[u8], last_in_floor: bool) {
    out.write_vint((1 << 1) | i32::from(last_in_floor))
        .expect("leaf code");
    let mut leaf_suffixes = CodecOutput::new(Vec::new());
    leaf_suffixes.write_vint(suffix.len() as i32).expect("len");
    leaf_suffixes.write_bytes(suffix).expect("suffix");
    let leaf_suffix_bytes = leaf_suffixes.into_inner();
    out.write_vint(((leaf_suffix_bytes.len() as i32) << 1) | 1)
        .expect("leaf suffix_code");
    out.write_bytes(&leaf_suffix_bytes).expect("leaf suffixes");
    let mut leaf_stats = CodecOutput::new(Vec::new());
    leaf_stats.write_vint(1).expect("doc_freq");
    let leaf_stats_bytes = leaf_stats.into_inner();
    out.write_vint(leaf_stats_bytes.len() as i32)
        .expect("stats len");
    out.write_bytes(&leaf_stats_bytes).expect("stats");
    let mut leaf_meta = CodecOutput::new(Vec::new());
    leaf_meta.write_vlong(0).expect("doc_start");
    leaf_meta.write_vint(0).expect("singleton");
    let leaf_meta_bytes = leaf_meta.into_inner();
    out.write_vint(leaf_meta_bytes.len() as i32)
        .expect("meta len");
    out.write_bytes(&leaf_meta_bytes).expect("meta");
}

fn write_tim_directory(out: &mut CodecOutput<Vec<u8>>, root_pos: u64, num_terms: i64) {
    let dir_pos = out.position() as i64;
    out.write_vint(1).expect("num_fields");
    out.write_vint(0).expect("field_number");
    out.write_vlong(num_terms).expect("num_terms");
    let mut root_code = CodecOutput::new(Vec::new());
    root_code
        .write_vlong((root_pos as i64) << 2)
        .expect("root_code");
    let root_code_bytes = root_code.into_inner();
    out.write_vint(root_code_bytes.len() as i32)
        .expect("root_code_len");
    out.write_bytes(&root_code_bytes).expect("root_code_bytes");
    out.write_vlong(num_terms).expect("sum_doc_freq");
    out.write_vint(1).expect("doc_count");
    out.write_vint(1).expect("long_count");
    out.write_long(dir_pos).expect("trailer");
}

fn crafted_depth_64_tim_dag() -> Vec<u8> {
    let mut out = CodecOutput::new(Vec::new());
    write_tim_headers(&mut out);

    let mut prev_pos = out.position();
    write_leaf_block(&mut out, b"z", true);

    for _ in 0..64 {
        let at = out.position();
        let delta = (at - prev_pos) as i64;
        let mut suffixes = CodecOutput::new(Vec::new());
        for prefix in [b"a", b"b"] {
            suffixes.write_vint((1 << 1) | 1).expect("sub-block entry");
            suffixes.write_bytes(prefix).expect("sub-block suffix");
            suffixes.write_vlong(delta).expect("sub-block delta");
        }
        let suffix_bytes = suffixes.into_inner();
        out.write_vint((2 << 1) | 1).expect("node code");
        out.write_vint((suffix_bytes.len() as i32) << 1)
            .expect("node suffix_code");
        out.write_bytes(&suffix_bytes).expect("node suffixes");
        out.write_vint(0).expect("node stats len");
        out.write_vint(0).expect("node meta len");
        prev_pos = at;
    }

    write_tim_directory(&mut out, prev_pos, 1);
    out.into_inner()
}

fn crafted_floor_chain_tim(floors: usize) -> Vec<u8> {
    let mut out = CodecOutput::new(Vec::new());
    write_tim_headers(&mut out);

    let mut floor_positions = Vec::with_capacity(floors);
    for idx in 0..floors {
        floor_positions.push(out.position());
        let suffix = [b'a' + idx as u8];
        write_leaf_block(&mut out, &suffix, idx + 1 == floors);
    }

    let root_pos = out.position();
    let mut suffixes = CodecOutput::new(Vec::new());
    for (idx, &floor_pos) in floor_positions.iter().enumerate() {
        let delta = (root_pos - floor_pos) as i64;
        suffixes.write_vint((1 << 1) | 1).expect("sub-block entry");
        suffixes
            .write_bytes(&[b'a' + idx as u8])
            .expect("sub-block suffix");
        suffixes.write_vlong(delta).expect("sub-block delta");
    }
    let suffix_bytes = suffixes.into_inner();
    out.write_vint(((floors as i32) << 1) | 1)
        .expect("root code");
    out.write_vint((suffix_bytes.len() as i32) << 1)
        .expect("root suffix_code");
    out.write_bytes(&suffix_bytes).expect("root suffixes");
    out.write_vint(0).expect("root stats len");
    out.write_vint(0).expect("root meta len");

    write_tim_directory(&mut out, root_pos, floors as i64);
    out.into_inner()
}

#[test]
fn block_tree_terms_enum_next_rejects_depth_64_tim_dag() {
    let (loose_dir, entry) = segment_with_crafted_tim("dag", &crafted_depth_64_tim_dag());
    let reader = SegmentReader::open(&loose_dir, &entry, 0).expect("segment reader");
    let terms = SegmentTerms::open(&reader).expect("terms");
    let field_terms = terms.terms(&reader, "f").expect("f");
    let mut enumerated = field_terms.iterator().expect("enum");
    let first = enumerated.next().expect("first term succeeds");
    assert!(first.is_some());
    let err = enumerated
        .next()
        .expect_err("depth-64 .tim DAG must be rejected immediately on re-visit");
    assert!(
        matches!(err, SearchError::Corrupt(ref msg) if msg.contains("visited more than once")),
        "unexpected error: {err:?}"
    );
}

#[test]
fn block_tree_terms_enum_next_rejects_revisited_floor_follower() {
    let floors = 4;
    let (loose_dir, entry) = segment_with_crafted_tim("floor", &crafted_floor_chain_tim(floors));
    let reader = SegmentReader::open(&loose_dir, &entry, 0).expect("segment reader");
    let terms = SegmentTerms::open(&reader).expect("terms");
    let field_terms = terms.terms(&reader, "f").expect("f");
    let mut enumerated = field_terms.iterator().expect("enum");

    for expected_idx in 0..floors {
        let term = enumerated
            .next()
            .expect("term in initial floor chain succeeds")
            .expect("expected term");
        assert_eq!(term, [b'a', b'a' + expected_idx as u8]);
    }

    let err = enumerated
        .next()
        .expect_err("re-visited floor follower F_2 must be rejected immediately");
    assert!(
        matches!(err, SearchError::Corrupt(ref msg) if msg.contains("visited more than once")),
        "unexpected error: {err:?}"
    );
}

#[test]
fn block_tree_terms_enum_reset_to_root_preserves_root_floor_offsets() {
    // Root block [R_0][R_1] where R_1 has a sub-block pointing to F (before R_0)
    // and we verify root_offsets caches all floor offsets across reset_to_root.
    let mut out = CodecOutput::new(Vec::new());
    write_tim_headers(&mut out);

    let r0_pos = out.position();
    write_leaf_block(&mut out, b"a", false);
    let r1_pos = out.position();
    let delta_to_r0 = (r1_pos - r0_pos) as i64;
    let mut suffixes = CodecOutput::new(Vec::new());
    suffixes.write_vint((1 << 1) | 1).expect("sub-block entry");
    suffixes.write_bytes(b"b").expect("sub-block suffix");
    suffixes.write_vlong(delta_to_r0).expect("delta to R_0");
    let suffix_bytes = suffixes.into_inner();
    out.write_vint((1 << 1) | 1).expect("R_1 code");
    out.write_vint((suffix_bytes.len() as i32) << 1)
        .expect("R_1 suffix_code");
    out.write_bytes(&suffix_bytes).expect("R_1 suffixes");
    out.write_vint(0).expect("R_1 stats len");
    out.write_vint(0).expect("R_1 meta len");
    write_tim_directory(&mut out, r0_pos, 2);

    let (loose_dir, entry) = segment_with_crafted_tim("root-floors", &out.into_inner());
    let reader = SegmentReader::open(&loose_dir, &entry, 0).expect("segment reader");
    let terms = SegmentTerms::open(&reader).expect("terms");
    let field_terms = terms.terms(&reader, "f").expect("f");
    let mut enumerated = field_terms.iterator().expect("enum");

    // First seek loads and caches root [R_0, R_1], finding term "a" in R_0.
    assert!(enumerated.seek_exact(b"a").expect("seek_exact a"));
    assert!(enumerated.term_state().is_some());
    // Second seek clears visited_blocks and re-inserts cached root_offsets [R_0, R_1],
    // then entering R_1's sub-block back to R_0 must still be rejected.
    let err = enumerated
        .seek_ceil(b"ba")
        .expect_err("re-visiting root floor R_0 via cached root_offsets must be rejected");
    assert!(
        matches!(err, SearchError::Corrupt(ref msg) if msg.contains("visited more than once")),
        "unexpected error: {err:?}"
    );
}
