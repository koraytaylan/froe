//! One batch, end to end, against any segment source: resolve, write the
//! content, run the hooks over what was written, maintain the synchronous
//! indexes, write their storage. Nothing is published here.
//!
//! A batch is cut at its save boundaries (`write-session-semantics.md`
//! §0): each segment — the transient operations between two boundaries, or
//! a `copy`, which commits on its own — is resolved over the head the
//! previous segment committed, written, checked by the hooks and indexed
//! exactly as an Oak commit would be, and its result is the next segment's
//! base. A segment Oak's commit would fail refuses the whole batch. The
//! last segment's head is the one the caller publishes, so the batch is
//! still one head move.
//!
//! The same sequence serves the lockless dry run — written into memory
//! over a read-only store ([`StagedSegments`]) — and the apply under the
//! lock, written into the store's fresh archives. Each writer is finished
//! before the next stage reads what it wrote, because a record can only be
//! read, or referenced by a later segment, once its segment is in the
//! store.

mod versioning;

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::sync::{Arc, RwLock};

use crate::content::node::NodeState;
use crate::content::provider::SegmentProvider;
use crate::content::template::{Template, read_template};
use crate::content::value::read_string;
use crate::error::Result;
use crate::segment::identifier::SegmentIdentifier;
use crate::segment::parsed_segment::ParsedSegment;
use crate::segment::record::RecordIdentifier;
use crate::segment::view::{SegmentBytes, SegmentView};
use crate::writer::content_edit::access_control::permission_store::{
    PermissionChange, permission_hook,
};
use crate::writer::content_edit::hooks::Hooks;
use crate::writer::content_edit::index_maintenance::{IndexReport, maintain};
use crate::writer::content_edit::model::{ContentPath, Operation, save_segments};
use crate::writer::content_edit::problem::EditResult;
use crate::writer::content_edit::session::values::{GeneratedValue, SessionValues};
use crate::writer::content_edit::system::{commit, content_root, registration};
use crate::writer::content_edit::tree::{
    ChangeScope, CommitWrites, ContentChange, DataStore, EditTree, WrittenBinary, WrittenContent,
    commit_writes,
};
use crate::writer::content_edit::users::UserEvent;
use crate::writer::content_edit::version::{CheckedIn, VersionClock, VersionEvent};
use crate::writer::record_writer::{RecordWriter, SegmentSink};
use crate::writer::segment_builder::BuiltSegment;

/// What a batch produced, before publication.
#[derive(Clone, Debug)]
pub struct StagedBatch {
    /// The head the batch was resolved against.
    pub head_before: RecordIdentifier,
    /// The super-root to publish; `None` when the batch changes nothing.
    pub head_after: Option<RecordIdentifier>,
    /// Every content change from `head_before` to `head_after`, in path
    /// order: across save boundaries, each path once, with its record
    /// before the batch and after it.
    pub changes: Vec<ContentChange>,
    /// The synchronous index deltas and the definitions left to lanes.
    pub index: IndexReport,
    /// The binaries written from files or inline content.
    pub binaries: Vec<WrittenBinary>,
    /// Every value the session or a commit generated — identifiers, times,
    /// the user id, counter values — in the order they were drawn.
    pub generated: Vec<GeneratedValue>,
    /// What versioning did — histories created and removed, check-outs,
    /// check-ins with their version names, restores, labels — in commit
    /// order (`write-versioning.md` §5.6).
    pub versioning: Vec<VersionEvent>,
    /// What `PermissionHook` wrote and removed in the permission store, in
    /// commit order (`write-access-control.md` §3).
    pub permissions: Vec<PermissionChange>,
    /// What the user-management calls reported — creations, removals, the
    /// members and impersonators Oak returned as failed — in operation
    /// order (`write-user-management.md` §9).
    pub users: Vec<UserEvent>,
}

/// Where a batch's new binary content goes (`write-registration-and-blobs.md`
/// §6.2, §6.5).
#[derive(Clone, Copy, Debug)]
pub(crate) enum NewBinaries<'data_store> {
    /// Into segments: the store shows no external blob store.
    Segments,
    /// Nowhere: the store uses an external blob store and none is named,
    /// so new binary content is refused (**R-external-blob-store**).
    Refused,
    /// From 16 512 bytes on, into this `FileDataStore`.
    DataStore(&'data_store DataStore),
}

/// Resolves, writes and checks `operations` over `head`, segment by
/// segment, with the session's user and clock from `session`. With
/// `auto_version`, every versionable node whose versioned state the
/// content operations change gets a new version (`write-versioning.md`
/// §5). `new_writer` opens a writer whose records `provider` can read once
/// it is finished.
pub(crate) fn stage<Sink: SegmentSink>(
    provider: &dyn SegmentProvider,
    head: RecordIdentifier,
    operations: &[Operation],
    new_binaries: NewBinaries<'_>,
    session: &SessionValues,
    auto_version: bool,
    new_writer: &mut dyn FnMut() -> Result<RecordWriter<Sink>>,
) -> EditResult<StagedBatch> {
    let (start, offset) = session.instant();
    let batch = Batch {
        provider,
        head,
        operations,
        new_binaries,
        session,
        clock: VersionClock::new(start, offset),
        versioning: RefCell::new(Versioning::default()),
        users: RefCell::new(Vec::new()),
    };
    let mut base = head;
    let mut commits = Vec::new();
    let mut segments = save_segments(operations).into_iter().peekable();
    while let Some(segment) = segments.peek() {
        let first = &operations[segment.start];
        let only_tests = operations[segment.clone()].iter().all(Operation::is_test);
        let produced = if first.is_registration() {
            batch
                .commit_registration(base, segment.start, new_writer)
                .map_err(|error| error.at_operation(segment.start))?
        } else if first.is_version_operation() {
            batch
                .commit_version_operation(base, segment.start, new_writer)
                .map_err(|error| error.at_operation(segment.start))?
        } else if only_tests {
            batch
                .commit_segment(base, segment.clone(), new_writer)?
                .into_iter()
                .collect()
        } else {
            break;
        };
        if let Some(last) = produced.last() {
            base = last.head;
        }
        commits.extend(produced);
        segments.next();
    }
    // The rest, cut at each explicit version operation: the content
    // between two of them is one phase of automatic versioning
    // (`write-versioning.md` §5.4), whose *S₀* is the state the operation
    // before it left; the operation commits on its own after the phase's
    // check-ins.
    let mut phase: Vec<Range<usize>> = Vec::new();
    for segment in segments {
        if operations[segment.start].is_version_operation() {
            base = batch.commit_content(base, &phase, auto_version, &mut commits, new_writer)?;
            phase.clear();
            let produced = batch
                .commit_version_operation(base, segment.start, new_writer)
                .map_err(|error| error.at_operation(segment.start))?;
            if let Some(last) = produced.last() {
                base = last.head;
            }
            commits.extend(produced);
        } else {
            phase.push(segment);
        }
    }
    base = batch.commit_content(base, &phase, auto_version, &mut commits, new_writer)?;
    let staged = batch.combine(base, commits)?;
    session.check_pins()?;
    Ok(staged)
}

/// The batch being staged.
struct Batch<'batch> {
    provider: &'batch dyn SegmentProvider,
    head: RecordIdentifier,
    operations: &'batch [Operation],
    new_binaries: NewBinaries<'batch>,
    session: &'batch SessionValues,
    /// The clock of every `jcr:created` the version code writes.
    clock: VersionClock,
    /// Automatic versioning's state across the batch's commits.
    versioning: RefCell<Versioning>,
    /// What the user-management calls reported, in operation order.
    users: RefCell<Vec<UserEvent>>,
}

/// What the version code carries from one commit to the next.
#[derive(Debug, Default)]
struct Versioning {
    /// Whether checked-in nodes are recorded rather than refused: the
    /// trial run of automatic versioning (§5.2).
    collecting: bool,
    /// The checked-in nodes recorded so far.
    collected: Vec<CheckedIn>,
    /// What versioning did so far.
    events: Vec<VersionEvent>,
}

/// What kind of Oak commit a commit stands for, which decides the hooks
/// that judge it.
#[derive(Clone, Debug)]
enum CommitKind {
    /// A session save or a workspace copy, with the copy's
    /// `jcr:copiedFrom` (`write-versioning.md` §4.6).
    Session { copied_from: Option<String> },
    /// A registry call's own write.
    Registration,
    /// A version manager call's write on a versionable node, which
    /// `VersionEditor` completes.
    VersionCall,
    /// A version history call's write in version storage, already
    /// completed as `VersionStorageEditor` completes it.
    History,
}

/// What one segment's commit wrote.
struct SegmentCommit {
    head: RecordIdentifier,
    changes: Vec<ContentChange>,
    index: IndexReport,
    binaries: Vec<WrittenBinary>,
    generated: Vec<GeneratedValue>,
    permissions: Vec<PermissionChange>,
}

impl Batch<'_> {
    /// The `FileDataStore` the batch writes new binaries to and reads
    /// existing external ones from, when one is named.
    fn data_store(&self) -> Option<&DataStore> {
        match self.new_binaries {
            NewBinaries::DataStore(data_store) => Some(data_store),
            NewBinaries::Segments | NewBinaries::Refused => None,
        }
    }

    /// One Oak commit: the `segment`'s operations over `base`, written,
    /// checked by the hooks, completed by the editors' own writes, with the
    /// synchronous indexes maintained. `None` when the segment changes
    /// nothing.
    fn commit_segment<Sink: SegmentSink>(
        &self,
        base: RecordIdentifier,
        segment: Range<usize>,
        new_writer: &mut dyn FnMut() -> Result<RecordWriter<Sink>>,
    ) -> EditResult<Option<SegmentCommit>> {
        let provider = self.provider;
        let mut tree = EditTree::new(provider, base)?;
        tree.set_batch_head(self.head);
        tree.set_session_values(self.session.clone().with_data_store(self.data_store()));
        if matches!(self.new_binaries, NewBinaries::Refused) {
            tree.refuse_new_binaries();
        }
        tree.set_checked_in_policy(self.checked_in_policy());
        let copied_from = self.copied_from(base, &segment)?;
        for index in segment {
            tree.apply(index, &self.operations[index])?;
        }
        self.record_checked_in(tree.take_checked_in());
        self.users.borrow_mut().extend(tree.take_user_events());
        let generated = tree.take_generated();
        let data_store = self.data_store();
        let mut writer = new_writer()?;
        let written = tree.write_with_data_store(&mut writer, data_store)?;
        writer.finish()?;
        let Some(written) = written else {
            return Ok(None);
        };
        drop(tree);
        self.complete_commit(
            base,
            written,
            generated,
            &CommitKind::Session { copied_from },
            new_writer,
        )
        .map(Some)
    }

    /// The commits of the registration operation at `index` over `base`
    /// (`write-registration-and-blobs.md` §5), each over the one before.
    fn commit_registration<Sink: SegmentSink>(
        &self,
        base: RecordIdentifier,
        index: usize,
        new_writer: &mut dyn FnMut() -> Result<RecordWriter<Sink>>,
    ) -> EditResult<Vec<SegmentCommit>> {
        let mut commits = Vec::new();
        let mut head = base;
        for step in registration::steps(&self.operations[index])? {
            match self.commit_step(head, &step, new_writer) {
                Ok(Some(commit)) => {
                    head = commit.head;
                    commits.push(commit);
                }
                Ok(None) => {}
                Err(error) if step.ignores(&error) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(commits)
    }
    /// One registration commit: `step`'s API writes over `base`, completed
    /// as any commit is.
    fn commit_step<Sink: SegmentSink>(
        &self,
        base: RecordIdentifier,
        step: &registration::Step,
        new_writer: &mut dyn FnMut() -> Result<RecordWriter<Sink>>,
    ) -> EditResult<Option<SegmentCommit>> {
        let tree = registration::write_step(self.provider, base, step)?;
        let Some(written) = write_tree(&tree, new_writer)? else {
            return Ok(None);
        };
        drop(tree);
        self.complete_commit(
            base,
            written,
            Vec::new(),
            &CommitKind::Registration,
            new_writer,
        )
        .map(Some)
    }

    /// Completes a written commit as Oak's hooks do (`write-session-semantics.md`
    /// §0, `write-registration-and-blobs.md` §3.3–§4.4, `write-versioning.md`
    /// §4, §6): the registry compiled when a type changed, `VersionHook`,
    /// the validators — with the repository scan a non-trivial type change
    /// triggers — over the written changes, the editors' writes (default
    /// types, counters, `rep:nsdata`), the synchronous indexes,
    /// `VersionablePathHook` and `JcrAllCommitHook`.
    fn complete_commit<Sink: SegmentSink>(
        &self,
        base: RecordIdentifier,
        written: WrittenContent,
        mut generated: Vec<GeneratedValue>,
        kind: &CommitKind,
        new_writer: &mut dyn FnMut() -> Result<RecordWriter<Sink>>,
    ) -> EditResult<SegmentCommit> {
        let provider = self.provider;
        let before = content_root(provider, base)?;
        let after = NodeState::new(provider, written.root);
        let mut lists = vec![written.changes.clone()];
        let (mut head, mut root) = (written.head, written.root);

        let types = commit::TypeChanges::between(&before, &after)?;
        let mut orders = None;
        if types.any() {
            let (tree, compiled_orders) = commit::compile_types(provider, head, root)?;
            orders = Some(compiled_orders);
            if let Some(compiled) = write_tree(&tree, new_writer)? {
                (head, root) = (compiled.head, compiled.root);
                lists.push(compiled.changes);
            }
        }
        let registry_root = root;
        let mut hook_writes = None;
        if let Some(hooked) = self.version_hook(
            base,
            head,
            root,
            &written.changes,
            kind,
            &mut generated,
            new_writer,
        )? {
            (head, root) = (hooked.head, hooked.root);
            hook_writes = Some(hooked.changes.clone());
            lists.push(hooked.changes);
        }
        let hooks = |root, scan| {
            Hooks::new(provider, registry_root, root, scan)
                .map(|hooks| hooks.with_data_store(self.data_store()))
                .map(|hooks| hooks.with_definition_orders(orders.as_ref()))
        };
        let mut defaults = match kind {
            // A history call's write is version storage's own, completed
            // as `VersionStorageEditor` completes it.
            CommitKind::History => {
                hooks(written.root, false)?.check_hook_writes(&written.changes)?
            }
            // The validators see `VersionHook`'s references in a new
            // versionable node (`write-versioning.md` §4): read at its head.
            _ if hook_writes.is_some() => {
                let read = net_changes(provider, base, head, &[&written.changes])?;
                hooks(root, false)?.check(&read)?
            }
            _ => hooks(written.root, matches!(kind, CommitKind::Registration))?
                .check(&written.changes)?,
        };
        if let Some(hook_writes) = &hook_writes {
            for (path, default) in hooks(root, false)?.check_hook_writes(hook_writes)? {
                defaults.entry(path).or_insert(default);
            }
        }
        // The security validators run after `IndexUpdate` and
        // `VersionablePathHook` (`write-content-edits.md` §1.6, #8): their
        // verdict over the content is taken here and raised after the index
        // pass, so a synchronous index's refusal comes first, as in Oak.
        let security = security_validators(before, after);
        let rebuild_namespace_data = commit::namespace_editor(&before, &after)?;
        if let Some(modified) = types.scanned_types(&before, &after)? {
            let scanned = orders.take().unwrap_or_default();
            commit::scan_repository(after, registry_root, scanned, &modified, &mut defaults)?;
        }

        let mut values = self.session.clone();
        let mut writer = new_writer()?;
        let rewritten = commit_writes(
            provider,
            head,
            root,
            &CommitWrites {
                defaults: &defaults,
                changes: &written.changes,
            },
            &mut values,
            &mut writer,
        )?;
        writer.finish()?;
        generated.extend(values.take_log());
        if let Some(rewritten) = rewritten {
            (head, root) = (rewritten.head, rewritten.root);
            lists.push(rewritten.changes);
        }
        if rebuild_namespace_data {
            let tree = commit::rebuild_namespace_data(provider, head, root)?;
            if let Some(rebuilt) = write_tree(&tree, new_writer)? {
                (head, root) = (rebuilt.head, rebuilt.root);
                lists.push(rebuilt.changes);
            }
        }
        let list_slices: Vec<&[ContentChange]> = lists.iter().map(Vec::as_slice).collect();
        let changes = if lists.len() == 1 {
            written.changes
        } else {
            net_changes(provider, base, head, &list_slices)?
        };
        self.finish_commit(
            base,
            (head, root),
            changes,
            security,
            generated,
            written.binaries,
            kind,
            new_writer,
        )
    }

    /// The end of [`Self::complete_commit`]: the synchronous indexes over
    /// `changes`, then the writes no index sees — `VersionablePathHook`'s,
    /// the security validators' verdict `security` (the privileges the
    /// commit added), `PermissionHook`'s (`write-access-control.md` §3) and
    /// `JcrAllCommitHook`'s.
    #[expect(
        clippy::too_many_arguments,
        reason = "the commit's state is handed over as the hooks leave it"
    )]
    fn finish_commit<Sink: SegmentSink>(
        &self,
        base: RecordIdentifier,
        (mut head, mut root): (RecordIdentifier, RecordIdentifier),
        mut changes: Vec<ContentChange>,
        security: EditResult<Vec<String>>,
        mut generated: Vec<GeneratedValue>,
        binaries: Vec<WrittenBinary>,
        kind: &CommitKind,
        new_writer: &mut dyn FnMut() -> Result<RecordWriter<Sink>>,
    ) -> EditResult<SegmentCommit> {
        let provider = self.provider;
        // The index pass reads binaries as the content pass wrote them: a
        // new or existing data-store record through the batch's store.
        let mut index_values = self.session.clone().with_data_store(self.data_store());
        let analyzer_resources =
            crate::index::lucene::documents::custom_analyzers::with_data_store(self.data_store());
        let maintained = maintain(
            provider,
            base,
            root,
            &changes,
            &mut index_values,
            new_writer,
        );
        drop(analyzer_resources);
        let (index_tree, index) = maintained?;
        generated.extend(index_values.take_log());
        if let Some(indexed) = write_tree(&index_tree, new_writer)? {
            (head, root) = (indexed.head, indexed.root);
            // The index pass rewrites a definition the batch added or
            // changed (`reindex`, `reindexCount`): its change carries the
            // record the head now holds, not the content pass's.
            changes = net_changes(provider, base, head, &[&changes])?;
        }
        if !matches!(kind, CommitKind::Registration) {
            let mut values = self.session.clone();
            let tree = {
                let mut versioning = self.versioning.borrow_mut();
                crate::writer::content_edit::version::storage::versionable_paths(
                    provider,
                    head,
                    root,
                    &changes,
                    &mut values,
                    &self.clock,
                    &mut versioning.events,
                )?
            };
            generated.extend(values.take_log());
            if let Some(tree) = tree
                && let Some(recorded) = write_tree(&tree, new_writer)?
            {
                (head, root) = (recorded.head, recorded.root);
                changes = net_changes(provider, base, head, &[&changes, &recorded.changes])?;
            }
        }
        let added_privileges = security?;
        let mut permissions = Vec::new();
        if let Some((tree, written)) = permission_hook(
            provider,
            head,
            content_root(provider, base)?.record_identifier(),
            root,
        )? {
            permissions = written;
            if let Some(hooked) = write_tree(&tree, new_writer)? {
                (head, root) = (hooked.head, hooked.root);
                changes = net_changes(provider, base, head, &[&changes, &hooked.changes])?;
            }
        }
        if !added_privileges.is_empty() {
            let tree = commit::update_jcr_all(provider, head, root, &added_privileges)?;
            if let Some(updated) = write_tree(&tree, new_writer)? {
                head = updated.head;
                changes = net_changes(provider, base, head, &[&changes, &updated.changes])?;
            }
        }
        Ok(SegmentCommit {
            head,
            changes,
            index,
            binaries,
            generated,
            permissions,
        })
    }

    /// The batch's result from its segments' commits, `head_after` the
    /// last one's head.
    fn combine(
        &self,
        head_after: RecordIdentifier,
        commits: Vec<SegmentCommit>,
    ) -> EditResult<StagedBatch> {
        let mut staged = StagedBatch {
            head_before: self.head,
            head_after: None,
            changes: Vec::new(),
            index: IndexReport::default(),
            binaries: Vec::new(),
            generated: Vec::new(),
            versioning: std::mem::take(&mut self.versioning.borrow_mut().events),
            permissions: Vec::new(),
            users: std::mem::take(&mut self.users.borrow_mut()),
        };
        if commits.is_empty() {
            return Ok(staged);
        }
        staged.head_after = Some(head_after);
        staged.changes = if commits.len() == 1 {
            commits[0].changes.clone()
        } else {
            let lists: Vec<&[ContentChange]> = commits
                .iter()
                .map(|commit| commit.changes.as_slice())
                .collect();
            net_changes(self.provider, self.head, head_after, &lists)?
        };
        for commit in commits {
            absorb_index_report(&mut staged.index, commit.index);
            staged.binaries.extend(commit.binaries);
            staged.generated.extend(commit.generated);
            staged.permissions.extend(commit.permissions);
        }
        Ok(staged)
    }
}

/// The security validators over a commit's content, in the order froe runs
/// them: `AccessControlValidator`, `UserValidator` and `PrivilegeValidator`;
/// the privileges the commit added.
fn security_validators(before: NodeState<'_>, after: NodeState<'_>) -> EditResult<Vec<String>> {
    crate::writer::content_edit::access_control::validator::validate(before, after)?;
    crate::writer::content_edit::users::validators::validate(before, after)?;
    commit::validate_privileges(&before, &after)
}

/// The changes several successive commits make, as one change list from
/// `head_before` to `head_after`: every path any commit changed, a subtree
/// change subsuming the changes below it, each with the record the path
/// held before the first commit and holds after the last, in path order.
/// A path that ends where it began is dropped.
pub(crate) fn net_changes(
    provider: &dyn SegmentProvider,
    head_before: RecordIdentifier,
    head_after: RecordIdentifier,
    lists: &[&[ContentChange]],
) -> Result<Vec<ContentChange>> {
    let mut scopes: BTreeMap<String, (ContentPath, ChangeScope)> = BTreeMap::new();
    for change in lists.iter().flat_map(|list| list.iter()) {
        scopes
            .entry(change.path.as_str().to_owned())
            .and_modify(|(_, scope)| {
                if change.scope == ChangeScope::Subtree {
                    *scope = ChangeScope::Subtree;
                }
            })
            .or_insert_with(|| (change.path.clone(), change.scope));
    }
    let subtrees: Vec<ContentPath> = scopes
        .values()
        .filter(|(_, scope)| *scope == ChangeScope::Subtree)
        .map(|(path, _)| path.clone())
        .collect();
    let root_before = content_root(provider, head_before)?;
    let root_after = content_root(provider, head_after)?;
    let mut changes = Vec::new();
    for (path, scope) in scopes.into_values() {
        if subtrees
            .iter()
            .any(|subtree| *subtree != path && path.is_same_or_descendant_of(subtree))
        {
            continue;
        }
        let before = crate::writer::content_edit::snapshot::node_at(root_before, &path)?
            .map(|node| node.record_identifier());
        let after = crate::writer::content_edit::snapshot::node_at(root_after, &path)?
            .map(|node| node.record_identifier());
        if before != after {
            changes.push(ContentChange {
                path,
                before,
                after,
                scope,
            });
        }
    }
    Ok(changes)
}

/// Writes `tree` with a writer of its own, finished before the result
/// is read; `None` when the tree changes nothing.
fn write_tree<Sink: SegmentSink>(
    tree: &EditTree<'_>,
    new_writer: &mut dyn FnMut() -> Result<RecordWriter<Sink>>,
) -> Result<Option<WrittenContent>> {
    let mut writer = new_writer()?;
    let written = tree.write(&mut writer)?;
    writer.finish()?;
    Ok(written)
}

/// Folds a later commit's index report into the batch's: each
/// definition's entries in commit order, the lane and skip lists merged.
fn absorb_index_report(batch: &mut IndexReport, later: IndexReport) {
    for delta in later.maintained {
        match batch
            .maintained
            .iter_mut()
            .find(|existing| existing.path == delta.path)
        {
            Some(existing) => {
                existing.removed.extend(delta.removed);
                existing.added.extend(delta.added);
            }
            None => batch.maintained.push(delta),
        }
    }
    batch.on_lane.extend(later.on_lane);
    batch.on_lane.sort();
    batch.on_lane.dedup();
    batch.skipped.extend(later.skipped);
    batch.skipped.sort();
    batch.skipped.dedup();
    batch.rebuilt.extend(later.rebuilt);
    batch.actions.extend(later.actions);
}

type StagedSegment = (Arc<ParsedSegment>, Arc<Vec<u8>>);

/// Segments written in memory over a read-only store: the dry run's
/// target, read back through the same provider interface as the store.
///
/// Bulk segments — binary content, up to 256 KiB each — are counted and
/// dropped rather than kept: no stage after the content write reads binary
/// bytes (a binary contributes no index key, and its length lives in the
/// data segment's value record), so the dry run's memory is bounded by the
/// node records it writes, not by the size of the binaries in the batch.
pub(crate) struct StagedSegments<'base> {
    base: &'base dyn SegmentProvider,
    written: RwLock<HashMap<SegmentIdentifier, StagedSegment>>,
    discarded: RwLock<HashSet<SegmentIdentifier>>,
}

impl<'base> StagedSegments<'base> {
    pub(crate) fn new(base: &'base dyn SegmentProvider) -> Self {
        Self {
            base,
            written: RwLock::new(HashMap::new()),
            discarded: RwLock::new(HashSet::new()),
        }
    }

    /// How many segments are held in memory, and how many bulk segments
    /// were written and dropped.
    #[cfg(test)]
    pub(crate) fn counts(&self) -> (usize, usize) {
        (
            self.written
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .len(),
            self.discarded
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .len(),
        )
    }

    /// What was written, so a test can move it into a memory store and
    /// chain commits over it.
    #[cfg(test)]
    pub(crate) fn into_written(self) -> Vec<(SegmentIdentifier, Arc<ParsedSegment>, Vec<u8>)> {
        self.written
            .into_inner()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .into_iter()
            .map(|(identifier, (parsed, bytes))| {
                let bytes = Arc::try_unwrap(bytes).unwrap_or_else(|shared| shared.as_ref().clone());
                (identifier, parsed, bytes)
            })
            .collect()
    }

    /// The sink a [`RecordWriter`] writes into.
    pub(crate) fn sink(&self) -> StagedSink<'_, 'base> {
        StagedSink { staged: self }
    }
}

/// Writes into [`StagedSegments`].
pub(crate) struct StagedSink<'staged, 'base> {
    staged: &'staged StagedSegments<'base>,
}

impl SegmentSink for StagedSink<'_, '_> {
    fn write_segment(&mut self, segment: BuiltSegment) -> Result<()> {
        if segment.identifier.is_bulk_segment() {
            self.staged
                .discarded
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(segment.identifier);
            return Ok(());
        }
        let parsed = Arc::new(ParsedSegment::parse(segment.identifier, &segment.bytes)?);
        self.staged
            .written
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(segment.identifier, (parsed, Arc::new(segment.bytes)));
        Ok(())
    }
}

impl SegmentProvider for StagedSegments<'_> {
    fn segment(&self, segment_identifier: SegmentIdentifier) -> Result<SegmentView<'_>> {
        if let Some((structure, bytes)) = self
            .written
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&segment_identifier)
        {
            return Ok(SegmentView {
                structure: Arc::clone(structure),
                bytes: SegmentBytes::Shared(Arc::clone(bytes)),
            });
        }
        if self
            .discarded
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(&segment_identifier)
        {
            return Err(crate::error::Error::InvalidFormat {
                details: format!(
                    "binary segment {segment_identifier} was written by the dry run and not kept \
                     in memory"
                ),
            });
        }
        self.base.segment(segment_identifier)
    }

    fn string(&self, record_identifier: RecordIdentifier) -> Result<Arc<str>> {
        read_string(self, record_identifier).map(Arc::from)
    }

    fn template(&self, record_identifier: RecordIdentifier) -> Result<Arc<Template>> {
        read_template(self, record_identifier).map(Arc::new)
    }
}
