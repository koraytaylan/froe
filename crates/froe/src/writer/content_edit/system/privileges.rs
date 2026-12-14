//! Privilege registration (`write-registration-and-blobs.md` §4):
//! `PrivilegeManagerImpl.registerPrivilege` and `PrivilegeDefinitionWriter`,
//! `PrivilegeValidator`'s checks, and `JcrAllCommitHook`'s update of
//! `jcr:all`.
//!
//! Privilege bits are `PrivilegeBits`: one `long` while it fits below
//! `Long.MAX_VALUE / 2`, an array of longs beyond. A new non-aggregate
//! privilege takes `rep:next` and advances it — a long shifts left; an
//! array whose last element is at or above the limit becomes one element
//! longer with only its last element, `1`, set.

use std::collections::BTreeMap;

use crate::content::property::PropertyType;
use crate::content::provider::SegmentProvider;
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::model::{BinarySource, TypedProperty, TypedValue};
use crate::writer::content_edit::problem::{EditError, EditResult};

use super::memory::{MemoryNode, multiple};

/// The path of the privilege store.
pub(super) const PRIVILEGES_PATH: &str = "/jcr:system/rep:privileges";

/// `PrivilegeBits.NEXT_AFTER_BUILT_INS`.
const NEXT_AFTER_BUILT_INS: i64 = 1 << 21;

/// `NamespaceConstants.RESERVED_PREFIXES`.
const RESERVED_PREFIXES: [&str; 8] = ["xml", "jcr", "nt", "mix", "xmlns", "rep", "sv", "oak"];

/// `PrivilegeBits`: the longs, a single one being the simple form.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) struct PrivilegeBits(Vec<i64>);

/// `Conversions.convert(value).toLong()`, as a stored property's
/// `getValue(Type.LONG, i)` reads any type: a number as Java casts it, a
/// date as epoch milliseconds, anything else through `Long.parseLong` of
/// its text — whose failure is Oak's `NumberFormatException`.
fn oak_long(provider: &dyn SegmentProvider, value: &TypedValue, name: &str) -> EditResult<i64> {
    let parsed = match value {
        TypedValue::Long(long) => Some(*long),
        #[expect(
            clippy::cast_possible_truncation,
            reason = "Java's (long) cast of a double saturates exactly as `as` does"
        )]
        TypedValue::Double(double) => Some(*double as i64),
        TypedValue::Decimal(text) => crate::java::big_decimal_long_value(text),
        TypedValue::Date(text) => crate::java::parse_epoch_milliseconds(text),
        TypedValue::Binary(BinarySource::Inline(bytes)) => {
            parse_long(&String::from_utf8_lossy(bytes))
        }
        TypedValue::Binary(BinarySource::Preserved { record, .. }) => parse_long(
            &String::from_utf8_lossy(&stored_binary(provider, *record, name)?),
        ),
        TypedValue::Binary(BinarySource::External { identifier }) => parse_long(
            &String::from_utf8_lossy(&external_binary(identifier, name)?),
        ),
        TypedValue::Binary(BinarySource::File(path)) => {
            return Err(failure(
                "R-external-blob-store",
                format!(
                    "{name} refers to a staged file {}, not a stored binary",
                    path.display()
                ),
            ));
        }
        TypedValue::Boolean(truth) => parse_long(&truth.to_string()),
        TypedValue::String(text)
        | TypedValue::Name(text)
        | TypedValue::Path(text)
        | TypedValue::Reference(text)
        | TypedValue::WeakReference(text)
        | TypedValue::Uri(text) => parse_long(text),
    };
    parsed.ok_or_else(|| {
        failure(
            "NumberFormatException",
            format!("{name}: {value:?} is not a long PrivilegeBits can read"),
        )
    })
}

fn external_binary(blob_identifier: &str, name: &str) -> EditResult<Vec<u8>> {
    crate::writer::content_edit::tree::external_content(None, blob_identifier).map_err(|_| {
        failure(
            "R-external-blob-store",
            format!(
                "{name} is an external binary, whose content is in a blob store \
                 froe is not given here"
            ),
        )
    })
}

/// A stored binary's content, as `Conversions.convert(Blob)` reads it;
/// one held in an external blob store is out of this reader's reach.
fn stored_binary(
    provider: &dyn SegmentProvider,
    record: RecordIdentifier,
    name: &str,
) -> EditResult<Vec<u8>> {
    match crate::content::value::read_binary_value(provider, record)? {
        crate::content::value::BinaryValue::External { blob_identifier } => {
            external_binary(&blob_identifier, name)
        }
        crate::content::value::BinaryValue::Inline { .. } => Ok(
            crate::content::value::read_binary_content(provider, record)?,
        ),
    }
}

/// `Long.parseLong(text)`.
fn parse_long(text: &str) -> Option<i64> {
    crate::java::parse_java_signed_decimal(text, i128::from(i64::MIN), i128::from(i64::MAX))
        .and_then(|value| i64::try_from(value).ok())
}

impl PrivilegeBits {
    /// `PrivilegeBits.getInstance(property)`: empty when absent; each value
    /// read as `getValue(Type.LONG, i)` converts it (`Conversions`); a
    /// single value must not be negative (`checkArgument`).
    pub(super) fn of(
        provider: &dyn SegmentProvider,
        node: &MemoryNode,
        name: &str,
    ) -> EditResult<Self> {
        let Some(property) = node.property(name) else {
            return Ok(Self(Vec::new()));
        };
        let mut longs = Vec::new();
        for value in property.values() {
            longs.push(oak_long(provider, value, name)?);
        }
        if let [single] = longs.as_slice()
            && *single < 0
        {
            return Err(failure(
                "IllegalArgumentException",
                format!("{name} holds the negative value {single}: PrivilegeBits.getInstance"),
            ));
        }
        Ok(Self(longs))
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.iter().all(|long| *long == 0)
    }

    /// `nextBits()`.
    pub(super) fn next(&self) -> Self {
        let limit = i64::MAX / 2;
        match self.0.split_last() {
            None => Self(vec![NEXT_AFTER_BUILT_INS]),
            Some((last, earlier)) if *last < limit => {
                let mut longs = earlier.to_vec();
                longs.push(last << 1);
                Self(longs)
            }
            Some(_) => {
                let mut longs = vec![0; self.0.len() + 1];
                if let Some(last) = longs.last_mut() {
                    *last = 1;
                }
                Self(longs)
            }
        }
    }

    /// `add(other)`: element-wise OR, the longer length kept.
    pub(super) fn or(&self, other: &Self) -> Self {
        let length = self.0.len().max(other.0.len());
        Self(
            (0..length)
                .map(|index| {
                    self.0.get(index).copied().unwrap_or(0)
                        | other.0.get(index).copied().unwrap_or(0)
                })
                .collect(),
        )
    }

    /// `includes(other)`: every bit of `other` is set here.
    fn includes(&self, other: &Self) -> bool {
        other.0.iter().enumerate().all(|(index, long)| {
            let mine = self.0.get(index).copied().unwrap_or(0);
            mine & long == *long
        })
    }

    /// `asPropertyState`: always `LONGS`.
    pub(super) fn to_property(&self) -> TypedProperty {
        multiple(
            PropertyType::Long,
            self.0.iter().copied().map(TypedValue::Long).collect(),
        )
    }
}

fn failure(rule: &'static str, details: impl std::fmt::Display) -> EditError {
    EditError::rule(rule, PRIVILEGES_PATH, details.to_string())
}

/// The arguments of `registerPrivilege`, names already mapped to Oak
/// names.
pub(super) struct Registration<'request> {
    pub(super) name: &'request str,
    pub(super) is_abstract: bool,
    /// The declared aggregates, duplicates removed, first occurrence kept.
    pub(super) aggregates: Vec<String>,
}

/// `PrivilegeDefinitionWriter.writeDefinitions` for one definition over the
/// privilege store `privileges`: the new child and `rep:next`.
pub(super) fn register(
    provider: &dyn SegmentProvider,
    privileges: &mut MemoryNode,
    registration: &Registration<'_>,
) -> EditResult<()> {
    let name = registration.name;
    if privileges.children.contains_key(name) {
        return Err(failure(
            "PrivilegeManager",
            format!("RepositoryException: Privilege definition with name '{name}' already exists."),
        ));
    }
    let mut next = PrivilegeBits::of(provider, privileges, "rep:next")?;
    if next.0.is_empty() {
        next = PrivilegeBits(vec![NEXT_AFTER_BUILT_INS]);
    }
    let mut definition = MemoryNode::typed("rep:Privilege");
    if registration.is_abstract {
        definition.set_boolean("rep:isAbstract", true);
    }
    if !registration.aggregates.is_empty() {
        definition.set_names("rep:aggregates", registration.aggregates.clone());
    }
    let bits = if let Some(bits) = built_in_bits(name) {
        bits
    } else if registration.aggregates.is_empty() {
        let bits = next.clone();
        next = next.next();
        bits
    } else {
        let mut bits = PrivilegeBits(Vec::new());
        for aggregate in &registration.aggregates {
            bits = bits.or(&bits_of(provider, privileges, aggregate)?);
        }
        if bits.is_empty() {
            return Err(failure(
                "PrivilegeManager",
                format!(
                    "RepositoryException: Illegal aggregation of non-exising privileges on \
                     '{name}'."
                ),
            ));
        }
        bits
    };
    definition.set("rep:bits", bits.to_property());
    privileges.children.insert(name.to_owned(), definition);
    privileges.set("rep:next", next.to_property());
    if let Some(order) = privileges.property(":childOrder").cloned() {
        let mut names: Vec<String> = order.values().iter().filter_map(name_of).collect();
        if !names.iter().any(|existing| existing == name) {
            names.push(name.to_owned());
        }
        privileges.set_names(":childOrder", names);
    }
    Ok(())
}

fn name_of(value: &TypedValue) -> Option<String> {
    match value {
        TypedValue::Name(text) | TypedValue::String(text) => Some(text.clone()),
        _ => None,
    }
}

/// `PrivilegeBits.BUILT_IN`: the bits of the non-aggregate built-in
/// privileges, in `PrivilegeBits`' order of allocation.
fn built_in_bits(name: &str) -> Option<PrivilegeBits> {
    const BUILT_IN: [&str; 21] = [
        "rep:readNodes",
        "rep:readProperties",
        "rep:addProperties",
        "rep:alterProperties",
        "rep:removeProperties",
        "jcr:addChildNodes",
        "jcr:removeChildNodes",
        "jcr:removeNode",
        "jcr:readAccessControl",
        "jcr:modifyAccessControl",
        "jcr:nodeTypeManagement",
        "jcr:versionManagement",
        "jcr:lockManagement",
        "jcr:lifecycleManagement",
        "jcr:retentionManagement",
        "jcr:workspaceManagement",
        "jcr:nodeTypeDefinitionManagement",
        "jcr:namespaceManagement",
        "rep:privilegeManagement",
        "rep:userManagement",
        "rep:indexDefinitionManagement",
    ];
    BUILT_IN
        .iter()
        .position(|built_in| *built_in == name)
        .map(|position| PrivilegeBits(vec![1 << position]))
}

/// `PrivilegeBitsProvider.getBits(name)`: the stored `rep:bits` — which
/// for a built-in privilege are its `BUILT_IN` bits in any store Oak
/// initialized — else the built-in bits, else none (an unknown name is
/// ignored).
fn bits_of(
    provider: &dyn SegmentProvider,
    privileges: &MemoryNode,
    name: &str,
) -> EditResult<PrivilegeBits> {
    match privileges.children.get(name) {
        Some(definition) => PrivilegeBits::of(provider, definition, "rep:bits"),
        None => Ok(built_in_bits(name).unwrap_or(PrivilegeBits(Vec::new()))),
    }
}

/// A stored definition's declared aggregates.
fn declared(definition: &MemoryNode) -> Vec<String> {
    definition.names("rep:aggregates")
}

/// `PrivilegeValidator.childNodeAdded` for the definition `name` added to
/// the store `before` became `after`, then the `rep:next` change.
pub(super) fn validate(
    provider: &dyn SegmentProvider,
    before: &MemoryNode,
    after: &MemoryNode,
    name: &str,
) -> EditResult<()> {
    let prefix = name.split_once(':').map_or("", |(prefix, _)| prefix);
    if RESERVED_PREFIXES.contains(&prefix) {
        return Err(failure(
            "PRIV-1",
            format!(
                "Privilege 1: Failed to register custom privilege: Definition uses reserved \
                 namespace: {name}"
            ),
        ));
    }
    let definition = &after.children[name];
    let bits = PrivilegeBits::of(provider, definition, "rep:bits")?;
    if bits.is_empty() {
        return Err(failure(
            "PRIV-48",
            "CONSTRAINT 48: PrivilegeBits are missing.",
        ));
    }
    let declared_names = declared(definition);
    if declared_names.is_empty() {
        for existing in before.children.values() {
            let existing_bits = PrivilegeBits::of(provider, existing, "rep:bits")?;
            if !existing_bits.is_empty() && bits.includes(&existing_bits) {
                return Err(failure(
                    "PRIV-49",
                    "CONSTRAINT 49: PrivilegeBits already in used.",
                ));
            }
        }
        return validate_next(provider, after, &bits);
    }
    if declared_names.len() == 1 {
        return Err(failure(
            "PRIV-50",
            "CONSTRAINT 50: Singular aggregation is equivalent to existing privilege.",
        ));
    }
    validate_aggregate(provider, before, name, &bits, &declared_names)
}

/// The checks of an aggregate definition: 51, 52, 53.
fn validate_aggregate(
    provider: &dyn SegmentProvider,
    before: &MemoryNode,
    name: &str,
    bits: &PrivilegeBits,
    declared_names: &[String],
) -> EditResult<()> {
    let definitions: BTreeMap<&str, Vec<String>> = before
        .children
        .iter()
        .map(|(existing, definition)| (existing.as_str(), declared(definition)))
        .collect();
    for aggregate in declared_names {
        if !definitions.contains_key(aggregate.as_str()) {
            return Err(failure(
                "PRIV-51",
                format!(
                    "CONSTRAINT 51: Declared aggregate '{aggregate}' is not a registered privilege."
                ),
            ));
        }
        if is_circular(name, aggregate, &definitions, &mut Vec::new())? {
            return Err(failure(
                "PRIV-52",
                format!(
                    "CONSTRAINT 52: Detected circular aggregation within custom privilege caused \
                     by {aggregate}"
                ),
            ));
        }
    }
    let resolved = resolve_aggregates(declared_names, &definitions, &mut Vec::new())?;
    for (existing, existing_declared) in &definitions {
        if existing_declared.is_empty() {
            continue;
        }
        let same_declared = {
            let mut left: Vec<&String> = declared_names.iter().collect();
            let mut right: Vec<&String> = existing_declared.iter().collect();
            left.sort();
            left.dedup();
            right.sort();
            right.dedup();
            left == right
        };
        if same_declared
            || resolved == resolve_aggregates(existing_declared, &definitions, &mut Vec::new())?
        {
            return Err(failure(
                "PRIV-53",
                format!(
                    "CONSTRAINT 53: Custom aggregate privilege '{name}' is already covered by \
                     '{existing}'"
                ),
            ));
        }
    }
    let mut expected = PrivilegeBits(Vec::new());
    for aggregate in declared_names {
        expected = expected.or(&bits_of(provider, before, aggregate)?);
    }
    if *bits != expected {
        return Err(failure(
            "PRIV-53",
            "CONSTRAINT 53: Invalid privilege bits for aggregated privilege definition.",
        ));
    }
    Ok(())
}

/// The aggregation depth up to which froe vouches that Java's stack holds
/// `PrivilegeValidator`'s recursion; deeper, Java's outcome depends on its
/// thread stack (**R-privilege-depth**, a decided refusal).
const MAXIMUM_AGGREGATION_DEPTH: usize = 1024;

/// The refusal of an aggregation deeper than froe follows.
fn too_deep() -> EditError {
    failure(
        "R-privilege-depth",
        format!(
            "the stored aggregation is deeper than {MAXIMUM_AGGREGATION_DEPTH}: whether Java's \
             recursion over it overflows depends on its thread stack"
        ),
    )
}

/// A stored aggregation cycle the recursion meets: Java recurses until
/// its stack overflows, whatever its size, and the commit fails.
fn endless(aggregate: &str) -> EditError {
    failure(
        "StackOverflowError",
        format!(
            "java.lang.StackOverflowError: the stored aggregation of {aggregate} is circular, \
             and PrivilegeValidator recurses through it without end"
        ),
    )
}

/// `isCircularAggregation(name, aggregate, definitions)`, recursion and
/// all: a member equal to `name` answers `true` at once; otherwise each
/// registered member is followed and the **last** answer stands, as
/// Oak's loop overwrites it. `path` holds the aggregates being followed.
fn is_circular<'definitions>(
    name: &str,
    aggregate: &'definitions str,
    definitions: &'definitions BTreeMap<&str, Vec<String>>,
    path: &mut Vec<&'definitions str>,
) -> EditResult<bool> {
    if name == aggregate {
        return Ok(true);
    }
    if path.contains(&aggregate) {
        return Err(endless(aggregate));
    }
    if path.len() > MAXIMUM_AGGREGATION_DEPTH {
        return Err(too_deep());
    }
    let Some(declared) = definitions.get(aggregate) else {
        return Ok(false);
    };
    path.push(aggregate);
    let mut circular = false;
    for member in declared {
        if member == name {
            path.pop();
            return Ok(true);
        }
        if definitions.contains_key(member.as_str()) {
            circular = is_circular(name, member, definitions, path)?;
        }
    }
    path.pop();
    Ok(circular)
}

/// `resolveAggregates`: the non-aggregate privileges a declared set
/// resolves to. `path` holds the aggregates being resolved.
fn resolve_aggregates<'definitions>(
    declared_names: &'definitions [String],
    definitions: &'definitions BTreeMap<&str, Vec<String>>,
    path: &mut Vec<&'definitions str>,
) -> EditResult<std::collections::BTreeSet<String>> {
    if path.len() > MAXIMUM_AGGREGATION_DEPTH {
        return Err(too_deep());
    }
    let mut resolved = std::collections::BTreeSet::new();
    for name in declared_names {
        let Some(members) = definitions.get(name.as_str()) else {
            return Err(failure(
                "PRIV-47",
                format!(
                    "CONSTRAINT 47: Invalid declared aggregate name {name}: Unknown privilege."
                ),
            ));
        };
        if members.is_empty() {
            resolved.insert(name.clone());
        } else {
            if path.contains(&name.as_str()) {
                return Err(endless(name));
            }
            path.push(name);
            resolved.extend(resolve_aggregates(members, definitions, path)?);
            path.pop();
        }
    }
    Ok(resolved)
}

/// `validateNext`: the stored `rep:next` must be `bits.nextBits()`.
fn validate_next(
    provider: &dyn SegmentProvider,
    after: &MemoryNode,
    bits: &PrivilegeBits,
) -> EditResult<()> {
    if PrivilegeBits::of(provider, after, "rep:next")? == bits.next() {
        Ok(())
    } else {
        Err(failure("PRIV-43", "CONSTRAINT 43: Next bits not updated"))
    }
}

/// `JcrAllCommitHook` for the privilege `name` added to `privileges`.
pub(super) fn update_jcr_all(
    provider: &dyn SegmentProvider,
    privileges: &mut MemoryNode,
    name: &str,
) -> EditResult<()> {
    if name == "jcr:all" {
        return Ok(());
    }
    let added = privileges.children[name].clone();
    // `nodeBuilder.child("jcr:all")`: a store without one gets a node with
    // no primary type, which the hook fills as it would the real one.
    let all = privileges.children.entry("jcr:all".to_owned()).or_default();
    let mut aggregates = all.names("rep:aggregates");
    if !aggregates.iter().any(|aggregate| aggregate == name) {
        aggregates.push(name.to_owned());
        all.set_names("rep:aggregates", aggregates);
    }
    if !added.has_property("rep:aggregates") {
        let bits = PrivilegeBits::of(provider, all, "rep:bits")?
            .or(&PrivilegeBits::of(provider, &added, "rep:bits")?);
        all.set("rep:bits", bits.to_property());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::{MemoryNode, PrivilegeBits, is_circular, resolve_aggregates};
    use crate::writer::content_edit::problem::{EditError, EditResult};

    #[test]
    fn bits_advance_as_privilege_bits_does() {
        assert_eq!(
            PrivilegeBits(vec![1 << 21]).next(),
            PrivilegeBits(vec![1 << 22])
        );
        let limit = i64::MAX / 2;
        assert_eq!(
            PrivilegeBits(vec![limit - 1]).next(),
            PrivilegeBits(vec![(limit - 1) << 1])
        );
        assert_eq!(
            PrivilegeBits(vec![limit + 1]).next(),
            PrivilegeBits(vec![0, 1])
        );
        assert_eq!(PrivilegeBits(vec![0, 1]).next(), PrivilegeBits(vec![0, 2]));
        assert_eq!(
            PrivilegeBits(vec![3]).or(&PrivilegeBits(vec![4, 1])),
            PrivilegeBits(vec![7, 1])
        );
    }

    #[test]
    fn stored_values_convert_as_oaks_getvalue_long_does() {
        use crate::writer::content_edit::model::{TypedProperty, TypedValue};
        let node = |value: TypedProperty| {
            let mut node = MemoryNode::typed("rep:Privilege");
            node.set("rep:bits", value);
            node
        };
        let provider = crate::writer::memory_segments::MemorySegments::default();
        let of = |value| PrivilegeBits::of(&provider, &node(value), "rep:bits");
        assert_eq!(
            of(TypedProperty::single(TypedValue::String("12".to_owned()))).unwrap(),
            PrivilegeBits(vec![12])
        );
        assert_eq!(
            of(TypedProperty::single(TypedValue::Double(3.9))).unwrap(),
            PrivilegeBits(vec![3])
        );
        let rule = |result: EditResult<PrivilegeBits>| match result {
            Err(EditError::Refused {
                problem: crate::writer::content_edit::problem::EditProblem::Refused { rule, .. },
                ..
            }) => rule,
            other => panic!("expected a refusal, got {other:?}"),
        };
        assert_eq!(
            rule(of(TypedProperty::single(TypedValue::Long(-1)))),
            "IllegalArgumentException"
        );
        assert_eq!(
            rule(of(TypedProperty::single(TypedValue::Boolean(true)))),
            "NumberFormatException"
        );
        // Only a single value is checked for its sign.
        let longs = TypedProperty::multiple(
            crate::content::property::PropertyType::Long,
            vec![TypedValue::Long(-1), TypedValue::Long(2)],
        )
        .unwrap();
        assert_eq!(of(longs).unwrap(), PrivilegeBits(vec![-1, 2]));
    }

    #[test]
    fn external_binary_privilege_property_returns_error_instead_of_panicking() {
        use crate::writer::content_edit::model::{BinarySource, TypedProperty, TypedValue};
        let mut node = MemoryNode::typed("rep:Privilege");
        node.set(
            "rep:bits",
            TypedProperty::single(TypedValue::Binary(BinarySource::External {
                identifier: format!("{}#32768", "a".repeat(64)),
            })),
        );
        let provider = crate::writer::memory_segments::MemorySegments::default();
        let error = PrivilegeBits::of(&provider, &node, "rep:bits")
            .expect_err("external binary privilege bits must return Err");
        assert!(matches!(
            error,
            EditError::Refused {
                problem: crate::writer::content_edit::problem::EditProblem::Refused {
                    rule: "R-external-blob-store",
                    ..
                },
                ..
            }
        ));
    }

    #[test]
    fn a_stored_aggregation_cycle_overflows_javas_stack() {
        let definitions: BTreeMap<&str, Vec<String>> = [
            ("ex:a", vec!["ex:b".to_owned()]),
            ("ex:b", vec!["ex:a".to_owned()]),
            ("ex:c", vec!["ex:d".to_owned()]),
            ("ex:d", Vec::new()),
        ]
        .into_iter()
        .collect();
        assert!(matches!(
            is_circular("ex:new", "ex:a", &definitions, &mut Vec::new()),
            Err(EditError::Refused { .. })
        ));
        assert!(!is_circular("ex:new", "ex:c", &definitions, &mut Vec::new()).unwrap());
        assert!(is_circular("ex:d", "ex:c", &definitions, &mut Vec::new()).unwrap());
        assert!(resolve_aggregates(&["ex:a".to_owned()], &definitions, &mut Vec::new()).is_err());
    }

    /// **R-privilege-depth**: a stored chain past the bound is refused
    /// by both recursions, and one within it is followed.
    #[test]
    fn a_stored_aggregation_past_the_depth_bound_is_refused() {
        let rule = |result: EditResult<()>| match result {
            Err(EditError::Refused {
                problem: crate::writer::content_edit::problem::EditProblem::Refused { rule, .. },
                ..
            }) => rule,
            other => panic!("expected a refusal, got {other:?}"),
        };
        let chain = |depth: usize| -> Vec<(String, Vec<String>)> {
            (0..=depth)
                .map(|level| {
                    let members = if level == 0 {
                        Vec::new()
                    } else {
                        vec![format!("ex:p{}", level - 1)]
                    };
                    (format!("ex:p{level}"), members)
                })
                .collect()
        };
        let deep = chain(super::MAXIMUM_AGGREGATION_DEPTH + 10);
        let definitions: BTreeMap<&str, Vec<String>> = deep
            .iter()
            .map(|(name, members)| (name.as_str(), members.clone()))
            .collect();
        let top = deep.last().unwrap().0.clone();
        assert_eq!(
            rule(is_circular("ex:new", &top, &definitions, &mut Vec::new()).map(|_| ())),
            "R-privilege-depth"
        );
        assert_eq!(
            rule(resolve_aggregates(&[top], &definitions, &mut Vec::new()).map(|_| ())),
            "R-privilege-depth"
        );
        let shallow = chain(super::MAXIMUM_AGGREGATION_DEPTH - 10);
        let definitions: BTreeMap<&str, Vec<String>> = shallow
            .iter()
            .map(|(name, members)| (name.as_str(), members.clone()))
            .collect();
        let top = shallow.last().unwrap().0.clone();
        assert!(!is_circular("ex:new", &top, &definitions, &mut Vec::new()).unwrap());
        assert!(resolve_aggregates(&[top], &definitions, &mut Vec::new()).is_ok());
    }
}
