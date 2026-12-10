//! Replays `RegexProbe`'s vectors: the systematic families (`cases`), the
//! case-partner sets (`case`), the property dumps (`props`) and the seeded
//! fuzz corpus.

use std::collections::HashMap;
use std::fmt::Write as _;

use super::clean_room::escape::unescape_utf16;
use super::clean_room::{Case, Outcome, VectorFile, load};
use crate::java::unicode::character;
use crate::regex::{Matcher, Pattern, RegexError};

const DIRECTORY: &str = "wp7-regex";

/// The exception class standing for a froe refusal in an [`Outcome`].
pub(super) const REFUSED: &str = "froe.TooComplex";

/// A probe input: `OP:N:` + escaped pattern (N characters) + escaped
/// subject.
pub(super) struct Probe {
    pub(super) op: char,
    pub(super) pattern: Vec<u16>,
    pub(super) subject: Vec<u16>,
}

pub(super) fn parse_input(input: &str) -> Probe {
    let (op, rest) = input.split_once(':').expect("OP:");
    let (length, rest) = rest.split_once(':').expect("OP:N:");
    let length: usize = length.parse().expect("a pattern length");
    let (pattern, subject) = rest.split_at(length);
    Probe {
        op: op.chars().next().expect("an op"),
        pattern: unescape_utf16(pattern).expect("an escaped pattern"),
        subject: unescape_utf16(subject).expect("an escaped subject"),
    }
}

/// The outcome of an error, in the probe's terms.
pub(super) fn thrown(error: &RegexError) -> Outcome {
    match error {
        RegexError::Syntax(syntax) => Outcome::threw(
            "java.util.regex.PatternSyntaxException",
            &syntax.to_string(),
        ),
        RegexError::IndexOutOfBounds(read) => Outcome::threw(
            "java.lang.StringIndexOutOfBoundsException",
            &read.string_message(),
        ),
        RegexError::TooComplex(limit) => Outcome::threw(REFUSED, &limit.to_string()),
        RegexError::Exception(exception) => {
            Outcome::threw(exception.class_name(), exception.message())
        }
    }
}

pub(super) fn spans(matcher: &Matcher) -> String {
    let mut text = String::new();
    for group in 0..=matcher.group_count() {
        if group > 0 {
            text.push(',');
        }
        let start = matcher.start(group as i64).expect("a current match");
        if start < 0 {
            text.push('_');
        } else {
            let end = matcher.end(group as i64).expect("a current match");
            let _ = write!(text, "{start}-{end}");
        }
    }
    text
}

fn run_op(op: char, matcher: &mut Matcher) -> Result<String, RegexError> {
    Ok(match op {
        'c' => format!("groups={}", matcher.group_count()),
        'm' => {
            if matcher.matches()? {
                spans(matcher)
            } else {
                "F".to_owned()
            }
        }
        'l' => {
            if matcher.looking_at()? {
                spans(matcher)
            } else {
                "F".to_owned()
            }
        }
        'f' => {
            let mut parts = Vec::new();
            while parts.len() < 12 {
                if !matcher.find()? {
                    parts.push("F".to_owned());
                    break;
                }
                parts.push(spans(matcher));
            }
            parts.join(" ")
        }
        other => panic!("unknown op {other}"),
    })
}

/// The pattern as Rust text, or `None` when it holds a lone surrogate the
/// `&str` API cannot carry.
pub(super) fn pattern_text(units: &[u16]) -> Option<String> {
    String::from_utf16(units).ok()
}

/// What froe does for one probe input.
pub(super) fn outcome(probe: &Probe) -> Option<Outcome> {
    let lone = pattern_text(&probe.pattern).is_none();
    let pattern = match Pattern::compile_utf16(&probe.pattern) {
        // froe's messages cannot carry a lone surrogate of the pattern.
        Err(RegexError::Syntax(_)) if lone => return None,
        Ok(pattern) => pattern,
        Err(error) => return Some(thrown(&error)),
    };
    let mut matcher = pattern.matcher(&probe.subject);
    Some(match run_op(probe.op, &mut matcher) {
        Ok(result) => Outcome::returned(&result),
        Err(error) => thrown(&error),
    })
}

fn is_stack_overflow(expected: &Outcome) -> bool {
    match expected {
        Outcome::Threw { class, message } => {
            class == "java.lang.StackOverflowError"
                || message.starts_with("Stack overflow during pattern compilation")
        }
        Outcome::Returned { .. } => false,
    }
}

/// The result of replaying a file.
#[derive(Default)]
pub(super) struct Replay {
    pub(super) compared: usize,
    pub(super) skipped: usize,
    pub(super) refusals: Vec<String>,
    pub(super) divergences: Vec<String>,
}

impl Replay {
    pub(super) fn record(&mut self, case: &Case, actual: Option<Outcome>) {
        let Some(actual) = actual else {
            self.skipped += 1;
            return;
        };
        self.compared += 1;
        if actual == case.expected {
            return;
        }
        let refused = matches!(&actual, Outcome::Threw { class, .. } if class == REFUSED);
        if refused {
            if !is_stack_overflow(&case.expected) {
                self.refusals.push(case.identifier.clone());
            }
            return;
        }
        self.divergences.push(format!(
            "{} input={} expected={:?} actual={:?}",
            case.identifier, case.input, case.expected, actual
        ));
    }

    #[track_caller]
    pub(super) fn assert_conforms(&self, name: &str, refusal_allowed: impl Fn(&str) -> bool) {
        if let Some(directory) = std::env::var_os("FROE_REGEX_DIVERGENCES") {
            let path = std::path::Path::new(&directory).join(format!("{name}.txt"));
            let _ = std::fs::write(path, self.divergences.join("\n"));
        }
        let unexpected: Vec<&String> = self
            .refusals
            .iter()
            .filter(|id| !refusal_allowed(id))
            .collect();
        assert!(self.compared > 0, "{name}: nothing compared");
        assert!(
            self.divergences.is_empty() && unexpected.is_empty(),
            "{name}: {} of {} cases diverge, {} unexpected refusals {:?}\n{}",
            self.divergences.len(),
            self.compared,
            unexpected.len(),
            unexpected.iter().take(20).collect::<Vec<_>>(),
            self.divergences
                .iter()
                .take(40)
                .cloned()
                .collect::<Vec<_>>()
                .join("\n")
        );
    }
}

pub(super) fn replay_file(
    file: &VectorFile,
    mut implementation: impl FnMut(&Case) -> Option<Outcome>,
) -> Replay {
    let mut replay = Replay::default();
    for case in &file.cases {
        let actual = implementation(case);
        replay.record(case, actual);
    }
    replay
}

fn is_stack_family(id: &str) -> bool {
    id.starts_with("stack")
}

#[test]
fn systematic_families_agree_with_the_jdk() {
    let file = load(&format!("{DIRECTORY}/cases.tsv.gz"));
    let replay = replay_file(&file, |case| outcome(&parse_input(&case.input)));
    replay.assert_conforms("cases", is_stack_family);
    assert_eq!(
        replay.skipped, 0,
        "cases with patterns froe's &str API cannot carry"
    );
}

#[test]
fn lookbehind_grid_agrees_with_the_jdk() {
    let file = load(&format!("{DIRECTORY}/lookbehind.tsv.gz"));
    let replay = replay_file(&file, |case| outcome(&parse_input(&case.input)));
    replay.assert_conforms("lookbehind", |_| false);
}

/// Classes whose `&&` right operand is a nested class followed by `&`:
/// Java's answers fit no rule the probes pin down (questions/wp7.md,
/// "Residual divergences").
const RESIDUAL_FOLLOWUPS: [&str; 4] = [
    "fu-class/16",
    "fu-class2/44",
    "fu-class2/56",
    "fu-class2/58",
];

#[test]
fn followup_questions_agree_with_the_jdk() {
    let file = load(&format!("{DIRECTORY}/followup.tsv"));
    let mut replay = replay_file(&file, |case| outcome(&parse_input(&case.input)));
    let before = replay.divergences.len();
    replay.divergences.retain(|line| {
        !RESIDUAL_FOLLOWUPS
            .iter()
            .any(|id| line.starts_with(&format!("{id} ")))
    });
    assert_eq!(
        before - replay.divergences.len(),
        RESIDUAL_FOLLOWUPS.len(),
        "a residual case changed"
    );
    replay.assert_conforms("followup", |_| false);
}

#[test]
fn seeded_fuzz_agrees_with_the_jdk() {
    let file = load(&format!("{DIRECTORY}/fuzz-seed-20261212.tsv.gz"));
    let replay = replay_file(&file, |case| outcome(&parse_input(&case.input)));
    replay.assert_conforms("fuzz", |_| false);
}

/// The full local fuzz corpus (about 10⁶ cases), when
/// `FROE_REGEX_FUZZ_FULL` names it; not committed (spec §12).
#[test]
#[ignore = "reads the uncommitted 10^6-case corpus named by FROE_REGEX_FUZZ_FULL"]
fn full_fuzz_agrees_with_the_jdk() {
    let path = std::env::var("FROE_REGEX_FUZZ_FULL").expect("FROE_REGEX_FUZZ_FULL");
    let bytes = std::fs::read(&path).expect("read the full corpus");
    let bytes = super::clean_room::gzip::gunzip(&bytes).expect("gunzip");
    let text = String::from_utf8(bytes).expect("UTF-8");
    let file = VectorFile::parse(&path, &text).expect("a vector file");
    let replay = replay_file(&file, |case| outcome(&parse_input(&case.input)));
    eprintln!(
        "full fuzz: {} compared, {} skipped, {} refusals, {} divergences",
        replay.compared,
        replay.skipped,
        replay.refusals.len(),
        replay.divergences.len()
    );
    replay.assert_conforms("full fuzz", |_| false);
}

/// The hex ranges the probe writes for a set of code points.
pub(super) fn ranges(points: &[u32]) -> String {
    if points.is_empty() {
        return "-".to_owned();
    }
    let mut text = String::new();
    let mut index = 0;
    while index < points.len() {
        let start = points[index];
        let mut end = start;
        while index + 1 < points.len() && points[index + 1] == end + 1 {
            index += 1;
            end = points[index];
        }
        if !text.is_empty() {
            text.push(',');
        }
        let _ = write!(text, "{start:X}");
        if end != start {
            let _ = write!(text, "-{end:X}");
        }
        index += 1;
    }
    text
}

/// Which of `candidates` a whole-input match of `pattern` accepts.
fn matched_points(pattern: &Pattern, candidates: impl Iterator<Item = u32>) -> Vec<u32> {
    let mut matcher = pattern.matcher(&[]);
    let mut units = Vec::with_capacity(2);
    let mut accepted = Vec::new();
    for point in candidates {
        units.clear();
        crate::java::unicode::push_utf16(&mut units, point);
        matcher.reset_input(&units);
        if matcher
            .matches()
            .expect("a single code point never refuses")
        {
            accepted.push(point);
        }
    }
    accepted
}

/// The simple-case classes the probe groups code points into.
fn case_classes() -> HashMap<u32, Vec<u32>> {
    fn find(parents: &mut [u32], point: u32) -> u32 {
        let mut root = point;
        while parents[root as usize] != root {
            root = parents[root as usize];
        }
        let mut walk = point;
        while parents[walk as usize] != root {
            let next = parents[walk as usize];
            parents[walk as usize] = root;
            walk = next;
        }
        root
    }
    let size = 0x11_0000_usize;
    let mut parents: Vec<u32> = (0..size as u32).collect();
    let union = |parents: &mut Vec<u32>, left: u32, right: u32| {
        let (left, right) = (find(parents, left), find(parents, right));
        if left != right {
            parents[left.max(right) as usize] = left.min(right);
        }
    };
    for point in 0..size as u32 {
        let upper = character::to_upper_case(point);
        union(&mut parents, point, upper);
        union(&mut parents, point, character::to_lower_case(point));
        union(&mut parents, point, character::to_title_case(point));
        union(&mut parents, point, character::to_lower_case(upper));
    }
    let mut classes: HashMap<u32, Vec<u32>> = HashMap::new();
    for point in 0..size as u32 {
        let root = find(&mut parents, point);
        classes.entry(root).or_default().push(point);
    }
    classes.retain(|_, members| members.len() > 1);
    let mut by_point = HashMap::new();
    for members in classes.values() {
        for &point in members {
            by_point.insert(point, members.clone());
        }
    }
    by_point
}

/// A literal the probe can write raw: not a metacharacter, not a line or
/// comment terminator, not a surrogate.
fn raw_safe(point: u32) -> bool {
    if (0xD800..0xE000).contains(&point) {
        return false;
    }
    if point < 0x80 {
        return character::is_letter_or_digit(point);
    }
    true
}

#[test]
fn case_partner_sets_agree_with_the_jdk() {
    let file = load(&format!("{DIRECTORY}/case.tsv.gz"));
    let recorded: HashMap<&str, &Case> = file
        .cases
        .iter()
        .map(|case| (case.identifier.as_str(), case))
        .collect();
    let classes = case_classes();
    let mut replay = Replay::default();
    // Every recorded row, and every code point with partners (whose
    // unrecorded rows mean "matches only itself").
    let mut points: Vec<u32> = classes.keys().copied().collect();
    points.sort_unstable();
    for &point in &points {
        let candidates = &classes[&point];
        for flag in ["(?i)", "(?iu)"] {
            let escaped = format!("\\x{{{point:X}}}");
            let raw: String = char::from_u32(point).map(String::from).unwrap_or_default();
            let mut forms = vec![
                ("ci-esc", format!("{flag}{escaped}")),
                ("ci-esc-class", format!("{flag}[{escaped}]")),
            ];
            if raw_safe(point) {
                forms.push(("ci-raw", format!("{flag}{raw}")));
                forms.push(("ci-raw-class", format!("{flag}[{raw}]")));
            }
            for (family, source) in forms {
                let id = format!("{family}/{point:X}{flag}");
                let pattern = Pattern::compile(&source).expect("a partner pattern compiles");
                let result = ranges(&matched_points(&pattern, candidates.iter().copied()));
                let expected = recorded.get(id.as_str()).map_or_else(
                    || Outcome::returned(&format!("{point:X}")),
                    |case| case.expected.clone(),
                );
                let case = Case {
                    identifier: id,
                    input: source,
                    expected,
                    line: 0,
                };
                replay.record(&case, Some(Outcome::returned(&result)));
            }
        }
    }
    for case in file
        .cases
        .iter()
        .filter(|case| case.identifier.starts_with("ci-dump/"))
    {
        replay.record(case, dump_outcome(case, all_points_sampled()));
    }
    replay.assert_conforms("case", |_| false);
}

/// The code points a dump compares by default: all of the BMP below the
/// CJK blocks, then a stride (spec §12: the full sweep runs locally with
/// `FROE_REGEX_FULL_DUMPS=1`).
fn all_points_sampled() -> Box<dyn Iterator<Item = u32>> {
    if std::env::var_os("FROE_REGEX_FULL_DUMPS").is_some() {
        return Box::new(0..=0x10_FFFF);
    }
    Box::new((0..0x3400).chain((0x3400..=0x10_FFFF).step_by(37)))
}

/// Replays a dump row over `points`: Java's ranges are restricted to
/// those points before comparing.
fn dump_outcome(case: &Case, points: Box<dyn Iterator<Item = u32>>) -> Option<Outcome> {
    let probe = parse_input(&case.input);
    let source = pattern_text(&probe.pattern)?;
    let pattern = match Pattern::compile(&source) {
        Ok(pattern) => pattern,
        Err(error) => return Some(thrown(&error)),
    };
    let points: Vec<u32> = points.collect();
    let Outcome::Returned { result } = &case.expected else {
        return Some(Outcome::returned("compiled"));
    };
    let expected = expand_ranges(result);
    let wanted: Vec<u32> = points
        .iter()
        .copied()
        .filter(|&point| expected.contains(point))
        .collect();
    let actual = matched_points(&pattern, points.into_iter());
    if actual == wanted {
        return Some(case.expected.clone());
    }
    let extra: Vec<u32> = actual
        .iter()
        .copied()
        .filter(|&point| !expected.contains(point))
        .collect();
    let missing: Vec<u32> = wanted
        .iter()
        .copied()
        .filter(|point| !actual.contains(point))
        .collect();
    Some(Outcome::returned(&format!(
        "extra {} missing {}",
        ranges(&extra),
        ranges(&missing)
    )))
}

/// The set a range dump names, as a sorted membership test.
pub(super) struct PointSet(Vec<(u32, u32)>);

impl PointSet {
    fn contains(&self, point: u32) -> bool {
        let index = self.0.partition_point(|&(_, high)| high < point);
        self.0.get(index).is_some_and(|&(low, _)| low <= point)
    }
}

fn expand_ranges(text: &str) -> PointSet {
    if text == "-" {
        return PointSet(Vec::new());
    }
    PointSet(
        text.split(',')
            .map(|part| {
                let (low, high) = part.split_once('-').unwrap_or((part, part));
                (
                    u32::from_str_radix(low, 16).expect("hex"),
                    u32::from_str_radix(high, 16).expect("hex"),
                )
            })
            .collect(),
    )
}

/// Loads a vector file whose probe wrote some rows twice (the same
/// pattern listed under two headings): later rows with a seen id are
/// dropped.
fn load_first_rows(relative_path: &str) -> VectorFile {
    let path = super::clean_room::fixture_root().join(relative_path);
    let bytes = std::fs::read(&path).expect("read the vectors");
    let bytes = super::clean_room::gzip::gunzip(&bytes).expect("gunzip");
    let text = String::from_utf8(bytes).expect("UTF-8");
    let mut seen = std::collections::HashSet::new();
    let mut kept = Vec::new();
    let mut header = false;
    for line in text.lines() {
        if line.starts_with("# end:") {
            continue;
        }
        if !header || line.starts_with('#') {
            header |= line.starts_with("case_id");
            kept.push(line.to_owned());
            continue;
        }
        let id = line.split('\t').next().unwrap_or_default().to_owned();
        if seen.insert(id) {
            kept.push(line.to_owned());
        }
    }
    kept.push(format!("# end: {}", seen.len()));
    VectorFile::parse(relative_path, &(kept.join("\n") + "\n")).expect("a vector file")
}

#[test]
fn property_dumps_agree_with_the_jdk() {
    let file = load_first_rows(&format!("{DIRECTORY}/props.tsv.gz"));
    let mut replay = Replay::default();
    for case in &file.cases {
        replay.record(case, dump_outcome(case, all_points_sampled()));
    }
    replay.assert_conforms("props", |_| false);
}
