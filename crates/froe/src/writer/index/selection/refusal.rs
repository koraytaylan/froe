//! The typed refusals a selection names, each carrying the definition's
//! path, and how each reads.

/// Why a definition was not selected.
///
/// Every variant carries the path, because a refusal an operator cannot
/// attribute is a refusal they will work around.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum SelectionRefusal {
    /// A `lucene` definition selected with no binary-text policy. froe
    /// extracts no binary text, so what a binary property contributes is
    /// an operator's decision; the gate refuses rather than skipping,
    /// because a rebuild that quietly left every binary out would be a
    /// fulltext index that answers fewer queries than Oak's.
    LuceneWithoutBinaryTextPolicy {
        /// The definition.
        path: String,
    },
    /// A `lucene` definition declaring something this plan does not
    /// reproduce: a definition-level `valueRegex` Java cannot compile, a
    /// property definition using
    /// `function`, `dynamicBoost`, `useInSimilarity` or `similarityTags`,
    /// a `compatVersion` of 1, a `maxFieldLength` of zero, a
    /// consumer-registered analyzer, or one of the other constructs
    /// `documents::rules` names.
    LuceneDefinitionUnsupported {
        /// The definition.
        path: String,
        /// What it declares, as the rules reader named it.
        reason: String,
    },
    /// A `lucene` definition with no `async` property. Oak documents
    /// `async` as required for a Lucene index and provides no oracle for
    /// the synchronous case, so froe refuses rather than guessing which
    /// state to build from.
    LuceneSynchronous {
        /// The definition.
        path: String,
    },
    /// An `elasticsearch` definition: its data lives outside the repository.
    ExternalIndex {
        /// The definition.
        path: String,
        /// Its stored `type`.
        index_type: String,
    },
    /// A `disabled` or `ordered` definition, which has no editor at all.
    NoEditor {
        /// The definition.
        path: String,
        /// Its stored `type`.
        index_type: String,
    },
    /// A definition froe could not model.
    Unmodellable {
        /// The definition.
        path: String,
        /// What went wrong reading it.
        reason: String,
    },
    /// A definition whose `PathFilter` Oak cannot construct. Oak's own cycle
    /// skips such a definition when the filter throws, so Oak leaves its
    /// `reindex` flag set and froe must not quietly succeed where Oak fails.
    PathFilterUnconstructable {
        /// The definition.
        path: String,
        /// Why the filter could not be constructed.
        reason: String,
    },
    /// A regular expression of the definition that `java.util.regex` does
    /// not compile — a property definition's `valuePattern`, a Lucene
    /// definition's `valueRegex` or an `isRegexp` property name. Oak
    /// compiles each while building the definition's editor
    /// (`ValuePattern`'s constructor, `IndexDefinition`'s), unguarded, so
    /// the `PatternSyntaxException` fails the cycle that would reindex it:
    /// Oak cannot rebuild the definition, and neither does froe.
    PatternSyntax {
        /// The definition.
        path: String,
        /// The pattern and Java's exception, as the engine reported them.
        reason: String,
    },
    /// A `lucene` definition Oak's own `LuceneIndexDefinition` throws on
    /// while it is built — a setting it cannot convert
    /// (`documents::definition_settings`), or a check its constructors
    /// make. Oak's cycle builds that definition in `getIndexEditor`: an
    /// `IllegalStateException` is caught by `IndexUpdate`, which skips the
    /// definition and leaves its `reindex` flag set; anything else fails
    /// the cycle. Either way Oak rebuilds nothing, and neither does froe.
    OakCannotBuild {
        /// The definition.
        path: String,
        /// The Java exception's simple name.
        exception: String,
        /// Its message.
        details: String,
    },
    /// A counter that is also maintained synchronously. Its lane's replay
    /// adds to what is there, so a counter rebuilt from the head and then
    /// replayed would be doubled.
    HybridCounter {
        /// The definition.
        path: String,
        /// The lane it also names.
        lane: String,
    },
    /// A definition carrying a composite-store mount's index data. A
    /// rebuild replaces the hidden children it produces, so rebuilding one
    /// of these would remove another mount's index — data froe did not
    /// write and cannot rebuild.
    MountFragmentPresent {
        /// The definition.
        path: String,
        /// The mount-decorated hidden child that was found.
        child_name: String,
    },
    /// A definition node whose parent is not named `oak:index`. Oak's
    /// `IndexUpdate` consults only the children of an `oak:index` node, so
    /// no cycle of Oak's ever maintains or rebuilds it.
    OutsideAnIndexContainer {
        /// The definition.
        path: String,
    },
    /// A nested definition whose owner — the node holding its `oak:index`
    /// — is not in the lane checkpoint's state. Oak's lane would enter the
    /// owner as an addition on its next cycle, with the definition's
    /// retained index data, so there is no rebuilt state for froe to
    /// match: refused rather than rebuilt over nothing.
    OwnerAbsentFromState {
        /// The definition.
        path: String,
        /// Its owner.
        owner: String,
        /// The checkpoint whose state lacks the owner.
        checkpoint: String,
    },
    /// A node that is not an `oak:QueryIndexDefinition`.
    NotADefinition {
        /// The node.
        path: String,
    },
    /// The lane's checkpoint no longer exists, and `--from-head` was not
    /// given.
    DanglingLaneCheckpoint {
        /// The definition.
        path: String,
        /// The lane it indexes on.
        lane: String,
        /// The checkpoint the lane names.
        checkpoint: String,
    },
    /// The lane has no entry on `/:async` at all. Oak's first cycle treats
    /// this like a lost checkpoint and diffs from the missing state, so it
    /// is the same hazard under a different shape — and its own variant, so
    /// an operator can tell them apart.
    LaneAbsent {
        /// The definition.
        path: String,
        /// The lane with no state.
        lane: String,
    },
    /// A Lucene definition is parked on `async-reindex`, the lane an
    /// out-of-band reindex moves a definition onto.
    LuceneParkedOnTheReindexLane {
        /// The definition.
        path: String,
    },
    /// A lane is mid-run: `/:async/async-reindex` carries a checkpoint.
    ReindexLaneInProgress {
        /// The definition.
        path: String,
    },
}

impl SelectionRefusal {
    /// The definition this refusal is about.
    #[must_use]
    pub fn path(&self) -> &str {
        match self {
            Self::LuceneWithoutBinaryTextPolicy { path }
            | Self::LuceneDefinitionUnsupported { path, .. }
            | Self::LuceneSynchronous { path }
            | Self::ExternalIndex { path, .. }
            | Self::NoEditor { path, .. }
            | Self::Unmodellable { path, .. }
            | Self::MountFragmentPresent { path, .. }
            | Self::HybridCounter { path, .. }
            | Self::PathFilterUnconstructable { path, .. }
            | Self::PatternSyntax { path, .. }
            | Self::OakCannotBuild { path, .. }
            | Self::OutsideAnIndexContainer { path }
            | Self::OwnerAbsentFromState { path, .. }
            | Self::NotADefinition { path }
            | Self::DanglingLaneCheckpoint { path, .. }
            | Self::LaneAbsent { path, .. }
            | Self::LuceneParkedOnTheReindexLane { path }
            | Self::ReindexLaneInProgress { path } => path,
        }
    }
}

impl SelectionRefusal {
    /// The refusals about where a definition sits rather than what it is.
    fn fmt_placement(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::OutsideAnIndexContainer { path } => write!(
                formatter,
                "{path} is not a child of an oak:index node, and Oak consults definitions \
                 only there, so no cycle of Oak's ever rebuilds it"
            ),
            Self::OwnerAbsentFromState {
                path,
                owner,
                checkpoint,
            } => write!(
                formatter,
                "{path} is nested under {owner}, which the lane checkpoint {checkpoint} does \
                 not hold; Oak's lane enters that owner as an addition with the retained \
                 index, so there is no rebuilt state to match"
            ),
            _ => unreachable!("only placement refusals are formatted here"),
        }
    }
}

impl std::fmt::Display for SelectionRefusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::LuceneWithoutBinaryTextPolicy { path } => write!(
                formatter,
                "{path} is a lucene definition and no binary-text policy was given; froe \
                 extracts no binary text, so the run needs one before it can rebuild it"
            ),
            Self::LuceneDefinitionUnsupported { path, reason } => {
                write!(formatter, "{path} cannot be rebuilt natively: {reason}")
            }
            Self::LuceneSynchronous { path } => write!(
                formatter,
                "{path} is a lucene definition with no async property, which Oak documents as \
                 required and provides no oracle for"
            ),
            Self::ExternalIndex { path, index_type } => write!(
                formatter,
                "{path} is of type {index_type}, whose data lives outside the repository"
            ),
            Self::NoEditor { path, index_type } => write!(
                formatter,
                "{path} is of type {index_type}, which Oak has no editor for"
            ),
            Self::Unmodellable { path, reason } => {
                write!(formatter, "{path} could not be read: {reason}")
            }
            Self::PathFilterUnconstructable { path, reason } => write!(
                formatter,
                "{path} has a path filter Oak cannot construct ({reason}), so Oak's own \
                 cycle skips it and leaves its reindex flag set"
            ),
            Self::PatternSyntax { path, reason } => write!(
                formatter,
                "{path} cannot be rebuilt: {reason}; Oak's editor raises that \
                 PatternSyntaxException while it is built, so Oak's own cycle fails on it too"
            ),
            Self::OakCannotBuild {
                path,
                exception,
                details,
            } if exception == "IllegalStateException" => write!(
                formatter,
                "{path} cannot be rebuilt: Oak's LuceneIndexDefinition throws {exception} \
                 ({details}) while it is built, which IndexUpdate catches, so Oak's own cycle \
                 skips it and leaves its reindex flag set"
            ),
            Self::OakCannotBuild {
                path,
                exception,
                details,
            } => write!(
                formatter,
                "{path} cannot be rebuilt: Oak's LuceneIndexDefinition throws {exception} \
                 ({details}) while it is built, so Oak's own reindex fails on it too"
            ),
            Self::HybridCounter { path, lane } => write!(
                formatter,
                "{path} is a counter maintained both synchronously and on lane {lane}; \
                 rebuilding it from either state and letting the other replay would \
                 double every count"
            ),
            Self::MountFragmentPresent { path, child_name } => write!(
                formatter,
                "{path} carries {child_name}, a composite-store mount's index data that \
                 a rebuild would remove and cannot reproduce"
            ),
            Self::OutsideAnIndexContainer { .. } | Self::OwnerAbsentFromState { .. } => {
                self.fmt_placement(formatter)
            }
            Self::NotADefinition { path } => {
                write!(formatter, "{path} is not an oak:QueryIndexDefinition")
            }
            Self::DanglingLaneCheckpoint {
                path,
                lane,
                checkpoint,
            } => write!(
                formatter,
                "{path} indexes on lane {lane}, whose checkpoint {checkpoint} no longer \
                 exists; rerun with --from-head to authorize a rebuild from the head"
            ),
            Self::LaneAbsent { path, lane } => write!(
                formatter,
                "{path} indexes on lane {lane}, which has no state on /:async; rerun \
                 with --from-head to authorize a rebuild from the head"
            ),
            Self::LuceneParkedOnTheReindexLane { path } => write!(
                formatter,
                "{path} is a lucene definition parked on the async-reindex lane, which no \
                 ordinary indexing cycle maintains; restore the lane it belongs on before \
                 rebuilding it"
            ),
            Self::ReindexLaneInProgress { path } => write!(
                formatter,
                "{path} is parked on the async-reindex lane and that lane has a \
                 checkpoint, so a reindex is already in progress"
            ),
        }
    }
}
