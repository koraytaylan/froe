//! Vector files: parsing the probes' TSV and comparing a Rust
//! implementation against it, case by case and field by field.
//!
//! The file is `# key: value` metadata lines, the header
//! `case_id input result exception_class exception_message` (tab
//! separated), one row per case, and an `# end: N` trailer. A row records
//! either a returned value (`exception_class` is `\N`) or a thrown
//! exception (`result` is `\N`). Fields stay in their escaped form, so a
//! comparison is exact even for strings a Rust `String` cannot hold.

use std::collections::{BTreeMap, HashSet};
use std::fmt;

use super::escape::{self, FieldError, NULL_FIELD};

/// The header line every vector file carries.
pub const HEADER: &str = "case_id\tinput\tresult\texception_class\texception_message";

/// What a call did: returned a value, or threw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Returned; the value's `String.valueOf` text, escaped, or `\N`.
    Returned { result: String },
    /// Threw; the exception's binary class name and its escaped message,
    /// or `\N` for a `null` message.
    Threw { class: String, message: String },
}

impl Outcome {
    /// A returned value, given as the text Java's `String.valueOf` gives.
    pub fn returned(text: &str) -> Self {
        Self::Returned {
            result: escape::escape(text),
        }
    }

    /// A returned string that may hold lone surrogates.
    pub fn returned_utf16(units: &[u16]) -> Self {
        Self::Returned {
            result: escape::escape_utf16(units),
        }
    }

    /// A returned value in its `Display` form (integers, booleans).
    pub fn returned_display(value: impl fmt::Display) -> Self {
        Self::returned(&value.to_string())
    }

    /// A returned `null`.
    pub fn returned_null() -> Self {
        Self::Returned {
            result: NULL_FIELD.to_owned(),
        }
    }

    /// A thrown exception with a message.
    pub fn threw(class: &str, message: &str) -> Self {
        Self::Threw {
            class: class.to_owned(),
            message: escape::escape(message),
        }
    }

    /// A thrown exception whose `getMessage()` is `null`.
    pub fn threw_without_message(class: &str) -> Self {
        Self::Threw {
            class: class.to_owned(),
            message: NULL_FIELD.to_owned(),
        }
    }

    /// The three compared fields, escaped: result, class, message.
    fn fields(&self) -> [&str; 3] {
        match self {
            Self::Returned { result } => [result, NULL_FIELD, NULL_FIELD],
            Self::Threw { class, message } => [NULL_FIELD, class, message],
        }
    }
}

/// One row of a vector file.
#[derive(Debug, Clone)]
pub struct Case {
    /// The probe's identifier for the case, unique within the file.
    pub identifier: String,
    /// The input column as written: escaped text, hex, or a probe-defined
    /// composite such as `index,length`.
    pub input: String,
    /// What Java did.
    pub expected: Outcome,
    /// One-based line number in the (decompressed) file.
    pub line: usize,
}

impl Case {
    /// The input as Rust text.
    pub fn input_text(&self) -> Result<String, FieldError> {
        escape::unescape(&self.input)
    }

    /// The input as Java's UTF-16 units, lone surrogates included.
    pub fn input_utf16(&self) -> Result<Vec<u16>, FieldError> {
        escape::unescape_utf16(&self.input)
    }

    /// The input as bytes, for probes that write it in hex.
    pub fn input_bytes(&self) -> Result<Vec<u8>, FieldError> {
        escape::decode_hex(&self.input)
    }
}

/// A parsed vector file.
#[derive(Debug, Clone)]
pub struct VectorFile {
    /// Where it came from, for messages.
    pub name: String,
    /// The `# key: value` lines before the header, values unescaped.
    pub metadata: BTreeMap<String, String>,
    /// Every case, in file order.
    pub cases: Vec<Case>,
}

impl VectorFile {
    /// Parses a file's text, refusing a missing header or trailer, a
    /// trailer count that disagrees, malformed rows and duplicate ids.
    pub fn parse(name: &str, text: &str) -> Result<Self, String> {
        let mut metadata = BTreeMap::new();
        let mut cases = Vec::new();
        let mut seen = HashSet::new();
        let mut header_seen = false;
        let mut trailer = None;
        for (index, line) in text.lines().enumerate() {
            let line_number = index + 1;
            let at = |reason: &str| format!("{name}:{line_number}: {reason}");
            if trailer.is_some() {
                return Err(at("content after the '# end' trailer"));
            }
            if let Some(comment) = line.strip_prefix("# ") {
                let (key, value) = comment
                    .split_once(": ")
                    .ok_or_else(|| at("metadata line without ': '"))?;
                if key == "end" {
                    trailer = Some(
                        value
                            .parse::<usize>()
                            .map_err(|_| at("bad '# end' count"))?,
                    );
                } else if header_seen {
                    return Err(at("metadata after the header"));
                } else {
                    let value =
                        escape::unescape(value).map_err(|error| at(&format!("{error:?}")))?;
                    metadata.insert(key.to_owned(), value);
                }
            } else if !header_seen {
                if line != HEADER {
                    return Err(at("expected the vector header"));
                }
                header_seen = true;
            } else {
                let case = parse_row(line, line_number).map_err(|reason| at(&reason))?;
                if !seen.insert(case.identifier.clone()) {
                    return Err(at(&format!("duplicate case id {}", case.identifier)));
                }
                cases.push(case);
            }
        }
        match trailer {
            None => Err(format!("{name}: no '# end' trailer (truncated output?)")),
            Some(count) if count != cases.len() => Err(format!(
                "{name}: trailer says {count} cases, file has {}",
                cases.len()
            )),
            Some(_) => Ok(Self {
                name: name.to_owned(),
                metadata,
                cases,
            }),
        }
    }

    /// The fuzz seed the probe recorded, if this is a seeded corpus.
    pub fn seed(&self) -> Option<u64> {
        self.metadata.get("seed").and_then(|seed| seed.parse().ok())
    }

    /// Runs `implementation` on every case and collects every divergence.
    pub fn compare(&self, implementation: impl FnMut(&Case) -> Outcome) -> Comparison<'_> {
        compare_cases(self, self.cases.iter(), implementation)
    }

    /// Like [`compare`](Self::compare), over only the cases whose id starts
    /// with `prefix`; a prefix matching nothing is a divergence of its own.
    pub fn compare_prefix(
        &self,
        prefix: &str,
        implementation: impl FnMut(&Case) -> Outcome,
    ) -> Comparison<'_> {
        let selected = self
            .cases
            .iter()
            .filter(|case| case.identifier.starts_with(prefix));
        let mut comparison = compare_cases(self, selected, implementation);
        comparison.selection = Some(prefix.to_owned());
        comparison
    }
}

fn parse_row(line: &str, line_number: usize) -> Result<Case, String> {
    let fields: Vec<&str> = line.split('\t').collect();
    let [case_id, input, result, class, message] = fields[..] else {
        return Err(format!(
            "expected 5 tab-separated fields, found {}",
            fields.len()
        ));
    };
    let expected = match (result, class) {
        (result, NULL_FIELD) if message == NULL_FIELD => Outcome::Returned {
            result: result.to_owned(),
        },
        (NULL_FIELD, class) if class != NULL_FIELD => Outcome::Threw {
            class: class.to_owned(),
            message: message.to_owned(),
        },
        _ => return Err("a row must either return or throw".to_owned()),
    };
    for field in [input, result, message] {
        if field != NULL_FIELD {
            escape::unescape_utf16(field)
                .map_err(|error| format!("bad field {field:?}: {error:?}"))?;
        }
    }
    Ok(Case {
        identifier: escape::unescape(case_id).map_err(|error| format!("bad case id: {error:?}"))?,
        input: input.to_owned(),
        expected,
        line: line_number,
    })
}

/// The names of the compared fields, in [`Outcome::fields`] order.
const FIELD_NAMES: [&str; 3] = ["result", "exception_class", "exception_message"];

fn compare_cases<'file>(
    file: &'file VectorFile,
    cases: impl Iterator<Item = &'file Case>,
    mut implementation: impl FnMut(&Case) -> Outcome,
) -> Comparison<'file> {
    let mut compared = 0;
    let mut divergences = Vec::new();
    for case in cases {
        compared += 1;
        let actual = implementation(case);
        let expected_fields = case.expected.fields();
        let actual_fields = actual.fields();
        for ((field, expected), actual) in
            FIELD_NAMES.iter().zip(expected_fields).zip(actual_fields)
        {
            if expected != actual {
                divergences.push(Divergence {
                    case,
                    field,
                    expected: expected.to_owned(),
                    actual: actual.to_owned(),
                });
            }
        }
    }
    Comparison {
        file,
        selection: None,
        compared,
        divergences,
    }
}

/// One field of one case that differs.
#[derive(Debug)]
pub struct Divergence<'file> {
    /// The case.
    pub case: &'file Case,
    /// `result`, `exception_class` or `exception_message`.
    pub field: &'static str,
    /// Java's value, escaped.
    pub expected: String,
    /// Rust's value, escaped.
    pub actual: String,
}

/// The result of running an implementation over a vector file.
#[derive(Debug)]
pub struct Comparison<'file> {
    file: &'file VectorFile,
    selection: Option<String>,
    /// How many cases ran.
    pub compared: usize,
    /// Every differing field, in file order.
    pub divergences: Vec<Divergence<'file>>,
}

/// How many divergences a failure report lists.
const REPORTED_DIVERGENCES: usize = 20;

impl Comparison<'_> {
    /// Panics with a report of the first divergences, by case id, unless
    /// every case matched and at least one case ran.
    #[track_caller]
    pub fn assert_conforms(&self) {
        assert!(self.compared > 0, "{self}");
        assert!(self.divergences.is_empty(), "{self}");
    }
}

impl fmt::Display for Comparison<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let selection = self
            .selection
            .as_deref()
            .map(|prefix| format!(" (cases {prefix}*)"))
            .unwrap_or_default();
        let diverging_cases: HashSet<&str> = self
            .divergences
            .iter()
            .map(|divergence| divergence.case.identifier.as_str())
            .collect();
        writeln!(
            formatter,
            "{}{selection}: {} of {} cases diverge ({} fields)",
            self.file.name,
            diverging_cases.len(),
            self.compared,
            self.divergences.len()
        )?;
        for divergence in self.divergences.iter().take(REPORTED_DIVERGENCES) {
            let case = divergence.case;
            writeln!(
                formatter,
                "  {} (line {}) input {:?}: {} expected {:?}, actual {:?}",
                case.identifier,
                case.line,
                case.input,
                divergence.field,
                divergence.expected,
                divergence.actual
            )?;
        }
        if self.divergences.len() > REPORTED_DIVERGENCES {
            writeln!(
                formatter,
                "  ... {} more",
                self.divergences.len() - REPORTED_DIVERGENCES
            )?;
        }
        Ok(())
    }
}
