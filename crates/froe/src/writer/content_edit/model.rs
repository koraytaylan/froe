//! The edit model: paths, typed values, node specifications and operations.
//!
//! Every type here is validated on construction, so a value that exists is
//! one the format could have printed: a [`ContentPath`] is absolute and
//! normalized, a [`TypedProperty`]'s values all carry its type, and the
//! text of a DATE, DOUBLE or DECIMAL is the text Oak would store.

use std::fmt;
use std::path::PathBuf;

use crate::content::property::PropertyType;
use crate::segment::record::RecordIdentifier;

mod access_control;
mod files;
mod registration;
mod users;
mod version;

pub use access_control::{AccessControlEntry, PolicyAction, PrincipalEntry, PrincipalPolicyAction};
pub use registration::{
    ALL_QUERY_OPERATORS, ChildDefinitionTemplate, NodeTypeSource, NodeTypeTemplate,
    OnParentVersion, PropertyDefinitionTemplate,
};
pub use users::{
    CreationPins, Password, UserAction, is_configured_password_hash, is_random_node_name,
};
pub use version::VersionAction;

/// Why a path was refused.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum PathProblem {
    /// The path does not start with `/`.
    NotAbsolute,
    /// The path ends with `/` (other than the root itself).
    TrailingSlash,
    /// A segment of the path is not a valid item name.
    InvalidSegment {
        /// The offending segment.
        segment: String,
        /// Why the segment was refused.
        reason: &'static str,
    },
}

impl fmt::Display for PathProblem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAbsolute => formatter.write_str("the path is not absolute"),
            Self::TrailingSlash => formatter.write_str("the path ends with '/'"),
            Self::InvalidSegment { segment, reason } => {
                write!(formatter, "the segment {segment:?} {reason}")
            }
        }
    }
}

/// Checks that `name` can name a node or property this format writes.
///
/// This is the syntax the format can judge alone: not empty, not `.` or
/// `..`, no `/`, no same-name-sibling index (`[`, `]`), none of the
/// characters JCR forbids in a name (`|`, `*`), no control character, and
/// not hidden — a `:`-prefixed item belongs to Oak's own bookkeeping, which
/// only froe's maintenance commands write. Oak's `NameValidator` checks
/// (namespace prefixes among them) are applied against the store when the
/// batch is planned.
pub fn validate_item_name(name: &str) -> Result<(), &'static str> {
    if name.is_empty() {
        return Err("is empty");
    }
    if name == "." || name == ".." {
        return Err("is a relative path step");
    }
    if name.starts_with(':') {
        return Err("is hidden (starts with ':')");
    }
    if let Some(character) = name.chars().find(|character| {
        matches!(character, '/' | '[' | ']' | '|' | '*') || character.is_control()
    }) {
        return Err(match character {
            '/' => "contains '/'",
            '[' | ']' => "carries a same-name-sibling index",
            '|' | '*' => "contains a character JCR forbids in names",
            _ => "contains a control character",
        });
    }
    Ok(())
}

/// An absolute, normalized content path, such as `/content/dam`.
///
/// The root is `/`. No segment is empty, `.`, `..` or hidden.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct ContentPath(String);

impl ContentPath {
    /// The root path, `/`.
    #[must_use]
    pub fn root() -> Self {
        Self("/".to_owned())
    }

    /// Parses and validates a path.
    pub fn parse(text: &str) -> Result<Self, PathProblem> {
        if !text.starts_with('/') {
            return Err(PathProblem::NotAbsolute);
        }
        if text == "/" {
            return Ok(Self::root());
        }
        if text.ends_with('/') {
            return Err(PathProblem::TrailingSlash);
        }
        for segment in text[1..].split('/') {
            validate_item_name(segment).map_err(|reason| PathProblem::InvalidSegment {
                segment: segment.to_owned(),
                reason,
            })?;
        }
        Ok(Self(text.to_owned()))
    }

    /// The path as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether this is the root path.
    #[must_use]
    pub fn is_root(&self) -> bool {
        self.0 == "/"
    }

    /// The path's segments, root first; empty for the root.
    pub fn segments(&self) -> impl Iterator<Item = &str> {
        self.0[1..].split('/').filter(|segment| !segment.is_empty())
    }

    /// The last segment, or `None` for the root.
    #[must_use]
    pub fn name(&self) -> Option<&str> {
        if self.is_root() {
            None
        } else {
            self.0.rsplit('/').next()
        }
    }

    /// The parent path, or `None` for the root.
    #[must_use]
    pub fn parent(&self) -> Option<Self> {
        if self.is_root() {
            return None;
        }
        let cut = self.0.rfind('/').unwrap_or(0);
        Some(if cut == 0 {
            Self::root()
        } else {
            Self(self.0[..cut].to_owned())
        })
    }

    /// The path of the child `name`, validating the name.
    pub fn child(&self, name: &str) -> Result<Self, PathProblem> {
        validate_item_name(name).map_err(|reason| PathProblem::InvalidSegment {
            segment: name.to_owned(),
            reason,
        })?;
        Ok(Self(if self.is_root() {
            format!("/{name}")
        } else {
            format!("{}/{name}", self.0)
        }))
    }

    /// The path of a stored child `name`, as the store names it — hidden
    /// and otherwise unusual names included, which an operation could not
    /// name but a walk of stored content meets.
    pub(crate) fn stored_child(&self, name: &str) -> Self {
        Self(if self.is_root() {
            format!("/{name}")
        } else {
            format!("{}/{name}", self.0)
        })
    }

    /// Whether `self` is `other` or one of its descendants.
    #[must_use]
    pub fn is_same_or_descendant_of(&self, other: &Self) -> bool {
        other.is_root()
            || self.0 == other.0
            || (self.0.starts_with(&other.0) && self.0.as_bytes()[other.0.len()] == b'/')
    }
}

impl fmt::Display for ContentPath {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// Where a BINARY value's bytes come from.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum BinarySource {
    /// A file, streamed when the batch is applied. Relative paths are
    /// resolved by the caller that applies the batch.
    File(PathBuf),
    /// Bytes carried in the edit itself (base64 in the format).
    Inline(Vec<u8>),
    /// An existing segment-stored binary, kept by record identity — what
    /// `froe get` prints for a binary, so a printed node round-trips
    /// without copying its content. The length is checked against the
    /// record when the batch is planned.
    Preserved {
        /// The binary's value record.
        record: RecordIdentifier,
        /// Its length in bytes.
        length: u64,
    },
    /// An existing reference into an external blob store, kept verbatim.
    External {
        /// The blob identifier.
        identifier: String,
    },
}

/// Why a value was refused.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ValueProblem {
    /// A value of one type was given where the property has another.
    TypeMismatch {
        /// The property's type.
        expected: PropertyType,
        /// The value's type.
        found: PropertyType,
    },
    /// The text is not a value of the type Oak would accept.
    Unparseable {
        /// The type.
        property_type: PropertyType,
        /// What was wrong.
        details: &'static str,
    },
}

impl fmt::Display for ValueProblem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TypeMismatch { expected, found } => write!(
                formatter,
                "a {} value where the property is {}",
                found.jcr_name(),
                expected.jcr_name()
            ),
            Self::Unparseable {
                property_type,
                details,
            } => write!(
                formatter,
                "not a {} value: {details}",
                property_type.jcr_name()
            ),
        }
    }
}

/// One JCR value. Construct the textual kinds through
/// [`TypedValue::from_text`], which validates and canonicalizes them.
#[derive(Clone, Debug)]
pub enum TypedValue {
    /// A string.
    String(String),
    /// A binary.
    Binary(BinarySource),
    /// A 64-bit integer.
    Long(i64),
    /// A double; NaN and the infinities are allowed, as in Java.
    Double(f64),
    /// A date in Jackrabbit's `±YYYY-MM-DDThh:mm:ss.SSSTZD` form.
    Date(String),
    /// A boolean.
    Boolean(bool),
    /// A JCR name.
    Name(String),
    /// A JCR path.
    Path(String),
    /// A hard reference to a node identifier.
    Reference(String),
    /// A weak reference to a node identifier.
    WeakReference(String),
    /// A URI.
    Uri(String),
    /// A decimal in `java.math.BigDecimal.toString` form.
    Decimal(String),
}

impl PartialEq for TypedValue {
    /// Doubles compare by bit pattern, so a NaN equals itself and `0.0`
    /// differs from `-0.0` — the identity Oak's stored text preserves.
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Double(left), Self::Double(right)) => left.to_bits() == right.to_bits(),
            (Self::String(left), Self::String(right))
            | (Self::Date(left), Self::Date(right))
            | (Self::Name(left), Self::Name(right))
            | (Self::Path(left), Self::Path(right))
            | (Self::Reference(left), Self::Reference(right))
            | (Self::WeakReference(left), Self::WeakReference(right))
            | (Self::Uri(left), Self::Uri(right))
            | (Self::Decimal(left), Self::Decimal(right)) => left == right,
            (Self::Binary(left), Self::Binary(right)) => left == right,
            (Self::Long(left), Self::Long(right)) => left == right,
            (Self::Boolean(left), Self::Boolean(right)) => left == right,
            _ => false,
        }
    }
}

impl TypedValue {
    /// The value's JCR type.
    #[must_use]
    pub fn property_type(&self) -> PropertyType {
        match self {
            Self::String(_) => PropertyType::String,
            Self::Binary(_) => PropertyType::Binary,
            Self::Long(_) => PropertyType::Long,
            Self::Double(_) => PropertyType::Double,
            Self::Date(_) => PropertyType::Date,
            Self::Boolean(_) => PropertyType::Boolean,
            Self::Name(_) => PropertyType::Name,
            Self::Path(_) => PropertyType::Path,
            Self::Reference(_) => PropertyType::Reference,
            Self::WeakReference(_) => PropertyType::WeakReference,
            Self::Uri(_) => PropertyType::Uri,
            Self::Decimal(_) => PropertyType::Decimal,
        }
    }

    /// Builds a value of a text-carried type — STRING, DATE, NAME, PATH,
    /// REFERENCE, WEAKREFERENCE, URI or DECIMAL — validating the text, and
    /// canonicalizing a DECIMAL to the `BigDecimal.toString` form Oak's
    /// `DecimalPropertyState` stores.
    pub fn from_text(property_type: PropertyType, text: &str) -> Result<Self, ValueProblem> {
        let refuse = |details| ValueProblem::Unparseable {
            property_type,
            details,
        };
        let non_empty = |text: &str| {
            if text.is_empty() {
                Err(refuse("the value is empty"))
            } else {
                Ok(text.to_owned())
            }
        };
        Ok(match property_type {
            PropertyType::String => Self::String(text.to_owned()),
            PropertyType::Uri => Self::Uri(text.to_owned()),
            PropertyType::Date => {
                if crate::java::parse_epoch_milliseconds(text).is_none() {
                    return Err(refuse(
                        "Jackrabbit's ISO8601 accepts only ±YYYY-MM-DDThh:mm:ss.SSSTZD",
                    ));
                }
                Self::Date(text.to_owned())
            }
            PropertyType::Name => Self::Name(non_empty(text)?),
            PropertyType::Path => Self::Path(non_empty(text)?),
            PropertyType::Reference => Self::Reference(non_empty(text)?),
            PropertyType::WeakReference => Self::WeakReference(non_empty(text)?),
            PropertyType::Decimal => Self::Decimal(
                canonical_decimal(text)
                    .ok_or_else(|| refuse("java.math.BigDecimal does not accept it"))?,
            ),
            PropertyType::Binary
            | PropertyType::Long
            | PropertyType::Double
            | PropertyType::Boolean => return Err(refuse("this type is not carried as text")),
        })
    }
}

/// The `java.math.BigDecimal.toString()` rendering of the decimal
/// `new BigDecimal(text)` parses, or `None` when that constructor would
/// throw (or the scale would leave Java's `int` range).
///
/// The constructor keeps the scale the text implies (`"1.50"` has scale
/// 2, `"1E+3"` scale −3), and `toString` prints plainly when the scale is
/// non-negative and the adjusted exponent is at least −6, and in
/// scientific notation otherwise.
///
/// Digits are what `Character.digit(char, 10)` accepts — every BMP decimal
/// digit, in the mantissa and in the exponent alike — and print as ASCII.
#[must_use]
pub fn canonical_decimal(text: &str) -> Option<String> {
    let ascii = ascii_decimal_digits(text);
    let text = ascii.as_str();
    let (negative, body) = match text.as_bytes().first()? {
        b'-' => (true, &text[1..]),
        b'+' => (false, &text[1..]),
        _ => (false, text),
    };
    let (mantissa, exponent) = match body.find(['e', 'E']) {
        Some(at) => (&body[..at], parse_decimal_exponent(&body[at + 1..])?),
        None => (body, 0),
    };
    let (integral, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    if integral.is_empty() && fraction.is_empty()
        || !integral
            .bytes()
            .chain(fraction.bytes())
            .all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let scale = i64::try_from(fraction.len()).ok()? - exponent;
    if i32::try_from(scale).is_err() {
        return None;
    }
    let digits: String = integral.chars().chain(fraction.chars()).collect();
    let coefficient = digits.trim_start_matches('0');
    let coefficient = if coefficient.is_empty() {
        "0"
    } else {
        coefficient
    };
    let length = coefficient.len() as i64;
    let adjusted = -scale + (length - 1);
    let mut rendered = String::new();
    if negative && coefficient != "0" {
        rendered.push('-');
    }
    if scale >= 0 && adjusted >= -6 {
        let scale = scale as usize;
        if scale == 0 {
            rendered.push_str(coefficient);
        } else if coefficient.len() > scale {
            let split = coefficient.len() - scale;
            rendered.push_str(&coefficient[..split]);
            rendered.push('.');
            rendered.push_str(&coefficient[split..]);
        } else {
            rendered.push_str("0.");
            rendered.extend(std::iter::repeat_n('0', scale - coefficient.len()));
            rendered.push_str(coefficient);
        }
    } else {
        rendered.push_str(&coefficient[..1]);
        if coefficient.len() > 1 {
            rendered.push('.');
            rendered.push_str(&coefficient[1..]);
        }
        if adjusted != 0 {
            rendered.push('E');
            if adjusted > 0 {
                rendered.push('+');
            }
            rendered.push_str(&adjusted.to_string());
        }
    }
    Some(rendered)
}

/// `text` with every non-ASCII BMP decimal digit replaced by its ASCII
/// digit, as `BigDecimal`'s parser reads it through `Character.digit`; a
/// supplementary character (a surrogate pair to Java) is never a digit and
/// is left for the parse to reject.
fn ascii_decimal_digits(text: &str) -> String {
    text.chars()
        .map(|character| {
            u16::try_from(u32::from(character))
                .ok()
                .filter(|_| !character.is_ascii())
                .and_then(crate::java::java_decimal_digit)
                .and_then(|digit| char::from_digit(u32::from(digit), 10))
                .unwrap_or(character)
        })
        .collect()
}

/// The exponent of a decimal: an optional sign and at least one digit,
/// within Java's `int`.
fn parse_decimal_exponent(text: &str) -> Option<i64> {
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let value: i64 = text.parse().ok()?;
    i32::try_from(value).ok().map(i64::from)
}

/// A property's type and values. A single-valued property holds exactly
/// one value; a multi-valued one any number, including none.
#[derive(Clone, PartialEq, Debug)]
pub struct TypedProperty {
    property_type: PropertyType,
    values: Vec<TypedValue>,
    multiple: bool,
}

impl TypedProperty {
    /// A single-valued property.
    #[must_use]
    pub fn single(value: TypedValue) -> Self {
        Self {
            property_type: value.property_type(),
            values: vec![value],
            multiple: false,
        }
    }

    /// A multi-valued property; every value must carry `property_type`.
    pub fn multiple(
        property_type: PropertyType,
        values: Vec<TypedValue>,
    ) -> Result<Self, ValueProblem> {
        if let Some(value) = values
            .iter()
            .find(|value| value.property_type() != property_type)
        {
            return Err(ValueProblem::TypeMismatch {
                expected: property_type,
                found: value.property_type(),
            });
        }
        Ok(Self {
            property_type,
            values,
            multiple: true,
        })
    }

    /// The property's type.
    #[must_use]
    pub fn property_type(&self) -> PropertyType {
        self.property_type
    }

    /// The values, in order.
    #[must_use]
    pub fn values(&self) -> &[TypedValue] {
        &self.values
    }

    /// Appends to a NAMES property without rebuilding the preceding values.
    pub(super) fn push_name(&mut self, name: String) {
        assert!(self.multiple && self.property_type == PropertyType::Name);
        self.values.push(TypedValue::Name(name));
    }

    /// Whether the property is multi-valued (`["a"]` and `"a"` differ).
    #[must_use]
    pub fn is_multiple(&self) -> bool {
        self.multiple
    }
}

/// A node to add, or a node as `froe get` prints it: its primary type,
/// mixins, properties and children, each list in order.
///
/// `jcr:primaryType` and `jcr:mixinTypes` are carried in their own fields,
/// never among `properties`.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct NodeSpec {
    /// The primary type, when the node has one.
    pub primary_type: Option<String>,
    /// The mixin types, in order.
    pub mixins: Vec<String>,
    /// The other properties, in order, names unique.
    pub properties: Vec<(String, TypedProperty)>,
    /// The children, in order, names unique.
    pub children: Vec<(String, NodeSpec)>,
}

/// A precondition a `test` operation checks against the state the
/// operations before it produced.
#[derive(Clone, PartialEq, Debug)]
pub enum Condition {
    /// The node exists (`true`) or does not (`false`).
    Exists(bool),
    /// The property exists with exactly this type, arity and values.
    PropertyEquals {
        /// The property's name.
        name: String,
        /// The expected property.
        property: TypedProperty,
    },
    /// The property does not exist.
    PropertyAbsent {
        /// The property's name.
        name: String,
    },
}

/// One edit operation.
#[derive(Clone, PartialEq, Debug)]
pub enum Operation {
    /// Abort the batch unless the condition holds at `path`.
    Test {
        /// The node the condition is about.
        path: ContentPath,
        /// The condition.
        condition: Condition,
    },
    /// Abort the batch unless the repository head is this record.
    TestHead {
        /// The expected head record.
        head: RecordIdentifier,
    },
    /// Set a property, replacing any existing one of the same name.
    Set {
        /// The node.
        path: ContentPath,
        /// The property name.
        name: String,
        /// The new property.
        property: TypedProperty,
    },
    /// Remove a property.
    RemoveProperty {
        /// The node.
        path: ContentPath,
        /// The property name.
        name: String,
    },
    /// Add a node (with any nested children) where none exists.
    AddNode {
        /// The new node's path.
        path: ContentPath,
        /// The node.
        node: NodeSpec,
    },
    /// Remove a node and its subtree.
    RemoveNode {
        /// The node.
        path: ContentPath,
    },
    /// Move a subtree, keeping its identifiers.
    Move {
        /// The source path.
        from: ContentPath,
        /// The destination path, which must not exist.
        to: ContentPath,
    },
    /// Copy a subtree, as JCR's workspace copy does.
    Copy {
        /// The source path.
        from: ContentPath,
        /// The destination path, which must not exist.
        to: ContentPath,
    },
    /// Rename a node in place, keeping its position among its siblings.
    Rename {
        /// The node.
        path: ContentPath,
        /// The new name.
        name: String,
    },
    /// Move a node before a sibling, or to the end when `before` is `None`.
    OrderBefore {
        /// The node to move.
        path: ContentPath,
        /// The sibling it moves before.
        before: Option<String>,
    },
    /// Replace a node's mixin types.
    SetMixins {
        /// The node.
        path: ContentPath,
        /// The new mixin types, in order.
        mixins: Vec<String>,
    },
    /// Change a node's primary type, as `Node.setPrimaryType` does.
    SetPrimaryType {
        /// The node.
        path: ContentPath,
        /// The new primary type.
        primary_type: String,
    },
    /// Lock a `mix:lockable` node, open-scoped, as
    /// `LockManager.lock(path, deep, false, …)` does.
    Lock {
        /// The node.
        path: ContentPath,
        /// Whether the lock covers the node's subtree.
        deep: bool,
    },
    /// Unlock a locked node, as `addLockToken(path)` and
    /// `LockManager.unlock(path)` do.
    Unlock {
        /// The node.
        path: ContentPath,
    },
    /// Register a namespace, as `NamespaceRegistry.registerNamespace` does.
    RegisterNamespace {
        /// The prefix.
        prefix: String,
        /// The namespace URI.
        uri: String,
    },
    /// Unregister a namespace, as `NamespaceRegistry.unregisterNamespace`
    /// does.
    UnregisterNamespace {
        /// The prefix.
        prefix: String,
    },
    /// Register node types from CND or templates.
    RegisterNodeTypes {
        /// The types.
        source: NodeTypeSource,
    },
    /// Unregister node types, as `NodeTypeManager.unregisterNodeTypes`
    /// does.
    UnregisterNodeTypes {
        /// The type names, in JCR form.
        names: Vec<String>,
    },
    /// A version operation on a versionable node (`write-versioning.md`
    /// §5.7), committed on its own.
    Version {
        /// The versionable node.
        path: ContentPath,
        /// What is done to it or its history.
        action: VersionAction,
    },
    /// Register a privilege, as `PrivilegeManager.registerPrivilege` does.
    RegisterPrivilege {
        /// The privilege name, in JCR form.
        name: String,
        /// Whether the privilege is abstract.
        is_abstract: bool,
        /// The declared aggregate privilege names, in JCR form.
        aggregates: Vec<String>,
    },
    /// An access-control edit of a node-based policy
    /// (`write-access-control.md` §5.2): the policy is read, changed and
    /// written back with `setPolicy`, or removed.
    AccessControl {
        /// The access-controlled node; `None` for the repository-level
        /// policy.
        path: Option<ContentPath>,
        /// What is done to the policy.
        action: PolicyAction,
    },
    /// An access-control edit of a system user's principal-based policy
    /// (`write-access-control.md` §4, §5.2).
    PrincipalPolicy {
        /// The principal's name.
        principal: String,
        /// What is done to the policy.
        action: PrincipalPolicyAction,
    },
    /// A user-management call on the authorizable `id` names
    /// (`write-user-management.md` §9).
    UserManagement {
        /// The authorizable's ID: the one created, or the one acted on.
        id: String,
        /// What is done.
        action: UserAction,
    },
}

impl Operation {
    /// Whether the JCR call this operation stands for commits on its own
    /// rather than joining the session's pending changes: a *save
    /// boundary* (`write-session-semantics.md` §0). `Workspace.copy`,
    /// `LockManager.lock` and `LockManager.unlock` read the persisted head
    /// and commit, so the operations before them are saved first and the
    /// ones after them start from their commit.
    /// A registration (`write-registration-and-blobs.md` §5) commits on its
    /// own too.
    #[must_use]
    pub fn commits_on_its_own(&self) -> bool {
        self.is_registration()
            || self.is_version_operation()
            || matches!(
                self,
                Operation::Copy { .. } | Operation::Lock { .. } | Operation::Unlock { .. }
            )
    }

    /// Whether the operation registers or unregisters a namespace, node
    /// types or a privilege: a call on a registry that commits through a
    /// fresh root, independently of the session.
    #[must_use]
    pub fn is_registration(&self) -> bool {
        matches!(
            self,
            Operation::RegisterNamespace { .. }
                | Operation::UnregisterNamespace { .. }
                | Operation::RegisterNodeTypes { .. }
                | Operation::UnregisterNodeTypes { .. }
                | Operation::RegisterPrivilege { .. }
        )
    }

    /// Whether the operation is an explicit version operation
    /// (`write-versioning.md` §5.7), which commits through the version
    /// manager rather than the session.
    #[must_use]
    pub fn is_version_operation(&self) -> bool {
        matches!(self, Operation::Version { .. })
    }

    /// Whether the operation only reads: a `test`.
    #[must_use]
    pub fn is_test(&self) -> bool {
        matches!(self, Operation::Test { .. } | Operation::TestHead { .. })
    }
}

/// The batch cut at its save boundaries: the ranges of `operations` Oak
/// commits one by one, in order. An operation that commits on its own is a
/// range by itself; the transient operations between two of them form one
/// range, saved together.
#[must_use]
pub(crate) fn save_segments(operations: &[Operation]) -> Vec<std::ops::Range<usize>> {
    let mut segments = Vec::new();
    let mut start = 0;
    for (index, operation) in operations.iter().enumerate() {
        if operation.commits_on_its_own() {
            if start < index {
                segments.push(start..index);
            }
            #[allow(clippy::range_plus_one)] // callers require half-open Range<usize> segments
            segments.push(index..index + 1);
            start = index + 1;
        }
    }
    if start < operations.len() {
        segments.push(start..operations.len());
    }
    segments
}
