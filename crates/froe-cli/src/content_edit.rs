//! `froe apply`, `froe set`, `froe remove`, `froe move` and `froe copy`:
//! surgical content edits on a stopped repository.
//!
//! The flow is the reindex's. `--dry-run` plans lockless and read-only, and
//! prints every change and every index entry the batch would add or remove.
//! Otherwise the command prepares under the lock (replanning from disk),
//! prints the plan, asks while holding the lock, applies with at most one head move
//! — reusing every value the plan generated, so what was confirmed is what
//! is published — and prints the outcome. `--generated` feeds a previous
//! run's generated values back in the same way. The one-shot commands build
//! a one-line batch in the edit format and go through exactly the same path,
//! so they validate exactly as `apply` does.

use std::fmt::Write as _;
use std::io::BufReader;
use std::path::Path;
use std::process::ExitCode;

use froe::writer::content_edit::{
    BinarySource, ChangeScope, DEFAULT_MIN_RECORD_LENGTH, DEFAULT_USER, DataStoreOptions,
    EditError, EditOptions, GeneratedValue, NodeSpec, Operation, PreparedEdit, StagedBatch,
    TypedProperty, TypedValue, parse_batch, parse_generated, parse_now, parse_operation,
    parse_time_zone, plan_edit, plan_replay,
};

use crate::mutation::{Confirmation, PromptAnswer, Report, confirm, report_cancelled};
use crate::output::{count_noun, sanitize_terminal_path, sanitize_terminal_text};
use crate::progress::Reporter;

/// How the outcome is printed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum EditOutput {
    /// Lines for a person.
    Text,
    /// One JSON object, for scripts.
    Json,
}

/// How an edit versions what it changes (`write-versioning.md` §5.1).
#[derive(Debug, clap::Args)]
pub(crate) struct VersioningFlags {
    /// Save as Oak's plain session does: no version is created for a
    /// changed versionable node, and an edit a checked-in node forbids is
    /// refused with Oak's code. By default each versionable node whose
    /// versioned state the batch changes gets one new version.
    #[arg(long)]
    pub(crate) no_auto_version: bool,
}

/// The flags every edit command shares.
#[derive(Debug, clap::Args)]
pub(crate) struct EditFlags {
    /// Plan read-only without the lock and print what would change.
    #[arg(long)]
    pub(crate) dry_run: bool,
    /// Confirm without reading an answer from standard input.
    #[arg(long, short = 'y')]
    pub(crate) yes: bool,
    /// Refuse unless the repository's head is this record (as `froe
    /// journal` prints it), so an edit planned against one revision is
    /// never applied to another.
    #[arg(long, value_name = "RECORD")]
    pub(crate) expect_head: Option<String>,
    /// The session user id written for `jcr:createdBy`,
    /// `jcr:lastModifiedBy` and `jcr:lockOwner`.
    #[arg(long, value_name = "ID", default_value = DEFAULT_USER)]
    pub(crate) user: String,
    /// The instant every autocreated date gets, as a JCR date
    /// (`2024-01-31T12:00:00.000+01:00`); its zone is the default for
    /// `--time-zone`. The host clock when absent.
    #[arg(long, value_name = "DATE")]
    pub(crate) now: Option<String>,
    /// The zone autocreated dates are written in: `UTC`, `Z` or `±hh:mm`.
    /// `UTC` unless `--now` names one.
    #[arg(long, value_name = "ZONE")]
    pub(crate) time_zone: Option<String>,
    /// The `FileDataStore` root new binaries of at least 16 512 bytes go
    /// to, as Oak's data store blob store writes them. Required to add
    /// binaries to a store whose archives reference an external blob
    /// store; give it too for a data-store-configured store that holds no
    /// external reference yet.
    #[arg(long, value_name = "DIR")]
    pub(crate) data_store: Option<std::path::PathBuf>,
    /// Content up to this many bytes gets an in-memory `0x` id rather than
    /// a data store record (the data store's `minRecordLength`).
    #[arg(
        long,
        value_name = "BYTES",
        default_value_t = DEFAULT_MIN_RECORD_LENGTH,
        requires = "data_store"
    )]
    pub(crate) data_store_min_record_length: u32,
    /// Whether data store ids end in `#<length>` (the data store's
    /// `encodeLengthInId`).
    #[arg(
        long,
        value_name = "BOOL",
        default_value_t = true,
        action = clap::ArgAction::Set,
        requires = "data_store"
    )]
    pub(crate) data_store_length_in_id: bool,
    /// Reuse the values a previous run generated — its `--output json`
    /// outcome, or JSON lines of `{"path","property","kind","value"}` —
    /// instead of drawing new identifiers, times, seeds, node names and
    /// salts. Missing, unused or incompatible entries refuse the batch.
    #[arg(long, value_name = "FILE")]
    pub(crate) generated: Option<std::path::PathBuf>,
    /// What a change on a versionable node does.
    #[command(flatten)]
    pub(crate) versioning: VersioningFlags,
    /// How to print the outcome.
    #[arg(long, value_enum, default_value = "text")]
    pub(crate) output: EditOutput,
}

fn is_bidi_format_char(character: char) -> bool {
    matches!(
        character,
        '\u{061c}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}'
    )
}

/// A JSON string literal.
fn json_string(text: &str) -> String {
    let mut quoted = String::with_capacity(text.len() + 2);
    quoted.push('"');
    for character in text.chars() {
        match character {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            '\n' => quoted.push_str("\\n"),
            '\r' => quoted.push_str("\\r"),
            '\t' => quoted.push_str("\\t"),
            control if control.is_control() || is_bidi_format_char(control) => {
                let _ = write!(quoted, "\\u{:04x}", control as u32);
            }
            other => quoted.push(other),
        }
    }
    quoted.push('"');
    quoted
}

fn is_valid_json_integer(text: &str) -> bool {
    let digits = text.strip_prefix('-').unwrap_or(text);
    if digits == "0" {
        return true;
    }
    let mut bytes = digits.bytes();
    bytes
        .next()
        .is_some_and(|first| matches!(first, b'1'..=b'9'))
        && bytes.all(|byte| byte.is_ascii_digit())
}

fn is_valid_json_number(text: &str) -> bool {
    let rest = text.strip_prefix('-').unwrap_or(text);
    let (mantissa, exponent) = match rest.find(['e', 'E']) {
        Some(pos) => (&rest[..pos], Some(&rest[pos + 1..])),
        None => (rest, None),
    };
    let (integer, fraction) = match mantissa.split_once('.') {
        Some((int_part, frac_part)) => (int_part, Some(frac_part)),
        None => (mantissa, None),
    };
    let integer_ok = if integer == "0" {
        true
    } else {
        let mut bytes = integer.bytes();
        bytes
            .next()
            .is_some_and(|first| matches!(first, b'1'..=b'9'))
            && bytes.all(|byte| byte.is_ascii_digit())
    };
    let fraction_ok = fraction
        .is_none_or(|frac| !frac.is_empty() && frac.bytes().all(|byte| byte.is_ascii_digit()));
    let exponent_ok = exponent.is_none_or(|exp| {
        let digits = exp.strip_prefix(['+', '-']).unwrap_or(exp);
        !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
    });
    integer_ok && fraction_ok && exponent_ok
}

/// One value of `froe set` in the edit format: validated numbers and
/// booleans as they are (with non-finite doubles encoded as strings), a
/// binary as a file, everything else — including invalid numbers/booleans
/// — as a quoted JSON string so commas cannot inject array elements.
fn value_json(property_type: &str, text: &str) -> String {
    match property_type {
        "Long" => {
            if is_valid_json_integer(text) && text.parse::<i64>().is_ok() {
                text.to_owned()
            } else {
                json_string(text)
            }
        }
        "Double" => match text {
            "NaN" | "Infinity" | "-Infinity" => json_string(text),
            _ if is_valid_json_number(text) && text.parse::<f64>().is_ok_and(f64::is_finite) => {
                text.to_owned()
            }
            _ => json_string(text),
        },
        "Boolean" => match text {
            "true" | "false" => text.to_owned(),
            _ => json_string(text),
        },
        "Binary" => format!("{{\"file\":{}}}", json_string(text)),
        _ => json_string(text),
    }
}

/// The batch line `froe set` stands for.
pub(crate) fn set_line(
    path: &str,
    name: &str,
    property_type: &str,
    values: &[String],
    multiple: bool,
) -> String {
    let value = if multiple {
        let values: Vec<String> = values
            .iter()
            .map(|value| value_json(property_type, value))
            .collect();
        format!("\"values\":[{}]", values.join(","))
    } else {
        format!(
            "\"value\":{}",
            value_json(property_type, values.first().map_or("", String::as_str))
        )
    };
    format!(
        "{{\"op\":\"set\",\"path\":{},\"property\":{},\"value\":{{\"type\":{},{value}}}}}",
        json_string(path),
        json_string(name),
        json_string(property_type)
    )
}

/// The batch line `froe remove` stands for.
pub(crate) fn remove_line(path: &str, property: Option<&str>) -> String {
    match property {
        Some(name) => format!(
            "{{\"op\":\"remove-property\",\"path\":{},\"property\":{}}}",
            json_string(path),
            json_string(name)
        ),
        None => format!("{{\"op\":\"remove-node\",\"path\":{}}}", json_string(path)),
    }
}

/// The batch line `froe move` or `froe copy` stands for.
pub(crate) fn relocation_line(op: &str, from: &str, to: &str) -> String {
    format!(
        "{{\"op\":\"{op}\",\"from\":{},\"to\":{}}}",
        json_string(from),
        json_string(to)
    )
}

/// Parses one-shot lines into operations, reporting a format error.
pub(crate) fn one_shot(line: &str) -> Result<Vec<Operation>, String> {
    parse_operation(line)
        .map(|operation| vec![operation])
        .map_err(|error| error.to_string())
}

/// Reads a batch file (or standard input for `-`), resolving relative
/// binary file paths against the batch file's directory.
pub(crate) fn read_batch(source: &Path) -> Result<Vec<Operation>, String> {
    let (parsed, base) = if source == Path::new("-") {
        let stdin = std::io::stdin();
        (
            parse_batch(stdin.lock()),
            std::env::current_dir().unwrap_or_default(),
        )
    } else {
        let file = std::fs::File::open(source)
            .map_err(|error| format!("{}: {error}", sanitize_terminal_path(source)))?;
        let base = source.parent().map(Path::to_path_buf).unwrap_or_default();
        (parse_batch(BufReader::new(file)), base)
    };
    let mut operations = parsed.map_err(|error| error.to_string())?;
    for operation in &mut operations {
        resolve_files(operation, &base);
    }
    Ok(operations)
}

/// Reads the generated values to reuse from the file `source` (standard
/// input may already carry the batch).
fn read_generated(source: &Path) -> Result<Vec<GeneratedValue>, String> {
    let file = std::fs::File::open(source)
        .map_err(|error| format!("{}: {error}", sanitize_terminal_path(source)))?;
    parse_generated(BufReader::new(file))
        .map_err(|error| format!("{}: {error}", sanitize_terminal_path(source)))
}

/// A property with every relative file source made absolute.
fn resolved(property: &TypedProperty, base: &Path) -> TypedProperty {
    let values: Vec<TypedValue> = property
        .values()
        .iter()
        .map(|value| match value {
            TypedValue::Binary(BinarySource::File(path)) if path.is_relative() => {
                TypedValue::Binary(BinarySource::File(base.join(path)))
            }
            other => other.clone(),
        })
        .collect();
    if property.is_multiple() {
        TypedProperty::multiple(property.property_type(), values)
            .unwrap_or_else(|_| property.clone())
    } else {
        values
            .into_iter()
            .next()
            .map_or_else(|| property.clone(), TypedProperty::single)
    }
}

fn resolve_spec(spec: &mut NodeSpec, base: &Path) {
    for (_, property) in &mut spec.properties {
        *property = resolved(property, base);
    }
    for (_, child) in &mut spec.children {
        resolve_spec(child, base);
    }
}

fn resolve_files(operation: &mut Operation, base: &Path) {
    match operation {
        Operation::Set { property, .. } => *property = resolved(property, base),
        Operation::AddNode { node, .. } => resolve_spec(node, base),
        _ => {}
    }
}

/// Runs an edit. Returns the exit code.
pub(crate) fn run_edit(
    repository: &Path,
    operations: Result<Vec<Operation>, String>,
    flags: &EditFlags,
    reporter: &Reporter,
) -> ExitCode {
    let operations = match operations {
        Ok(operations) => operations,
        Err(error) => {
            eprintln!("froe: {}", sanitize_terminal_text(&error));
            return ExitCode::FAILURE;
        }
    };
    let mut expect_head = None;
    if let Some(text) = &flags.expect_head {
        let Some(record) = froe::journal::parse_record_identifier_text(text) else {
            eprintln!(
                "froe: --expect-head {} is not a record identifier",
                sanitize_terminal_text(text)
            );
            return ExitCode::FAILURE;
        };
        expect_head = Some(record);
    }
    if flags.user.is_empty() {
        eprintln!("froe: --user must name a user id");
        return ExitCode::FAILURE;
    }
    let mut options = EditOptions {
        expect_head,
        user: flags.user.clone(),
        data_store: flags.data_store.as_ref().map(|directory| DataStoreOptions {
            directory: directory.clone(),
            min_record_length: flags.data_store_min_record_length,
            length_in_id: flags.data_store_length_in_id,
        }),
        auto_version: !flags.versioning.no_auto_version,
        ..EditOptions::default()
    };
    if let Some(text) = &flags.now {
        let Some((now, offset)) = parse_now(text) else {
            eprintln!(
                "froe: --now {} is not a JCR date as Oak writes one (yyyy-MM-ddTHH:mm:ss.SSS and Z or \
                 ±hh:mm)",
                sanitize_terminal_text(text)
            );
            return ExitCode::FAILURE;
        };
        options.now = Some(now);
        options.time_zone_offset_minutes = offset;
    }
    if let Some(text) = &flags.time_zone {
        let Some(offset) = parse_time_zone(text) else {
            eprintln!(
                "froe: --time-zone {} is not UTC, Z or ±hh:mm",
                sanitize_terminal_text(text)
            );
            return ExitCode::FAILURE;
        };
        options.time_zone_offset_minutes = offset;
    }
    if let Some(source) = &flags.generated {
        match read_generated(source) {
            Ok(generated) => options.generated = generated,
            Err(error) => {
                eprintln!("froe: --generated {}", sanitize_terminal_text(&error));
                return ExitCode::FAILURE;
            }
        }
    }
    match run_edit_inner(repository, operations, options, flags, reporter) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            reporter.finish();
            eprintln!("froe: {}", sanitize_terminal_text(&error.to_string()));
            ExitCode::FAILURE
        }
    }
}

fn run_edit_inner(
    repository: &Path,
    operations: Vec<Operation>,
    options: EditOptions,
    flags: &EditFlags,
    reporter: &Reporter,
) -> Result<bool, EditError> {
    if flags.dry_run {
        let plan = if flags.generated.is_some() {
            plan_replay(repository, &operations, &options)?
        } else {
            plan_edit(repository, &operations, &options)?
        };
        reporter.finish();
        if let Some(warning) = &plan.apply_warning {
            eprintln!("froe: warning: {}", sanitize_terminal_text(warning));
        }
        print_staged(&plan.staged, flags, plan.apply_warning.as_deref());
        return Ok(true);
    }
    reporter.status(
        "note: the repository must be offline — no Oak instance may be running against it, and \
         the edit holds the repository lock from planning through publication",
    );
    let prepared = if flags.generated.is_some() {
        PreparedEdit::prepare_replay(repository, operations, options)?
    } else {
        PreparedEdit::prepare(repository, operations, options)?
    };
    reporter.finish();
    let staged = &prepared.plan().staged;
    if !has_writes(staged) {
        print_staged(staged, flags, None);
        return Ok(true);
    }
    if flags.yes {
        if flags.output == EditOutput::Text {
            print_changes(staged, &mut Report::Preview);
        }
    } else {
        let mut report = match flags.output {
            EditOutput::Text => Report::Preview,
            EditOutput::Json => Report::Prompt,
        };
        print_changes(staged, &mut report);
        print_effects(staged, false, &mut report);
    }
    let directory = sanitize_terminal_path(&prepared.plan().directory);
    let action = if staged.head_after.is_some() {
        let changes = count_noun(staged.changes.len() as u64, "change", "changes");
        format!("about to apply {changes} in {directory}")
    } else {
        format!("about to update the data store for {directory} without moving the head")
    };
    let answer = confirm(
        &action,
        Confirmation::from_assume_yes_flag(flags.yes),
        reporter,
    );
    if answer != PromptAnswer::Yes {
        report_cancelled("edit", answer);
        return Ok(false);
    }
    let outcome = prepared.apply()?;
    print_staged(&outcome.staged, flags, None);
    Ok(true)
}

// Oak creates records even for values removed before the save. In-memory
// ids encode the bytes themselves and produce neither a file nor a tracker line.
fn created_records(staged: &StagedBatch) -> impl Iterator<Item = &str> {
    staged
        .created_binaries
        .iter()
        .map(String::as_str)
        .filter(|identifier| !identifier.starts_with("0x"))
}

fn has_writes(staged: &StagedBatch) -> bool {
    staged.head_after.is_some() || created_records(staged).next().is_some()
}

fn scope_name(before: bool, after: bool, scope: ChangeScope) -> &'static str {
    match (scope, before, after) {
        (ChangeScope::Node, _, _) => "changed",
        (ChangeScope::Subtree, false, true) => "added",
        (ChangeScope::Subtree, true, false) => "removed",
        (ChangeScope::Subtree, _, _) => "replaced",
    }
}

fn print_changes(staged: &StagedBatch, report: &mut Report) {
    for change in &staged.changes {
        report.line(format_args!(
            "{:<9}{}",
            scope_name(
                change.before.is_some(),
                change.after.is_some(),
                change.scope
            ),
            sanitize_terminal_text(change.path.as_str())
        ));
    }
}

/// Prints a dry run, a no-op or the applied batch, including storage-only writes.
fn print_staged(staged: &StagedBatch, flags: &EditFlags, warning: Option<&str>) {
    let published = staged.head_after.filter(|_| !flags.dry_run);
    let mut report = match published {
        Some(head) => Report::Completed(format!("edit committed at {head}")),
        None if !flags.dry_run && has_writes(staged) => Report::Completed(format!(
            "data store updated, head unchanged at {}",
            staged.head_before
        )),
        None => Report::Preview,
    };
    if flags.output == EditOutput::Json {
        report.line(format_args!(
            "{}",
            json_report(staged, published, flags.dry_run, warning)
        ));
        return;
    }
    if !has_writes(staged) {
        // What Oak reports without writing — members it skipped, an
        // impersonation not granted — is an outcome even then.
        print_users(staged, &mut report);
        report.line(format_args!(
            "nothing to do: every operation leaves the content as it is"
        ));
        return;
    }
    if flags.dry_run {
        print_changes(staged, &mut report);
    }
    // Interactive text mode already showed these effects under the lock.
    if flags.dry_run || flags.yes {
        print_effects(staged, flags.dry_run, &mut report);
    }
    let before = staged.head_before;
    match published {
        Some(head) => report.line(format_args!("head moved: {before} -> {head}")),
        None if flags.dry_run => report.line(format_args!(
            "dry-run: repository was not modified (head {before})"
        )),
        None => report.line(format_args!("data store updated, head unchanged: {before}")),
    }
}

fn print_effects(staged: &StagedBatch, dry_run: bool, report: &mut Report) {
    for delta in &staged.index.maintained {
        if delta.added.is_empty() && delta.removed.is_empty() {
            continue;
        }
        report.line(format_args!(
            "index    {}: {} added, {} removed",
            sanitize_terminal_text(&delta.path),
            delta.added.len(),
            delta.removed.len()
        ));
        if dry_run {
            for entry in &delta.removed {
                report.line(format_args!(
                    "  - {} {}",
                    sanitize_terminal_text(&entry.key),
                    sanitize_terminal_text(&entry.path)
                ));
            }
            for entry in &delta.added {
                report.line(format_args!(
                    "  + {} {}",
                    sanitize_terminal_text(&entry.key),
                    sanitize_terminal_text(&entry.path)
                ));
            }
        }
    }
    for (path, lane) in &staged.index.on_lane {
        report.line(format_args!(
            "lane     {} catches up on lane {}",
            sanitize_terminal_text(path),
            sanitize_terminal_text(lane)
        ));
    }
    print_index_lifecycle(staged, report);
    print_binaries(staged, report);
    for event in &staged.versioning {
        let detail = event
            .detail
            .as_deref()
            .map(|detail| format!(" {}", sanitize_terminal_text(detail)))
            .unwrap_or_default();
        report.line(format_args!(
            "version  {} {}{detail}",
            event.kind.name(),
            sanitize_terminal_text(&event.path)
        ));
    }
    print_permissions(staged, report);
    print_users(staged, report);
    // Keep replay values on stdout. The JSON prompt only needs the count.
    if matches!(report, Report::Prompt) && !staged.generated.is_empty() {
        report.line(format_args!(
            "generated {}",
            count_noun(staged.generated.len() as u64, "value", "values")
        ));
        return;
    }
    for value in &staged.generated {
        let property = if value.property.is_empty() {
            String::new()
        } else {
            format!("/@{}", sanitize_terminal_text(&value.property))
        };
        report.line(format_args!(
            "generated {}{property} {}: {}",
            sanitize_terminal_text(value.path.as_str()),
            value.kind.name(),
            sanitize_terminal_text(&value.value)
        ));
    }
}

fn print_binaries(staged: &StagedBatch, report: &mut crate::mutation::Report) {
    for identifier in created_records(staged) {
        report.line(format_args!(
            "data store record {}",
            sanitize_terminal_text(identifier)
        ));
    }
    for binary in &staged.binaries {
        let stored = binary
            .blob_identifier
            .as_deref()
            .map(|identifier| format!(", blob {}", sanitize_terminal_text(identifier)))
            .unwrap_or_default();
        report.line(format_args!(
            "binary   {}/@{}: {} bytes, crc32 {:08x}{stored}",
            sanitize_terminal_text(binary.path.as_str()),
            sanitize_terminal_text(&binary.property),
            binary.length,
            binary.crc32
        ));
    }
}

/// The rebuilds the commit makes, each a traversal of its owner's
/// subtree, and what `IndexUpdate` writes into definitions.
fn print_index_lifecycle(staged: &StagedBatch, report: &mut crate::mutation::Report) {
    for rebuilt in &staged.index.rebuilt {
        report.line(format_args!(
            "rebuild  {} over {}: {} nodes traversed, {} entries",
            sanitize_terminal_text(&rebuilt.path),
            sanitize_terminal_text(&rebuilt.owner),
            rebuilt.nodes_visited,
            rebuilt.entries
        ));
    }
    for action in &staged.index.actions {
        report.line(format_args!(
            "index    {}: {}",
            sanitize_terminal_text(&action.path),
            sanitize_terminal_text(&action.action)
        ));
    }
}

/// The `rebuilds` and `index_actions` arrays of the JSON report.
fn json_index_lifecycle(json: &mut String, staged: &StagedBatch) {
    json.push_str(",\"rebuilds\":[");
    for (index, rebuilt) in staged.index.rebuilt.iter().enumerate() {
        if index > 0 {
            json.push(',');
        }
        let _ = write!(
            json,
            "{{\"path\":{},\"owner\":{},\"nodes_visited\":{},\"entries\":{}}}",
            json_string(&rebuilt.path),
            json_string(&rebuilt.owner),
            rebuilt.nodes_visited,
            rebuilt.entries
        );
    }
    json.push_str("],\"index_actions\":[");
    for (index, action) in staged.index.actions.iter().enumerate() {
        if index > 0 {
            json.push(',');
        }
        let _ = write!(
            json,
            "{{\"path\":{},\"action\":{}}}",
            json_string(&action.path),
            json_string(&action.action)
        );
    }
    json.push(']');
}

/// Record creation and binary values saved in the tree are separate effects.
fn json_binaries(json: &mut String, staged: &StagedBatch) {
    json.push_str(",\"created_binaries\":[");
    for (index, identifier) in created_records(staged).enumerate() {
        if index > 0 {
            json.push(',');
        }
        json.push_str(&json_string(identifier));
    }
    json.push(']');
    json.push_str(",\"binaries\":[");
    for (index, binary) in staged.binaries.iter().enumerate() {
        if index > 0 {
            json.push(',');
        }
        let _ = write!(
            *json,
            "{{\"path\":{},\"property\":{},\"length\":{},\"crc32\":\"{:08x}\",\"blob_id\":{}}}",
            json_string(binary.path.as_str()),
            json_string(&binary.property),
            binary.length,
            binary.crc32,
            binary
                .blob_identifier
                .as_deref()
                .map_or_else(|| "null".to_owned(), json_string)
        );
    }
    json.push(']');
}

/// What `PermissionHook` wrote into the permission store: one line per
/// principal and access-controlled path (`write-access-control.md` §3).
fn print_permissions(staged: &StagedBatch, report: &mut crate::mutation::Report) {
    for change in &staged.permissions {
        let path = if change.path.is_empty() {
            "(repository)"
        } else {
            change.path.as_str()
        };
        let entries = match change.kind {
            froe::writer::content_edit::PermissionChangeKind::Written => {
                format!(": {} entries", change.entries)
            }
            froe::writer::content_edit::PermissionChangeKind::Removed => String::new(),
        };
        report.line(format_args!(
            "permission {} {} at {}{entries}",
            change.kind.name(),
            sanitize_terminal_text(&change.principal),
            sanitize_terminal_text(path)
        ));
    }
}

/// What the user-management calls reported (`write-user-management.md`
/// §9): one line per creation, removal, and call Oak answered without
/// writing.
fn print_users(staged: &StagedBatch, report: &mut crate::mutation::Report) {
    for event in &staged.users {
        let detail = event
            .detail
            .as_deref()
            .map(|detail| format!(" {}", sanitize_terminal_text(detail)))
            .unwrap_or_default();
        report.line(format_args!(
            "user     {} {} at {}{detail}",
            event.kind.name(),
            sanitize_terminal_text(&event.id),
            sanitize_terminal_text(&event.path)
        ));
    }
}

/// The JSON `users` array: what the user-management calls reported.
fn json_users(json: &mut String, staged: &StagedBatch) {
    json.push_str(",\"users\":[");
    for (index, event) in staged.users.iter().enumerate() {
        if index > 0 {
            json.push(',');
        }
        let detail = event
            .detail
            .as_deref()
            .map_or_else(|| "null".to_owned(), json_string);
        let _ = write!(
            json,
            "{{\"kind\":{},\"id\":{},\"path\":{},\"detail\":{detail}}}",
            json_string(event.kind.name()),
            json_string(&event.id),
            json_string(&event.path)
        );
    }
    json.push(']');
}

/// The JSON `permissions` array: what `PermissionHook` wrote and removed.
fn json_permissions(json: &mut String, staged: &StagedBatch) {
    json.push_str(",\"permissions\":[");
    for (index, change) in staged.permissions.iter().enumerate() {
        if index > 0 {
            json.push(',');
        }
        let _ = write!(
            json,
            "{{\"kind\":{},\"principal\":{},\"path\":{},\"entries\":{}}}",
            json_string(change.kind.name()),
            json_string(&change.principal),
            json_string(&change.path),
            change.entries
        );
    }
    json.push(']');
}

/// The JSON `versioning` array: what versioning did, in commit order.
fn json_versioning(json: &mut String, staged: &StagedBatch) {
    json.push_str(",\"versioning\":[");
    for (index, event) in staged.versioning.iter().enumerate() {
        if index > 0 {
            json.push(',');
        }
        let detail = event
            .detail
            .as_deref()
            .map_or_else(|| "null".to_owned(), json_string);
        let _ = write!(
            json,
            "{{\"kind\":{},\"path\":{},\"detail\":{detail}}}",
            json_string(event.kind.name()),
            json_string(&event.path)
        );
    }
    json.push(']');
}

fn json_report(
    staged: &StagedBatch,
    published: Option<froe::segment::record::RecordIdentifier>,
    dry_run: bool,
    warning: Option<&str>,
) -> String {
    let mut json = String::from("{");
    let _ = write!(
        json,
        "\"dry_run\":{dry_run},\"head_before\":\"{}\"",
        staged.head_before
    );
    if let Some(head) = published {
        let _ = write!(json, ",\"head_after\":\"{head}\"");
    } else {
        json.push_str(",\"head_after\":null");
    }
    // A staging record belongs to a temporary writer and cannot identify
    // the future commit. Retain the key for consumers of earlier reports.
    let _ = write!(
        json,
        ",\"would_change\":{},\"would_write_storage\":{},\"planned_head\":null",
        staged.head_after.is_some(),
        has_writes(staged)
    );
    json.push_str(",\"apply_warning\":");
    json.push_str(&warning.map_or_else(|| "null".to_owned(), json_string));
    json.push_str(",\"changes\":[");
    for (index, change) in staged.changes.iter().enumerate() {
        if index > 0 {
            json.push(',');
        }
        let _ = write!(
            json,
            "{{\"path\":{},\"change\":\"{}\"}}",
            json_string(change.path.as_str()),
            scope_name(
                change.before.is_some(),
                change.after.is_some(),
                change.scope
            )
        );
    }
    json.push_str("],\"indexes\":[");
    for (index, delta) in staged.index.maintained.iter().enumerate() {
        if index > 0 {
            json.push(',');
        }
        let entries = |entries: &[froe::writer::content_edit::IndexEntry]| {
            entries
                .iter()
                .map(|entry| format!("[{},{}]", json_string(&entry.key), json_string(&entry.path)))
                .collect::<Vec<_>>()
                .join(",")
        };
        let _ = write!(
            json,
            "{{\"path\":{},\"added\":[{}],\"removed\":[{}]}}",
            json_string(&delta.path),
            entries(&delta.added),
            entries(&delta.removed)
        );
    }
    json.push_str("],\"lanes\":[");
    for (index, (path, lane)) in staged.index.on_lane.iter().enumerate() {
        if index > 0 {
            json.push(',');
        }
        let _ = write!(
            json,
            "{{\"path\":{},\"lane\":{}}}",
            json_string(path),
            json_string(lane)
        );
    }
    json.push(']');
    json_index_lifecycle(&mut json, staged);
    json_binaries(&mut json, staged);
    json_versioning(&mut json, staged);
    json_permissions(&mut json, staged);
    json_users(&mut json, staged);
    json.push_str(",\"generated\":[");
    for (index, value) in staged.generated.iter().enumerate() {
        if index > 0 {
            json.push(',');
        }
        let _ = write!(
            json,
            "{{\"path\":{},\"property\":{},\"kind\":{},\"value\":{}}}",
            json_string(value.path.as_str()),
            json_string(&value.property),
            json_string(value.kind.name()),
            json_string(&value.value)
        );
    }
    json.push_str("]}");
    json
}

#[cfg(test)]
mod tests {
    use super::{json_string, one_shot, set_line};

    #[test]
    fn json_string_escapes_c1_controls_and_bidi_characters() {
        let encoded = json_string("a\u{007f}\u{009b}\u{202e}\u{2066}b");
        assert_eq!(encoded, r#""a\u007f\u009b\u202e\u2066b""#);
    }

    #[test]
    fn set_line_accepts_special_doubles_and_rejects_json_injection() {
        for special in ["NaN", "Infinity", "-Infinity"] {
            let line = set_line("/content/page", "d", "Double", &[special.to_owned()], false);
            one_shot(&line).unwrap_or_else(|error| panic!("{special} failed: {error}"));
        }

        let injected = set_line("/content/page", "d", "Double", &["1, 2".to_owned()], true);
        let err = one_shot(&injected).expect_err("comma injection must be rejected");
        assert!(err.contains("not a double"), "unexpected error: {err}");

        let injected_long = set_line("/content/page", "l", "Long", &["1, 2".to_owned()], true);
        assert!(one_shot(&injected_long).is_err());

        let injected_bool = set_line(
            "/content/page",
            "b",
            "Boolean",
            &["true, false".to_owned()],
            true,
        );
        assert!(one_shot(&injected_bool).is_err());
    }
}
