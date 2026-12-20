//! The final external ID is known after the operation has created its
//! binary. Compare it before the save, keeping every creation event even
//! when the entire content change disappears (§6.5, §6.7).

use super::{
    BinaryInput, BinarySource, CreatedBinaries, EditTree, Result, StagedBinary, TypedProperty,
    TypedValue, sources_equal,
};
use crate::content::{PropertyType, SegmentProvider};
use crate::writer::content_edit::tree::{EditedChild, EditedNode, base_property};

impl CreatedBinaries<'_> {
    /// Walk only the edited overlay. This also covers moves and user
    /// properties, whose final paths need not match the input paths.
    pub(crate) fn preserve_matching_assignments(&self, tree: &mut EditTree<'_>) -> Result<()> {
        if self.values.is_empty() {
            return Ok(());
        }
        let mut pending = vec![&mut tree.root];
        while let Some(node) = pending.pop() {
            if node.base.is_some() {
                self.preserve_node(tree.provider, node)?;
            }
            for child in node.children.entries.values_mut() {
                if let EditedChild::Present(child) = child {
                    pending.push(child);
                }
            }
        }
        Ok(())
    }

    fn preserve_node(&self, provider: &dyn SegmentProvider, node: &mut EditedNode) -> Result<()> {
        let mut unchanged = Vec::new();
        for (name, value) in &node.properties {
            let Some(value) = value else { continue };
            if value.property_type() != PropertyType::Binary
                || node
                    .converted_binaries
                    .as_ref()
                    .is_some_and(|names| names.contains(name))
                || !value.values().iter().any(|v| self.staged_id(v).is_some())
            {
                continue;
            }
            if let Some(base) = base_property(provider, node, name)?
                && self.matches(provider, &base, value)?
            {
                unchanged.push(name.clone());
            }
        }
        for name in unchanged {
            node.properties.remove(&name);
        }
        Ok(())
    }

    fn staged_id<'a>(&'a self, value: &'a TypedValue) -> Option<&'a str> {
        let input = match value {
            TypedValue::Binary(BinarySource::File(path)) => BinaryInput::File(path),
            TypedValue::Binary(BinarySource::Inline(bytes)) => BinaryInput::Inline(bytes),
            _ => return None,
        };
        match self.values.get(&input)? {
            StagedBinary::External { identifier, .. } => Some(identifier),
            StagedBinary::Segment(_) => None,
        }
    }

    fn matches(
        &self,
        provider: &dyn SegmentProvider,
        base: &TypedProperty,
        supplied: &TypedProperty,
    ) -> Result<bool> {
        if base.is_multiple() != supplied.is_multiple()
            || base.values().len() != supplied.values().len()
        {
            return Ok(false);
        }
        for (old, new) in base.values().iter().zip(supplied.values()) {
            let (TypedValue::Binary(stored), TypedValue::Binary(source)) = (old, new) else {
                return Ok(false);
            };
            if let Some(id) = self.staged_id(new) {
                // Exact identity includes the storage policy. Equal bytes
                // cannot substitute for a requested change of location.
                if !matches!(stored, BinarySource::External { identifier } if identifier == id) {
                    return Ok(false);
                }
            } else if !sources_equal(provider, self.files, stored, source)? {
                return Ok(false);
            }
        }
        Ok(true)
    }
}
