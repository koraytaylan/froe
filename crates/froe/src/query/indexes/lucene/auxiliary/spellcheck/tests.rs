//! Spellcheck against the pinned image: QI §8.5 #11's `spellcheck('appel')`
//! over "apple" and "apply" (rows in score order; a term the index holds
//! and a three-letter term give none) and QE §14 #33's virtual rows, with
//! the request parsing, both edit passes, the fifty-term queue and the
//! ten-word cut, frequency and string tie-breaks, lower-casing, shingles,
//! deleted documents, `:spellcheck` as the re-check field, the
//! `:ancestors` clause, and a custom analyzer whose stop words make the
//! re-check throw after the rows before it.
//!
//! The oracle is `tests/fixtures/query-spellcheck/`: `SpellcheckProbe.java`
//! has oak-lucene 1.90.0's own `DefaultIndexWriter` write `:data` for each
//! script, then replays `LucenePropertyIndex`'s spellcheck branch over it
//! in the image (`run.sh CASE`). `expected.tsv` holds, per native string,
//! the spell checker's words (string, score bits, frequency), the re-check
//! queries, the rows emitted and the exception `loadDocs` would catch. The
//! tests store the dumped directory under a definition as Oak stores it and
//! answer each string through [`LuceneFeature::virtual_rows`].

use std::collections::BTreeMap;
use std::path::Path;

use super::{Spellcheck, escape, spellcheck_query, suggest_similar};
use crate::content::node::NodeState;
use crate::content::property::PropertyType;
use crate::index::definition::IndexDefinition;
use crate::index::lucene::documents::rules::IndexingRules;
use crate::index::lucene::search::api::LeafReaderView;
use crate::index::lucene::search::reader::view::{IndexReaderView, open_index_directory};
use crate::index::lucene::search::text::query_text::query_to_string;
use crate::java_hash::{GenericJavaHashSet, JavaListValuedHashMap};
use crate::query::indexes::lucene::LuceneFeature;
use crate::query::model::ast::QueryOptions;
use crate::query::model::filter::{Filter, PathRestriction, PropertyRestriction};
use crate::query::model::index_api::{IndexPlan, IndexRow, NodeTypeInfo, QueryContext};
use crate::query::model::settings::Settings;
use crate::query::model::values::{PropertyValue, Value};
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::fixture::{self, Node};
use crate::writer::index::lucene_directory::{DirectoryListing, OakDirectoryWriter};
use crate::writer::memory_segments::MemorySegments;
use crate::writer::record_writer::{
    ChildNodesToWrite, PropertyToWrite, PropertyValuesToWrite, sort_properties_for_template,
};

/// `IndexDefinition.getFunctionName()` of the probe's definitions.
const FUNCTION: &str = "native*lucene";

/// The definition's path in [`store`].
const DEFINITION: &str = "/oak:index/lucene";

// ---------------------------------------------------------------------------
// The image's answers.

/// One `expected.tsv` line.
struct Expected {
    /// The descendant restriction's path, if any.
    under: Option<String>,
    /// The native string.
    request: String,
    /// The spell checker's words: string, score bits, frequency.
    words: Vec<(String, u32, i32)>,
    /// The re-check queries' `toString`, `null` for none.
    queries: Vec<String>,
    /// The rows emitted.
    rows: Vec<String>,
    /// Whether `loadDocs` caught an exception.
    failed: bool,
}

fn column(text: &str) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    text.split('|').map(str::to_owned).collect()
}

fn case_root(case: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/query-spellcheck/out")
        .join(case)
}

fn expected(case: &str) -> Vec<Expected> {
    let text = std::fs::read_to_string(case_root(case).join("expected.tsv")).expect("expected.tsv");
    text.lines()
        .map(|line| {
            let columns: Vec<&str> = line.split('\t').collect();
            assert_eq!(columns.len(), 5, "{line}");
            let (under, request) = match columns[0].split_once(' ') {
                Some((under, request)) if under.starts_with('/') => {
                    (Some(under.to_owned()), request.to_owned())
                }
                _ => (None, columns[0].to_owned()),
            };
            let words = column(columns[1])
                .into_iter()
                .map(|word| {
                    let mut parts = word.rsplitn(3, '=');
                    let freq = parts.next().expect("freq").parse().expect("a freq");
                    let bits = u32::from_str_radix(parts.next().expect("bits"), 16).expect("bits");
                    (parts.next().expect("string").to_owned(), bits, freq)
                })
                .collect();
            Expected {
                under,
                request,
                words,
                queries: column(columns[2]),
                rows: column(columns[3]),
                failed: columns[4] != "-",
            }
        })
        .collect()
}

/// The case's dumped `:data`.
fn dumped(case: &str) -> BTreeMap<String, Vec<u8>> {
    let mut files = BTreeMap::new();
    for entry in std::fs::read_dir(case_root(case).join("data")).expect("data") {
        let entry = entry.expect("an entry");
        let name = entry.file_name().into_string().expect("a UTF-8 name");
        if !name.starts_with('.') {
            files.insert(name, std::fs::read(entry.path()).expect("a file"));
        }
    }
    files
}

// ---------------------------------------------------------------------------
// The store.

/// What a script sets on the probe's definition.
#[derive(Default)]
struct Case {
    /// `prop` lines: the `title` property definition's booleans.
    title: &'static [(&'static str, bool)],
    /// `set` lines with a boolean.
    booleans: &'static [(&'static str, bool)],
    /// `set` lines with a string.
    strings: &'static [(&'static str, &'static str)],
    /// `analyzer`: `analyzers/default/@class`.
    analyzer: Option<&'static str>,
}

/// A store whose `/oak:index/lucene` is the probe's definition with the
/// case's `:data`.
fn store(case: &str, settings: &Case) -> (MemorySegments, RecordIdentifier) {
    let mut writer = fixture::writer();
    let mut directory = OakDirectoryWriter::new(&mut writer, 4096, DirectoryListing::Saved);
    for (name, bytes) in &dumped(case) {
        directory
            .add_file(name, std::io::Cursor::new(bytes))
            .expect("a file");
    }
    let data = directory.finish().expect("a directory");
    let mut children = vec![(":data".to_owned(), data)];
    let mut title = Node::typed("nt:unstructured").string("name", "title");
    for (name, value) in settings.title {
        title = title.boolean(name, *value);
    }
    let rules = Node::typed("nt:unstructured").child(
        "nt:base",
        Node::typed("nt:unstructured").child(
            "properties",
            Node::typed("nt:unstructured").child("title", title),
        ),
    );
    children.push(("indexRules".to_owned(), fixture::write(&mut writer, &rules)));
    if let Some(class) = settings.analyzer {
        let analyzers = Node::typed("nt:unstructured").child(
            "default",
            Node::typed("nt:unstructured").string("class", class),
        );
        children.push((
            "analyzers".to_owned(),
            fixture::write(&mut writer, &analyzers),
        ));
    }
    let mut property = |name: &str, property_type: PropertyType, value: &str| PropertyToWrite {
        name: name.to_owned(),
        property_type,
        values: PropertyValuesToWrite::Single(writer.write_string(value).expect("a value")),
    };
    let mut properties = vec![
        property("type", PropertyType::String, "lucene"),
        property("compatVersion", PropertyType::Long, "2"),
    ];
    for (name, value) in settings.booleans {
        properties.push(property(
            name,
            PropertyType::Boolean,
            if *value { "true" } else { "false" },
        ));
    }
    for (name, value) in settings.strings {
        properties.push(property(name, PropertyType::String, value));
    }
    sort_properties_for_template(&mut properties);
    let definition = writer
        .write_node(
            Some("oak:QueryIndexDefinition"),
            &[],
            &ChildNodesToWrite::Many(children),
            &properties,
        )
        .expect("the definition");
    let index = writer
        .write_node(
            Some("nt:unstructured"),
            &[],
            &ChildNodesToWrite::One {
                name: "lucene".to_owned(),
                node: definition,
            },
            &[],
        )
        .expect("oak:index");
    let root = writer
        .write_node(
            Some("rep:root"),
            &[],
            &ChildNodesToWrite::One {
                name: "oak:index".to_owned(),
                node: index,
            },
            &[],
        )
        .expect("the root");
    (writer.finish().expect("the store"), root)
}

/// No node types: spellcheck never asks.
struct NoTypes;

impl NodeTypeInfo for NoTypes {
    fn exists(&self, _: &str) -> bool {
        false
    }
    fn is_mixin(&self, _: &str) -> bool {
        false
    }
    fn supertypes(&self, _: &str) -> GenericJavaHashSet<String> {
        GenericJavaHashSet::new()
    }
    fn primary_subtypes(&self, _: &str) -> GenericJavaHashSet<String> {
        GenericJavaHashSet::new()
    }
    fn mixin_subtypes(&self, _: &str) -> GenericJavaHashSet<String> {
        GenericJavaHashSet::new()
    }
    fn named_single_valued_properties(&self, _: &str) -> Vec<String> {
        Vec::new()
    }
}

/// The filter `spellcheck(…)` or `native('lucene', …)` produces, with the
/// descendant restriction `under`.
fn filter(request: &str, under: Option<&str>) -> Filter {
    let value = PropertyValue::single(PropertyType::String, Value::String(request.into()));
    let mut restriction = PropertyRestriction::new(FUNCTION.to_owned());
    restriction.first = Some(value.clone());
    restriction.last = Some(value);
    restriction.first_including = true;
    restriction.last_including = true;
    let mut restrictions = JavaListValuedHashMap::new();
    restrictions.put(FUNCTION.into(), restriction);
    Filter {
        selector_name: "a".to_owned(),
        node_type_name: Some("nt:base".to_owned()),
        is_mixin: false,
        matches_all_types: true,
        supertypes: GenericJavaHashSet::new(),
        primary_types: GenericJavaHashSet::new(),
        mixin_types: GenericJavaHashSet::new(),
        path: under.unwrap_or("/").into(),
        path_restriction: if under.is_some() {
            PathRestriction::AllChildren
        } else {
            PathRestriction::NoRestriction
        },
        path_plan: None,
        property_restrictions: restrictions,
        restriction_index: crate::query::model::filter::restrict::RestrictionIndex::default(),
        fulltext_conditions: Vec::new(),
        full_text_constraint: None,
        always_false: false,
        query_statement: crate::java_text::JavaText::default(),
        query_options: QueryOptions::default(),
        distinct: false,
        preparing: false,
    }
}

/// The suggestion of each row, checking the row's shape.
fn row_texts(rows: &[IndexRow]) -> Vec<String> {
    rows.iter()
        .map(|row| {
            assert_eq!(row.path, "/");
            assert!(row.is_virtual);
            let column = |name: &str| {
                row.columns
                    .iter()
                    .find(|(column, _)| column == name)
                    .and_then(|(_, value)| value.as_ref())
                    .map(|value| value.values[0].clone())
            };
            let Some(Value::String(text)) = column("rep:spellcheck()") else {
                panic!("no rep:spellcheck() in {row:?}");
            };
            assert_eq!(column("rep:suggest()"), Some(Value::String(text.clone())));
            assert_eq!(column("jcr:score"), Some(Value::Double(1.0)));
            text.into_lossy()
        })
        .collect()
}

/// The definition node of [`store`], read as the index reads it.
fn read_definition<'a>(root: &NodeState<'a>) -> (NodeState<'a>, IndexDefinition, IndexingRules) {
    let node = root
        .child_node("oak:index")
        .expect("a read")
        .expect("oak:index")
        .child_node("lucene")
        .expect("a read")
        .expect("the definition");
    let definition = IndexDefinition::read(&node, DEFINITION).expect("the definition");
    let rules = IndexingRules::read(&node, DEFINITION, root, &mut Vec::new()).expect("the rules");
    (node, definition, rules)
}

/// Answers every line of `case` and compares it with the image.
fn answer_case(case: &str, settings: &Case) {
    let (segments, root) = store(case, settings);
    let root = NodeState::new(&segments, root);
    let (node, definition, rules) = read_definition(&root);
    let spellcheck =
        Spellcheck::new(&definition, &rules, Some(FUNCTION.to_owned())).expect("the feature");
    let data = open_index_directory(&segments, &node, &definition, ":data", None)
        .expect("a read")
        .expect(":data");
    let reader = IndexReaderView::open(&data)
        .expect("the reader")
        .expect("a commit");
    let leaves: Vec<&dyn LeafReaderView> = Vec::new();
    let settings = Settings::IMAGE;
    let cx = QueryContext {
        provider: &segments,
        root,
        settings: &settings,
        node_types: &NoTypes,
        data_store: None,
    };
    let lines = expected(case);
    assert!(!lines.is_empty());
    for line in lines {
        let plan = IndexPlan::new(
            DEFINITION.to_owned(),
            filter(&line.request, line.under.as_deref()),
        );
        assert!(spellcheck.wants(&plan.filter), "{}", line.request);
        let answer = spellcheck.virtual_rows(&plan, &leaves, &cx);
        if line.failed && line.rows.is_empty() {
            let error = answer.expect_err(&line.request);
            assert!(error.refusal.is_none(), "{}", line.request);
        } else {
            let rows = answer
                .unwrap_or_else(|error| panic!("{}: {error:?}", line.request))
                .expect("spellcheck rows");
            assert_eq!(row_texts(&rows), line.rows, "{:?}", line.request);
        }
        // The spell checker alone, and the re-check queries.
        let Ok(text) = spellcheck_query(&line.request.replace("spellcheck?", "")) else {
            assert!(line.failed && line.words.is_empty(), "{}", line.request);
            continue;
        };
        let units: Vec<u16> = text.encode_utf16().collect();
        let words = suggest_similar(&reader, &units).expect("suggestions");
        let found: Vec<(String, u32, i32)> = words
            .iter()
            .map(|word| {
                (
                    String::from_utf16(&word.string).expect("a word"),
                    word.score.to_bits(),
                    word.freq,
                )
            })
            .collect();
        assert_eq!(found, line.words, "{:?}", line.request);
        let descendant = spellcheck.descendant_path(&plan).expect("a path");
        let mut queries = Vec::new();
        for word in &words {
            let query = spellcheck
                .recheck_query(&word.string, descendant.as_deref())
                .expect("a query");
            let Some(query) = query else {
                queries.push("null".to_owned());
                break;
            };
            queries.push(query_to_string(&query));
        }
        assert_eq!(queries, line.queries, "{:?}", line.request);
    }
}

/// QI §8.5 #11 and QE §14 #33: "appel" suggests "apple" before "apply";
/// a term the index holds ("apple", and "bandana" whose only document was
/// deleted) and a three-letter term suggest nothing. With them: both
/// passes, frequency and string tie-breaks, lower-casing, shingled
/// phrases, a deleted document's word and a `:spellcheck`-only word
/// dropped by the re-check, non-ASCII and astral terms, and every
/// request-parsing failure.
#[test]
fn spellchecks_match_the_image() {
    answer_case(
        "plain",
        &Case {
            title: &[("analyzed", true), ("useInSpellcheck", true)],
            ..Case::default()
        },
    );
}

/// Fifty-one candidates at one edit: the second pass is skipped, the queue
/// drops one, and ten words come back by frequency, then string.
#[test]
fn a_full_first_pass_matches_the_image() {
    answer_case(
        "many",
        &Case {
            title: &[("analyzed", true), ("useInSpellcheck", true)],
            ..Case::default()
        },
    );
}

/// A definition that is not full-text enabled re-checks on `:spellcheck`
/// through its own analyzer.
#[test]
fn spellcheck_field_rechecks_match_the_image() {
    answer_case(
        "nofulltext",
        &Case {
            title: &[("propertyIndex", true), ("useInSpellcheck", true)],
            strings: &[("functionName", "lucene")],
            ..Case::default()
        },
    );
}

/// The re-check under `isdescendantnode` gains the `:ancestors` clause.
#[test]
fn descendant_spellchecks_match_the_image() {
    answer_case(
        "paths",
        &Case {
            title: &[("analyzed", true), ("useInSpellcheck", true)],
            booleans: &[("evaluatePathRestrictions", true)],
            ..Case::default()
        },
    );
}

/// `EnglishAnalyzer` as the default: stems in the re-check, and a stop
/// word's `null` query throws, keeping the rows before it.
#[test]
fn custom_analyzer_spellchecks_match_the_image() {
    answer_case(
        "english",
        &Case {
            title: &[("analyzed", true), ("useInSpellcheck", true)],
            analyzer: Some("org.apache.lucene.analysis.en.EnglishAnalyzer"),
            ..Case::default()
        },
    );
}

/// Only the definition's function restriction starting `spellcheck?` is
/// wanted.
#[test]
fn only_a_spellcheck_request_is_wanted() {
    let case = Case {
        title: &[("analyzed", true), ("useInSpellcheck", true)],
        ..Case::default()
    };
    let (segments, root) = store("paths", &case);
    let root = NodeState::new(&segments, root);
    let (_, definition, rules) = read_definition(&root);
    let spellcheck =
        Spellcheck::new(&definition, &rules, Some(FUNCTION.to_owned())).expect("feature");
    assert!(spellcheck.wants(&filter("spellcheck?term=a", None)));
    assert!(!spellcheck.wants(&filter("suggest?term=a", None)));
    assert!(!spellcheck.wants(&filter("mlt?mlt.fl=:path", None)));
    assert!(!spellcheck.wants(&filter("text:a", None)));
    let without = Spellcheck::new(&definition, &rules, None).expect("feature");
    assert!(!without.wants(&filter("spellcheck?term=a", None)));
}

#[test]
fn parsing_takes_the_last_term_and_fails_as_oak_does() {
    assert_eq!(spellcheck_query("term=a&term=b").expect("parsed"), "b");
    assert_eq!(spellcheck_query("x=1&term=a&&").expect("parsed"), "a");
    let missing = spellcheck_query("x=1").expect_err("no term");
    assert_eq!(missing.java_class, "java.lang.NullPointerException");
    let unparsable = spellcheck_query("term=").expect_err("unparsable");
    assert_eq!(unparsable.java_class, "java.lang.RuntimeException");
    assert_eq!(
        unparsable.message,
        "Unparsable native Lucene Spellcheck query: term="
    );
}

#[test]
fn escaping_marks_the_classic_syntax() {
    let units = |text: &str| text.encode_utf16().collect::<Vec<u16>>();
    assert_eq!(
        escape(&units("a-b:c\\d/e\"f é")),
        units("a\\-b\\:c\\\\d\\/e\\\"f é")
    );
}

/// The re-check's `createPhraseQuery(":fulltext", escape(text))` over an
/// analyzer that throws at each stage, or whose first token has position
/// increment 0, as the image builds it
/// (`tests/fixtures/lucene-query-analyzer-failures/`).
#[test]
fn the_recheck_answers_every_analyzer_failure_as_the_image() {
    use crate::index::lucene::search::text::analysis_failures::{esc_units, printed, replay};
    let chain = |error: &crate::query::QueryError| {
        let mut links = Vec::new();
        let mut link = Some(error);
        while let Some(error) = link {
            let mut text = error.java_class.clone();
            if !error.message.is_empty() {
                text.push_str(": ");
                text.push_str(error.message.lossy());
            }
            links.push(text);
            link = error.cause.as_deref();
        }
        links.join(" | ")
    };
    replay("phrase", |analyzer, text| {
        let units: Vec<u16> = text.encode_utf16().collect();
        let stream = analyzer.tokens_units(super::FULLTEXT_FIELD, &escape(&units));
        match super::recheck_phrase(&stream, super::FULLTEXT_FIELD) {
            Ok(Some(query)) => printed(&query),
            Ok(None) => "= null".to_owned(),
            Err(error) if error.refusal.is_none() => {
                let chain: Vec<u16> = chain(&error).encode_utf16().collect();
                format!("! {}", esc_units(&chain))
            }
            Err(error) => format!("refused: {error}"),
        }
    });
}

/// Review follow-up 3 (task 1375): the image's helpful
/// `NullPointerException` texts (`tests/fixtures/query-review-1375-3/
/// out/npe.tsv`) for a request without `term` (`new Term(":spellcheck",
/// null)`) and for a suggestion the analyzer drops, whose `null` re-check
/// query the search throws on — directly, or as the `MUST` clause of the
/// `:ancestors` wrap.
#[test]
fn the_null_pointers_carry_the_image_s_texts() {
    use crate::index::lucene::search::scoring::searcher::IndexSearcher;
    let missing = spellcheck_query("x=1").expect_err("no term");
    assert_eq!(
        missing.message,
        "Cannot invoke \"java.lang.CharSequence.length()\" because \"text\" is null"
    );
    let case = Case {
        title: &[("analyzed", true), ("useInSpellcheck", true)],
        analyzer: Some("org.apache.lucene.analysis.en.EnglishAnalyzer"),
        ..Case::default()
    };
    let (segments, root) = store("english", &case);
    let root = NodeState::new(&segments, root);
    let (node, definition, rules) = read_definition(&root);
    let spellcheck =
        Spellcheck::new(&definition, &rules, Some(FUNCTION.to_owned())).expect("the feature");
    let data = open_index_directory(&segments, &node, &definition, ":data", None)
        .expect("a read")
        .expect(":data");
    let reader = IndexReaderView::open(&data)
        .expect("the reader")
        .expect("a commit");
    let searcher = IndexSearcher::new(&reader, Settings::IMAGE.boolean_clause_limit);
    let stop: Vec<u16> = "the".encode_utf16().collect();
    let rewrite = "Cannot invoke \"org.apache.lucene.search.Query.rewrite(\
                   org.apache.lucene.index.IndexReader)\" because ";
    let direct = spellcheck
        .accessible(&searcher, &stop, None)
        .expect_err("a null query");
    assert_eq!(direct.java_class, "java.lang.NullPointerException");
    assert_eq!(direct.message, format!("{rewrite}\"query\" is null"));
    let wrapped = spellcheck
        .accessible(&searcher, &stop, Some("/content"))
        .expect_err("a null clause");
    assert_eq!(
        wrapped.message,
        format!(
            "{rewrite}the return value of \"org.apache.lucene.search.BooleanClause.getQuery()\" \
             is null"
        )
    );
}
