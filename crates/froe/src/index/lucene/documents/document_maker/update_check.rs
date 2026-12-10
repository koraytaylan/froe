//! `makeDocument`'s answer without the document: whether
//! `FulltextIndexEditor.leave` would count a node into
//! `:status/indexedNodes`.

use super::{DocumentMaker, DocumentState, PATH_FIELD, includes_property_type, string_field};
use crate::content::node::{NodeState, PropertyState};
use crate::index::IndexResult;
use crate::index::lucene::documents::rules::AppliedRule;
use crate::index::lucene::writer::{InversionFailure, first_inversion_failure};

/// What `FulltextIndexEditor.addOrUpdate` does with a node's document.
#[derive(Debug)]
pub enum DocumentOutcome {
    /// `makeDocument` returns `null`: nothing is written or counted.
    None,
    /// The document is written and counted — or its inversion throws what
    /// fails the commit, which the rebuild raises.
    Indexed,
    /// Its inversion throws an `IllegalArgumentException`: Lucene keeps it
    /// deleted, the editor logs it and does not count it, and an
    /// `updateDocument`'s delete term is never applied.
    Deleted(InversionFailure),
}

impl DocumentMaker<'_> {
    /// `makeDocument(state, isUpdate, propertiesModified)` as
    /// `FulltextIndexEditor.addOrUpdate` calls it: [`Self::make`] with the
    /// update check of [`Self::yields_document`] between the fields and
    /// the node name.
    ///
    /// # Errors
    ///
    /// What [`Self::make`] raises.
    pub fn make_for_editor(
        &self,
        node: &NodeState<'_>,
        path: &str,
        rule: &AppliedRule<'_>,
        is_update: bool,
        properties_modified: &[PropertyState],
    ) -> IndexResult<Option<super::MadeDocument>> {
        let mut state = self.fields_before_the_update_check(node, path, rule)?;
        if !state.dirty {
            state.dirty = single_property_removed(rule, properties_modified)?;
        }
        if is_update && !state.dirty {
            return Ok(None);
        }
        Self::add_node_name_field(path, rule, &mut state);
        if !rule.indexes_all_nodes_of_matching_type && !state.dirty {
            return Ok(None);
        }
        self.index_node_name(path, rule, &mut state)?;
        if self.rules.evaluate_path_restrictions {
            self.index_ancestors(path, &mut state);
        }
        // What an analyzer threw rides in its fields, for the writer's
        // inversion to meet (as [`Self::make`]).
        Ok(Some(self.finalize(state)))
    }

    /// Whether `makeDocument(state, isUpdate, propertiesModified)` returns
    /// a document at all — what `FulltextIndexEditor.leave` counts into
    /// `:status/indexedNodes` — without building one.
    ///
    /// Oak's order is the specification: the property, aggregate, marker
    /// and function fields set `dirty`; a clean document is made dirty by
    /// `indexIfSinglePropertyRemoved` when one of `properties_modified` (the
    /// **before** states of the properties the commit changed or removed)
    /// has a definition that indexes it and a type either list admits; an
    /// update that is still clean returns `null` there; then the node name
    /// field and the empty-document check.
    ///
    /// The maker's binary policy decides nothing for that: Oak's binary
    /// branch marks the document dirty whatever the extraction returns.
    /// But `addOrUpdate` returns `false` as well when
    /// `IndexWriter.updateDocument` throws an `IllegalArgumentException`
    /// inverting the document (Lucene keeps it deleted), so a document
    /// whose inversion throws one is not counted either — which the text
    /// the policy extracts can decide.
    ///
    /// # Errors
    ///
    /// What [`Self::make`] raises before its node-name field.
    pub fn yields_document(
        &self,
        node: &NodeState<'_>,
        path: &str,
        rule: &AppliedRule<'_>,
        is_update: bool,
        properties_modified: &[PropertyState],
    ) -> IndexResult<bool> {
        Ok(matches!(
            self.document_outcome(node, path, rule, is_update, properties_modified)?,
            DocumentOutcome::Indexed
        ))
    }

    /// [`Self::yields_document`]'s answer, with the failure of a document
    /// Lucene keeps deleted.
    ///
    /// # Errors
    ///
    /// What [`Self::make`] raises before its node-name field.
    pub fn document_outcome(
        &self,
        node: &NodeState<'_>,
        path: &str,
        rule: &AppliedRule<'_>,
        is_update: bool,
        properties_modified: &[PropertyState],
    ) -> IndexResult<DocumentOutcome> {
        let mut state = self.fields_before_the_update_check(node, path, rule)?;
        let mut dirty = state.dirty;
        if !dirty {
            dirty = single_property_removed(rule, properties_modified)?;
        }
        if is_update && !dirty {
            return Ok(DocumentOutcome::None);
        }
        if !(dirty || rule.node_name_indexed || rule.indexes_all_nodes_of_matching_type) {
            return Ok(DocumentOutcome::None);
        }
        // The rest of the document, as `make` builds it, for the writer's
        // inversion to judge.
        Self::add_node_name_field(path, rule, &mut state);
        self.index_node_name(path, rule, &mut state)?;
        if self.rules.evaluate_path_restrictions {
            self.index_ancestors(path, &mut state);
        }
        let made = self.finalize(state);
        Ok(match first_inversion_failure(&made.document) {
            Some(failure) if failure.is_illegal_argument() => DocumentOutcome::Deleted(failure),
            _ => DocumentOutcome::Indexed,
        })
    }

    /// Everything `makeDocument` adds before `indexIfSinglePropertyRemoved`
    /// and the update check.
    pub(super) fn fields_before_the_update_check(
        &self,
        node: &NodeState<'_>,
        path: &str,
        rule: &AppliedRule<'_>,
    ) -> IndexResult<DocumentState> {
        let mut state = DocumentState::new(path);
        state.add(string_field(PATH_FIELD, path, true));
        self.index_properties(node, path, rule, &mut state)?;
        self.index_aggregates(node, rule, &mut state)?;
        Self::index_null_markers(node, rule, &mut state)?;
        self.index_function_restrictions(node, path, rule, &mut state)?;
        Self::index_not_null_markers(node, rule, &mut state)?;
        Ok(state)
    }
}

/// `indexIfSinglePropertyRemoved`: whether a changed or removed property's
/// before state has a definition with `index` whose own type list, or the
/// rule's, admits its type.
fn single_property_removed(
    rule: &AppliedRule<'_>,
    properties_modified: &[PropertyState],
) -> IndexResult<bool> {
    for property in properties_modified {
        if let Some(definition) = rule.config_of(&property.name)?
            && definition.index
            && (includes_property_type(&definition.included_property_types, property)
                || includes_property_type(&rule.include_property_types, property))
        {
            return Ok(true);
        }
    }
    Ok(false)
}
