//! `LucenePropertyIndex.getLuceneFieldName(p, pr)` (QI §4.4): the Lucene
//! field a full-text term is searched in.
//!
//! Ported from Oak 1.90.0 `oak-lucene` `LucenePropertyIndex`
//! (`getLuceneFieldName`), `FieldNames` (`FULLTEXT`,
//! `FULLTEXT_RELATIVE_NODE`, `ANALYZED_FIELD_PREFIX`, `SIMILARITY_TAGS`,
//! `createFulltextFieldName`, `createAnalyzedFieldName`) and `oak-search`
//! `FulltextIndex.isNodePath`, Apache-2.0, read at the
//! `jackrabbit-oak-1.90.0` tag.

/// `FieldNames.FULLTEXT`: the node-scope field every analyzed value of a
/// node goes into.
pub(crate) const FULLTEXT: &str = ":fulltext";

/// `FieldNames.FULLTEXT_RELATIVE_NODE`: the prefix of an aggregated
/// relative node's full-text field.
const FULLTEXT_RELATIVE_NODE: &str = "fullnode:";

/// `FieldNames.ANALYZED_FIELD_PREFIX`: the prefix of a property's analyzed
/// field.
const ANALYZED_FIELD_PREFIX: &str = "full:";

/// `FieldNames.SIMILARITY_TAGS`, the dynamic-boost tags field (no colon).
pub(crate) const SIMILARITY_TAGS: &str = "simtags";

/// `FieldNames.createAnalyzedFieldName(name)`: `full:` + the name.
pub(crate) fn analyzed_field_name(name: &str) -> String {
    format!("{ANALYZED_FIELD_PREFIX}{name}")
}

/// `getLuceneFieldName(p, pr)` (QI §4.4) for the full-text property `p`
/// (`None` for every property) of a plan that is `path_transformed` or not:
///
/// * `None` → `:fulltext`;
/// * a node path (`p` ends with `/*`, `FulltextIndex.isNodePath`) →
///   `fullnode:` + its parent (`createFulltextFieldName`), or, when the
///   path is transformed, its last element `*`, which then maps to
///   `:fulltext`;
/// * any other `p` → `full:` + `p`, or `full:` + its last element when the
///   path is transformed.
pub(crate) fn lucene_field_name(property: Option<&str>, path_transformed: bool) -> String {
    let Some(property) = property else {
        return FULLTEXT.to_owned();
    };
    let field = if property.ends_with("/*") {
        if path_transformed {
            name(property).to_owned()
        } else {
            format!("{FULLTEXT_RELATIVE_NODE}{}", parent_path(property))
        }
    } else if path_transformed {
        analyzed_field_name(name(property))
    } else {
        analyzed_field_name(property)
    };
    if field == "*" {
        FULLTEXT.to_owned()
    } else {
        field
    }
}

/// `PathUtils.getName(path)` of a relative path: the text after the last
/// `/`.
fn name(path: &str) -> &str {
    path.rfind('/').map_or(path, |slash| &path[slash + 1..])
}

/// `PathUtils.getParentPath(path)` of a relative path of at least two
/// elements (a node path `…/*`): the text before the last `/`, or `/`
/// when that is the only one.
fn parent_path(path: &str) -> &str {
    match path.rfind('/') {
        Some(0) => "/",
        Some(slash) => &path[..slash],
        None => "",
    }
}

#[cfg(test)]
mod tests {
    use super::lucene_field_name;

    /// The table of QI §4.4, both columns.
    #[test]
    fn field_names_follow_the_table_of_qi_4_4() {
        let rows = [
            (None, ":fulltext", ":fulltext"),
            (Some("jcr:content/*"), "fullnode:jcr:content", ":fulltext"),
            (Some("a/b/*"), "fullnode:a/b", ":fulltext"),
            (Some("title"), "full:title", "full:title"),
            (
                Some("jcr:content/title"),
                "full:jcr:content/title",
                "full:title",
            ),
        ];
        for (property, plain, transformed) in rows {
            assert_eq!(lucene_field_name(property, false), plain, "{property:?}");
            assert_eq!(
                lucene_field_name(property, true),
                transformed,
                "{property:?}"
            );
        }
    }
}
