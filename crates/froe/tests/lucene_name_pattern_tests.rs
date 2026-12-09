//! `isRegexp` property names, replayed against Java's own engine.
//!
//! `tests/fixtures/java-regular-expression-vectors.tsv` holds a table of
//! patterns and property paths that the judge evaluated inside the pinned
//! image, through Oak's own `NamePattern` logic — the parent-and-name
//! split and a whole-string match, not a bare regular-expression match.
//!
//! Every pattern must answer as Java does: froe evaluates the name
//! expression with its exact `java.util.regex` engine, so only a pattern
//! Java's own parser refuses is refused.
//!
//! `docs/analysis/lucene-oak-documents.md` §2.4 is the specification these
//! confirm.

use froe::index::IndexError;
use froe::index::lucene::documents::name_pattern::{ALL_PROPERTIES, NamePattern};

fn fixture(name: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("read {name}: {error}"))
}

/// One row: a pattern, a property path, and Java's verdict.
struct Vector {
    pattern: String,
    path: String,
    verdict: String,
}

fn vectors() -> Vec<Vector> {
    let text = fixture("java-regular-expression-vectors.tsv");
    let mut rows = Vec::new();
    for line in text.lines() {
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        let fields: Vec<&str> = line.split('\t').collect();
        assert_eq!(fields.len(), 3, "three columns: {line}");
        rows.push(Vector {
            pattern: unescape(fields[0]),
            path: unescape(fields[1]),
            verdict: fields[2].to_owned(),
        });
    }
    rows
}

fn unescape(text: &str) -> String {
    if text == "\\e" {
        String::new()
    } else {
        text.to_owned()
    }
}

/// Every row answers as Java does: a pattern Java's parser refuses is
/// refused here as a `PatternSyntaxException`, and every other one matches
/// exactly as Java's engine did.
#[test]
fn every_pattern_answers_as_javas_own_engine_does() {
    for vector in vectors() {
        match NamePattern::parse("/oak:index/test", &vector.pattern) {
            Ok(pattern) => {
                assert_ne!(
                    vector.verdict, "invalid",
                    "froe accepted {:?}, which Java's own parser refuses",
                    vector.pattern
                );
                let matched = pattern.matches(&vector.path).expect("a verdict");
                assert_eq!(
                    matched,
                    vector.verdict == "match",
                    "{:?} against {:?}: Java says {}",
                    vector.pattern,
                    vector.path,
                    vector.verdict
                );
            }
            Err(refusal) => {
                assert_eq!(
                    vector.verdict, "invalid",
                    "froe refuses {:?}, which Java compiles: {refusal}",
                    vector.pattern
                );
                assert!(
                    matches!(refusal, IndexError::NamePatternFailed { .. }),
                    "{refusal}"
                );
                assert!(refusal.to_string().contains("near index"), "{refusal}");
            }
        }
    }
}

/// The catch-all is the one pattern whose parent is special-cased, and it
/// is what the fixture's default definition uses.
#[test]
fn the_catch_all_pattern_matches_a_relative_name_and_no_path() {
    let pattern = NamePattern::parse("/oak:index/test", ALL_PROPERTIES).expect("the catch-all");
    let matches = |path: &str| pattern.matches(path).expect("a verdict");
    assert!(matches("jcr:title"));
    // A hidden name goes through the patterns too, which is the bug
    // compatibility Oak's own comment records.
    assert!(matches(":nodeName"));
    assert!(!matches("jcr:content/jcr:title"));
    assert_eq!(pattern.text(), ALL_PROPERTIES);
}

/// Without the special case, a pattern's parent path has to equal the
/// property's — which is what makes `jcr:content/.*` a relative-name
/// pattern and `/.*` one that matches only an absolute path.
#[test]
fn a_patterns_parent_path_must_equal_the_propertys() {
    let relative = NamePattern::parse("/oak:index/test", "jcr:content/.*").expect("a pattern");
    let verdict = |pattern: &NamePattern, path: &str| pattern.matches(path).expect("a verdict");
    assert!(verdict(&relative, "jcr:content/jcr:title"));
    assert!(!verdict(&relative, "jcr:title"));
    assert!(!verdict(&relative, "other/jcr:title"));
    let absolute = NamePattern::parse("/oak:index/test", "/.*").expect("a pattern");
    assert!(verdict(&absolute, "/jcr:title"));
    assert!(!verdict(&absolute, "jcr:title"));
}

/// Java's full syntax is evaluated, not a subset: escapes, counted
/// quantifiers, inline flags, look-arounds and back-references.
#[test]
fn constructs_beyond_the_former_subset_are_evaluated() {
    let verdict = |pattern: &str, path: &str| {
        NamePattern::parse("/oak:index/test", pattern)
            .expect("Java compiles it")
            .matches(path)
            .expect("a verdict")
    };
    assert!(verdict(r"\d+", "123"));
    assert!(!verdict(r"\w+", "a-b"));
    assert!(verdict("a{2,3}", "aaa"));
    assert!(verdict("(?i)abc", "ABC"));
    assert!(verdict("(?:ab)c", "abc"));
    assert!(verdict(r"(a)\1", "aa"));
    assert!(!verdict("(?=a)b", "b"));
    assert!(verdict("(a*)*b", "aaab"));
    assert!(verdict("jcr:content/\\p{Lu}.*", "jcr:content/Title"));
}
