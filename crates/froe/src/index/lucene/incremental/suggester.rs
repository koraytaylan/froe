//! The suggester Oak keeps beside a synchronous index with `useInSuggest`
//! (`:suggest-data`), as `SuggestHelper.updateSuggester` builds it.
//!
//! `DefaultIndexWriter.updateSuggester` opens a near-real-time reader on
//! the index writer and hands `LuceneDictionary(reader, ":suggest")` to
//! oak-lucene 1.90.0's `AnalyzingInfixSuggester(LUCENE_47, …, 3)`:
//!
//! * the dictionary is every distinct `:suggest` term of the reader's
//!   segments, deleted documents' included, in byte order, each of weight
//!   one; with no document carrying `:suggest` nothing is built;
//! * `build` indexes one document per term in a temporary directory —
//!   `text` (the term analyzed by the writer's analyzer, `DOCS_ONLY`,
//!   norms omitted, and its bytes as `BINARY` doc values), `textgrams`
//!   (the same tokens through `EdgeNGramTokenFilter(1, 3)`) and `weight`
//!   (`NUMERIC`, one) — then, the weights all equal, `addIndexes` copies
//!   that segment unsorted into the suggest directory, opened with
//!   `OpenMode.CREATE` and `Lucene46Codec`: one segment, not compound
//!   (`useCompoundFile` over an emptied commit), `source =
//!   addIndexes(IndexReader...)`, and a commit three versions on, which
//!   leaves the previous build's files unreferenced and deleted.
//!
//! A token stream that throws a `RuntimeException` aborts the build before
//! the suggest directory is touched; Oak swallows it and still records
//! `lastUpdated`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use super::commit::{self, CommitEntry};
use super::{ScratchDirectory, latest_commit, lucene_diagnostics, segment_name};
use crate::error::Result;
use crate::external_sort::{RunLocation, SortBudget};
use crate::index::lucene::codec::field_infos::DocValuesType;
use crate::index::lucene::codec::postings::IndexOptions;
use crate::index::lucene::codec::segment_info::{SegmentDirectory, SegmentOptions};
use crate::index::lucene::segment_reader::{IndexFiles, SegmentFiles};
use crate::index::lucene::segments::SegmentEntry;
use crate::index::lucene::writer::{
    DocValue, Document, Field, GlobalFieldNumbers, InversionFailure, LuceneIndexWriter,
    MergedFieldInfo, MergedPosting, SegmentCodec, Token, first_inversion_failure,
};

/// The field the dictionary reads.
pub const SUGGEST_FIELD: &str = ":suggest";

/// `AnalyzingInfixSuggester`'s `minPrefixChars`, as Oak constructs it.
const MINIMUM_PREFIX_CHARACTERS: usize = 3;

/// The distinct `:suggest` terms of `segments`, in byte order, or `None`
/// when no segment has a document carrying the field
/// (`reader.getDocCount(":suggest") == 0`).
///
/// # Errors
///
/// A segment that cannot be read.
pub fn suggest_terms(
    files: &dyn IndexFiles,
    segments: &[SegmentEntry],
) -> Result<Option<Vec<Vec<u8>>>> {
    let mut terms: BTreeSet<Vec<u8>> = BTreeSet::new();
    let mut any = false;
    for entry in segments {
        let reader = SegmentFiles::open(files, entry)?;
        let fields = reader.field_infos()?;
        if !fields.iter().any(|field| field.info.name == SUGGEST_FIELD) {
            continue;
        }
        for term in reader.terms(&fields, SUGGEST_FIELD)? {
            any |= !term.postings.is_empty();
            terms.insert(term.term);
        }
    }
    Ok(any.then(|| terms.into_iter().collect()))
}

/// `EdgeNGramTokenFilter(LUCENE_47, input, 1, 3)`: each token's first one
/// to three code points, as long as the token has them. A token without
/// a code point (`curGramSize` 1 > `curCodePointCount` 0) emits nothing,
/// and its position increment carries over (`savePosIncr +=`) to the next
/// token's first gram.
#[must_use]
pub fn edge_grams(tokens: &[Token]) -> Vec<Token> {
    let mut grams = Vec::new();
    let mut saved_increment = 0_i32;
    for token in tokens {
        saved_increment = saved_increment.wrapping_add(token.position_increment);
        let text = String::from_utf8_lossy(&token.bytes);
        let mut ends: Vec<usize> = text
            .char_indices()
            .skip(1)
            .map(|(at, _)| at)
            .chain((!text.is_empty()).then_some(text.len()))
            .collect();
        ends.truncate(MINIMUM_PREFIX_CHARACTERS);
        for (gram, end) in ends.into_iter().enumerate() {
            grams.push(Token {
                bytes: text.as_bytes()[..end].to_vec(),
                position_increment: if gram == 0 {
                    std::mem::take(&mut saved_increment)
                } else {
                    0
                },
                start_offset: token.start_offset,
                end_offset: token.end_offset,
                payload: None,
            });
        }
    }
    grams
}

/// What analyzing one term gives: its tokens, or what the stream threw.
pub type Analyzed = std::result::Result<Vec<Token>, InversionFailure>;

/// The analyzer's answer for the `text` field as the writer's tokens.
pub fn analyzed_text(result: &crate::index::lucene::analysis::TokenStreamResult) -> Analyzed {
    if let Some(error) = &result.failure {
        return Err(InversionFailure {
            field: "text".to_owned(),
            error: error.clone(),
        });
    }
    Ok(result
        .tokens
        .iter()
        .map(|token| Token {
            bytes: token.term.as_bytes().to_vec(),
            position_increment: token.position_increment,
            start_offset: token.start_offset,
            end_offset: token.end_offset,
            payload: token.payload.clone(),
        })
        .collect())
}

/// Where a suggester build reads the previous suggest directory and
/// writes the new one.
pub struct SuggestPlaces<'a> {
    /// The suggest directory's files as they stand.
    pub files: &'a dyn IndexFiles,
    /// Their names.
    pub listing: &'a [String],
    /// A scratch directory of its own.
    pub scratch: &'a Path,
    /// Where the writer's sorts spill.
    pub runs: &'a RunLocation,
    /// Their memory budget.
    pub budget: &'a SortBudget,
}

/// A build's result.
pub enum SuggestBuild {
    /// The suggest directory's new files and the ones deleted.
    Written {
        /// New files, by name, at their scratch paths.
        written: BTreeMap<String, PathBuf>,
        /// Files deleted.
        removed: BTreeSet<String>,
        /// The names of `written` in the order Lucene closed them.
        close_order: Vec<String>,
    },
    /// `build` threw before the suggest directory was opened.
    Failed(InversionFailure),
}

/// The temporary index's three fields, numbered as its documents add
/// them: `text`, `textgrams`, then `weight`.
fn suggester_fields() -> Vec<MergedFieldInfo> {
    let indexed = |name: &str, number: i32, doc_values| MergedFieldInfo {
        name: name.to_owned(),
        number,
        indexed: true,
        options: IndexOptions::Documents,
        omit_norms: true,
        doc_values,
        norms: false,
        payloads: false,
    };
    vec![
        indexed("text", 0, Some(DocValuesType::Binary)),
        indexed("textgrams", 1, None),
        MergedFieldInfo {
            name: "weight".to_owned(),
            number: 2,
            indexed: false,
            options: IndexOptions::Documents,
            omit_norms: false,
            doc_values: Some(DocValuesType::Numeric),
            norms: false,
            payloads: false,
        },
    ]
}

/// One term's document as the temporary writer inverts it.
fn term_document(tokens: Vec<Token>) -> Document {
    let grams = edge_grams(&tokens);
    let mut text = Field::indexed("text", IndexOptions::Documents, tokens);
    text.omit_norms = true;
    let mut textgrams = Field::indexed("textgrams", IndexOptions::Documents, grams);
    textgrams.omit_norms = true;
    Document {
        fields: vec![text, textgrams],
    }
}

/// The distinct terms of one field's tokens, as `DOCS_ONLY` postings.
fn postings_of(field: i32, tokens: &[Token]) -> Vec<MergedPosting> {
    let distinct: BTreeSet<&[u8]> = tokens.iter().map(|token| token.bytes.as_slice()).collect();
    distinct
        .into_iter()
        .map(|term| MergedPosting {
            field,
            term: term.to_vec(),
            frequency: 1,
            positions: Vec::new(),
        })
        .collect()
}

/// `AnalyzingInfixSuggester.build` over `terms`, writing the suggest
/// directory `places` holds.
///
/// # Errors
///
/// A previous suggest directory that cannot be read, or a failed write.
pub fn build_suggester(
    places: &SuggestPlaces<'_>,
    terms: &[Vec<u8>],
    analyze: &dyn Fn(&str) -> Analyzed,
    timestamp: i64,
) -> Result<SuggestBuild> {
    // The temporary index: every document inverted before the suggest
    // directory is opened.
    let mut documents: Vec<(Vec<MergedPosting>, BTreeMap<i32, DocValue>)> = Vec::new();
    for term in terms {
        let text = String::from_utf8_lossy(term);
        let tokens = match analyze(&text) {
            Ok(tokens) => tokens,
            Err(failure) => return Ok(SuggestBuild::Failed(failure)),
        };
        let document = term_document(tokens);
        if let Some(failure) = first_inversion_failure(&document) {
            return Ok(SuggestBuild::Failed(failure));
        }
        let mut postings = postings_of(0, &document.fields[0].tokens);
        postings.extend(postings_of(1, &document.fields[1].tokens));
        let mut values = BTreeMap::new();
        values.insert(0, DocValue::Binary(term.clone()));
        values.insert(2, DocValue::Numeric(1));
        documents.push((postings, values));
    }

    // `new IndexWriter(dir, CREATE)`: the last commit read for its
    // counter, version and generation, then cleared (`changed()`).
    let existing = latest_commit(places.files, places.listing)?;
    let (version, counter, generation) = existing.as_ref().map_or((0, 0, 0), |commit| {
        (commit.version, commit.counter, commit.generation)
    });
    let name = segment_name(counter);
    let mut directory = ScratchDirectory::new(places.scratch)?;
    let mut writer =
        LuceneIndexWriter::new(&mut directory, places.runs.clone(), places.budget.clone())
            .with_codec(SegmentCodec::Lucene46)
            .into_index(&name, GlobalFieldNumbers::new());
    writer.declare_merged_fields(&suggester_fields())?;
    let norms = BTreeMap::new();
    for (postings, values) in documents {
        writer.add_merged_document(Some(&[]), postings, &values, &norms)?;
    }
    let options = SegmentOptions {
        compound: false,
        diagnostics: lucene_diagnostics("addIndexes(IndexReader...)", timestamp, &[]),
        java_file_order: true,
    };
    let (_, flushed) = writer.finish_segment(&options)?;

    // `changed()` at open, `newSegmentName`, the checkpoint adding it.
    let next_generation = generation + 1;
    let entries = [CommitEntry {
        name: flushed.name.clone(),
        codec_name: flushed.codec_name.clone(),
        deletion_generation: -1,
        deletion_count: 0,
    }];
    let commit_name = commit::commit_file_name(next_generation);
    let mut failure = None;
    directory.write_file(&commit_name, &mut |sink| {
        if let Err(error) = commit::write_commit(sink, version + 3, counter + 1, &entries, &[]) {
            failure = Some(error);
        }
        Ok(())
    })?;
    directory.write_file("segments.gen", &mut |sink| {
        if let Err(error) = commit::write_generation(sink, next_generation) {
            failure = Some(error);
        }
        Ok(())
    })?;
    if let Some(error) = failure {
        return Err(error);
    }
    let close_order = directory.close_order(directory.written.keys());
    let written = directory.written;
    let removed = places
        .listing
        .iter()
        .filter(|name| !written.contains_key(*name))
        .cloned()
        .collect();
    Ok(SuggestBuild::Written {
        written,
        removed,
        close_order,
    })
}

#[cfg(test)]
mod tests;
