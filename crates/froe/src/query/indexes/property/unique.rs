//! `UniqueEntryStoreStrategy` at query time (QI §2.4): `query` and
//! `count`.
//!
//! A key node `:index/<key>` holds its indexed path as the value of its
//! `entry` property (`index-property-storage.md` §3), so a lookup is one
//! child read per key, in the `values` set's **forward** iteration order;
//! with no values every key is returned in raw stored order, the hidden
//! `:` key of the empty string included. There is no path pruning: the
//! engine filters. The storage reader of plans 0007 and 0011–0012
//! ([`crate::index::property::unique`]) sorts its keys and skips a key
//! without `entry`, where Oak throws, so this reads the nodes directly;
//! the property name is that reader's
//! [`ENTRY_PROPERTY_NAME`](crate::index::property::unique::ENTRY_PROPERTY_NAME).

use crate::content::node::PropertyValues;
use crate::content::property::PropertyValue;
use crate::content::{BinaryValue, NodeState};
use crate::index::property::unique::ENTRY_PROPERTY_NAME;
use crate::query::QueryError;

use super::counting::{count_sync, long_value};
use super::{
    ENTRY_COUNT_PROPERTY_NAME, ILLEGAL_STATE_EXCEPTION, INDEX_OUT_OF_BOUNDS_EXCEPTION, IndexPaths,
    ListPaths, NO_SUCH_ELEMENT_EXCEPTION, NULL_POINTER_EXCEPTION, PathIterable, unreadable,
};

/// The helpful `NullPointerException` text of `produce` on a key node
/// without `entry`: `s.count()` on the local `s`.
const NO_ENTRY_IN_QUERY: &str =
    "Cannot invoke \"org.apache.jackrabbit.oak.api.PropertyState.count()\" because \"s\" is null";

/// The helpful `NullPointerException` text of `count` on a key node
/// without `entry`: `count()` on `getProperty("entry")`'s result.
const NO_ENTRY_IN_COUNT: &str = "Cannot invoke \"org.apache.jackrabbit.oak.api.PropertyState.count()\" \
     because the return value of \
     \"org.apache.jackrabbit.oak.spi.state.NodeState.getProperty(String)\" is null";

/// `UniqueEntryStoreStrategy.query(filter, indexName, indexMeta, values)`:
/// the lazily evaluated `Iterable` of the paths the keys hold (QI §2.4.1).
pub(crate) struct UniqueQuery<'a> {
    index: Option<NodeState<'a>>,
    values: Option<Vec<String>>,
}

impl<'a> UniqueQuery<'a> {
    /// The strategy over the storage child `storage_name` of `index_meta`
    /// (`:index` for a property index; the hybrid index's own node name
    /// for Lucene's synchronous unique properties). `values` are the
    /// encoded keys in the set's iteration order; `None` is every key.
    pub(crate) fn new(
        index_meta: &NodeState<'a>,
        storage_name: &str,
        values: Option<Vec<String>>,
    ) -> Result<Self, QueryError> {
        Ok(Self {
            index: index_meta
                .child_node(storage_name)
                .map_err(|error| unreadable(&error))?,
            values,
        })
    }
}

impl<'a> PathIterable<'a> for UniqueQuery<'a> {
    fn iterator(&self) -> Result<Box<dyn IndexPaths + 'a>, QueryError> {
        let Some(values) = &self.values else {
            let entries = match &self.index {
                Some(index) => index
                    .child_node_entries()
                    .map_err(|error| unreadable(&error))?,
                None => Vec::new(),
            };
            return Ok(Box::new(EveryKey {
                keys: entries.into_iter(),
            }));
        };
        let mut list = Vec::new();
        if let Some(index) = &self.index {
            for value in values {
                if let Some(key) = index
                    .child_node(value)
                    .map_err(|error| unreadable(&error))?
                {
                    list.push(produce(&key).map_err(QueryError::while_iterating)?);
                }
            }
        }
        Ok(Box::new(ListPaths::new(list)))
    }
}

/// The iterator over every key in stored order, producing each one's
/// path as it is read.
struct EveryKey<'a> {
    keys: std::vec::IntoIter<(String, NodeState<'a>)>,
}

impl IndexPaths for EveryKey<'_> {
    fn has_next(&mut self) -> Result<bool, QueryError> {
        Ok(self.keys.len() > 0)
    }

    fn next(&mut self) -> Result<String, QueryError> {
        let Some((_, key)) = self.keys.next() else {
            return Err(QueryError::new(NO_SUCH_ELEMENT_EXCEPTION, String::new()).while_iterating());
        };
        produce(&key).map_err(QueryError::while_iterating)
    }
}

/// The `HitProducer` of `query`: the single `entry` value, or for a key in
/// the duplicate state the values joined with `", "` — a path that does
/// not exist, which the engine's node read then drops.
fn produce(key: &NodeState<'_>) -> Result<String, QueryError> {
    let Some(entry) = key
        .property(ENTRY_PROPERTY_NAME)
        .map_err(|error| unreadable(&error))?
    else {
        return Err(QueryError::new(NULL_POINTER_EXCEPTION, NO_ENTRY_IN_QUERY));
    };
    let values: &[PropertyValue] = match &entry.values {
        PropertyValues::Single(value) => std::slice::from_ref(value),
        PropertyValues::Multiple(values) => values,
    };
    if values.len() <= 1 {
        let Some(value) = values.first() else {
            return Err(QueryError::new(
                INDEX_OUT_OF_BOUNDS_EXCEPTION,
                "Index 0 out of bounds for length 0",
            ));
        };
        return string_value(key, value);
    }
    let mut joined = String::new();
    for (index, value) in values.iter().enumerate() {
        if index > 0 {
            joined.push_str(", ");
        }
        joined.push_str(&string_value(key, value)?);
    }
    Ok(joined)
}

/// `getValue(Type.STRING, i)` of a segment-store value: the stored text,
/// an inline binary's bytes as UTF-8, and the `IllegalStateException` of
/// an external binary.
fn string_value(key: &NodeState<'_>, value: &PropertyValue) -> Result<String, QueryError> {
    match value {
        PropertyValue::Binary(BinaryValue::Inline {
            record_identifier, ..
        }) => crate::content::value::read_binary_content(key.provider(), *record_identifier)
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
            .map_err(|error| unreadable(&error)),
        PropertyValue::Binary(BinaryValue::External { .. }) => {
            Err(QueryError::new(ILLEGAL_STATE_EXCEPTION, String::new()))
        }
        other => Ok(other.as_text().unwrap_or_default()),
    }
}

/// `UniqueEntryStoreStrategy.count(root, indexMeta, values, max)`
/// (QI §2.4.2); the filter is ignored, so there is no path scaling.
pub(crate) fn count(
    index_meta: &NodeState<'_>,
    storage_name: &str,
    values: Option<&[String]>,
    _max: i32,
) -> Result<i64, QueryError> {
    let index = index_meta
        .child_node(storage_name)
        .map_err(|error| unreadable(&error))?;
    match values {
        None => {
            let mut count = 0i64;
            if let Some(entry_count) = index_meta
                .property(ENTRY_COUNT_PROPERTY_NAME)
                .map_err(|error| unreadable(&error))?
            {
                count = long_value(index_meta, &entry_count)?;
                if count >= 0 {
                    return Ok(count);
                }
            }
            if count == 0 {
                let approximate = count_sync(index.as_ref())?;
                if approximate != -1 {
                    return Ok(approximate);
                }
            }
            // `getChildNodeCount(max)` of a segment node is its exact
            // child count.
            let children = match &index {
                Some(index) => index
                    .child_node_count()
                    .map_err(|error| unreadable(&error))?,
                None => 0,
            };
            Ok((1i64.wrapping_add(children as i64)).wrapping_mul(10))
        }
        Some([value]) => {
            let key = match &index {
                Some(index) => index
                    .child_node(value)
                    .map_err(|error| unreadable(&error))?,
                None => None,
            };
            let Some(key) = key else {
                return Ok(0);
            };
            match key
                .property(ENTRY_PROPERTY_NAME)
                .map_err(|error| unreadable(&error))?
            {
                Some(entry) => Ok(match &entry.values {
                    PropertyValues::Single(_) => 1,
                    PropertyValues::Multiple(values) => values.len() as i64,
                }),
                None => Err(QueryError::new(NULL_POINTER_EXCEPTION, NO_ENTRY_IN_COUNT)),
            }
        }
        Some(values) => Ok(values.len() as i64),
    }
}

#[cfg(test)]
mod tests {
    use super::{UniqueQuery, count};
    use crate::content::NodeState;
    use crate::content::property::PropertyType;
    use crate::query::QueryError;
    use crate::query::indexes::property::test_support::{at, hash_set_order, with_root};
    use crate::query::indexes::property::{ChainedPaths, PathCursor};
    use crate::query::model::index_api::Cursor;
    use crate::query::model::settings::Settings;
    use crate::writer::content_edit::fixture::Node;

    fn entry(path: &str) -> Node {
        Node::default().multiple("entry", PropertyType::String, &[path])
    }

    /// `/oak:index/uid` (`unique = true`) with `:index` holding `keys`.
    fn store(keys: Vec<(&str, Node)>, definition: impl FnOnce(Node) -> Node) -> Node {
        let mut index = Node::default();
        for (key, node) in keys {
            index = index.child(key, node);
        }
        let definition = definition(
            Node::typed("oak:QueryIndexDefinition")
                .string("type", "property")
                .boolean("unique", true)
                .names("propertyNames", &["uid"])
                .child(":index", index),
        );
        Node::default().child(
            "oak:index",
            Node::typed("nt:unstructured").child("uid", definition),
        )
    }

    fn abc() -> Node {
        store(
            vec![
                ("a", entry("/content/a")),
                ("b", entry("/content/b")),
                ("c", entry("/content/c")),
                (":", entry("/content/empty")),
            ],
            |definition| definition,
        )
    }

    fn definition<'p>(root: &NodeState<'p>) -> NodeState<'p> {
        at(root, "oak:index/uid")
    }

    fn rows(root: &NodeState<'_>, values: Option<&[String]>) -> Result<Vec<String>, QueryError> {
        let query = UniqueQuery::new(&definition(root), ":index", values.map(<[String]>::to_vec))?;
        let settings = Settings::IMAGE;
        let mut cursor = PathCursor::new(
            Box::new(ChainedPaths::new(vec![Box::new(query)])),
            &settings,
        );
        let mut rows = Vec::new();
        while let Some(row) = cursor.next_row()? {
            rows.push(row.path);
        }
        Ok(rows)
    }

    /// QI §8.1 #9: one key, several keys in forward `HashSet` order, and
    /// every key in stored order with the empty string's key.
    #[test]
    fn unique_lookups_follow_the_set_forward_and_every_key_is_stored_order() {
        with_root(&abc(), |root| {
            assert_eq!(
                rows(root, Some(&["a".to_owned()][..])).expect("rows"),
                ["/content/a"]
            );
            let values = hash_set_order(&["c", "a", "b"]);
            assert_eq!(values, ["a", "b", "c"]);
            let in_rows = rows(root, Some(&values[..])).expect("rows");
            assert_eq!(in_rows, ["/content/a", "/content/b", "/content/c"]);
            let reversed: Vec<String> = values.iter().rev().cloned().collect();
            assert_eq!(
                rows(root, Some(&reversed[..])).expect("rows"),
                ["/content/c", "/content/b", "/content/a"],
                "the order is the set's, not the statement's"
            );
            let every = rows(root, None).expect("rows");
            let stored: Vec<String> = at(&definition(root), ":index")
                .child_node_entries()
                .expect("readable")
                .into_iter()
                .map(|(key, _)| match key.as_str() {
                    ":" => "/content/empty".to_owned(),
                    key => format!("/content/{key}"),
                })
                .collect();
            assert_eq!(every, stored);
            assert!(every.contains(&"/content/empty".to_owned()));
        });
    }

    /// QI §2.4.2: one key costs its entries, several their number, and
    /// "every value" the counts in order.
    #[test]
    fn unique_counts_as_oak_does() {
        with_root(&abc(), |root| {
            let definition = definition(root);
            let one = |value: &str| {
                count(&definition, ":index", Some(&[value.to_owned()][..]), 100).expect("count")
            };
            assert_eq!(one("a"), 1);
            assert_eq!(one("absent"), 0);
            let several = ["a", "zz", "q"].map(str::to_owned);
            assert_eq!(
                count(&definition, ":index", Some(&several[..]), 100).expect("count"),
                3
            );
            assert_eq!(
                count(&definition, ":index", Some(&[][..]), 100).expect("count"),
                0
            );
            // No entryCount, no approximate count: (1 + 4 children) * 10.
            assert_eq!(count(&definition, ":index", None, 100).expect("count"), 50);
        });
        let counted = |entry_count: Option<i64>, approximate: Option<i64>| {
            store(vec![("a", entry("/content/a"))], move |definition| {
                let definition = match entry_count {
                    Some(value) => {
                        definition.prop("entryCount", PropertyType::Long, &value.to_string())
                    }
                    None => definition,
                };
                match approximate {
                    Some(value) => {
                        let index = Node::default().child("a", entry("/content/a")).prop(
                            ":count_1",
                            PropertyType::Long,
                            &value.to_string(),
                        );
                        let mut definition = definition;
                        definition.children = vec![(":index".to_owned(), index)];
                        definition
                    }
                    None => definition,
                }
            })
        };
        let every =
            |root: &NodeState<'_>| count(&definition(root), ":index", None, 100).expect("count");
        with_root(&counted(Some(7), Some(400)), |root| {
            assert_eq!(every(root), 7);
        });
        with_root(&counted(None, Some(400)), |root| {
            assert_eq!(every(root), 400);
        });
        // A negative entryCount skips the approximate count.
        with_root(&counted(Some(-1), Some(400)), |root| {
            assert_eq!(every(root), 20);
        });
    }

    /// A key in the duplicate state joins its paths; a key without `entry`
    /// is Oak's `NullPointerException`, raised while iterating.
    #[test]
    fn duplicates_join_and_a_missing_entry_throws() {
        let root = store(
            vec![
                (
                    "d",
                    Node::default().multiple("entry", PropertyType::String, &["/p", "/q"]),
                ),
                ("n", Node::default()),
            ],
            |definition| definition,
        );
        with_root(&root, |root| {
            assert_eq!(
                rows(root, Some(&["d".to_owned()][..])).expect("rows"),
                ["/p, /q"]
            );
            assert_eq!(
                count(
                    &definition(root),
                    ":index",
                    Some(&["d".to_owned()][..]),
                    100
                )
                .expect("count"),
                2
            );
            let error = rows(root, Some(&["n".to_owned()][..])).expect_err("no entry");
            assert_eq!(error.java_class, "java.lang.NullPointerException");
            assert_eq!(error.phase, crate::query::ErrorPhase::WhileIterating);
            let error = count(
                &definition(root),
                ":index",
                Some(&["n".to_owned()][..]),
                100,
            )
            .expect_err("no entry");
            assert_eq!(error.java_class, "java.lang.NullPointerException");
        });
    }
}
