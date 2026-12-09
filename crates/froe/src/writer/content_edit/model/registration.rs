//! The registration operations' payloads: namespaces, node types and
//! privileges registered through Oak's administrative APIs
//! (`write-registration-and-blobs.md` §2–§4).
//!
//! A node type arrives either as CND text, which froe parses exactly as
//! Jackrabbit's `CndImporter` does, or as [`NodeTypeTemplate`]s, the JSON
//! form of `NodeTypeManager.registerNodeTypes` templates. Names stay in
//! the JCR form they were given in; they are resolved against the
//! repository's namespaces when the operation commits.

use crate::content::property::PropertyType;

use super::TypedProperty;

/// `OnParentVersionAction`: what a check-in does with an item.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum OnParentVersion {
    /// `COPY`, the default.
    #[default]
    Copy,
    /// `VERSION`.
    Version,
    /// `INITIALIZE`.
    Initialize,
    /// `COMPUTE`.
    Compute,
    /// `IGNORE`.
    Ignore,
    /// `ABORT`.
    Abort,
}

impl OnParentVersion {
    /// Every action, in `OnParentVersionAction`'s constant order.
    pub const ALL: [OnParentVersion; 6] = [
        OnParentVersion::Copy,
        OnParentVersion::Version,
        OnParentVersion::Initialize,
        OnParentVersion::Compute,
        OnParentVersion::Ignore,
        OnParentVersion::Abort,
    ];

    /// `OnParentVersionAction.nameFromValue`: the upper-case word stored in
    /// `jcr:onParentVersion`.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            OnParentVersion::Copy => "COPY",
            OnParentVersion::Version => "VERSION",
            OnParentVersion::Initialize => "INITIALIZE",
            OnParentVersion::Compute => "COMPUTE",
            OnParentVersion::Ignore => "IGNORE",
            OnParentVersion::Abort => "ABORT",
        }
    }

    /// The action named `name` (exactly as [`Self::name`] prints it).
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|action| action.name() == name)
    }
}

/// The query operators a property definition offers by default, in the
/// order `PropertyDefinitionTemplateImpl` lists them.
pub const ALL_QUERY_OPERATORS: [&str; 7] = [
    "jcr.operator.equal.to",
    "jcr.operator.greater.than",
    "jcr.operator.greater.than.or.equal.to",
    "jcr.operator.less.than",
    "jcr.operator.less.than.or.equal.to",
    "jcr.operator.like",
    "jcr.operator.not.equal.to",
];

/// A property definition of a [`NodeTypeTemplate`]
/// (`PropertyDefinitionTemplateImpl`).
#[expect(
    clippy::struct_excessive_bools,
    reason = "mirrors the template's boolean attributes one to one"
)]
#[derive(Clone, PartialEq, Debug)]
pub struct PropertyDefinitionTemplate {
    /// The property name in JCR form, or `*` for a residual definition.
    pub name: String,
    /// The required type; `None` is `UNDEFINED`.
    pub required_type: Option<PropertyType>,
    /// Whether the property is multi-valued.
    pub multiple: bool,
    /// Whether the property is mandatory.
    pub mandatory: bool,
    /// Whether the property is autocreated.
    pub auto_created: bool,
    /// Whether the property is protected.
    pub protected: bool,
    /// The on-parent-version action.
    pub on_parent_version: OnParentVersion,
    /// The value constraints; `None` leaves `jcr:valueConstraints` unset.
    pub value_constraints: Option<Vec<String>>,
    /// The default values, always a multi-valued property; `None` leaves
    /// `jcr:defaultValues` unset.
    pub default_values: Option<TypedProperty>,
    /// The available query operators, stored verbatim.
    pub query_operators: Vec<String>,
    /// Whether the property is full-text searchable.
    pub full_text_searchable: bool,
    /// Whether query results can be ordered by the property.
    pub query_orderable: bool,
}

impl PropertyDefinitionTemplate {
    /// A definition with the programmatic template's defaults: `STRING`,
    /// single-valued, `COPY`, searchable and orderable, every query
    /// operator, no constraints and no default values.
    #[must_use]
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            required_type: Some(PropertyType::String),
            multiple: false,
            mandatory: false,
            auto_created: false,
            protected: false,
            on_parent_version: OnParentVersion::Copy,
            value_constraints: None,
            default_values: None,
            query_operators: ALL_QUERY_OPERATORS
                .iter()
                .map(|operator| (*operator).to_owned())
                .collect(),
            full_text_searchable: true,
            query_orderable: true,
        }
    }
}

/// A child-node definition of a [`NodeTypeTemplate`]
/// (`NodeDefinitionTemplateImpl`).
#[expect(
    clippy::struct_excessive_bools,
    reason = "mirrors the template's boolean attributes one to one"
)]
#[derive(Clone, PartialEq, Debug, Default)]
pub struct ChildDefinitionTemplate {
    /// The child name in JCR form, or `*` for a residual definition.
    pub name: String,
    /// The required primary types; `None` leaves
    /// `jcr:requiredPrimaryTypes` unset, an empty list stays empty.
    pub required_primary_types: Option<Vec<String>>,
    /// The default primary type.
    pub default_primary_type: Option<String>,
    /// Whether same-name siblings are allowed.
    pub same_name_siblings: bool,
    /// Whether the child is mandatory.
    pub mandatory: bool,
    /// Whether the child is autocreated.
    pub auto_created: bool,
    /// Whether the child is protected.
    pub protected: bool,
    /// The on-parent-version action.
    pub on_parent_version: OnParentVersion,
}

/// A node type to register (`NodeTypeTemplateImpl`).
#[expect(
    clippy::struct_excessive_bools,
    reason = "mirrors the template's boolean attributes one to one"
)]
#[derive(Clone, PartialEq, Debug)]
pub struct NodeTypeTemplate {
    /// The type's name in JCR form.
    pub name: String,
    /// The declared supertypes, in order.
    pub supertypes: Vec<String>,
    /// Whether the type is a mixin.
    pub mixin: bool,
    /// Whether its nodes have orderable children.
    pub orderable: bool,
    /// Whether the type is abstract.
    pub is_abstract: bool,
    /// Whether the type is queryable.
    pub queryable: bool,
    /// The primary item's name.
    pub primary_item: Option<String>,
    /// The property definitions, in declared order.
    pub properties: Vec<PropertyDefinitionTemplate>,
    /// The child-node definitions, in declared order.
    pub children: Vec<ChildDefinitionTemplate>,
}

impl NodeTypeTemplate {
    /// A template with the programmatic defaults: a queryable,
    /// non-abstract primary type without supertypes or items.
    #[must_use]
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            supertypes: Vec::new(),
            mixin: false,
            orderable: false,
            is_abstract: false,
            queryable: true,
            primary_item: None,
            properties: Vec::new(),
            children: Vec::new(),
        }
    }
}

/// Where the node types of a `register-node-types` operation come from.
#[derive(Clone, PartialEq, Debug)]
pub enum NodeTypeSource {
    /// CND text, imported as `CndImporter.registerNodeTypes(reader,
    /// session, reregisterExisting)` does.
    Cnd {
        /// The CND text.
        text: String,
        /// Whether types already registered are registered again rather
        /// than skipped.
        reregister_existing: bool,
    },
    /// Templates, registered as `NodeTypeManager.registerNodeTypes(templates,
    /// allowUpdate)` does.
    Templates {
        /// The templates, in order.
        types: Vec<NodeTypeTemplate>,
        /// Whether a registered type may be replaced.
        allow_update: bool,
    },
}
