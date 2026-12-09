//! The access-control operations (`write-access-control.md` §5.2): the
//! `AccessControlManager` call sequences on a node-based policy, addressed
//! by path, and on a principal-based policy, addressed by principal name.

use super::{ContentPath, TypedProperty};

/// One entry of a node-based access control list, as an `add-ace` or a
/// `set-acl` describes it: `ACL.addEntry(principal, privileges, allow,
/// restrictions, mvRestrictions)`'s arguments.
#[derive(Clone, PartialEq, Debug)]
pub struct AccessControlEntry {
    /// The principal's name.
    pub principal: String,
    /// Whether the entry grants (`true`) or denies.
    pub allow: bool,
    /// The privilege names, in JCR form.
    pub privileges: Vec<String>,
    /// The restrictions, by name: a single-valued property is passed in
    /// the `restrictions` map, a multi-valued one in `mvRestrictions`.
    pub restrictions: Vec<(String, TypedProperty)>,
}

/// One entry of a principal-based policy: `PrincipalPolicyImpl.addEntry`'s
/// arguments.
#[derive(Clone, PartialEq, Debug)]
pub struct PrincipalEntry {
    /// The path the entry applies to; `None` for the repository level.
    pub effective_path: Option<ContentPath>,
    /// The privilege names, in JCR form.
    pub privileges: Vec<String>,
    /// The restrictions, by name, as for [`AccessControlEntry`].
    pub restrictions: Vec<(String, TypedProperty)>,
}

/// What an operation on a node-based policy does between reading the
/// policy and writing it back with `setPolicy` (or removing it).
#[derive(Clone, PartialEq, Debug)]
pub enum PolicyAction {
    /// `add-ace`: `acl.addEntry`.
    AddEntry(AccessControlEntry),
    /// `remove-ace`: `acl.removeAccessControlEntry` of the equal entry.
    RemoveEntry(AccessControlEntry),
    /// `order-ace`: `acl.orderBefore(entry, before)`.
    OrderEntry {
        /// The entry moved.
        entry: AccessControlEntry,
        /// The entry it moves before; `None` moves it to the end.
        before: Option<AccessControlEntry>,
    },
    /// `set-acl`: every entry removed, then each given one added.
    SetEntries(Vec<AccessControlEntry>),
    /// `remove-acl`: `acm.removePolicy`.
    RemovePolicy,
}

impl PolicyAction {
    /// The operation's `op` name in the edit format.
    #[must_use]
    pub fn operation_name(&self) -> &'static str {
        match self {
            PolicyAction::AddEntry(_) => "add-ace",
            PolicyAction::RemoveEntry(_) => "remove-ace",
            PolicyAction::OrderEntry { .. } => "order-ace",
            PolicyAction::SetEntries(_) => "set-acl",
            PolicyAction::RemovePolicy => "remove-acl",
        }
    }
}

/// What an operation on a principal-based policy does.
#[derive(Clone, PartialEq, Debug)]
pub enum PrincipalPolicyAction {
    /// `add-principal-entry`: `policy.addEntry`.
    AddEntry(PrincipalEntry),
    /// `remove-principal-entry`: `policy.removeAccessControlEntry` of the
    /// equal entry.
    RemoveEntry(PrincipalEntry),
    /// `order-principal-entry`: `policy.orderBefore(entry, before)`.
    OrderEntry {
        /// The entry moved.
        entry: PrincipalEntry,
        /// The entry it moves before; `None` moves it to the end.
        before: Option<PrincipalEntry>,
    },
    /// `set-principal-policy`: every entry removed, then each given one
    /// added.
    SetEntries(Vec<PrincipalEntry>),
    /// `remove-principal-policy`: `acm.removePolicy`.
    RemovePolicy,
}

impl PrincipalPolicyAction {
    /// The operation's `op` name in the edit format.
    #[must_use]
    pub fn operation_name(&self) -> &'static str {
        match self {
            PrincipalPolicyAction::AddEntry(_) => "add-principal-entry",
            PrincipalPolicyAction::RemoveEntry(_) => "remove-principal-entry",
            PrincipalPolicyAction::OrderEntry { .. } => "order-principal-entry",
            PrincipalPolicyAction::SetEntries(_) => "set-principal-policy",
            PrincipalPolicyAction::RemovePolicy => "remove-principal-policy",
        }
    }
}
