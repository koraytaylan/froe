//! `LucenePropertyIndex.getLuceneFieldName(p, pr)` (QI §4.4): the Lucene
//! field a full-text term is searched in.
//!
//! Ported from Oak 1.90.0 `oak-lucene` `LucenePropertyIndex`
//! (`getLuceneFieldName`), `FieldNames` (`FULLTEXT`,
//! `FULLTEXT_RELATIVE_NODE`, `ANALYZED_FIELD_PREFIX`, `SIMILARITY_TAGS`,
//! `createFulltextFieldName`, `createAnalyzedFieldName`) and `oak-search`
//! `FulltextIndex.isNodePath`, Apache-2.0, read at the
//! `jackrabbit-oak-1.90.0` tag.

use crate::java_text::JavaText;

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
///
/// The property is a Java string, and so is the field: a name an `XPath`
/// escape made can hold an unpaired surrogate, which the field keeps.
pub(crate) fn lucene_field_name(property: Option<&JavaText>, path_transformed: bool) -> JavaText {
    let Some(property) = property else {
        return FULLTEXT.into();
    };
    let units = property.units();
    let prefixed = |prefix: &str, rest: &[u16]| {
        let mut field = JavaText::from(prefix);
        field.push_text(&JavaText::from_units(rest));
        field
    };
    let field = if units.ends_with(&[SLASH, u16::from(b'*')]) {
        if path_transformed {
            JavaText::from_units(name(&units))
        } else {
            prefixed(FULLTEXT_RELATIVE_NODE, parent_path(&units))
        }
    } else if path_transformed {
        prefixed(ANALYZED_FIELD_PREFIX, name(&units))
    } else {
        prefixed(ANALYZED_FIELD_PREFIX, &units)
    };
    if field == "*" { FULLTEXT.into() } else { field }
}

/// `/`.
const SLASH: u16 = b'/' as u16;

/// `PathUtils.getName(path)` of a relative path: the text after the last
/// `/`.
fn name(path: &[u16]) -> &[u16] {
    path.iter()
        .rposition(|&unit| unit == SLASH)
        .map_or(path, |slash| &path[slash + 1..])
}

/// `PathUtils.getParentPath(path)` of a relative path of at least two
/// elements (a node path `…/*`): the text before the last `/`, or `/`
/// when that is the only one.
fn parent_path(path: &[u16]) -> &[u16] {
    match path.iter().rposition(|&unit| unit == SLASH) {
        Some(0) => &path[..1],
        Some(slash) => &path[..slash],
        None => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::lucene_field_name;
    use crate::java_text::JavaText;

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
            let property = property.map(JavaText::from);
            let property = property.as_ref();
            assert_eq!(lucene_field_name(property, false), plain, "{property:?}");
            assert_eq!(
                lucene_field_name(property, true),
                transformed,
                "{property:?}"
            );
        }
        // An unpaired surrogate stays in the field (`full:q\ud800`).
        for (property, plain) in [
            (
                &[0x71, 0xD800][..],
                &[0x66, 0x75, 0x6C, 0x6C, 0x3A, 0x71, 0xD800][..],
            ),
            (
                &[0x63, 0xD800, 0x2F, 0x2A][..],
                &[
                    0x66, 0x75, 0x6C, 0x6C, 0x6E, 0x6F, 0x64, 0x65, 0x3A, 0x63, 0xD800,
                ][..],
            ),
        ] {
            let field = lucene_field_name(Some(&JavaText::from_units(property)), false);
            assert_eq!(*field.units(), *plain);
        }
    }
}
