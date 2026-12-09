//! Shared checking of one leaf parser's vectors under
//! `tests/fixtures/tika/<parser>/`.
//!
//! Each vector is an input `NAME.bin` with `NAME.type` (the `Content-Type`
//! Oak sets), optionally `NAME.encoding` (its `Content-Encoding`), and
//! `NAME.expected`, which the image's Tika wrote (`extract.jsp`, see
//! `tests/fixtures/tika/README.md`): a status line — `OK`, `LIMIT` or
//! `ERROR <throwable>` — then the handler's text as four-digit hex UTF-16
//! units, the partial text for an error.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use froe::tika::{ExtractionError, JavaCharsets, Metadata, Options};

mod jdk;

/// A leaf parser's entry point: `froe::tika::<parser>::parse_<format>`.
pub(crate) type ParseFn =
    fn(&[u8], &str, &mut Metadata, Options<'_>) -> Result<String, ExtractionError>;

/// The single-byte JDK charsets `charsets.txt` records, decoding byte by
/// byte as the JDK's REPLACE decoders do, plus the JDK's UTF-8, UTF-16,
/// UTF-16BE, UTF-16LE and US-ASCII decoders with malformed input replaced.
pub(crate) struct Charsets {
    tables: BTreeMap<String, Vec<u16>>,
}

impl Charsets {
    /// Reads `tests/fixtures/tika/charsets.txt`, then every other
    /// single-byte JDK charset from `leaf-charsets/tables.txt`.
    pub(crate) fn load() -> Self {
        let text = std::fs::read_to_string(root().join("charsets.txt")).unwrap()
            + &std::fs::read_to_string(root().join("leaf-charsets/tables.txt")).unwrap();
        let mut tables = BTreeMap::new();
        for (name, units) in text
            .lines()
            .filter_map(|line| line.strip_prefix("table "))
            .map(|line| {
                let mut fields = line.split(' ');
                let name = fields.next().unwrap().to_owned();
                let units = fields
                    .map(|unit| u16::from_str_radix(unit, 16).unwrap())
                    .collect();
                (name, units)
            })
        {
            // `charsets.txt` first; the full dump only adds what it lacks.
            tables.entry(name).or_insert(units);
        }
        Self { tables }
    }
}

impl JavaCharsets for Charsets {
    fn decode(&self, name: &str, bytes: &[u8]) -> Option<Vec<u16>> {
        match name {
            "UTF-8" => Some(jdk::utf8(bytes)),
            "UTF-16" => Some(jdk::utf16(bytes, None)),
            "UTF-16BE" => Some(jdk::utf16(bytes, Some(true))),
            "UTF-16LE" => Some(jdk::utf16(bytes, Some(false))),
            "US-ASCII" => Some(
                bytes
                    .iter()
                    .map(|&byte| {
                        if byte.is_ascii() {
                            u16::from(byte)
                        } else {
                            jdk::REPLACEMENT
                        }
                    })
                    .collect(),
            ),
            _ => {
                let table = self.tables.get(name)?;
                Some(bytes.iter().map(|byte| table[usize::from(*byte)]).collect())
            }
        }
    }
}

/// `tests/fixtures/tika`.
pub(crate) fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tika")
}

/// One vector: its name and its files' contents by extension.
struct Vector {
    name: String,
    files: BTreeMap<String, Vec<u8>>,
}

/// Every vector of `tests/fixtures/tika/<directory>`, sorted by name: from
/// the archive `<directory>.zip` (a deflated zip of the same files, read
/// with froe's own `ZipInputStream` port) when it exists, else from the
/// directory's loose files.
fn vectors(directory: &str) -> Vec<Vector> {
    let archive = root().join(format!("{directory}.zip"));
    let files: Vec<(String, Vec<u8>)> = if archive.exists() {
        froe::tika::zip::read_archive(&std::fs::read(&archive).unwrap()).unwrap()
    } else {
        std::fs::read_dir(root().join(directory))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.is_file())
            .map(|path| {
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                (name, std::fs::read(&path).unwrap())
            })
            .collect()
    };
    let mut by_stem: BTreeMap<String, BTreeMap<String, Vec<u8>>> = BTreeMap::new();
    for (name, bytes) in files {
        let name = name.rsplit('/').next().unwrap_or(&name).to_owned();
        if let Some((stem, extension)) = name.rsplit_once('.') {
            by_stem
                .entry(stem.to_owned())
                .or_default()
                .insert(extension.to_owned(), bytes);
        }
    }
    by_stem
        .into_iter()
        .filter(|(_, files)| files.contains_key("bin"))
        .map(|(name, files)| Vector { name, files })
        .collect()
}

/// Reads a `.expected` file: whether the parse threw, and the text.
fn read_expected(content: &[u8]) -> (bool, Vec<u16>) {
    let content = std::str::from_utf8(content).expect("an ASCII expected text");
    let (status, hex) = content.split_once('\n').expect("a status line");
    let digits: String = hex.chars().filter(char::is_ascii_hexdigit).collect();
    let units = digits
        .as_bytes()
        .chunks(4)
        .map(|unit| u16::from_str_radix(std::str::from_utf8(unit).unwrap(), 16).unwrap())
        .collect();
    (status.starts_with("ERROR"), units)
}

/// What a corpus check found.
#[derive(Debug, Default)]
pub(crate) struct Tally {
    /// Comparisons (vector × write limit) that agree.
    pub(crate) agreed: usize,
    /// Vectors froe refuses, with the reason.
    pub(crate) refused: Vec<String>,
    /// Vectors froe answers differently: each is a test failure.
    pub(crate) differing: Vec<String>,
}

/// One comparison's outcome.
#[derive(Debug)]
enum Verdict {
    /// froe gives what Oak indexes.
    Agrees,
    /// froe refuses, for this reason.
    Refused(String),
    /// froe gives something else: the details.
    Differs(String),
}

impl Verdict {
    /// Whether `self` and `other` are the same kind of verdict.
    fn same_kind(&self, other: &Self) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(other)
    }
}

/// One vector's input and what the image wrote for it.
struct Case<'v> {
    content: &'v [u8],
    media_type: String,
    encoding: Option<String>,
    failed: bool,
    units: Vec<u16>,
}

/// Runs `parse` over `case` with `limit` and compares with what Oak
/// indexes: `None` for `TextExtractionError`; a limit the recorded text
/// exceeds stops the parse there.
fn judge(parse: ParseFn, case: &Case<'_>, limit: Option<usize>, charsets: &Charsets) -> Verdict {
    let mut metadata = Metadata::new();
    if let Some(name) = &case.encoding {
        metadata.set_name("Content-Encoding", name);
    }
    let options = Options {
        write_limit: limit,
        charsets,
    };
    let result = parse(case.content, &case.media_type, &mut metadata, options);
    let units = &case.units;
    let oak = match limit {
        Some(limit) if units.len() > limit => Some(&units[..limit]),
        _ if case.failed => None,
        _ => Some(&units[..]),
    };
    match (result, oak) {
        (Err(ExtractionError::Unsupported { reason }), _) => Verdict::Refused(reason),
        (Err(ExtractionError::Failed { .. }), None) => Verdict::Agrees,
        (Ok(text), Some(oak)) if text.encode_utf16().eq(oak.iter().copied()) => Verdict::Agrees,
        (found, oak) => Verdict::Differs(format!(
            "limit {limit:?}:\n froe {found:?}\n oak  {:?}",
            oak.map(String::from_utf16_lossy)
        )),
    }
}

/// Checks every vector of `directory` with `parse` at four write limits
/// (none, 0, half the text, one less than the text) and fails the test on
/// any disagreement or on more than `max_refused` refusals. When
/// `dispatched`, every comparison also runs through `froe::tika::parse`,
/// the registry's dispatch, which must reach the same verdict; an entry
/// point that models a stream `froe::tika::parse` does not
/// (`oakstream::BlobStream`) is checked alone.
pub(crate) fn check_corpus(
    directory: &str,
    parse: ParseFn,
    max_refused: usize,
    dispatched: bool,
) -> Tally {
    let charsets = Charsets::load();
    let mut tally = Tally::default();
    let mut dispatch_differing = Vec::new();
    for vector in vectors(directory) {
        let text = |extension: &str| {
            vector
                .files
                .get(extension)
                .map(|bytes| String::from_utf8_lossy(bytes).trim().to_owned())
        };
        let (failed, units) =
            read_expected(vector.files.get("expected").expect("a .expected file"));
        let case = Case {
            content: &vector.files["bin"],
            media_type: text("type").expect("a .type file"),
            encoding: text("encoding"),
            failed,
            units,
        };
        let input = format!("{directory}/{}", vector.name);
        let limits = [
            None,
            Some(0),
            Some(case.units.len() / 2),
            Some(case.units.len().saturating_sub(1)),
        ];
        for limit in limits {
            let verdict = judge(parse, &case, limit, &charsets);
            if dispatched {
                let through = judge(froe::tika::parse, &case, limit, &charsets);
                if !verdict.same_kind(&through) {
                    dispatch_differing.push(format!(
                        "{input} limit {limit:?}: {verdict:?} directly, {through:?} dispatched"
                    ));
                }
            }
            match verdict {
                Verdict::Agrees => tally.agreed += 1,
                Verdict::Refused(reason) => {
                    tally.refused.push(format!("{input}: {reason}"));
                    break;
                }
                Verdict::Differs(detail) => {
                    tally.differing.push(format!("{input} {detail}"));
                    break;
                }
            }
        }
    }
    report(directory, &tally, max_refused);
    assert!(
        dispatch_differing.is_empty(),
        "{} comparisons differ through froe::tika::parse:\n{}",
        dispatch_differing.len(),
        first_lines(&dispatch_differing)
    );
    tally
}

/// The first ten of `lines`, one per line.
fn first_lines(lines: &[String]) -> String {
    lines
        .iter()
        .take(10)
        .cloned()
        .collect::<Vec<_>>()
        .join("\n")
}

/// Prints `tally` and fails the test on a difference or on more than
/// `max_refused` refusals.
fn report(directory: &str, tally: &Tally, max_refused: usize) {
    eprintln!(
        "{directory}: agreed {}, refused {}, differing {}",
        tally.agreed,
        tally.refused.len(),
        tally.differing.len()
    );
    for line in tally.refused.iter().take(5) {
        eprintln!("refused {line}");
    }
    assert!(
        tally.differing.is_empty(),
        "{} vectors differ:\n{}",
        tally.differing.len(),
        first_lines(&tally.differing)
    );
    assert!(
        tally.refused.len() <= max_refused,
        "{} vectors refused (at most {max_refused} expected)",
        tally.refused.len()
    );
}
