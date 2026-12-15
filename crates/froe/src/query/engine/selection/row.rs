//! The row a query evaluates: each selector's current index row, read
//! through the administrative session's tree over the store
//! ([`RowNodes`], QE §4.5, §9; QL §12.2).
//!
//! The session's `Tree` (`oak-core` `plugins/tree/impl/AbstractTree.java`
//! of Apache Jackrabbit Oak 1.90.0, read at the tag) hides every item
//! whose name starts with `:`; its properties are the node state's in
//! order (`jcr:primaryType`, `jcr:mixinTypes`, then the template's); its
//! children follow `getChildNames()`: with a `NAMES` `:childOrder`, the
//! listed names that are children (each once), then the others in the
//! child map's order (`OrderedChildnameIterator`); otherwise the map's
//! order (WSS §4.2).

use std::collections::HashMap;

use crate::content::property::PropertyValue as StoredValue;
use crate::content::{BinaryValue, NodeState, PropertyState, PropertyValues};
use crate::query::QueryError;
#[cfg(test)]
use crate::query::engine::evaluate::Evaluator;
use crate::query::engine::evaluate::operands::{RowNodes, path_elements};
use crate::query::indexes::property::unreadable;
use crate::query::model::index_api::{IndexRow, RowView};

use crate::query::model::values::{
    BinaryReference, JavaBigDecimal, PropertyType, PropertyValue, Value,
};

/// `:childOrder`.
const CHILD_ORDER: &str = ":childOrder";

/// One selector's current row: `SelectorImpl.currentRow`, `None` before
/// the first row, after the last and on an outer join's null side.
#[derive(Debug, Clone, Default)]
pub(crate) struct SelectorRow {
    /// The index row.
    pub(crate) row: Option<IndexRow>,
    /// Whether the selector's index is a `FulltextQueryIndex` (QI §1).
    pub(crate) full_text_index: bool,
    /// Whether the selector's index is a `NativeQueryIndex`, which only
    /// compatVersion 1's `AggregateIndex` (full-text, not native) tells
    /// apart from `full_text_index`.
    pub(crate) native_query_index: bool,
}

/// The current rows of a query's selectors over the store: what
/// constraints, join conditions, columns and orderings read (the
/// [`RowNodes`] that `evaluate-constraints-per-row` declared).
pub(crate) struct StoreRow<'r, 'a> {
    /// The query's evaluator; [`RowView::property`] is its
    /// `current_oak_property`.
    #[cfg(test)]
    pub(crate) evaluator: &'r Evaluator<'r>,
    /// The content root (the query's `rootState`).
    pub(crate) root: NodeState<'a>,
    /// Each selector's current row, in `QueryImpl.selectors` order.
    pub(crate) selectors: &'r [SelectorRow],
}

impl StoreRow<'_, '_> {
    /// The selector's current index row.
    fn current(&self, selector: usize) -> Option<&IndexRow> {
        self.selectors.get(selector)?.row.as_ref()
    }

    /// The stored node at the absolute `path`, walked from the root by
    /// `getChildNode`.
    fn node(&self, path: &str) -> Result<Option<NodeState<'_>>, QueryError> {
        let mut node = self.root;
        for name in path_elements(path) {
            match node.child_node(name).map_err(|error| unreadable(&error))? {
                Some(child) => node = child,
                None => return Ok(None),
            }
        }
        Ok(Some(node))
    }

    /// The existing node at `path`: [`RowNodes`] is only asked about nodes
    /// it said exist.
    fn existing(&self, path: &str) -> Result<NodeState<'_>, QueryError> {
        self.node(path)?
            .ok_or_else(|| unreadable(&format!("the node {path} is not in the store")))
    }
}

impl RowView for StoreRow<'_, '_> {
    fn selector_path(&self, selector: usize) -> Option<&str> {
        self.current(selector).map(|row| row.path.as_str())
    }

    #[cfg(test)]
    fn property(
        &self,
        selector: usize,
        relative_path: &str,
    ) -> Result<Option<PropertyValue>, QueryError> {
        Ok(self
            .evaluator
            .current_oak_property(self, selector, relative_path, None)?
            .map(|current| current.value))
    }

    fn index_column(
        &self,
        selector: usize,
        column: &str,
    ) -> Result<Option<&PropertyValue>, QueryError> {
        match self.current(selector) {
            Some(row) => row.column(column),
            None => Ok(None),
        }
    }

    fn uses_full_text_index(&self, selector: usize) -> bool {
        self.selectors
            .get(selector)
            .is_some_and(|row| row.full_text_index)
    }

    fn uses_native_query_index(&self, selector: usize) -> bool {
        self.selectors
            .get(selector)
            .is_some_and(|row| row.native_query_index)
    }
}

impl RowNodes for StoreRow<'_, '_> {
    fn is_virtual_row(&self, selector: usize) -> bool {
        self.current(selector).is_some_and(|row| row.is_virtual)
    }

    fn node_exists(&self, path: &str) -> Result<bool, QueryError> {
        Ok(self.node(path)?.is_some())
    }

    fn node_property(&self, path: &str, name: &str) -> Result<Option<PropertyValue>, QueryError> {
        if is_hidden(name) {
            return Ok(None);
        }
        let node = self.existing(path)?;
        match node.property(name).map_err(|error| unreadable(&error))? {
            Some(state) => {
                let mut value = stored_value(&state)?;
                external_records(&node, name, &mut value)?;
                Ok(Some(value))
            }
            None => Ok(None),
        }
    }

    fn node_properties(&self, path: &str) -> Result<Vec<PropertyValue>, QueryError> {
        let node = self.existing(path)?;
        node.properties()
            .map_err(|error| unreadable(&error))?
            .iter()
            .filter(|state| !is_hidden(&state.name))
            .map(stored_value)
            .collect()
    }

    fn child_paths(&self, path: &str) -> Result<Vec<String>, QueryError> {
        let node = self.existing(path)?;
        let names = child_names(&node)?;
        Ok(names
            .into_iter()
            .filter(|name| !is_hidden(name))
            .map(|name| {
                if path == "/" {
                    format!("/{name}")
                } else {
                    format!("{path}/{name}")
                }
            })
            .collect())
    }
}

/// `NodeStateUtils.isHidden(name)`.
fn is_hidden(name: &str) -> bool {
    name.starts_with(':')
}

/// `AbstractTree.getChildNames()` over a stored node (module docs).
fn child_names(node: &NodeState<'_>) -> Result<Vec<String>, QueryError> {
    let all: Vec<String> = node
        .child_node_entries()
        .map_err(|error| unreadable(&error))?
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    let order = node
        .property(CHILD_ORDER)
        .map_err(|error| unreadable(&error))?;
    // `order.getType() == NAMES`: any other type orders nothing.
    let Some(PropertyState {
        property_type: PropertyType::Name,
        values: PropertyValues::Multiple(listed),
        ..
    }) = order
    else {
        return Ok(all);
    };
    Ok(ordered_child_names(
        listed.iter().filter_map(|value| match value {
            StoredValue::Name(name) => Some(name.as_str()),
            _ => None,
        }),
        all,
    ))
}

/// `OrderedChildnameIterator(ordered, all)`, drained: each listed name
/// that is a child, in `listed` order (consuming the earliest unconsumed
/// occurrence in `all`), then every remaining child in `all`'s order.
fn ordered_child_names<'n>(
    listed: impl Iterator<Item = &'n str>,
    mut all: Vec<String>,
) -> Vec<String> {
    let len = all.len();
    let mut next = vec![usize::MAX; len];
    let mut heads: HashMap<&str, usize> = HashMap::with_capacity(len);
    for (idx, name) in all.iter().enumerate().rev() {
        if let Some(prev) = heads.insert(name.as_str(), idx) {
            next[idx] = prev;
        }
    }
    let mut consumed = vec![false; len];
    let mut order = Vec::with_capacity(len);
    for name in listed {
        if let Some(head) = heads.get_mut(name)
            && *head != usize::MAX
        {
            let idx = *head;
            *head = next[idx];
            consumed[idx] = true;
            order.push(idx);
        }
    }
    drop(heads);
    let mut names = Vec::with_capacity(len);
    for idx in order {
        names.push(std::mem::take(&mut all[idx]));
    }
    for (idx, name) in all.into_iter().enumerate() {
        if !consumed[idx] {
            names.push(name);
        }
    }
    names
}

/// Gives each external binary of the stored property `name` its value
/// record ([`BinaryReference::StoredExternal`]), whose id is the
/// `SegmentBlob`'s `toString()` a native query's text prints (probed,
/// `tests/fixtures/query-review-1375-3/out/values.tsv`).
fn external_records(
    node: &NodeState<'_>,
    name: &str,
    value: &mut PropertyValue,
) -> Result<(), QueryError> {
    let external = |value: &Value| {
        matches!(
            value,
            Value::Binary(BinaryReference::Stored(BinaryValue::External { .. }))
        )
    };
    if !value.values.iter().any(external) {
        return Ok(());
    }
    let records = node
        .property_value_records(name)
        .map_err(|error| unreadable(&error))?
        .unwrap_or_default();
    for (single, record_identifier) in value.values.iter_mut().zip(records) {
        if let Value::Binary(BinaryReference::Stored(BinaryValue::External { blob_identifier })) =
            single
        {
            *single = Value::Binary(BinaryReference::StoredExternal {
                record_identifier,
                blob_identifier: std::mem::take(blob_identifier),
            });
        }
    }
    Ok(())
}

/// A stored property as a query value (`Origin::Segment`): names, paths,
/// references and URIs as their text, binaries by reference, decimals
/// parsed where their text is `BigDecimal.toString()`'s.
///
/// A stored DECIMAL whose text is not canonical, or does not parse, stays
/// text ([`Value::StoredDecimal`]): `SegmentPropertyState.getValue` hands
/// a string read the stored text and parses it (`new BigDecimal`) only
/// for a number read, so its `NumberFormatException` is raised there, not
/// when the row is read.
///
/// # Errors
///
/// None yet; the signature keeps room for a read that fails.
pub(crate) fn stored_value(state: &PropertyState) -> Result<PropertyValue, QueryError> {
    let value = |stored: &StoredValue| -> Result<Value, QueryError> {
        Ok(match stored {
            StoredValue::String(text)
            | StoredValue::Name(text)
            | StoredValue::Path(text)
            | StoredValue::Reference(text)
            | StoredValue::WeakReference(text)
            | StoredValue::Uri(text) => Value::String(text.into()),
            StoredValue::Binary(binary) => Value::Binary(BinaryReference::Stored(binary.clone())),
            StoredValue::Long(number) => Value::Long(*number),
            StoredValue::Double(number) => Value::Double(*number),
            StoredValue::Date(text) => Value::Date(text.clone()),
            StoredValue::Boolean(truth) => Value::Boolean(*truth),
            StoredValue::Decimal(text) => match JavaBigDecimal::parse(text) {
                Ok(number) if number.to_string() == *text => Value::Decimal(number),
                _ => Value::StoredDecimal(text.clone()),
            },
        })
    };
    Ok(match &state.values {
        PropertyValues::Single(stored) => {
            PropertyValue::single(state.property_type, value(stored)?)
        }
        PropertyValues::Multiple(stored) => PropertyValue::array(
            state.property_type,
            stored.iter().map(value).collect::<Result<_, _>>()?,
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query::engine::evaluate::operands::Current;
    use crate::query::indexes::property::test_support::with_root;
    use crate::query::model::settings::Settings;
    use crate::query::model::values::conversion::{NO_STORE, OakPathMapper};
    use crate::writer::content_edit::fixture::Node;

    struct Identity;

    impl OakPathMapper for Identity {
        fn oak_path(&self, jcr_path: &str) -> Option<String> {
            Some(jcr_path.to_owned())
        }
    }

    fn string(text: &str) -> PropertyValue {
        PropertyValue::single(PropertyType::String, Value::String(text.into()))
    }

    /// `/t` (ordered: `:childOrder` lists `c`, `x`, `a`, `c`), children
    /// stored `a`, `b`, `c`, `:hidden`; `/t/a` with properties.
    fn store() -> Node {
        let t = Node::typed("nt:unstructured")
            .child(
                "a",
                Node::typed("nt:unstructured")
                    .mixin("mix:title")
                    .string("p", "x")
                    .string(":secret", "s")
                    .multiple("tags", PropertyType::Long, &["1", "2"])
                    .prop("d", PropertyType::Decimal, "1.50")
                    .child("jcr:content", Node::default().string("title", "inner")),
            )
            .child("b", Node::default())
            .child("c", Node::default())
            .child(":hidden", Node::default())
            .names(":childOrder", &["c", "x", "a", "c"]);
        Node::default().child("t", t)
    }

    fn with_row(selectors: &[SelectorRow], check: impl FnOnce(&StoreRow<'_, '_>)) {
        with_root(&store(), |root| {
            let names = vec!["s".to_owned(), "u".to_owned()];
            let settings = Settings::IMAGE;
            let evaluator = Evaluator {
                selectors: &names,
                bindings: &[],
                settings: &settings,
                binaries: NO_STORE,
                mapper: &Identity,
            };
            let row = StoreRow {
                evaluator: &evaluator,
                root: *root,
                selectors,
            };
            check(&row);
        });
    }

    fn at(path: &str) -> SelectorRow {
        SelectorRow {
            row: Some(IndexRow {
                path: path.to_owned(),
                columns: vec![("jcr:score".to_owned(), Some(string("0.5")))],
                is_virtual: false,
                failing_columns: Vec::new(),
            }),
            full_text_index: true,
            native_query_index: true,
        }
    }

    /// A stored DECIMAL reads as its stored text and throws only when read
    /// as a number; the messages are the image's `new BigDecimal`
    /// (`q13-utf8-lone-surrogates/number-parse.tsv`, `bigDecimal/8`, and
    /// `bigDecimal/9`–`/11` for the canonical forms).
    #[test]
    fn a_stored_decimal_parses_only_on_a_number_read() {
        use crate::query::model::values::conversion::{Origin, text};
        let stored = |value: &str| {
            stored_value(&PropertyState {
                name: "d".to_owned(),
                property_type: PropertyType::Decimal,
                values: PropertyValues::Single(StoredValue::Decimal(value.to_owned())),
            })
            .expect("the row reads")
        };
        // Canonical text is the parsed number.
        assert!(matches!(stored("1.50").values[..], [Value::Decimal(_)]));
        for (value, number) in [("abc", None), ("-0", Some("0")), ("1.0E+1", Some("10"))] {
            let read = stored(value);
            assert_eq!(read.values, [Value::StoredDecimal(value.to_owned())]);
            assert_eq!(text(&read.values[0], NO_STORE).expect("text"), value);
            let decimal = read.value_as(PropertyType::Decimal, Origin::Segment, NO_STORE);
            match number {
                Some(number) => match decimal.expect("parses") {
                    Value::Decimal(parsed) => assert_eq!(parsed.to_string(), number, "{value}"),
                    other => panic!("not a decimal: {other:?}"),
                },
                None => assert_eq!(
                    decimal.expect_err("not a number").to_string(),
                    "java.lang.NumberFormatException: Character a is neither a decimal digit \
                     number, decimal point, nor \"e\" notation exponential mark."
                ),
            }
        }
    }

    #[test]
    fn children_follow_the_child_order_then_the_map() {
        let listed = ["c", "x", "a", "c"];
        let all = vec!["a".to_owned(), "b".to_owned(), "c".to_owned()];
        assert_eq!(
            ordered_child_names(listed.into_iter(), all.clone()),
            ["c", "a", "b"]
        );
        // Nothing listed: the map's order.
        assert_eq!(ordered_child_names([].into_iter(), all.clone()), all);
        with_row(&[at("/t"), SelectorRow::default()], |row| {
            let children = row.child_paths("/t").expect("children");
            // `:hidden` never shows; `b` follows the listed ones.
            assert_eq!(children, ["/t/c", "/t/a", "/t/b"]);
            assert_eq!(row.child_paths("/").expect("root"), ["/t"]);
        });
    }

    #[test]
    fn the_session_tree_hides_colon_names() {
        with_row(&[at("/t/a"), SelectorRow::default()], |row| {
            assert!(row.node_exists("/t/a/jcr:content").expect("read"));
            assert!(!row.node_exists("/t/zz").expect("read"));
            assert_eq!(row.node_property("/t/a", ":secret").expect("read"), None);
            assert_eq!(
                row.node_property("/t/a", "p").expect("read"),
                Some(string("x"))
            );
            // The node state's order: the type names first, then the
            // template's (whatever order it keeps), `:secret` left out.
            let properties = row.node_properties("/t/a").expect("read");
            assert_eq!(properties.len(), 5);
            assert_eq!(
                properties[0],
                PropertyValue::single(PropertyType::Name, Value::String("nt:unstructured".into()))
            );
            assert_eq!(
                properties[1],
                PropertyValue::array(PropertyType::Name, vec![Value::String("mix:title".into())])
            );
            let of_type = |property_type| {
                properties[2..]
                    .iter()
                    .find(|property| property.property_type == property_type)
                    .expect("present")
            };
            assert_eq!(of_type(PropertyType::String), &string("x"));
            assert_eq!(
                of_type(PropertyType::Long),
                &PropertyValue::array(PropertyType::Long, vec![Value::Long(1), Value::Long(2)])
            );
            assert_eq!(
                of_type(PropertyType::Decimal).values,
                [Value::Decimal(
                    JavaBigDecimal::parse("1.50").expect("decimal")
                )]
            );
        });
    }

    #[test]
    fn the_row_view_reads_the_current_rows() {
        with_row(&[at("/t/a"), SelectorRow::default()], |row| {
            assert_eq!(row.selector_path(0), Some("/t/a"));
            assert_eq!(row.selector_path(1), None);
            assert_eq!(row.selector_path(7), None);
            assert!(row.uses_full_text_index(0));
            assert!(!row.uses_full_text_index(1));
            assert!(!row.is_virtual_row(0));
            assert_eq!(row.index_column(0, "jcr:score"), Ok(Some(&string("0.5"))));
            assert_eq!(row.index_column(0, "rep:excerpt"), Ok(None));
            assert_eq!(row.index_column(1, "jcr:score"), Ok(None));
            // `property` is `currentOakProperty`: relative, pseudo and
            // missing properties.
            assert_eq!(
                row.property(0, "jcr:content/title").expect("read"),
                Some(string("inner"))
            );
            assert_eq!(row.property(0, "p").expect("read"), Some(string("x")));
            assert_eq!(
                row.property(0, "jcr:path").expect("read"),
                Some(string("/t/a"))
            );
            assert_eq!(row.property(0, "missing").expect("read"), None);
            assert_eq!(row.property(1, "p").expect("read"), None);
            let current = row
                .evaluator
                .current_oak_property(row, 0, "p", None)
                .expect("read");
            assert_eq!(current, Some(Current::segment(string("x"))));
        });
    }

    fn naive_ordered_child_names<'n>(
        listed: impl Iterator<Item = &'n str>,
        all: Vec<String>,
    ) -> Vec<String> {
        let mut all = all.into_iter();
        let mut read_ahead: Vec<String> = Vec::new();
        let mut names = Vec::new();
        for name in listed {
            while !read_ahead.iter().any(|read| read == name) {
                match all.next() {
                    Some(next) => read_ahead.push(next),
                    None => break,
                }
            }
            if let Some(position) = read_ahead.iter().position(|read| read == name) {
                names.push(read_ahead.remove(position));
            }
        }
        names.extend(read_ahead);
        names.extend(all);
        names
    }

    #[test]
    fn ordered_child_names_matches_naive_across_edge_cases() {
        let cases: &[(&[&str], &[&str])] = &[
            (&[], &[]),
            (&["x", "y"], &[]),
            (&[], &["a", "b", "c"]),
            (&["x", "y"], &["a", "b", "c"]),
            (&["c", "b", "a"], &["a", "b", "c"]),
            (&["b"], &["a", "b", "c"]),
            (&["c", "x", "a", "c"], &["a", "b", "c"]),
            (&["a", "a"], &["a", "b", "a"]),
            (&["a", "a", "a"], &["a", "b", "a"]),
            (&["a"], &["a", "b", "a"]),
            (&["b", "a", "b"], &["a", "b", "a", "b"]),
        ];
        for (listed, all) in cases {
            let owned_all: Vec<String> = all.iter().map(|s| (*s).to_owned()).collect();
            let expected = naive_ordered_child_names(listed.iter().copied(), owned_all.clone());
            let actual = ordered_child_names(listed.iter().copied(), owned_all);
            assert_eq!(actual, expected, "listed={listed:?} all={all:?}");
        }
    }

    #[test]
    fn ordered_child_names_handles_50k_reversed_in_linear_time() {
        const COUNT: usize = 50_000;
        let all: Vec<String> = (0..COUNT).map(|i| format!("c{i}")).collect();
        let reversed: Vec<String> = all.iter().rev().cloned().collect();
        let start = std::time::Instant::now();
        let actual = ordered_child_names(reversed.iter().map(String::as_str), all);
        let elapsed = start.elapsed();
        assert_eq!(actual, reversed);
        assert!(
            elapsed < std::time::Duration::from_secs(1),
            "ordered_child_names took {elapsed:?} for {COUNT} children"
        );
    }
}
