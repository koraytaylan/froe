//! A canonical, deterministic rendering of everything a repository holds.
//!
//! The point of a digest is comparison. Maintenance is supposed to move
//! bytes without changing content, and the only way to hold it to that is
//! to render the content the same way before and after and diff the two.
//! `froe check` cannot answer this: it proves every record *parses*, which
//! a store whose properties decoded at the wrong arity also does.
//!
//! Three properties make the rendering comparable rather than merely
//! detailed:
//!
//! * **It is sorted.** Children and properties are emitted in UTF-8 byte
//!   order of their names, never in the order the map or template happens
//!   to store them. Two encodings of the same content — a map that split
//!   into a branch where the other stayed a leaf, a template whose slots
//!   hash differently — are legal alternatives, and a digest that ordered
//!   by storage would report a difference where there is none.
//! * **It excludes identity.** Record identifiers, segment identifiers and
//!   stable identifiers are all absent, because compaction legitimately
//!   changes every one of them. What survives compaction is exactly what
//!   this renders.
//! * **It includes arity and type.** `tags=String[1]:a` and `tags=String:a`
//!   are different lines. Arity in particular is invisible to a check that
//!   only resolves records, and getting it wrong silently changes what an
//!   application reads back.
//!
//! Scope is the *super-root*, not the content tree: `root`'s subtree, the
//! super-root's own properties, and every checkpoint — including each
//! checkpoint node's own properties, because its expiry timestamp drives
//! froe's own retirement decisions and a corrupted one is self-fulfilling.
//!
//! # Lookup probes
//!
//! Oak reaches a child or property two ways: by enumerating them, and by
//! looking one up by name — `MapRecord.getEntry` descending on the
//! unsigned scrambled hash, `Template.getPropertyTemplate` binary-searching
//! the signed hash. Those paths read different bytes. A map leaf or
//! template slot array written in the wrong order leaves every entry
//! *present under enumeration* — so a digest, an export, and a consistency
//! check all pass — while `getChildNode("page3")` returns nothing and the
//! application 404s on a node the digest just proved exists. Sorting by
//! name, which the digest does for comparability, actively erases the
//! evidence.
//!
//! So every enumerated child and property is also looked up by name, and a
//! disagreement is reported. This is the only check here that reads the
//! bytes an ordinary traversal never touches.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{BufRead, Read, Write};

use crate::cache::{BoundedCache, CacheWeight};
use crate::checksum::Crc32;
use crate::content::node::{NodeState, PropertyValues};
use crate::content::property::PropertyValue;
use crate::content::value::{BinaryValue, read_binary_stream};
use crate::error::{Error, Result};
use crate::index::IndexError;
use crate::index::lanes::AsyncLanes;
use crate::segment::record::RecordIdentifier;
use crate::store::Repository;

/// The buffer a binary is folded through. Binaries are stored in 4 KiB
/// blocks, so a multiple of that reads whole blocks and keeps the checksum
/// on its striding path.
const BINARY_BUFFER_BYTES: usize = 64 * 1024;

/// Byte ceiling for checksums of inline binaries already folded on this
/// walk. A miss re-reads that one binary through `BINARY_BUFFER_BYTES`;
/// it never re-walks a subtree, so eviction is time rather than a different
/// digest. Insertion-order eviction matches a forward traversal: repeats
/// inside the current working set hit, a checkpoint after the head may not.
const BINARY_CHECKSUM_CACHE_BUDGET_BYTES: usize = 16 * 1024 * 1024;

/// How many lookup disagreements are retained before the digest stops
/// recording individuals. The count keeps rising; only the detail is
/// capped, so a systemically mis-ordered store reports a number rather
/// than exhausting memory naming every node in it.
const MAXIMUM_REPORTED_LOOKUP_FAILURES: usize = 64;

/// The path prefix under which a checkpoint's subtree is rendered. Not a
/// legal JCR name, so it can never collide with content.
const CHECKPOINT_PATH_PREFIX: &str = "#checkpoint";

/// The synthetic path of the super-root's own properties.
const SUPER_ROOT_PATH: &str = "#super-root";

/// What a digest run observed, beside the digest itself.
///
/// `#[non_exhaustive]`: this grew a field in 0.11 and will grow more, and a
/// downstream match or literal should not break each time. Construct one
/// with [`DigestSummary::default`] and read the fields you need.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct DigestSummary {
    /// Nodes rendered, across the content tree and every checkpoint.
    pub nodes: u64,
    /// Properties rendered.
    pub properties: u64,
    /// Properties omitted because their names matched an excluded prefix.
    /// They are counted rather than silently dropped, so the summary line
    /// says how much a run excused.
    pub excluded_properties: u64,
    /// Binary values whose content was read and checksummed.
    pub binaries: u64,
    /// Bytes of binary content read.
    pub binary_bytes: u64,
    /// Checkpoints rendered.
    pub checkpoints: u64,
    /// Children or properties that enumeration found and lookup did not
    /// agree about. Capped at a fixed number of entries so a systemically
    /// mis-ordered store reports a count rather than exhausting memory
    /// naming every node in it; `lookup_failures` carries the true total.
    pub reported_lookup_failures: Vec<String>,
    /// The total number of lookup disagreements.
    pub lookup_failures: u64,
    /// Checkpoint names referenced by `/:async` that no longer exist.
    /// Oak's asynchronous index lanes resume from these; a missing one
    /// silently costs a full reindex rather than failing.
    pub dangling_async_checkpoints: Vec<String>,
}

impl DigestSummary {
    /// Whether the run found nothing wrong. The digest itself still has to
    /// be compared against a baseline — this only covers the invariants
    /// the run can judge on its own.
    #[must_use]
    pub fn is_clean(&self) -> bool {
        self.lookup_failures == 0 && self.dangling_async_checkpoints.is_empty()
    }

    fn record_lookup_failure(&mut self, detail: String) {
        self.lookup_failures += 1;
        if self.reported_lookup_failures.len() < MAXIMUM_REPORTED_LOOKUP_FAILURES {
            self.reported_lookup_failures.push(detail);
        }
    }
}

/// Renders `repository` to `output` and returns what the run observed.
///
/// After the format header, output is one line per node, `\n`-terminated:
///
/// ```text
/// <path>\t<name>=<Type>[2]:<value>\x1F<value>\t<name>=<Type>:<value>
/// ```
///
/// Properties are separated by tabs and multiple values by `\x1F`. Names
/// and values escape those bytes, backslashes, newlines and carriage returns.
/// Property names also escape `=` as `\u003d`, so the first literal `=` in
/// a property field separates the name from the type.
///
/// Binary values render as `<length>/<bytes read>@<crc32>` over their content, so a
/// binary that changed is a changed line rather than an unchanged record
/// identifier. External blobs render as `external:<identifier>`, which is
/// all the store itself knows about them.
pub fn digest_repository<Output: Write + ?Sized>(
    repository: &Repository,
    output: &mut Output,
) -> Result<DigestSummary> {
    digest_repository_excluding(repository, &[], &[], output)
}

/// Digests exactly like [`digest_repository`], omitting the content
/// subtrees under the given path prefixes and the properties whose names
/// start with one of the given property prefixes.
///
/// The subtree exclusion is the mechanism that lets a digest taken before a
/// confirmed version-history purge be compared against one taken after it,
/// with the purge and nothing else excused. It applies to the head's
/// content tree only, never to checkpoint snapshots: a purge preserves
/// those, so their sections must stay byte-identical.
///
/// The property exclusion is the mechanism plan 0007's reindex oracle
/// needs. Oak's approximate counters write `:count_<random uuid>`
/// properties whose names, presence and values are all drawn from a random
/// generator, so two indexes built from identical content differ on them by
/// design. Unlike the subtree exclusion it applies to **every node in the
/// rendering** — content, super-root and every checkpoint — because a
/// counter property appears wherever the index node it annotates does.
///
/// After the format line, a digest with exclusions names them: `#excluded`, a tab and
/// each subtree prefix, then `#excluded-properties`, a tab and each
/// property prefix. Two digests are therefore never compared blind — the
/// comparison helpers treat those headers as lines like any other, which
/// makes a full digest and an excluding one deliberately incomparable.
pub fn digest_repository_excluding<Output: Write + ?Sized>(
    repository: &Repository,
    excluded_content_prefixes: &[String],
    excluded_property_prefixes: &[String],
    output: &mut Output,
) -> Result<DigestSummary> {
    let summary = render_digest(
        repository,
        excluded_content_prefixes,
        excluded_property_prefixes,
        &mut |line| {
            output
                .write_all(line.as_bytes())
                .map_err(Error::InputOutput)
        },
    )?;
    output.flush()?;
    Ok(summary)
}

mod comparison;
pub use comparison::{DigestReport, PathSample, compare_repository_digest};

const FORMAT_HEADER: &str = "#froe-digest\t3\n";

fn render_digest(
    repository: &Repository,
    excluded_content_prefixes: &[String],
    excluded_property_prefixes: &[String],
    output: &mut dyn FnMut(&str) -> Result<()>,
) -> Result<DigestSummary> {
    let mut normalized_excluded_content: Vec<String> = excluded_content_prefixes
        .iter()
        .map(|prefix| crate::content::normalized_path(prefix))
        .collect();
    normalized_excluded_content.sort();
    normalized_excluded_content.dedup();

    let mut summary = DigestSummary::default();
    let mut renderer = Renderer {
        repository,
        buffer: vec![0u8; BINARY_BUFFER_BYTES],
        binary_checksums: BoundedCache::new(BINARY_CHECKSUM_CACHE_BUDGET_BYTES),
        excluded_property_prefixes,
    };
    output(FORMAT_HEADER)?;
    for (label, prefixes) in [
        ("#excluded", normalized_excluded_content.as_slice()),
        ("#excluded-properties", excluded_property_prefixes),
    ] {
        if prefixes.is_empty() {
            continue;
        }
        let mut sorted: Vec<&String> = prefixes.iter().collect();
        sorted.sort();
        let mut header = String::from(label);
        for prefix in sorted {
            header.push('\t');
            header.push_str(&escape(prefix));
        }
        header.push('\n');
        output(&header)?;
    }

    // The content tree first, so the commonest diff — a content change —
    // appears at the top of the output rather than after the checkpoints.
    if !normalized_excluded_content
        .iter()
        .any(|prefix| prefix == "/")
    {
        renderer.walk_excluding(
            &repository.content_root()?,
            "",
            &normalized_excluded_content,
            output,
            &mut summary,
        )?;
    }

    // The super-root's own properties. Its children are `root` and
    // `checkpoints`, both rendered separately, so only the line is emitted.
    renderer.emit_node(&repository.head(), SUPER_ROOT_PATH, output, &mut summary)?;

    let mut sorted = repository.checkpoints()?;
    // Sorted, because the checkpoints map is stored by hash and a digest
    // that followed it would reorder whenever a checkpoint was added.
    sorted.sort_by(|left, right| left.0.as_bytes().cmp(right.0.as_bytes()));
    for (name, node) in &sorted {
        summary.checkpoints += 1;
        let path = format!("{CHECKPOINT_PATH_PREFIX}/{}", escape(name));
        renderer.walk_excluding(node, &path, &[], output, &mut summary)?;
    }

    // The rule lives with the lane model it belongs to; the digest is one
    // of its two callers. It resolves `/checkpoints` itself rather than
    // taking the set this walk gathered — the same answer from the same
    // store, and one fewer thing for the two to disagree about.
    summary.dangling_async_checkpoints =
        AsyncLanes::dangling_checkpoints(&repository.content_root()?, &repository.head()).map_err(
            |error| match error {
                // Reading `/:async` and `/checkpoints` is all it does, so
                // this is the only variant it can reach. The other arm
                // carries the message rather than discarding it, because a
                // variant that becomes reachable later must not go silent.
                IndexError::Record(source) => source,
                other => Error::InvalidFormat {
                    details: other.to_string(),
                },
            },
        )?;

    Ok(summary)
}

struct Renderer<'repository> {
    repository: &'repository Repository,
    buffer: Vec<u8>,
    binary_checksums: BoundedCache<RecordIdentifier, CachedBinaryChecksum>,
    /// Applied at every node rather than at a subtree root, because the
    /// properties this excuses — Oak's `:count_*` approximate counters —
    /// are scattered through the index storage rather than gathered under
    /// one path.
    excluded_property_prefixes: &'repository [String],
}

/// What folding one inline binary produced, so a later property that names
/// the same record does not stream it again.
#[derive(Clone, Copy)]
struct CachedBinaryChecksum {
    read_bytes: u64,
    checksum: u32,
}

impl CacheWeight for CachedBinaryChecksum {
    fn cache_weight(&self) -> usize {
        std::mem::size_of::<Self>()
    }
}

/// One step of the explicit walk. Pending children only hold their own
/// names. Visiting appends to the shared path buffers and leaving restores
/// their lengths and the ancestor set. This makes the cycle check exact: a
/// corrupt child pointer back into an ancestor terminates instead of
/// looping forever, while a legitimately repeated subtree elsewhere in the
/// tree is still rendered.
enum Step<'provider> {
    Visit {
        node: NodeState<'provider>,
        name: Option<String>,
    },
    Leave {
        record: RecordIdentifier,
        path_length: usize,
        raw_path_length: usize,
    },
}

/// Whether `path` lies under any of the excluded prefixes (or is one).
fn excluded(path: &str, prefixes: &[String]) -> bool {
    prefixes.iter().any(|prefix| {
        path.strip_prefix(prefix.as_str())
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    })
}

fn double_bits_for_equality(value: f64) -> u64 {
    if value.is_nan() {
        0x7FF8_0000_0000_0000
    } else {
        value.to_bits()
    }
}

fn property_value_agrees(left: &PropertyValue, right: &PropertyValue) -> bool {
    match (left, right) {
        (PropertyValue::Double(left_value), PropertyValue::Double(right_value)) => {
            double_bits_for_equality(*left_value) == double_bits_for_equality(*right_value)
        }
        _ => left == right,
    }
}

fn property_values_agree(left: &PropertyValues, right: &PropertyValues) -> bool {
    match (left, right) {
        (PropertyValues::Single(left_value), PropertyValues::Single(right_value)) => {
            property_value_agrees(left_value, right_value)
        }
        (PropertyValues::Multiple(left_values), PropertyValues::Multiple(right_values)) => {
            left_values.len() == right_values.len()
                && left_values
                    .iter()
                    .zip(right_values.iter())
                    .all(|(l, r)| property_value_agrees(l, r))
        }
        _ => false,
    }
}

impl Renderer<'_> {
    fn walk_excluding(
        &mut self,
        root: &NodeState<'_>,
        root_path: &str,
        excluded_prefixes: &[String],
        output: &mut dyn FnMut(&str) -> Result<()>,
        summary: &mut DigestSummary,
    ) -> Result<()> {
        let mut path = root_path.to_owned();
        let mut raw_path = if excluded_prefixes.is_empty() {
            String::new()
        } else {
            root_path.to_owned()
        };
        let mut stack = vec![Step::Visit {
            node: *root,
            name: None,
        }];
        let mut ancestors: HashSet<RecordIdentifier> = HashSet::new();

        while let Some(step) = stack.pop() {
            match step {
                Step::Leave {
                    record,
                    path_length,
                    raw_path_length,
                } => {
                    ancestors.remove(&record);
                    path.truncate(path_length);
                    raw_path.truncate(raw_path_length);
                }
                Step::Visit { node, name } => {
                    let path_length = path.len();
                    let raw_path_length = raw_path.len();
                    if let Some(name) = name {
                        if !excluded_prefixes.is_empty() {
                            raw_path.push('/');
                            raw_path.push_str(&name);
                            if excluded(&raw_path, excluded_prefixes) {
                                raw_path.truncate(raw_path_length);
                                continue;
                            }
                        }
                        path.push('/');
                        push_escaped(&mut path, &name, false);
                    }

                    let record = node.record_identifier();
                    if !ancestors.insert(record) {
                        return Err(Error::InvalidFormat {
                            details: format!(
                                "the node at {} is its own ancestor, so the tree cannot be \
                                 rendered; this is corruption, not deep content",
                                display_path(&path)
                            ),
                        });
                    }
                    stack.push(Step::Leave {
                        record,
                        path_length,
                        raw_path_length,
                    });

                    self.emit_node(&node, &path, output, summary)?;

                    // Enumerated once and reused for both the lookup probe
                    // and the scheduling, because enumeration is the
                    // expensive half of a wide node and doing it twice
                    // would double the cost of the whole walk.
                    let mut entries = node.child_node_entries()?;
                    entries.sort_by(|left, right| left.0.as_bytes().cmp(right.0.as_bytes()));
                    for (name, child) in &entries {
                        let found = node.child_node(name)?;
                        if found.map(|found| found.record_identifier())
                            != Some(child.record_identifier())
                        {
                            summary.record_lookup_failure(format!(
                                "{}: child {name:?} is present when enumerated but not \
                                 reachable by lookup, so an application resolving that path \
                                 finds nothing",
                                display_path(&path)
                            ));
                        }
                    }
                    for (name, child) in entries.into_iter().rev() {
                        stack.push(Step::Visit {
                            node: child,
                            name: Some(name),
                        });
                    }
                }
            }
        }
        Ok(())
    }

    fn emit_node(
        &mut self,
        node: &NodeState<'_>,
        path: &str,
        output: &mut dyn FnMut(&str) -> Result<()>,
        summary: &mut DigestSummary,
    ) -> Result<()> {
        summary.nodes += 1;

        // Sort lightweight slot descriptors. The value and its lookup
        // probe live only until this property has been emitted.
        let template = node.template()?;
        let mut slots = Vec::with_capacity(template.properties.len() + 2);
        if template.primary_type.is_some() {
            slots.push(("jcr:primaryType", None));
        }
        if template.has_mixin_types {
            slots.push(("jcr:mixinTypes", None));
        }
        let excluded = |name: &str| {
            self.excluded_property_prefixes
                .iter()
                .any(|prefix| name.starts_with(prefix))
        };
        if template.properties.iter().any(|p| !excluded(&p.name)) {
            let mut index = 0;
            node.visit_stored_property_records(&template, |_, record| {
                slots.push((
                    template.properties[index].name.as_str(),
                    Some((index, record)),
                ));
                index += 1;
                Ok(())
            })?;
        } else {
            summary.excluded_properties += template.properties.len() as u64;
        }
        slots.retain(|(name, _)| {
            let skip = excluded(name);
            summary.excluded_properties += u64::from(skip);
            !skip
        });
        slots.sort_by_key(|(name, _)| *name);
        output(display_path(path))?;
        let mut line = String::with_capacity(64);
        for (name, slot) in slots {
            let property = match slot {
                Some((index, record)) => {
                    node.property_from_value(&template.properties[index], record)?
                }
                None => NodeState::property_from_template_head(&template, name)
                    .expect("only populated template fields are scheduled"),
            };
            line.clear();
            summary.properties += 1;
            line.push('\t');
            push_escaped(&mut line, &property.name, true);
            line.push('=');
            line.push_str(property.property_type.jcr_name());
            let values = match &property.values {
                PropertyValues::Single(value) => std::slice::from_ref(value),
                PropertyValues::Multiple(values) => {
                    // A separator alone cannot distinguish [] from [""].
                    line.push('[');
                    line.push_str(&values.len().to_string());
                    line.push(']');
                    values.as_slice()
                }
            };
            line.push(':');
            output(&line)?;
            for (index, value) in values.iter().enumerate() {
                if index > 0 {
                    output("\u{1F}")?;
                }
                output(&self.render_value(value, summary)?)?;
            }
            let found = node.property(&property.name)?;
            let agrees = found.as_ref().is_some_and(|found| {
                found.property_type == property.property_type
                    && property_values_agree(&found.values, &property.values)
            });
            if !agrees {
                summary.record_lookup_failure(format!(
                    "{}: property {:?} is present when enumerated but {} when looked up by name",
                    display_path(path),
                    property.name,
                    if found.is_some() {
                        "decodes differently"
                    } else {
                        "absent"
                    }
                ));
            }
        }

        output("\n")
    }

    fn render_value(
        &mut self,
        value: &PropertyValue,
        summary: &mut DigestSummary,
    ) -> Result<String> {
        match value {
            PropertyValue::Binary(BinaryValue::Inline {
                length,
                record_identifier,
            }) => {
                let folded = self.fold_inline_binary(*record_identifier)?;
                summary.binaries += 1;
                summary.binary_bytes += folded.read_bytes;
                // The declared length is rendered beside the content
                // checksum rather than trusted: a length that disagrees
                // with what the blocks actually yield is itself damage,
                // and it shows up here as a changed line.
                Ok(format!(
                    "{length}/{}@{:08x}",
                    folded.read_bytes, folded.checksum
                ))
            }
            PropertyValue::Binary(BinaryValue::External { blob_identifier }) => {
                Ok(format!("external:{}", escape(blob_identifier)))
            }
            other => Ok(escape(&other.as_text().unwrap_or_default())),
        }
    }

    fn fold_inline_binary(
        &mut self,
        record_identifier: RecordIdentifier,
    ) -> Result<CachedBinaryChecksum> {
        if let Some(cached) = self.binary_checksums.get(&record_identifier) {
            return Ok(cached);
        }
        let mut stream = read_binary_stream(self.repository, record_identifier)?;
        let mut running = Crc32::new();
        let mut read_bytes: u64 = 0;
        loop {
            let count = stream.read(&mut self.buffer).map_err(Error::InputOutput)?;
            if count == 0 {
                break;
            }
            running.update(&self.buffer[..count]);
            read_bytes += count as u64;
        }
        let folded = CachedBinaryChecksum {
            read_bytes,
            checksum: running.finish(),
        };
        self.binary_checksums.insert(record_identifier, folded);
        Ok(folded)
    }
}

/// The rendered form of a path. The content root is `/`; everything else
/// already carries its leading separator or its synthetic prefix.
fn display_path(path: &str) -> &str {
    if path.is_empty() { "/" } else { path }
}

/// Escapes a path component, exclusion prefix or property value.
fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    push_escaped(&mut escaped, text, false);
    escaped
}

/// Escapes backslashes and the delimiters reserved for this field.
fn push_escaped(escaped: &mut String, text: &str, property_name: bool) {
    if !text.bytes().any(|byte| {
        matches!(byte, b'\\' | b'\t' | b'\n' | b'\r' | 0x1f) || (property_name && byte == b'=')
    }) {
        escaped.push_str(text);
        return;
    }
    for character in text.chars() {
        match character {
            '\\' => escaped.push_str("\\\\"),
            '\t' => escaped.push_str("\\t"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\u{1F}' => escaped.push_str("\\u001f"),
            '=' if property_name => escaped.push_str("\\u003d"),
            other => escaped.push(other),
        }
    }
}

fn split_digest_line(line: &str) -> (&str, &str) {
    match line.split_once('\t') {
        Some((path, properties)) => (path, properties),
        None => (line, ""),
    }
}

fn strip_line_ending(line: &str) -> &str {
    if let Some(without_lf) = line.strip_suffix('\n') {
        without_lf.strip_suffix('\r').unwrap_or(without_lf)
    } else {
        line
    }
}

fn read_next_baseline_line<'buf, B: BufRead>(
    reader: &mut B,
    scratch: &'buf mut Vec<u8>,
) -> Result<Option<&'buf str>> {
    loop {
        scratch.clear();
        let read = reader
            .read_until(b'\n', scratch)
            .map_err(Error::InputOutput)?;
        if read == 0 {
            return Ok(None);
        }
        if !matches!(scratch.as_slice(), b"\n" | b"\r\n") {
            break;
        }
    }
    let line = std::str::from_utf8(scratch).map_err(|error| Error::InvalidFormat {
        details: format!("the baseline digest is not valid UTF-8: {error}"),
    })?;
    Ok(Some(strip_line_ending(line)))
}

fn record_mismatch_line(
    line: &str,
    other_pending: &mut BTreeMap<String, String>,
    own_pending: &mut BTreeMap<String, String>,
    changed: &mut Vec<String>,
) {
    let (path, properties) = split_digest_line(line);
    if let Some(other_properties) = other_pending.remove(path) {
        if other_properties != properties {
            changed.push(path.to_owned());
        }
    } else {
        own_pending.insert(path.to_owned(), properties.to_owned());
    }
}

/// Tees a digest stream to an inner writer while comparing it line-by-line
/// against a baseline reader in arbitrary path order. Memory grows with
/// unmatched rows and differences. For version validation of a baseline
/// against a repository and a bounded report, use [`compare_repository_digest`].
///
/// Identical lines encountered in lockstep are discarded immediately without
/// retaining either line; only unmatched lines remain in `pending_baseline`
/// or `pending_current` until the matching path arrives on the other side,
/// yielding the same sorted [`DigestDifference`] as [`compare_digests`].
pub struct StreamingDigestWriter<W, B> {
    inner: W,
    baseline: B,
    baseline_scratch: Vec<u8>,
    current_scratch: Vec<u8>,
    pending_baseline: BTreeMap<String, String>,
    pending_current: BTreeMap<String, String>,
    changed: Vec<String>,
    deferred_error: Option<Error>,
}

impl<W: Write, B: BufRead> StreamingDigestWriter<W, B> {
    /// Creates a streaming comparator that writes current digest bytes to
    /// `inner` while reading baseline digest lines from `baseline`.
    #[must_use]
    pub fn new(inner: W, baseline: B) -> Self {
        Self {
            inner,
            baseline,
            baseline_scratch: Vec::new(),
            current_scratch: Vec::new(),
            pending_baseline: BTreeMap::new(),
            pending_current: BTreeMap::new(),
            changed: Vec::new(),
            deferred_error: None,
        }
    }

    /// Processes any final line without a trailing newline, drains remaining
    /// baseline lines, flushes the inner writer, and returns the sorted
    /// [`DigestDifference`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidFormat`] if either stream contains invalid
    /// UTF-8, or [`Error::InputOutput`] if reading the baseline or flushing
    /// the inner writer fails.
    pub fn finish(mut self) -> Result<DigestDifference> {
        if let Some(error) = self.deferred_error.take() {
            return Err(error);
        }
        if !self.current_scratch.is_empty() {
            let tail = std::mem::take(&mut self.current_scratch);
            self.process_current_line_bytes(&tail);
            if let Some(error) = self.deferred_error.take() {
                return Err(error);
            }
        }
        while let Some(base_line) =
            read_next_baseline_line(&mut self.baseline, &mut self.baseline_scratch)?
        {
            record_mismatch_line(
                base_line,
                &mut self.pending_current,
                &mut self.pending_baseline,
                &mut self.changed,
            );
        }
        self.inner.flush().map_err(Error::InputOutput)?;
        self.changed.sort();
        Ok(DigestDifference {
            removed: self.pending_baseline.into_keys().collect(),
            added: self.pending_current.into_keys().collect(),
            changed: self.changed,
        })
    }

    fn feed_current_bytes(&mut self, bytes: &[u8]) {
        if self.deferred_error.is_some() {
            return;
        }
        let mut rest = bytes;
        if !self.current_scratch.is_empty() {
            if let Some(newline_pos) = rest.iter().position(|&byte| byte == b'\n') {
                self.current_scratch
                    .extend_from_slice(&rest[..=newline_pos]);
                let line_bytes = std::mem::take(&mut self.current_scratch);
                self.process_current_line_bytes(&line_bytes);
                self.current_scratch = line_bytes;
                self.current_scratch.clear();
                rest = &rest[newline_pos + 1..];
            } else {
                self.current_scratch.extend_from_slice(rest);
                return;
            }
        }
        while !rest.is_empty() && self.deferred_error.is_none() {
            if let Some(newline_pos) = rest.iter().position(|&byte| byte == b'\n') {
                self.process_current_line_bytes(&rest[..=newline_pos]);
                rest = &rest[newline_pos + 1..];
            } else {
                self.current_scratch.extend_from_slice(rest);
                break;
            }
        }
    }

    fn process_current_line_bytes(&mut self, bytes: &[u8]) {
        let Ok(line) = std::str::from_utf8(bytes) else {
            self.deferred_error = Some(Error::InvalidFormat {
                details: "the digest is not valid UTF-8".to_owned(),
            });
            return;
        };
        let cur_line = strip_line_ending(line);
        if cur_line.is_empty() {
            return;
        }
        let base_line =
            match read_next_baseline_line(&mut self.baseline, &mut self.baseline_scratch) {
                Ok(line) => line,
                Err(error) => {
                    self.deferred_error = Some(error);
                    return;
                }
            };
        if let Some(base_line) = base_line {
            if cur_line == base_line {
                return;
            }
            record_mismatch_line(
                base_line,
                &mut self.pending_current,
                &mut self.pending_baseline,
                &mut self.changed,
            );
        }
        record_mismatch_line(
            cur_line,
            &mut self.pending_baseline,
            &mut self.pending_current,
            &mut self.changed,
        );
    }
}

impl<W: Write, B: BufRead> Write for StreamingDigestWriter<W, B> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let written = self.inner.write(buf)?;
        self.feed_current_bytes(&buf[..written]);
        Ok(written)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// Reads a digest back into `path -> line` form, for callers that want to
/// report *where* two digests differ rather than that they do.
///
/// Comparing whole files answers "did anything change"; a repository whose
/// digest changed is only actionable once the operation that changed it
/// can be pointed at a node.
#[must_use]
pub fn parse_digest(digest: &str) -> HashMap<&str, &str> {
    digest
        .lines()
        .filter(|line| !line.is_empty())
        .map(split_digest_line)
        .collect()
}

/// How two digests differ, as paths rather than as line numbers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DigestDifference {
    /// Paths present in the baseline and absent afterwards.
    pub removed: Vec<String>,
    /// Paths absent from the baseline and present afterwards.
    pub added: Vec<String>,
    /// Paths present in both whose properties differ.
    pub changed: Vec<String>,
}

impl DigestDifference {
    /// Whether the two digests are identical.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.removed.is_empty() && self.added.is_empty() && self.changed.is_empty()
    }
}

/// Compares two digests, reporting the paths that differ.
///
/// Headers participate as ordinary rows. To validate a baseline against
/// the current digest format before comparing, use [`compare_repository_digest`].
#[must_use]
pub fn compare_digests(baseline: &str, current: &str) -> DigestDifference {
    let baseline_nodes = parse_digest(baseline);
    let current_nodes = parse_digest(current);
    let mut difference = DigestDifference::default();
    for (path, properties) in &baseline_nodes {
        match current_nodes.get(path) {
            None => difference.removed.push((*path).to_owned()),
            Some(current_properties) if current_properties != properties => {
                difference.changed.push((*path).to_owned());
            }
            Some(_) => {}
        }
    }
    for path in current_nodes.keys() {
        if !baseline_nodes.contains_key(path) {
            difference.added.push((*path).to_owned());
        }
    }
    difference.removed.sort();
    difference.added.sort();
    difference.changed.sort();
    difference
}

#[cfg(test)]
#[path = "digest_tests.rs"]
mod tests;
