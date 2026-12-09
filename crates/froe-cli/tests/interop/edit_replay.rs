//! Replaying one batch on both sides: Oak through the edit probe first,
//! then froe on its own copy with every value Oak drew passed in through
//! `--generated`, so the two stores can be compared byte for byte.
//!
//! froe's dry run names every value the batch generates — by node,
//! property and kind — and each is looked up in Oak's node store at the
//! same item (an authorizable's random path mapped through its ID) until
//! the pinned dry run asks for nothing more. A batch Oak refuses must be
//! refused by froe too, with the head unmoved.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use froe::writer::content_edit::{GeneratedKind, GeneratedValue, parse_generated};

use super::*;

/// What a case expects of both sides.
#[derive(Clone, Debug)]
pub(crate) enum Expect {
    /// Oak saves it and froe publishes it.
    Saved,
    /// Oak refuses it, naming `oak`, and froe refuses it, naming `froe`.
    Refused {
        oak: &'static str,
        froe: &'static str,
    },
    /// Whatever Oak does, froe does: a save compared, or a refusal.
    Either,
    /// froe refuses by decision (a rule Oak has no counterpart for); Oak is
    /// not asked.
    FroeRefuses(&'static str),
}

/// The context every case runs in: Oak's port, froe's copy, a directory
/// for the batches, and what each case did.
pub(crate) struct Runner {
    pub(crate) port: u16,
    pub(crate) store: PathBuf,
    pub(crate) work: PathBuf,
    /// One line per case: its ID and outcome.
    pub(crate) log: Vec<String>,
    /// Versionable paths whose version API answers are compared at the end.
    pub(crate) versionables: Vec<String>,
    /// The path of every authorizable a saved case created, by ID.
    pub(crate) authorizables: std::collections::BTreeMap<String, String>,
    /// Refusals whose wording differs from the expectation: reported at
    /// the end, so one run shows them all.
    pub(crate) findings: Vec<String>,
}

/// One case: its batch, the version calls Oak makes around it, and froe's
/// extra flags.
pub(crate) struct Case {
    id: String,
    batch: String,
    before: Vec<(&'static str, String)>,
    after: Vec<(&'static str, String)>,
    flags: Vec<&'static str>,
    expect: Expect,
}

impl Case {
    /// A case both sides save.
    pub(crate) fn saved(id: &str, lines: &[String]) -> Self {
        Self {
            id: id.to_owned(),
            batch: lines.join("\n") + "\n",
            before: Vec::new(),
            after: Vec::new(),
            flags: Vec::new(),
            expect: Expect::Saved,
        }
    }

    /// A case both sides refuse.
    pub(crate) fn refused(
        id: &str,
        lines: &[String],
        oak: &'static str,
        froe: &'static str,
    ) -> Self {
        Self {
            expect: Expect::Refused { oak, froe },
            ..Self::saved(id, lines)
        }
    }

    /// A case whose outcome Oak decides: froe must follow it.
    pub(crate) fn either(id: &str, lines: &[String]) -> Self {
        Self {
            expect: Expect::Either,
            ..Self::saved(id, lines)
        }
    }

    /// A batch froe refuses by decision, naming `rule`.
    pub(crate) fn decided(id: &str, lines: &[String], rule: &'static str) -> Self {
        Self {
            expect: Expect::FroeRefuses(rule),
            ..Self::saved(id, lines)
        }
    }

    /// The hand-derived automatic-versioning sequence: Oak's version calls
    /// before the content operations and after their save.
    pub(crate) fn versioning(
        mut self,
        before: &[(&'static str, &str)],
        after: &[(&'static str, &str)],
    ) -> Self {
        self.before = before
            .iter()
            .map(|(op, path)| (*op, (*path).to_owned()))
            .collect();
        self.after = after
            .iter()
            .map(|(op, path)| (*op, (*path).to_owned()))
            .collect();
        self
    }

    /// An extra flag for `froe apply`.
    pub(crate) fn flag(mut self, flag: &'static str) -> Self {
        self.flags.push(flag);
        self
    }
}

impl Runner {
    /// Records a finding the run reports at its end, and shows it now.
    fn finding(&mut self, line: String) {
        eprintln!("  FINDING {line}");
        self.findings.push(line);
    }

    /// Records one case's outcome, and shows it as the run goes.
    fn note(&mut self, line: String) {
        eprintln!("  case {line}");
        self.log.push(line);
    }

    /// Runs `case` on both sides.
    pub(crate) fn run(&mut self, case: &Case) {
        let started = Instant::now();
        let directory = self.work.join("cases");
        std::fs::create_dir_all(&directory).expect("create the case directory");
        let batch = directory.join(format!("{}.jsonl", case.id));
        std::fs::write(&batch, &case.batch).expect("write the case batch");
        if let Expect::FroeRefuses(rule) = case.expect {
            let head = froe_head(&self.store);
            let stderr = froe_refusal(&self.store, &batch, &case.flags);
            if !stderr.contains(rule) {
                self.finding(format!(
                    "{}: froe refused with {stderr:?}, not {rule}",
                    case.id
                ));
            }
            assert_eq!(
                froe_head(&self.store),
                head,
                "{}: a refusal moved the head",
                case.id
            );
            self.note(format!("{} refused by froe's decision {rule}", case.id));
            return;
        }
        let probe = probe_batch(&case.batch, &case.before, &case.after);
        let oak = oak_run(self.port, &probe);
        let expect = match (&case.expect, &oak.refusal) {
            (Expect::Either, None) => Expect::Saved,
            (Expect::Either, Some(_)) => Expect::Refused { oak: "", froe: "" },
            (expect, _) => expect.clone(),
        };
        match &expect {
            Expect::Either | Expect::FroeRefuses(_) => unreachable!("decided above"),
            Expect::Saved => {
                if let Some(refusal) = &oak.refusal {
                    // Neither side moves: the run goes on, and fails at the end.
                    self.finding(format!(
                        "{}: Oak refused a batch it should save: {refusal}\n{}",
                        case.id, case.batch
                    ));
                    return;
                }
                let outcome = self.apply_pinned(case, &batch, &oak);
                for (id, path) in &oak.created {
                    self.authorizables.insert(id.clone(), path.clone());
                }
                assert_versioning(case, &outcome);
                assert_reports(case, &oak, &outcome);
                self.note(format!("{} saved ({:?})", case.id, started.elapsed()));
            }
            Expect::Refused {
                oak: expected_oak,
                froe: expected_froe,
            } => {
                let refusal = oak.refusal.as_deref().unwrap_or_else(|| {
                    panic!(
                        "{}: Oak saved a batch it should refuse:\n{}",
                        case.id, case.batch
                    )
                });
                if !refusal.contains(expected_oak) {
                    self.finding(format!(
                        "{}: Oak refused with {refusal:?}, not {expected_oak:?}",
                        case.id
                    ));
                }
                let head = froe_head(&self.store);
                let stderr = froe_refusal(&self.store, &batch, &case.flags);
                if !stderr.contains(expected_froe) {
                    self.finding(format!(
                        "{}: froe refused with {stderr:?}, not {expected_froe:?} (Oak: {refusal})",
                        case.id
                    ));
                }
                assert_eq!(
                    froe_head(&self.store),
                    head,
                    "{}: a refusal moved the head",
                    case.id
                );
                self.note(format!(
                    "{} refused by both (Oak: {}; froe: {})",
                    case.id,
                    first_line(refusal),
                    first_line(&stderr)
                ));
            }
        }
    }

    /// The path of an authorizable a case created.
    pub(crate) fn authorizable(&self, id: &str) -> String {
        self.authorizables
            .get(id)
            .unwrap_or_else(|| panic!("no case created {id}"))
            .clone()
    }

    /// A value Oak holds now, read from its node store.
    pub(crate) fn oak_value(&self, path: &str, property: &str) -> String {
        oak_read(self.port, &[(path.to_owned(), property.to_owned())])
            .remove(0)
            .and_then(|mut values| (values.len() == 1).then(|| values.remove(0)))
            .unwrap_or_else(|| panic!("Oak holds no single {path}/@{property}"))
    }

    /// froe's dry runs until every value Oak drew is pinned, then the
    /// apply; returns the apply's JSON outcome.
    fn apply_pinned(&self, case: &Case, batch: &Path, oak: &OakRun) -> Json {
        let pins_file = batch.with_extension("generated.jsonl");
        let mut pins: Vec<GeneratedValue> = Vec::new();
        for round in 0.. {
            assert!(round < 6, "{}: the pins never settled", case.id);
            write_pins(&pins_file, &pins);
            let outcome = froe_outcome(
                &self.store,
                batch,
                &pins_file,
                !pins.is_empty(),
                &case.flags,
                true,
            );
            let wanted = pinnable(&outcome, oak, self.port);
            if wanted == pins {
                break;
            }
            pins = wanted;
        }
        let head = froe_head(&self.store);
        let outcome = froe_outcome(
            &self.store,
            batch,
            &pins_file,
            !pins.is_empty(),
            &case.flags,
            false,
        );
        let moved = froe_head(&self.store) != head;
        let changed = !outcome.get("changes").as_array().is_empty();
        assert!(
            moved || !changed,
            "{}: froe reported changes but did not move the head",
            case.id
        );
        outcome
    }
}

fn first_line(text: &str) -> &str {
    text.lines()
        .find(|line| !line.trim().is_empty() && !line.starts_with("froe: note:"))
        .unwrap_or("")
        .trim()
}

/// Runs `froe apply` expecting a refusal; returns its standard error.
fn froe_refusal(store: &Path, batch: &Path, flags: &[&str]) -> String {
    let mut arguments = vec![
        "apply",
        store.to_str().unwrap(),
        batch.to_str().unwrap(),
        "--yes",
        "--now",
        "2026-01-01T00:00:00.000Z",
    ];
    arguments.extend_from_slice(flags);
    froe_failure(&arguments)
}

/// `froe apply --output json`, dry or not, with the pins when there are any.
fn froe_outcome(
    store: &Path,
    batch: &Path,
    pins: &Path,
    pinned: bool,
    flags: &[&str],
    dry_run: bool,
) -> Json {
    let mut arguments = vec![
        "apply",
        store.to_str().unwrap(),
        batch.to_str().unwrap(),
        "--output",
        "json",
    ];
    arguments.push(if dry_run { "--dry-run" } else { "--yes" });
    if pinned {
        arguments.push("--generated");
        arguments.push(pins.to_str().unwrap());
    }
    arguments.extend_from_slice(flags);
    Json::parse(&froe(&arguments))
}

fn json_string(text: &str) -> String {
    let mut out = String::from("\"");
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            character if u32::from(character) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", u32::from(character));
            }
            character => out.push(character),
        }
    }
    out.push('"');
    out
}

fn write_pins(file: &Path, pins: &[GeneratedValue]) {
    let mut text = String::new();
    for pin in pins {
        let _ = writeln!(
            text,
            "{{\"path\":{},\"property\":{},\"kind\":{},\"value\":{}}}",
            json_string(pin.path.as_str()),
            json_string(&pin.property),
            json_string(pin.kind.name()),
            json_string(&pin.value)
        );
    }
    std::fs::write(file, text).expect("write the pins");
}

/// froe's path of an authorizable mapped to Oak's, through the IDs both
/// sides created.
fn path_mapper(outcome: &Json, oak: &OakRun) -> Vec<(String, String)> {
    outcome
        .get("users")
        .as_array()
        .iter()
        .filter(|event| event.get("kind").as_str() == "created")
        .filter_map(|event| {
            let id = event.get("id").as_str();
            oak.created
                .iter()
                .find(|(created, _)| created == id)
                .map(|(_, oak_path)| (event.get("path").as_str().to_owned(), oak_path.clone()))
        })
        .collect()
}

fn mapped(path: &str, mapping: &[(String, String)]) -> String {
    for (from, to) in mapping {
        if path == from {
            return to.clone();
        }
        if let Some(rest) = path.strip_prefix(from.as_str())
            && rest.starts_with('/')
        {
            return format!("{to}{rest}");
        }
    }
    path.to_owned()
}

/// Every generated value of the outcome that Oak holds an answer for, as
/// a pin: the value Oak stored at the same item.
fn pinnable(outcome: &Json, oak: &OakRun, port: u16) -> Vec<GeneratedValue> {
    let generated = parse_generated(std::io::Cursor::new(outcome.text.clone()))
        .expect("froe's outcome parses as generated values");
    let mapping = path_mapper(outcome, oak);
    let items: Vec<(String, String)> = generated
        .iter()
        .map(|value| {
            let path = mapped(value.path.as_str(), &mapping);
            let property = match value.kind {
                GeneratedKind::NodeName => "rep:authorizableId".to_owned(),
                _ => value.property.clone(),
            };
            (path, property)
        })
        .collect();
    let answers = oak_read(port, &items);
    let mut pins = Vec::new();
    let mut names_resolved = true;
    for (value, ((path, _), answer)) in generated.iter().zip(items.iter().zip(answers)) {
        let Some(mut answer) = answer.filter(|answer| answer.len() == 1) else {
            if value.kind == GeneratedKind::NodeName {
                names_resolved = false;
            }
            continue;
        };
        let stored = answer.remove(0);
        let pinned = match value.kind {
            // Node names are taken in order, so only an unbroken prefix of
            // them can be pinned.
            GeneratedKind::NodeName if !names_resolved => continue,
            GeneratedKind::NodeName => path.rsplit('/').next().unwrap_or_default().to_owned(),
            GeneratedKind::Salt => match stored
                .strip_prefix("{SHA-256}")
                .and_then(|rest| rest.split('-').next())
            {
                Some(salt) => salt.to_owned(),
                None => continue,
            },
            _ => stored,
        };
        pins.push(GeneratedValue {
            path: froe::writer::content_edit::ContentPath::parse(path)
                .expect("a mapped path is a content path"),
            property: value.property.clone(),
            kind: value.kind,
            value: pinned,
        });
    }
    pins
}

/// froe's check-outs and check-ins equal the hand-derived sequence.
fn assert_versioning(case: &Case, outcome: &Json) {
    if case.before.is_empty() && case.after.is_empty() {
        return;
    }
    let mut expected = Vec::new();
    for (op, path) in case.before.iter().chain(&case.after) {
        match *op {
            "checkpoint" => {
                expected.push(format!("checkin {path}"));
                expected.push(format!("checkout {path}"));
            }
            op => expected.push(format!("{op} {path}")),
        }
    }
    let actual: Vec<String> = outcome
        .get("versioning")
        .as_array()
        .iter()
        .filter(|event| matches!(event.get("kind").as_str(), "checkin" | "checkout"))
        .map(|event| {
            format!(
                "{} {}",
                event.get("kind").as_str(),
                event.get("path").as_str()
            )
        })
        .collect();
    assert_eq!(
        actual, expected,
        "{}: froe's automatic versioning is not the hand-derived sequence",
        case.id
    );
}

/// What Oak's user manager reported without failing, froe reports too.
fn assert_reports(case: &Case, oak: &OakRun, outcome: &Json) {
    let mut expected = BTreeSet::new();
    for report in &oak.reports {
        let mut fields = report.splitn(3, ' ');
        let (kind, id, detail) = (
            fields.next().unwrap_or_default(),
            fields.next().unwrap_or_default(),
            fields.next().unwrap_or_default(),
        );
        match (kind, detail) {
            ("members-not-added" | "members-not-removed", "") => {}
            ("members-not-added" | "members-not-removed", members) => {
                let mut members: Vec<&str> = members.split(',').collect();
                members.sort_unstable();
                expected.insert(format!("{kind} {id} {}", members.join(",")));
            }
            ("grant-impersonation", "false") => {
                expected.insert(format!("impersonation-not-granted {id}"));
            }
            ("revoke-impersonation", "false") => {
                expected.insert(format!("impersonation-not-revoked {id}"));
            }
            ("remove-authorizable-property", "false") => {
                expected.insert(format!("property-absent {id}"));
            }
            _ => {}
        }
    }
    let actual: BTreeSet<String> = outcome
        .get("users")
        .as_array()
        .iter()
        .filter_map(|event| {
            let kind = event.get("kind").as_str();
            let id = event.get("id").as_str();
            match kind {
                "members-not-added" | "members-not-removed" => {
                    let mut members: Vec<&str> = event.get("detail").as_str().split(',').collect();
                    members.sort_unstable();
                    Some(format!("{kind} {id} {}", members.join(",")))
                }
                "impersonation-not-granted" | "impersonation-not-revoked" | "property-absent" => {
                    Some(format!("{kind} {id}"))
                }
                _ => None,
            }
        })
        .collect();
    assert_eq!(
        actual, expected,
        "{}: froe reports differently from Oak's user manager",
        case.id
    );
}

// ---------------------------------------------------------------------------
// A minimal JSON reader for froe's outcome.
// ---------------------------------------------------------------------------

/// A parsed JSON value, with the text it came from.
#[derive(Clone, Debug, Default)]
pub(crate) struct Json {
    value: Value,
    text: String,
}

#[derive(Clone, Debug, Default)]
enum Value {
    #[default]
    Null,
    Scalar(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}

static NULL: Json = Json {
    value: Value::Null,
    text: String::new(),
};

impl Json {
    pub(crate) fn parse(text: &str) -> Json {
        let bytes: Vec<char> = text.trim().chars().collect();
        let mut at = 0;
        let value = parse_value(&bytes, &mut at);
        Json {
            text: text.trim().to_owned(),
            ..value
        }
    }

    pub(crate) fn get(&self, key: &str) -> &Json {
        match &self.value {
            Value::Object(entries) => entries
                .iter()
                .find(|(name, _)| name == key)
                .map_or(&NULL, |(_, value)| value),
            _ => &NULL,
        }
    }

    pub(crate) fn as_array(&self) -> &[Json] {
        match &self.value {
            Value::Array(items) => items,
            _ => &[],
        }
    }

    pub(crate) fn as_str(&self) -> &str {
        match &self.value {
            Value::Scalar(text) => text,
            _ => "",
        }
    }
}

fn skip_space(text: &[char], at: &mut usize) {
    while *at < text.len() && text[*at].is_whitespace() {
        *at += 1;
    }
}

fn parse_value(text: &[char], at: &mut usize) -> Json {
    skip_space(text, at);
    let value = match text[*at] {
        '{' => {
            *at += 1;
            let mut entries = Vec::new();
            loop {
                skip_space(text, at);
                if text[*at] == '}' {
                    *at += 1;
                    break;
                }
                let key = parse_string(text, at);
                skip_space(text, at);
                *at += 1; // ':'
                entries.push((key, parse_value(text, at)));
                skip_space(text, at);
                if text[*at] == ',' {
                    *at += 1;
                }
            }
            Value::Object(entries)
        }
        '[' => {
            *at += 1;
            let mut items = Vec::new();
            loop {
                skip_space(text, at);
                if text[*at] == ']' {
                    *at += 1;
                    break;
                }
                items.push(parse_value(text, at));
                skip_space(text, at);
                if text[*at] == ',' {
                    *at += 1;
                }
            }
            Value::Array(items)
        }
        '"' => Value::Scalar(parse_string(text, at)),
        _ => {
            let start = *at;
            while *at < text.len()
                && !matches!(text[*at], ',' | '}' | ']')
                && !text[*at].is_whitespace()
            {
                *at += 1;
            }
            let word: String = text[start..*at].iter().collect();
            if word == "null" {
                Value::Null
            } else {
                Value::Scalar(word)
            }
        }
    };
    Json {
        value,
        text: String::new(),
    }
}

fn parse_string(text: &[char], at: &mut usize) -> String {
    *at += 1; // the opening quote
    let mut out = String::new();
    while text[*at] != '"' {
        if text[*at] == '\\' {
            *at += 1;
            match text[*at] {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'r' => out.push('\r'),
                'b' => out.push('\u{8}'),
                'f' => out.push('\u{c}'),
                'u' => {
                    let hex: String = text[*at + 1..*at + 5].iter().collect();
                    *at += 4;
                    let unit = u32::from_str_radix(&hex, 16).expect("a \\u escape");
                    if (0xD800..0xDC00).contains(&unit) && text.get(*at + 1) == Some(&'\\') {
                        let low: String = text[*at + 3..*at + 7].iter().collect();
                        let low = u32::from_str_radix(&low, 16).expect("a low surrogate");
                        *at += 6;
                        let code = 0x10000 + ((unit - 0xD800) << 10) + (low - 0xDC00);
                        out.push(char::from_u32(code).unwrap_or('\u{fffd}'));
                    } else {
                        out.push(char::from_u32(unit).unwrap_or('\u{fffd}'));
                    }
                }
                other => out.push(other),
            }
        } else {
            out.push(text[*at]);
        }
        *at += 1;
    }
    *at += 1;
    out
}

// ---------------------------------------------------------------------------
// The comparison scope.
// ---------------------------------------------------------------------------

/// What a digest line must name to be compared: the edited content and
/// root-level definitions, version storage, the permission store, users
/// and groups, the registries and new `/jcr:system` children — and every
/// index entry naming one of them.
const SCOPE: &[&str] = &[
    "froe-edits",
    "jcr:versionStorage",
    "rep:permissionStore",
    // A value naming an authorizable (`/home/...` as a path value).
    ":/home/",
    "jcr:nodeTypes",
    "rep:namespaces",
    "rep:privileges",
    "/jcr:system/froe",
    "/rep:policy",
    "/rep:repoPolicy",
];

/// Every in-scope digest line of `store`, `:count_*` removed.
pub(crate) fn scoped_lines(store: &Path) -> BTreeSet<String> {
    digest_store(store)
        .lines()
        .filter(|line| !line.starts_with("#checkpoint"))
        // The async lane's approximate counts, which Oak's booted lane
        // updates on its own; and `/content`, whose child order Sling's
        // content loader rewrites on every boot.
        .filter(|line| !line.starts_with("/oak:index/counter/") && !line.starts_with("/content\t"))
        // A synchronous Lucene definition's files, which carry Oak's random
        // `uniqueKey` and commit times: compared by enumeration instead.
        .filter(|line| {
            !crate::content_edit_lucene::is_synchronous_index_data(
                line.split('\t').next().unwrap_or_default(),
            )
        })
        .filter(|line| {
            line.starts_with("/\t")
                || line.starts_with("/home\t")
                || line.starts_with("/home/")
                || SCOPE.iter().any(|needle| line.contains(needle))
        })
        .filter_map(lane_view)
        .map(|line| {
            line.split('\t')
                .filter(|field| !field.starts_with(":count_"))
                .collect::<Vec<_>>()
                .join("\t")
        })
        .collect()
}

/// What of an asynchronous definition the batch wrote: its own properties
/// and its synchronous `:property-index`. The lane of the booted Oak
/// builds the rest (`:data`, `:status`, `:index-definition`) and stamps
/// the definition (`reindex`, `reindexCount`, `seed`, `:version`); froe
/// leaves them to the lane.
fn lane_view(line: &str) -> Option<String> {
    let path = line.split('\t').next().unwrap_or_default();
    let Some(definition) = crate::phase_content_edit::LANE_DEFINITIONS
        .iter()
        .find(|candidate| path == **candidate || path.starts_with(&format!("{candidate}/")))
    else {
        return Some(line.to_owned());
    };
    if path == *definition {
        let stamped = [":version=", "reindex=", "reindexCount=", "seed="];
        return Some(
            line.split('\t')
                .filter(|field| !stamped.iter().any(|prefix| field.starts_with(prefix)))
                .collect::<Vec<_>>()
                .join("\t"),
        );
    }
    path.starts_with(&format!("{definition}/:property-index"))
        .then(|| line.to_owned())
}

/// Both stores render every in-scope line identically.
pub(crate) fn assert_scoped_digests_equal(froe_store: &Path, oak_store: &Path) -> usize {
    let ours = scoped_lines(froe_store);
    let theirs = scoped_lines(oak_store);
    let mut difference = String::new();
    let mut count = 0;
    for line in theirs.difference(&ours) {
        count += 1;
        if count <= 80 {
            let _ = writeln!(difference, "  only in Oak's:  {}", clip(line));
        }
    }
    for line in ours.difference(&theirs) {
        count += 1;
        if count <= 160 {
            let _ = writeln!(difference, "  only in froe's: {}", clip(line));
        }
    }
    std::fs::write(
        froe_store.with_extension("scope.txt"),
        ours.iter().cloned().collect::<Vec<_>>().join("\n"),
    )
    .expect("keep froe's scoped digest");
    std::fs::write(
        oak_store.with_extension("scope.txt"),
        theirs.iter().cloned().collect::<Vec<_>>().join("\n"),
    )
    .expect("keep Oak's scoped digest");
    assert!(
        difference.is_empty(),
        "froe's stores differ from Oak's in {count} line(s):\n{difference}"
    );
    ours.len()
}

fn clip(line: &str) -> String {
    if line.len() <= 600 {
        return line.to_owned();
    }
    let mut end = 600;
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &line[..end])
}
