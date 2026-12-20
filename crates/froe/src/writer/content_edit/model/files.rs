//! Resolve file sources in place, without copying unrelated values or inline binaries.
use std::path::Path;

use super::{
    BinarySource, Condition, NodeSpec, NodeTypeSource, Operation, PolicyAction,
    PrincipalPolicyAction, TypedProperty, TypedValue, UserAction,
};

fn resolve(property: &mut TypedProperty, base: &Path) {
    for value in &mut property.values {
        if let TypedValue::Binary(BinarySource::File(path)) = value
            && path.is_relative()
        {
            *path = base.join(&*path);
        }
    }
}

fn properties(items: &mut [(String, TypedProperty)], base: &Path) {
    for (_, property) in items {
        resolve(property, base);
    }
}

fn subtree(node: &mut NodeSpec, base: &Path) {
    properties(&mut node.properties, base);
    for (_, child) in &mut node.children {
        subtree(child, base);
    }
}

impl Operation {
    /// Resolve relative binary file names against the batch directory. This
    /// includes comparisons, so a test sees the same source as an earlier set.
    /// No file is opened and absolute paths are left alone.
    pub fn resolve_binary_files(&mut self, base: &Path) {
        match self {
            Self::Set { property, .. }
            | Self::Test {
                condition: Condition::PropertyEquals { property, .. },
                ..
            }
            | Self::UserManagement {
                action: UserAction::SetProperty { property, .. },
                ..
            } => resolve(property, base),
            Self::AddNode { node, .. } => subtree(node, base),
            Self::RegisterNodeTypes {
                source: NodeTypeSource::Templates { types, .. },
            } => {
                for template in types {
                    for definition in &mut template.properties {
                        if let Some(default) = &mut definition.default_values {
                            resolve(default, base);
                        }
                    }
                }
            }
            Self::AccessControl { action, .. } => match action {
                PolicyAction::AddEntry(entry) | PolicyAction::RemoveEntry(entry) => {
                    properties(&mut entry.restrictions, base);
                }
                PolicyAction::OrderEntry { entry, before } => {
                    properties(&mut entry.restrictions, base);
                    if let Some(other) = before {
                        properties(&mut other.restrictions, base);
                    }
                }
                PolicyAction::SetEntries(entries) => {
                    for entry in entries {
                        properties(&mut entry.restrictions, base);
                    }
                }
                PolicyAction::RemovePolicy => {}
            },
            Self::PrincipalPolicy { action, .. } => match action {
                PrincipalPolicyAction::AddEntry(entry)
                | PrincipalPolicyAction::RemoveEntry(entry) => {
                    properties(&mut entry.restrictions, base);
                }
                PrincipalPolicyAction::OrderEntry { entry, before } => {
                    properties(&mut entry.restrictions, base);
                    if let Some(other) = before {
                        properties(&mut other.restrictions, base);
                    }
                }
                PrincipalPolicyAction::SetEntries(entries) => {
                    for entry in entries {
                        properties(&mut entry.restrictions, base);
                    }
                }
                PrincipalPolicyAction::RemovePolicy => {}
            },
            Self::Test {
                condition: Condition::Exists(_) | Condition::PropertyAbsent { .. },
                ..
            }
            | Self::TestHead { .. }
            | Self::RemoveProperty { .. }
            | Self::RemoveNode { .. }
            | Self::Move { .. }
            | Self::Copy { .. }
            | Self::Rename { .. }
            | Self::OrderBefore { .. }
            | Self::SetMixins { .. }
            | Self::SetPrimaryType { .. }
            | Self::Lock { .. }
            | Self::Unlock { .. }
            | Self::RegisterNamespace { .. }
            | Self::UnregisterNamespace { .. }
            | Self::RegisterNodeTypes {
                source: NodeTypeSource::Cnd { .. },
            }
            | Self::UnregisterNodeTypes { .. }
            | Self::Version { .. }
            | Self::RegisterPrivilege { .. }
            | Self::UserManagement {
                action:
                    UserAction::CreateUser { .. }
                    | UserAction::CreateGroup { .. }
                    | UserAction::CreateSystemUser { .. }
                    | UserAction::AddMembers(_)
                    | UserAction::RemoveMembers(_)
                    | UserAction::SetPassword(_)
                    | UserAction::Disable(_)
                    | UserAction::GrantImpersonation(_)
                    | UserAction::RevokeImpersonation(_)
                    | UserAction::RemoveProperty { .. }
                    | UserAction::Remove,
                ..
            } => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{BinarySource, NodeTypeSource, Operation, TypedValue, UserAction};
    use crate::writer::content_edit::parse_operation;

    #[test]
    fn authorizable_resolves_relative_files_only() {
        let mut operation = parse_operation(r#"{"op":"set-authorizable-property","id":"user","property":"profile/photo","value":{"type":"Binary","values":[{"file":"image"},{"base64":"YQ=="}]}}"#).unwrap();
        let base = std::env::temp_dir();
        operation.resolve_binary_files(&base);
        operation.resolve_binary_files(&base.join("other"));
        let Operation::UserManagement {
            action: UserAction::SetProperty { property, .. },
            ..
        } = operation
        else {
            panic!()
        };
        assert_eq!(
            property.values(),
            &[
                TypedValue::Binary(BinarySource::File(base.join("image"))),
                TypedValue::Binary(BinarySource::Inline(vec![b'a'])),
            ]
        );
    }

    #[test]
    fn template_defaults_resolve_files() {
        let mut op = parse_operation(r#"{"op":"register-node-types","types":[{"name":"test","properties":[{"name":"photo","requiredType":"Binary","defaultValues":{"type":"Binary","values":[{"file":"photo.bin"}]}}]}]}"#).unwrap();
        let base = std::env::temp_dir();
        op.resolve_binary_files(&base);
        let Operation::RegisterNodeTypes {
            source: NodeTypeSource::Templates { types, .. },
        } = op
        else {
            panic!()
        };
        assert_eq!(
            types[0].properties[0]
                .default_values
                .as_ref()
                .unwrap()
                .values(),
            &[TypedValue::Binary(BinarySource::File(
                base.join("photo.bin")
            ))]
        );
    }
}
