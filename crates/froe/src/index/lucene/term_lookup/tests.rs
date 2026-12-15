use std::collections::BTreeMap;
use std::io::{Cursor, Write};
use std::ops::ControlFlow;

use super::{
    FoundTerm, MAX_DOCUMENT_FREQUENCY, TermShape, decode_term, find_in_block, paths_for_term,
    visit_documents,
};
use crate::external_sort::{RunLocation, SortBudget};
use crate::index::lucene::SegmentEntry;
use crate::index::lucene::codec::data_output::CodecOutput;
use crate::index::lucene::codec::postings::IndexOptions;
use crate::index::lucene::codec::segment_info::SegmentDirectory;
use crate::index::lucene::compound::read_table_of_contents;
use crate::index::lucene::read::{LuceneReadError, Reader};
use crate::index::lucene::search::api::SearchError;
use crate::index::lucene::search::reader::segment::{
    CompositeSegments, MemoryDirectory, SegmentReader,
};
use crate::index::lucene::writer::{
    Document, Field, LuceneIndexWriter, SegmentCodec, StoredValue, Token,
};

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

fn write_doc_header_and_forutil() -> (CodecOutput<Vec<u8>>, u64) {
    let mut doc = CodecOutput::new(Vec::new());
    doc.write_header("Lucene41PostingsWriterDoc", 0)
        .expect("header");
    // ForUtil table: PackedInts version 1, then 32 FORMAT_PACKED entries.
    doc.write_vint(1).expect("packed ints version");
    for bits in 1..=32 {
        doc.write_vint(bits - 1).expect("format");
    }
    let doc_start = doc.position();
    (doc, doc_start)
}

fn unpack_segment(label: &str, doc_count: usize) -> (MemoryDirectory, SegmentEntry) {
    let runs = std::env::temp_dir().join(format!(
        "froe-term-lookup-{label}-{}-{:?}",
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
    for i in 0..doc_count {
        let mut path_field = Field::stored(":path", StoredValue::Text(format!("/n{i}")));
        path_field.omit_norms = true;
        let mut term_field = Field::indexed(
            "f",
            IndexOptions::Documents,
            vec![Token::new(b"shared".to_vec(), 1, 0, 6)],
        );
        term_field.omit_norms = true;
        writer
            .add_document(&Document::new().with(path_field).with(term_field))
            .expect("add");
    }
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
            Cursor::new(entries_bytes),
            "_0.cfe",
            entries_bytes.len() as u64,
        ),
        compound_bytes.len() as i64,
    )
    .expect("toc");
    let mut loose = BTreeMap::new();
    let mut si_files = Vec::new();
    for toc_entry in &toc.entries {
        let full_name = format!("_0{}", toc_entry.name);
        let start = usize::try_from(toc_entry.offset).expect("offset");
        let len = usize::try_from(toc_entry.length).expect("len");
        loose.insert(
            full_name.clone(),
            compound_bytes[start..start + len].to_vec(),
        );
        si_files.push(full_name);
    }
    entry.info.compound = false;
    entry.info.files = si_files;
    (MemoryDirectory { files: loose }, entry)
}

#[test]
fn decode_term_rejects_huge_long_count_and_ttf_overflow() {
    let shape = TermShape {
        long_count: usize::MAX,
        frequencies: false,
        positions: false,
        offsets: false,
    };
    assert!(decode_term(&[1], &[0], 0, &shape).is_none());

    let mut stats = CodecOutput::new(Vec::new());
    stats.write_vint(1).expect("doc freq");
    stats.write_vlong(i64::MAX).expect("ttf delta");
    let stats_bytes = stats.into_inner();
    let shape_freq = TermShape {
        long_count: 1,
        frequencies: true,
        positions: false,
        offsets: false,
    };
    assert!(decode_term(&stats_bytes, &[0, 0], 0, &shape_freq).is_none());
}

#[test]
fn read_documents_uses_unsigned_shift_for_tail_doc_deltas() {
    let (mut doc, doc_start) = write_doc_header_and_forutil();
    // code = -1 as i32 (0xFFFF_FFFF): odd (no freq), unsigned >> 1 == i32::MAX
    doc.write_vint(-1).expect("code");
    let bytes = doc.into_inner();
    let mut reader = Reader::new(Cursor::new(&bytes), "_0.doc", bytes.len() as u64);
    let found = FoundTerm {
        document_frequency: 1,
        document_start: doc_start,
        singleton: None,
    };
    let mut docs = Vec::new();
    visit_documents(&mut reader, &found, true, i32::MAX, |d| {
        docs.push(d);
        Ok(ControlFlow::Continue(()))
    })
    .expect("reads");
    assert_eq!(docs, vec![i32::MAX]);
}

#[test]
fn visit_documents_rejects_out_of_bounds_doc_freq_and_truncated_width_zero_streams() {
    // Non-positive document_frequency is rejected before touching `.doc`.
    let mut empty = Reader::new(Cursor::new(&[][..]), "_0.doc", 0);
    for bad in [0, -5] {
        let found = FoundTerm {
            document_frequency: bad,
            document_start: 0,
            singleton: None,
        };
        let err = visit_documents(&mut empty, &found, false, 10, |_| {
            Ok(ControlFlow::Continue(()))
        })
        .expect_err("reject non-positive doc freq");
        assert!(matches!(err, LuceneReadError::Malformed { .. }), "{err}");
    }

    // document_frequency > max_doc and > MAX_DOCUMENT_FREQUENCY are rejected before `.doc`.
    for (df, max_doc) in [(11, 10), (MAX_DOCUMENT_FREQUENCY + 1, i32::MAX)] {
        let found = FoundTerm {
            document_frequency: df,
            document_start: 0,
            singleton: None,
        };
        let err = visit_documents(&mut empty, &found, false, max_doc, |_| {
            Ok(ControlFlow::Continue(()))
        })
        .expect_err("reject oversized doc freq");
        assert!(
            matches!(err, LuceneReadError::ImplausibleLength { .. }),
            "{err}"
        );
    }

    // Truncated width-0 `.doc` stream (only 1 block of 2 bytes when df = 256 needs >= 4 bytes).
    let (mut doc, doc_start) = write_doc_header_and_forutil();
    doc.write_byte(0).expect("width 0");
    doc.write_vint(1).expect("all equal delta");
    let bytes = doc.into_inner();
    let mut reader = Reader::new(Cursor::new(&bytes), "_0.doc", bytes.len() as u64);
    let found = FoundTerm {
        document_frequency: 256,
        document_start: doc_start,
        singleton: None,
    };
    let err = visit_documents(&mut reader, &found, false, 256, |_| {
        Ok(ControlFlow::Continue(()))
    })
    .expect_err("reject truncated width-0 stream");
    assert!(matches!(err, LuceneReadError::Truncated { .. }), "{err}");

    // Frequencies = true needs >= 4 bytes per full block; 3 bytes must be rejected.
    let (mut doc, doc_start) = write_doc_header_and_forutil();
    doc.write_byte(0).expect("width 0");
    doc.write_vint(1).expect("delta");
    doc.write_byte(0).expect("partial freq block");
    let bytes = doc.into_inner();
    let mut reader = Reader::new(Cursor::new(&bytes), "_0.doc", bytes.len() as u64);
    let found = FoundTerm {
        document_frequency: 128,
        document_start: doc_start,
        singleton: None,
    };
    let err = visit_documents(&mut reader, &found, true, 128, |_| {
        Ok(ControlFlow::Continue(()))
    })
    .expect_err("reject truncated freq block");
    assert!(matches!(err, LuceneReadError::Truncated { .. }), "{err}");

    // Tail docs need >= 1 byte each; 2 bytes cannot hold 3 tail docs.
    let (mut doc, doc_start) = write_doc_header_and_forutil();
    doc.write_byte(1).expect("tail 1");
    doc.write_byte(1).expect("tail 2");
    let bytes = doc.into_inner();
    let mut reader = Reader::new(Cursor::new(&bytes), "_0.doc", bytes.len() as u64);
    let found = FoundTerm {
        document_frequency: 3,
        document_start: doc_start,
        singleton: None,
    };
    let err = visit_documents(&mut reader, &found, false, 3, |_| {
        Ok(ControlFlow::Continue(()))
    })
    .expect_err("reject truncated tail");
    assert!(matches!(err, LuceneReadError::Truncated { .. }), "{err}");
}

#[test]
fn paths_for_term_rejects_doc_freq_above_max_doc_in_segment_reader() {
    let (dir_five, _) = unpack_segment("max-doc-5", 5);
    let five_tim = dir_five.files.get("_0.tim").expect(".tim").clone();
    let (mut dir, entry) = unpack_segment("max-doc-3", 3);
    // Transplant `.tim` whose `shared` term has document_frequency = 5 into a 3-doc segment,
    // and clear `.doc` to prove `paths_for_term` rejects before decoding `.doc`.
    dir.files.insert("_0.tim".to_owned(), five_tim);
    dir.files.insert("_0.doc".to_owned(), Vec::new());
    let leaf = SegmentReader::open(&dir, &entry, 0).expect("segment reader");
    let err = paths_for_term(&leaf, "f", b"shared", 10).expect_err("reject df > max_doc");
    assert!(matches!(err, SearchError::Corrupt(_)), "{err:?}");
}

#[test]
fn paths_for_term_stops_early_and_handles_zero_limit() {
    let (mut dir, entry) = unpack_segment("early-stop", 200);
    // Corrupt the second block / tail of `.doc` by truncating `.doc` right after the
    // first 128-doc block + 128-doc freq/tail margin? Wait: if we truncate `.doc`,
    // the `min_bytes` check for all 200 docs would fire before streaming. Instead,
    // corrupt the bytes *inside* the second half of `.doc` (beyond the first block)
    // so `min_bytes` passes but reading past block 1 would fail with Invalid/Malformed!
    {
        let doc_bytes = dir.files.get_mut("_0.doc").expect(".doc");
        let len = doc_bytes.len();
        // Overwrite the last 10 bytes (tail VInts) with invalid continuation bytes (0x80)
        // so reading to the end would fail with MalformedVariableInteger.
        for byte in &mut doc_bytes[len - 10..] {
            *byte = 0x80;
        }
    }
    let leaf = SegmentReader::open(&dir, &entry, 0).expect("segment reader");
    // limit == 0 returns empty cleanly without touching `.doc`.
    assert_eq!(
        paths_for_term(&leaf, "f", b"shared", 0).expect("limit 0"),
        Vec::<String>::new()
    );
    // limit == 3 collects the first 3 live paths from block 1 and stops before reading
    // the corrupted tail!
    assert_eq!(
        paths_for_term(&leaf, "f", b"shared", 3).expect("limit 3"),
        vec!["/n0", "/n1", "/n2"]
    );
    // Asking for all 200 hits reaches the corrupted tail and fails.
    let err = paths_for_term(&leaf, "f", b"shared", 200).expect_err("reaches corrupted tail");
    assert!(matches!(err, SearchError::Corrupt(_)), "{err:?}");
}

fn write_sub_block(out: &mut CodecOutput<Vec<u8>>, suffix: &[u8], delta: u64) -> u64 {
    let block_offset = out.position();
    // entry_count = 1, last_in_floor = true -> code = (1 << 1) | 1
    out.write_vint(3).expect("code");
    let mut suffixes = CodecOutput::new(Vec::new());
    // sub_block = true -> (suffix.len() << 1) | 1
    suffixes
        .write_vint(((suffix.len() as i32) << 1) | 1)
        .expect("entry code");
    suffixes.write_bytes(suffix).expect("suffix");
    suffixes.write_vlong(delta as i64).expect("delta");
    let suffix_bytes = suffixes.into_inner();
    // is_leaf = false -> (suffix_bytes.len() << 1) | 0
    out.write_vint((suffix_bytes.len() as i32) << 1)
        .expect("suffix code");
    out.write_bytes(&suffix_bytes).expect("suffixes");
    out.write_vint(0).expect("statistics length");
    out.write_vint(0).expect("metadata length");
    block_offset
}

#[test]
fn find_in_block_resolves_deep_sub_block_chain_iteratively_on_small_stack() {
    const DEPTH: usize = 5_000;
    let mut out = CodecOutput::new(Vec::new());

    // Leaf block at offset 0: matches remaining empty suffix after DEPTH bytes.
    let mut prev_block = out.position();
    out.write_vint(3).expect("code"); // entry_count = 1, last_in_floor = true
    // is_leaf = true, 1 byte of suffixes ([0] for length=0 term)
    out.write_vint((1 << 1) | 1).expect("suffix code");
    out.write_byte(0).expect("empty suffix");
    out.write_vint(1).expect("statistics length");
    out.write_vint(1).expect("document frequency = 1");
    out.write_vint(2).expect("metadata length");
    out.write_vlong(42).expect("document_start");
    out.write_vint(7).expect("singleton");

    // Chain DEPTH sub-blocks, each advancing prefix by 1 byte ('a') and pointing back.
    for _ in 0..DEPTH {
        let delta = out.position() - prev_block;
        prev_block = write_sub_block(&mut out, b"a", delta);
    }

    let bytes = out.into_inner();
    let root_block = prev_block;

    let handle = std::thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(move || {
            let term = vec![b'a'; DEPTH];
            let shape = TermShape {
                long_count: 1,
                frequencies: false,
                positions: false,
                offsets: false,
            };
            let mut reader = Reader::new(Cursor::new(&bytes), "_0.tim", bytes.len() as u64);
            let found = find_in_block(&mut reader, root_block, 0, &term, &shape)
                .expect("deep sub-block chain resolves")
                .expect("term found");
            assert_eq!(found.document_frequency, 1);
            assert_eq!(found.document_start, 42);
            assert_eq!(found.singleton, Some(7));
        })
        .expect("spawn 256 KiB stack thread");
    handle
        .join()
        .expect("thread finished without stack overflow");
}

#[test]
fn walk_block_rejects_zero_sub_block_delta() {
    let shape = TermShape {
        long_count: 1,
        frequencies: false,
        positions: false,
        offsets: false,
    };
    let mut out = CodecOutput::new(Vec::new());
    let block = write_sub_block(&mut out, b"a", 0);
    let bytes = out.into_inner();

    for term in [b"ab".as_slice(), b"zz".as_slice()] {
        let mut reader = Reader::new(Cursor::new(&bytes), "_0.tim", bytes.len() as u64);
        let Err(err) = find_in_block(&mut reader, block, 0, term, &shape) else {
            panic!("delta == 0 must fail for term {term:?}");
        };
        assert!(matches!(err, LuceneReadError::Malformed { .. }), "{err}");
    }
}
