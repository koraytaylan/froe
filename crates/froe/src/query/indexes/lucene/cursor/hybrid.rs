//! `mergePropertyIndexResult` (QI §3.6.3): the paths a hybrid definition's
//! synchronous `:property-index` holds for the plan's restriction, which
//! the cursor returns before every Lucene row, each with score `0`.
//!
//! Ported from oak-lucene 1.90.0's `LucenePropertyIndex
//! .mergePropertyIndexResult` and `property/HybridPropertyIndexLookup`, and
//! oak-core's `ValuePatternUtil.getAllValues` and `PropertyIndexUtil.encode`
//! (Apache-2.0, `jackrabbit-oak-1.90.0`).
//!
//! The lookup runs when the plan is executed, as Oak's `query` calls
//! `lookup.query` there: the values are read and encoded, the
//! `:property-index/<name>` node, its `storageType` and its buckets are
//! read, and each strategy's `Iterable` is made. The strategies walk their
//! entries only as the rows are read. A unique property is
//! `UniqueEntryStoreStrategy` over the property's node; any other is
//! `ContentMirrorStoreStrategy` over the `head` bucket, then the
//! `previous` one, each named by its property and skipped when absent or
//! empty, with the plan's path prefix and `prependPathPrefix = false`. A
//! synchronous node-type restriction looks up `jcr:primaryType` with the
//! filter's primary types, then `jcr:mixinTypes` with its mixin types.
//!
//! Every path is made absolute (`/` prepended to a relative one), then
//! mapped through `transformPath` for a relative plan, a path that maps to
//! nothing dropped. These rows are not filtered by the path restriction:
//! the strategies prune by it themselves.

use std::collections::HashSet;

use crate::content::node::NodeState;
use crate::index::strict_string;
use crate::java_hash::JavaHashSet;
use crate::query::QueryError;
use crate::query::indexes::lucene::planner::PlanResult;
use crate::query::indexes::property::mirror::MirrorQuery;
use crate::query::indexes::property::unique::UniqueQuery;
use crate::query::indexes::property::{
    ChainedPaths, IndexPaths, NULL_POINTER_EXCEPTION, PathIterable, unreadable,
};
use crate::query::indexes::type_registry::TypeSet;
use crate::query::model::filter::{Filter, PropertyRestriction};
use crate::query::model::index_api::{IndexPlan, QueryContext};
use crate::query::model::settings::Settings;
use crate::query::model::values::compare::equal;
use crate::query::model::values::conversion::{BinaryContent, Origin, ValueError, text};
use crate::query::model::values::{PropertyType, PropertyValue, Value};

use super::{MIXIN_TYPES, PRIMARY_TYPE, PathTransform};

/// `HybridPropertyIndexUtil.PROPERTY_INDEX`.
const PROPERTY_INDEX: &str = ":property-index";

/// `HybridPropertyIndexUtil.PROP_HEAD_BUCKET`.
const HEAD_BUCKET: &str = "head";

/// `HybridPropertyIndexUtil.PROP_PREVIOUS_BUCKET`.
const PREVIOUS_BUCKET: &str = "previous";

/// `HybridPropertyIndexUtil.PROP_STORAGE_TYPE`.
const STORAGE_TYPE: &str = "storageType";

/// `HybridPropertyIndexUtil.STORAGE_TYPE_UNIQUE`.
const STORAGE_TYPE_UNIQUE: &str = "unique";

/// `PropertyIndexUtil`'s token for the empty value.
const EMPTY_TOKEN: &str = ":";

/// `PropertyIndexUtil`'s cut: the UTF-16 units a key is encoded from.
const MAX_STRING_LENGTH: usize = 100;

/// The hybrid paths of `plan`, or `None` when the plan has no
/// synchronous property result and no synchronous node-type restriction.
///
/// # Errors
///
/// A value that does not read as a string (Oak's exception), or a store
/// read that fails.
pub(super) fn paths<'a>(
    plan: &IndexPlan,
    result: &PlanResult,
    cx: &QueryContext<'a>,
    binaries: &dyn BinaryContent,
) -> Result<Option<Box<dyn IndexPaths + 'a>>, QueryError> {
    if result.property_index_result.is_none() && !result.sync_node_type_restrictions {
        return Ok(None);
    }
    let lookup = Lookup {
        index: node_at(&cx.root, &result.index_path)?,
        path_prefix: plan.path_prefix.clone(),
        filter: plan.filter.clone(),
        settings: cx.settings,
    };
    let iterables = if let Some(index_result) = &result.property_index_result {
        let values = all_values(&index_result.restriction, binaries)?;
        lookup.query(&index_result.property_name, values.map(|set| encode(&set)))?
    } else {
        // `Validate.checkState(pr.evaluateSyncNodeTypeRestriction())`.
        let names = |types: &crate::java_hash::GenericJavaHashSet<String>, null: bool| {
            // `newName(types).getValue(STRINGS)` into `SetUtils.toSet`,
            // then `PropertyIndexUtil.encode`, whose `v.isEmpty()` throws
            // on the `null` of a nameless selector type (task 1375's F7b);
            // nothing else in it throws, so where `null` sits is moot.
            if null {
                return Err(QueryError::new(
                    NULL_POINTER_EXCEPTION,
                    crate::query::indexes::node_type::ENCODE_NULL_MESSAGE,
                ));
            }
            let mut set = JavaHashSet::<String>::new();
            for name in types.iter() {
                set.insert(name.clone());
            }
            let units: Vec<Vec<u16>> = set
                .iter()
                .map(|name| name.encode_utf16().collect())
                .collect();
            Ok(encode(&units))
        };
        let filter = &plan.filter;
        let primary = names(&filter.primary_types, filter.null_in(TypeSet::PrimaryTypes))?;
        let mut iterables = lookup.query(PRIMARY_TYPE, Some(primary))?;
        let mixin = names(&filter.mixin_types, filter.null_in(TypeSet::MixinTypes))?;
        iterables.extend(lookup.query(MIXIN_TYPES, Some(mixin))?);
        iterables
    };
    Ok(Some(Box::new(HybridPaths {
        paths: ChainedPaths::new(iterables),
        transform: PathTransform::of(result),
        next: None,
    })))
}

/// `NodeStateUtils.getNode(root, path)`: `None` for a missing node.
fn node_at<'a>(root: &NodeState<'a>, path: &str) -> Result<Option<NodeState<'a>>, QueryError> {
    let mut node = *root;
    for name in path.split('/').filter(|name| !name.is_empty()) {
        match node.child_node(name).map_err(|error| unreadable(&error))? {
            Some(child) => node = child,
            None => return Ok(None),
        }
    }
    Ok(Some(node))
}

/// `new HybridPropertyIndexLookup(indexPath, indexState, pathPrefix,
/// false)`.
struct Lookup<'a> {
    /// `indexState`: the definition node, `None` when it does not exist.
    index: Option<NodeState<'a>>,
    /// `pathPrefix`.
    path_prefix: String,
    /// The plan's filter, which the strategies prune by.
    filter: Filter,
    /// The image's settings.
    settings: &'a Settings,
}

impl<'a> Lookup<'a> {
    /// `query(filter, propertyName, encodedValues)`: the strategies'
    /// iterables, in chain order. `values` `None` is every value.
    fn query(
        &self,
        property_name: &str,
        values: Option<Vec<String>>,
    ) -> Result<Vec<Box<dyn PathIterable<'a> + 'a>>, QueryError> {
        let read = |node: &NodeState<'a>, name: &str| {
            node.child_node(name).map_err(|error| unreadable(&error))
        };
        // `getNodeName`: `/` replaced by `_`.
        let node_name = property_name.replace('/', "_");
        let Some(index) = &self.index else {
            return Ok(Vec::new());
        };
        let Some(root) = read(index, PROPERTY_INDEX)? else {
            return Ok(Vec::new());
        };
        let Some(property_node) = read(&root, &node_name)? else {
            return Ok(Vec::new());
        };
        let storage = property_node
            .property(STORAGE_TYPE)
            .map_err(|error| unreadable(&error))?;
        if strict_string(storage.as_ref()) == Some(STORAGE_TYPE_UNIQUE) {
            return Ok(vec![Box::new(UniqueQuery::new(&root, &node_name, values)?)]);
        }
        let mut iterables: Vec<Box<dyn PathIterable<'a> + 'a>> = Vec::new();
        for bucket_property in [HEAD_BUCKET, PREVIOUS_BUCKET] {
            let bucket_name = property_node
                .property(bucket_property)
                .map_err(|error| unreadable(&error))?;
            let Some(bucket_name) = strict_string(bucket_name.as_ref()) else {
                continue;
            };
            // `bucket.getChildNodeCount(1) == 0`.
            let empty = match read(&property_node, bucket_name)? {
                Some(bucket) => {
                    bucket
                        .child_node_count()
                        .map_err(|error| unreadable(&error))?
                        == 0
                }
                None => true,
            };
            if empty {
                continue;
            }
            let query = MirrorQuery::new(
                &self.filter,
                &property_node,
                bucket_name,
                values.clone(),
                self.settings,
            )?
            .with_path_prefix(&self.path_prefix, false);
            iterables.push(Box::new(query));
        }
        Ok(iterables)
    }
}

/// `ValuePatternUtil.getAllValues(restriction)`: an equality's values
/// (`first.equals(last)`, both inclusive) or an `IN` list's (a
/// `LinkedHashSet` of each value's set), as UTF-16; `None` for anything
/// else, which is every value.
fn all_values(
    restriction: &PropertyRestriction,
    binaries: &dyn BinaryContent,
) -> Result<Option<Vec<Vec<u16>>>, QueryError> {
    if restriction.first_including
        && restriction.last_including
        && let (Some(first), Some(last)) = (&restriction.first, &restriction.last)
        && equal(first, last, binaries).map_err(ValueError::into_query_error)?
    {
        return Ok(Some(read(
            first,
            restriction.value_units.as_deref(),
            binaries,
        )?));
    }
    let Some(list) = &restriction.list else {
        return Ok(None);
    };
    let mut seen = HashSet::new();
    let mut values = Vec::new();
    for value in list {
        for units in read(value, None, binaries)? {
            if seen.insert(units.clone()) {
                values.push(units);
            }
        }
    }
    Ok(Some(values))
}

/// `ValuePatternUtil.read(value, MATCH_ALL)`: `getValue(Type.STRINGS)`
/// into a `HashSet`, in its iteration order; `units` are the exact text
/// of a single STRING value holding a lone surrogate.
fn read(
    value: &PropertyValue,
    units: Option<&[u16]>,
    binaries: &dyn BinaryContent,
) -> Result<Vec<Vec<u16>>, QueryError> {
    let mut set = JavaHashSet::<Vec<u16>>::new();
    match units {
        Some(units) if !value.is_array => {
            set.insert(units.to_vec());
        }
        _ => {
            for single in value
                .values_as(PropertyType::String, Origin::Memory, binaries)
                .map_err(ValueError::into_query_error)?
            {
                let string = match single {
                    Value::String(string) => string,
                    other => text(&other, binaries).map_err(ValueError::into_query_error)?,
                };
                set.insert(string.units().into_owned());
            }
        }
    }
    Ok(set.iter().map(<[u16]>::to_vec).collect())
}

/// `PropertyIndexUtil.encode(set)`: each value's key — the empty token,
/// or its first 100 units URL-encoded as UTF-8 — into a new `HashSet`, in
/// its iteration order. An empty set is returned as it is.
fn encode(values: &[Vec<u16>]) -> Vec<String> {
    let mut keys = JavaHashSet::<String>::new();
    for value in values {
        keys.insert(if value.is_empty() {
            EMPTY_TOKEN.to_owned()
        } else {
            crate::java::url_encode(value.iter().copied().take(MAX_STRING_LENGTH))
        });
    }
    keys.iter().map(str::to_owned).collect()
}

/// The chained strategies' paths, made absolute, transformed, and the
/// ones that transform to nothing dropped (`FluentIterable.transform`,
/// `filter(Objects::nonNull)`).
struct HybridPaths<'a> {
    paths: ChainedPaths<'a>,
    transform: PathTransform,
    /// The next kept path, once looked ahead.
    next: Option<String>,
}

impl IndexPaths for HybridPaths<'_> {
    fn has_next(&mut self) -> Result<bool, QueryError> {
        while self.next.is_none() {
            if !self.paths.has_next()? {
                return Ok(false);
            }
            let path = self.paths.next()?;
            let path = if path.starts_with('/') {
                path
            } else {
                format!("/{path}")
            };
            self.next = self.transform.apply(&path);
        }
        Ok(true)
    }

    fn next(&mut self) -> Result<String, QueryError> {
        if !self.has_next()? {
            return Err(QueryError::new(
                crate::query::indexes::property::NO_SUCH_ELEMENT_EXCEPTION,
                String::new(),
            )
            .while_iterating());
        }
        Ok(self.next.take().unwrap_or_default())
    }
}
