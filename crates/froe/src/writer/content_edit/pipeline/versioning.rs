//! The batch's versioning (`write-versioning.md` §4, §5): `VersionHook`
//! inside each commit, the explicit version operations as the commits
//! their calls make, and automatic versioning around the content commits
//! — check-outs before, check-ins (deepest first) after, each an Oak
//! commit of its own inside the batch's single head move.

use std::ops::Range;

use crate::error::Result;
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::model::{ContentPath, Operation, TypedProperty};
use crate::writer::content_edit::node_types::NodeTypeRegistry;
use crate::writer::content_edit::problem::EditResult;
use crate::writer::content_edit::session::values::GeneratedValue;
use crate::writer::content_edit::snapshot::node_at;
use crate::writer::content_edit::system::content_root;
use crate::writer::content_edit::tree::{ContentChange, EditTree, WrittenContent, set_property};
use crate::writer::content_edit::version::editor::{self, Commit};
use crate::writer::content_edit::version::operations::{self, Step};
use crate::writer::content_edit::version::storage::VersionWrites;
use crate::writer::content_edit::version::view::{is_versionable_state, property_of};
use crate::writer::content_edit::version::{
    BASE_VERSION, CheckedIn, CheckedInPolicy, IS_CHECKED_OUT, auto, boolean, single_text,
};
use crate::writer::record_writer::{RecordWriter, SegmentSink};

use super::{Batch, CommitKind, SegmentCommit, net_changes, write_tree};

impl Batch<'_> {
    /// The policy a commit's checked-in failures follow now.
    pub(super) fn checked_in_policy(&self) -> CheckedInPolicy {
        let versioning = self.versioning.borrow();
        if versioning.collecting {
            CheckedInPolicy::Collect(versioning.collected.clone())
        } else {
            CheckedInPolicy::Refuse
        }
    }

    /// Keeps the checked-in nodes a commit recorded.
    pub(super) fn record_checked_in(&self, recorded: Vec<CheckedIn>) {
        let mut versioning = self.versioning.borrow_mut();
        for checked_in in recorded {
            if !versioning.collected.contains(&checked_in) {
                versioning.collected.push(checked_in);
            }
        }
    }

    /// The `jcr:copiedFrom` of a `copy` segment over `base`: the source's
    /// `jcr:baseVersion` when the source is versionable (§4.6).
    pub(super) fn copied_from(
        &self,
        base: RecordIdentifier,
        segment: &Range<usize>,
    ) -> EditResult<Option<String>> {
        let Some(Operation::Copy { from, .. }) = self.operations.get(segment.start) else {
            return Ok(None);
        };
        let root = content_root(self.provider, base)?;
        let Some(source) = node_at(root, from)? else {
            return Ok(None);
        };
        if !is_versionable_state(&NodeTypeRegistry::new(&root)?, &source)? {
            return Ok(None);
        }
        Ok(source
            .property(BASE_VERSION)?
            .map(crate::writer::content_edit::snapshot::typed_property)
            .and_then(|property| single_text(&property)))
    }

    /// `VersionHook` over a commit that wrote `changes` from `base` to the
    /// content root `root` of `head`: what it wrote, if anything.
    #[expect(
        clippy::too_many_arguments,
        reason = "the hook reads the commit's two states and its kind"
    )]
    pub(super) fn version_hook<Sink: SegmentSink>(
        &self,
        base: RecordIdentifier,
        head: RecordIdentifier,
        root: RecordIdentifier,
        changes: &[ContentChange],
        kind: &CommitKind,
        generated: &mut Vec<GeneratedValue>,
        new_writer: &mut dyn FnMut() -> Result<RecordWriter<Sink>>,
    ) -> EditResult<Option<WrittenContent>> {
        let copied_from = match kind {
            CommitKind::Session { copied_from } => copied_from.as_deref(),
            CommitKind::VersionCall => None,
            CommitKind::Registration | CommitKind::History => return Ok(None),
        };
        let provider = self.provider;
        let commit = Commit {
            provider,
            before: content_root(provider, base)?,
            after: crate::content::node::NodeState::new(provider, root),
            changes,
            copied_from,
        };
        let mut values = self.session.clone();
        let mut policy = self.checked_in_policy();
        let tree = {
            let mut versioning = self.versioning.borrow_mut();
            let mut writes = VersionWrites::new(
                provider,
                head,
                root,
                &mut values,
                &self.clock,
                &mut versioning.events,
            )?;
            editor::run(&mut writes, &commit, &mut policy)?;
            writes.tree
        };
        self.record_checked_in(policy.take());
        generated.extend(values.take_log());
        Ok(write_tree(&tree, new_writer)?)
    }

    /// The commits the explicit version operation at `index` makes over
    /// `base` (§5.7), each over the one before.
    pub(super) fn commit_version_operation<Sink: SegmentSink>(
        &self,
        base: RecordIdentifier,
        index: usize,
        new_writer: &mut dyn FnMut() -> Result<RecordWriter<Sink>>,
    ) -> EditResult<Vec<SegmentCommit>> {
        let Some(Operation::Version { path, action }) = self.operations.get(index) else {
            return Ok(Vec::new());
        };
        let mut head = base;
        let mut commits = Vec::new();
        for call in operations::calls(action) {
            let root = content_root(self.provider, head)?;
            let Some(step) = operations::step(root, path, &call)? else {
                continue;
            };
            let commit = match &step {
                Step::Versionable {
                    path,
                    property,
                    value,
                } => self.commit_versionable_write(head, path, property, value, new_writer)?,
                Step::Label { .. } | Step::RemoveVersion { .. } => {
                    self.commit_history_step(head, &step, new_writer)?
                }
            };
            if let Some(commit) = commit {
                head = commit.head;
                commits.push(commit);
            }
        }
        Ok(commits)
    }

    /// A version manager call's commit: `property` of the versionable at
    /// `path` set to `value` over `base`, then the hooks.
    fn commit_versionable_write<Sink: SegmentSink>(
        &self,
        base: RecordIdentifier,
        path: &ContentPath,
        property: &str,
        value: &TypedProperty,
        new_writer: &mut dyn FnMut() -> Result<RecordWriter<Sink>>,
    ) -> EditResult<Option<SegmentCommit>> {
        let provider = self.provider;
        let mut tree = EditTree::new(provider, base)?;
        let segments: Vec<&str> = path.segments().collect();
        if let Some(node) = tree.node_at_segments(&segments, false)? {
            set_property(provider, node, property, Some(value.clone()))?;
        }
        let Some(written) = write_tree(&tree, new_writer)? else {
            return Ok(None);
        };
        drop(tree);
        self.complete_commit(
            base,
            written,
            Vec::new(),
            &CommitKind::VersionCall,
            new_writer,
        )
        .map(Some)
    }

    /// A version history call's commit over `base`: the label or version
    /// removal, as `VersionStorageEditor` completes it, then the indexes.
    fn commit_history_step<Sink: SegmentSink>(
        &self,
        base: RecordIdentifier,
        step: &Step,
        new_writer: &mut dyn FnMut() -> Result<RecordWriter<Sink>>,
    ) -> EditResult<Option<SegmentCommit>> {
        let provider = self.provider;
        let root = content_root(provider, base)?.record_identifier();
        let mut values = self.session.clone();
        let tree = {
            let mut versioning = self.versioning.borrow_mut();
            let mut writes = VersionWrites::new(
                provider,
                base,
                root,
                &mut values,
                &self.clock,
                &mut versioning.events,
            )?;
            writes.history_step(step)?;
            writes.tree
        };
        let Some(written) = write_tree(&tree, new_writer)? else {
            return Ok(None);
        };
        drop(tree);
        self.complete_commit(
            base,
            written,
            values.take_log(),
            &CommitKind::History,
            new_writer,
        )
        .map(Some)
    }

    /// The content segments over `base`, each one Oak commit; returns the
    /// last head.
    fn run_segments<Sink: SegmentSink>(
        &self,
        base: RecordIdentifier,
        segments: &[Range<usize>],
        commits: &mut Vec<SegmentCommit>,
        new_writer: &mut dyn FnMut() -> Result<RecordWriter<Sink>>,
    ) -> EditResult<RecordIdentifier> {
        let mut head = base;
        for segment in segments {
            if let Some(commit) = self.commit_segment(head, segment.clone(), new_writer)? {
                head = commit.head;
                commits.push(commit);
            }
        }
        Ok(head)
    }

    /// The content segments over `s0`, versioned when `auto_version`
    /// (§5.2–§5.5): a trial run decides **W**; when a member is checked in
    /// the content is run again after checking it out; then each member
    /// still versionable is checked in, deepest first. Returns the last
    /// head.
    pub(super) fn commit_content<Sink: SegmentSink>(
        &self,
        s0: RecordIdentifier,
        segments: &[Range<usize>],
        auto_version: bool,
        commits: &mut Vec<SegmentCommit>,
        new_writer: &mut dyn FnMut() -> Result<RecordWriter<Sink>>,
    ) -> EditResult<RecordIdentifier> {
        if segments.is_empty() || !auto_version {
            return self.run_segments(s0, segments, commits, new_writer);
        }
        let clock_mark = self.clock.mark();
        let events_mark = self.versioning.borrow().events.len();
        let users_mark = self.users.borrow().len();
        self.versioning.borrow_mut().collecting = true;
        let mut trial = Vec::new();
        let trial_head = self.run_segments(s0, segments, &mut trial, new_writer);
        let recorded = {
            let mut versioning = self.versioning.borrow_mut();
            versioning.collecting = false;
            std::mem::take(&mut versioning.collected)
        };
        let s1 = trial_head?;
        let provider = self.provider;
        let lists: Vec<&[ContentChange]> = trial
            .iter()
            .map(|commit| commit.changes.as_slice())
            .collect();
        let changes = net_changes(provider, s0, s1, &lists)?;
        let before = content_root(provider, s0)?;
        let members = auto::union(
            auto::changed_versionables(provider, before, content_root(provider, s1)?, &changes)?,
            auto::checked_in_members(before, &recorded)?,
        );
        let mut head = if members.iter().all(|member| member.checked_out) {
            commits.extend(trial);
            s1
        } else {
            self.clock.reset(clock_mark);
            self.versioning.borrow_mut().events.truncate(events_mark);
            self.users.borrow_mut().truncate(users_mark);
            let mut head = s0;
            for member in members.iter().filter(|member| !member.checked_out) {
                if let Some(commit) = self.commit_versionable_write(
                    head,
                    &member.path_before,
                    IS_CHECKED_OUT,
                    &boolean(true),
                    new_writer,
                )? {
                    head = commit.head;
                    commits.push(commit);
                }
            }
            self.run_segments(head, segments, commits, new_writer)?
        };
        for (member, path) in auto::check_in_order(content_root(provider, head)?, &members)? {
            let flags: &[bool] = if member.checked_out {
                &[false, true]
            } else {
                &[false]
            };
            for &flag in flags {
                if self.checked_out_at(head, &path)? == Some(flag) {
                    continue;
                }
                if let Some(commit) = self.commit_versionable_write(
                    head,
                    &path,
                    IS_CHECKED_OUT,
                    &boolean(flag),
                    new_writer,
                )? {
                    head = commit.head;
                    commits.push(commit);
                }
            }
        }
        Ok(head)
    }

    /// The `jcr:isCheckedOut` of the node at `path` under `head`.
    fn checked_out_at(
        &self,
        head: RecordIdentifier,
        path: &ContentPath,
    ) -> EditResult<Option<bool>> {
        let root = content_root(self.provider, head)?;
        let Some(node) = node_at(root, path)? else {
            return Ok(None);
        };
        let view = crate::writer::content_edit::tree::NodeView::Stored(node);
        Ok(property_of(self.provider, &view, IS_CHECKED_OUT)?
            .map(|flag| crate::writer::content_edit::version::view::boolean_value(&flag)))
    }
}
