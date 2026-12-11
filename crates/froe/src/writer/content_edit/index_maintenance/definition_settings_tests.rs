//! A synchronous Lucene definition whose setting Oak cannot convert
//! (`documents::config_util`, `documents::definition_settings`).
//! `LuceneIndexEditorProvider.getIndexEditor` builds `LuceneIndexDefinition`
//! for the commit; `IndexUpdate` catches an `IllegalStateException` out of
//! it — every multi-valued setting — and skips the definition for the
//! commit, leaving its `reindex` flag set, while any other exception
//! (`NumberFormatException`, `ArithmeticException`,
//! `IllegalArgumentException`, `NullPointerException`) fails the commit.
//! One test per class of setting, plus the conversions that succeed.

use crate::content::property::PropertyType;
use crate::writer::content_edit::fixture::Node;
use crate::writer::content_edit::problem::{EditError, EditProblem};

use super::lifecycle_lucene_tests::hybrid;
use super::lifecycle_tests::{boolean, child, commit, node, repository, set_line, titled};

/// A synchronous Lucene definition, each level adjusted by its closure.
fn lucene(
    definition: impl FnOnce(Node) -> Node,
    rule: impl FnOnce(Node) -> Node,
    property: impl FnOnce(Node) -> Node,
) -> Node {
    definition(
        Node::typed("oak:QueryIndexDefinition")
            .string("type", "lucene")
            .string(
                "codec",
                crate::index::lucene::documents::rules::OAK_CODEC_NAME,
            ),
    )
    .child(
        "indexRules",
        Node::typed("nt:unstructured").child(
            "nt:unstructured",
            rule(Node::typed("nt:unstructured")).child(
                "properties",
                Node::typed("nt:unstructured").child(
                    "title",
                    property(
                        Node::typed("nt:unstructured")
                            .string("name", "jcr:title")
                            .boolean("propertyIndex", true),
                    ),
                ),
            ),
        ),
    )
}

/// What a commit beside a `reindex`-flagged `definition` comes to: the
/// refusal's rule and details in full; `accepted` when the definition was
/// rebuilt; `skipped` when the commit went through and left the
/// definition untouched, still flagged and without `:data`.
fn outcome(definition: Node) -> String {
    committed(definition.boolean("reindex", true))
}

fn committed(definition: Node) -> String {
    let (mut store, head) = repository(
        vec![("lucene", definition)],
        Node::typed("nt:unstructured").child("a", titled("alpha")),
    );
    match commit(
        &mut store,
        head,
        &[&set_line("/content", "x", "String", r#""y""#)],
    ) {
        Err(EditError::Refused {
            problem: EditProblem::Refused { rule, details, .. },
            ..
        }) => format!("{rule} {details}"),
        Err(other) => format!("other {other}"),
        Ok((head, _)) => {
            let definition = node(&store, head, "/oak:index/lucene");
            if child(&definition, ":data").is_none()
                && boolean(&definition, "reindex") == Some(true)
            {
                "skipped".to_owned()
            } else {
                "accepted".to_owned()
            }
        }
    }
}

fn same<T>(node: T) -> T {
    node
}

#[test]
fn a_multi_valued_boolean_skips_the_definition() {
    // `IndexingRule`: `getOptionalValue(config, "inherited", true)` throws
    // `IllegalStateException`, which `IndexUpdate` catches.
    assert_eq!(
        outcome(lucene(
            same,
            |rule| rule.multiple("inherited", PropertyType::Boolean, &["true", "false"]),
            same,
        )),
        "skipped"
    );
}

#[test]
fn an_int_setting_fails_on_text_and_on_overflow() {
    // `PropertyDefinition`: `getOptionalValue(defn, "weight", int)` is
    // `Math.toIntExact(getValue(LONG))`: `Long.parseLong` of a STRING ...
    assert_eq!(
        outcome(lucene(same, same, |property| property.string("weight", "heavy"))),
        "IndexUpdate NumberFormatException: For input string: \"heavy\""
    );
    // ... and `toIntExact` of a LONG past `int`.
    assert_eq!(
        outcome(lucene(
            |definition| definition.prop("blobSize", PropertyType::Long, "3000000000"),
            same,
            same,
        )),
        "IndexUpdate ArithmeticException: integer overflow"
    );
}

#[test]
fn a_long_setting_fails_on_text() {
    // `getOptionalValue(defn, "entryCount", DEFAULT_ENTRY_COUNT)`, a long.
    assert_eq!(
        outcome(lucene(
            |definition| definition.string("entryCount", "many"),
            same,
            same,
        )),
        "IndexUpdate NumberFormatException: For input string: \"many\""
    );
}

#[test]
fn a_float_or_double_setting_fails_on_text() {
    // `IndexingRule`: `getOptionalValue(config, "boost", float)` is
    // `getValue(DOUBLE).floatValue()`, `Double.parseDouble` of a STRING.
    assert_eq!(
        outcome(lucene(same, |rule| rule.string("boost", " loud "), same)),
        "IndexUpdate NumberFormatException: For input string: \"loud\""
    );
    // `getOptionalValue(defn, "costPerExecution", 1.0)`: blank text is
    // `Double.parseDouble`'s "empty String".
    assert_eq!(
        outcome(lucene(
            |definition| definition.string("costPerExecution", "  "),
            same,
            same,
        )),
        "IndexUpdate NumberFormatException: empty String"
    );
}

#[test]
fn a_multi_valued_string_setting_skips_the_definition() {
    // `PropertyDefinition`: `getOptionalValue(defn, "function", null)`.
    assert_eq!(
        outcome(lucene(same, same, |property| property.multiple(
            "function",
            PropertyType::String,
            &["lower([jcr:title])", "upper([jcr:title])"],
        ))),
        "skipped"
    );
}

#[test]
fn a_multi_valued_setting_read_outside_the_constructor_skips_too() {
    // `LuceneIndexDefinition`'s own `saveDirectoryListing` read runs after
    // `super(...)`, outside the constructor's `try`, and is still inside
    // `getIndexEditor`.
    assert_eq!(
        outcome(lucene(
            |definition| definition.multiple(
                "saveDirectoryListing",
                PropertyType::Boolean,
                &["true"],
            ),
            same,
            same,
        )),
        "skipped"
    );
}

#[test]
fn the_format_version_fails_before_the_constructor() {
    // `IndexFormatVersion.getVersion(Math.toIntExact(getValue(LONG)))`.
    assert_eq!(
        outcome(lucene(
            |definition| definition.prop("compatVersion", PropertyType::Long, "3"),
            same,
            same,
        )),
        "IndexUpdate IllegalArgumentException: Unknown version : 3"
    );
    // A direct `getValue` of a multi-valued property: `Validate.checkState`'s
    // bare `IllegalStateException`, caught like the rest.
    assert_eq!(
        outcome(lucene(
            |definition| definition.multiple("compatVersion", PropertyType::Long, &["2"]),
            same,
            same,
        )),
        "skipped"
    );
}

#[test]
fn a_multi_valued_direct_read_skips_the_definition() {
    // `buildMimeTypeMap`: `getValue(Type.STRING)` of `mappedType`.
    assert_eq!(
        outcome(lucene(
            |definition| definition.child(
                "tika",
                Node::typed("nt:unstructured").child(
                    "mimeTypes",
                    Node::typed("nt:unstructured").child(
                        "application",
                        Node::typed("nt:unstructured").child(
                            "x-custom",
                            Node::typed("nt:unstructured").multiple(
                                "mappedType",
                                PropertyType::String,
                                &["text/plain", "text/html"],
                            ),
                        ),
                    ),
                ),
            ),
            same,
            same,
        )),
        "skipped"
    );
}

#[test]
fn a_type_that_is_not_a_single_string_fails_with_a_null_pointer() {
    // `getPropertyType`: `getString("type")` is null for a NAME, and
    // `PropertyType.valueFromName(null)` dereferences it.
    assert!(
        outcome(lucene(same, same, |property| property.prop(
            "type",
            PropertyType::Name,
            "String"
        )))
        .starts_with("IndexUpdate NullPointerException: ")
    );
}

#[test]
fn values_oak_converts_and_reads_it_skips_are_accepted() {
    // A DOUBLE weight is `(long) 2.5`, a padded STRING boost parses, a
    // STRING "TRUE" is `Boolean.parseBoolean`, a DECIMAL `blobSize` is
    // `BigDecimal.longValue`.
    assert_eq!(
        outcome(lucene(
            |definition| definition
                .prop("blobSize", PropertyType::Decimal, "2048.75")
                .string("evaluatePathRestrictions", "TRUE"),
            |rule| rule.string("boost", " 2.0 "),
            |property| property.prop("weight", PropertyType::Double, "2.5"),
        )),
        "accepted"
    );
    // `getOptionalValueIfIndexed`: an unindexed definition reads none of
    // its gated settings, whatever they hold.
    assert_eq!(
        outcome(lucene(same, same, |property| property
            .boolean("index", false)
            .multiple(
                "analyzed",
                PropertyType::Boolean,
                &["true", "false"]
            ))),
        "accepted"
    );
}

#[test]
fn a_hybrid_definitions_property_callback_fails_and_skips_the_same_way() {
    // The hybrid editor builds the same `LuceneIndexDefinition` for its
    // property callback, on every commit.
    assert_eq!(
        committed(hybrid(false).string("costPerEntry", "cheap")),
        "IndexUpdate NumberFormatException: For input string: \"cheap\""
    );
    // A multi-valued one skips the definition: the commit goes through and
    // no `:property-index` entry is written for the new title.
    let (mut store, head) = repository(
        vec![(
            "hybrid",
            hybrid(false).multiple("costPerEntry", PropertyType::Double, &["1.0"]),
        )],
        Node::typed("nt:unstructured"),
    );
    let (head, _) = commit(
        &mut store,
        head,
        &[r#"{"op":"add-node","path":"/content/a","primaryType":"nt:unstructured","properties":{"jcr:title":{"type":"String","value":"alpha"}}}"#],
    )
    .unwrap();
    assert!(child(&node(&store, head, "/oak:index/hybrid"), ":property-index").is_none());
}
