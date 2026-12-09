//! Shared reading of the Tika vectors under `tests/fixtures/tika/`.
//!
//! Every vector is an input file beside a `.expected` file the image's
//! Tika wrote (`tests/fixtures/tika/README.md` says how): a status line —
//! `OK`, `LIMIT` or `ERROR <throwable>` — then the handler's text as
//! four-digit hex UTF-16 units, the partial text for an error. A line
//! `*<n>` stands for the line before it repeated `n` more times.
//!
//! A corpus directory's files live in `<directory>.pack.zip` (see
//! `generator/pack_fixtures.py`): a deflated zip whose one entry is a
//! stored zip of the files, both read with froe's `ZipInputStream` port.
//! [`Corpus::load`] falls back to the loose directory when there is no
//! pack, as after `pack_fixtures.py expand`.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use froe::tika::{ExtractionError, JavaCharsets, Metadata, Options, parse};

/// What the image's Tika recorded for one input.
pub(crate) struct Expected {
    /// Whether the parse threw.
    pub(crate) failed: bool,
    /// The text the handler held (the partial text when it threw).
    pub(crate) units: Vec<u16>,
}

/// Reads a `.expected` file's content.
pub(crate) fn read_expected(content: &[u8]) -> Expected {
    let content = std::str::from_utf8(content).expect("an ASCII expected text");
    let (status, hex) = content.split_once('\n').expect("a status line");
    let mut digits = String::new();
    let mut previous = "";
    for line in hex.lines() {
        if let Some(count) = line.strip_prefix('*') {
            let count: usize = count.trim().parse().expect("a repeat count");
            digits.push_str(&previous.repeat(count));
        } else {
            digits.push_str(line.trim());
            previous = line.trim();
        }
    }
    let digits: String = digits.chars().filter(char::is_ascii_hexdigit).collect();
    let units = digits
        .as_bytes()
        .chunks(4)
        .map(|unit| u16::from_str_radix(std::str::from_utf8(unit).unwrap(), 16).unwrap())
        .collect();
    Expected {
        failed: status.starts_with("ERROR"),
        units,
    }
}

/// The JDK charsets as the fixtures record them: the single-byte charsets
/// of `charsets.txt`, decoding byte by byte as the JDK's REPLACE decoders
/// do, and for the others the exact decodes `charset-decodes.txt` holds —
/// every (charset, bytes) request froe makes over the multi-byte vectors,
/// decoded by the image's JDK.
pub(crate) struct TableCharsets {
    tables: BTreeMap<String, Vec<u16>>,
    decodes: HashMap<(String, Vec<u8>), Vec<u16>>,
}

/// `charset-decodes.txt`: `<charset> <bytes as hex> <UTF-16 units as hex,
/// four digits each>` per line (`-` for no units).
fn read_decodes() -> HashMap<(String, Vec<u8>), Vec<u16>> {
    let text =
        std::fs::read_to_string(fixture_root().join("charset-decodes.txt")).unwrap_or_default();
    text.lines()
        .filter(|line| !line.is_empty())
        .map(|line| {
            let mut fields = line.split(' ');
            let name = fields.next().unwrap().to_owned();
            let bytes = hex_bytes(fields.next().unwrap());
            let units = fields
                .next()
                .unwrap()
                .trim_start_matches('-')
                .as_bytes()
                .chunks(4)
                .map(|unit| u16::from_str_radix(std::str::from_utf8(unit).unwrap(), 16).unwrap())
                .collect();
            ((name, bytes), units)
        })
        .collect()
}

/// Bytes from contiguous hex digits.
fn hex_bytes(hex: &str) -> Vec<u8> {
    hex.as_bytes()
        .chunks(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

impl TableCharsets {
    /// Reads `tests/fixtures/tika/charsets.txt` and `charset-decodes.txt`.
    pub(crate) fn load() -> Self {
        let text = std::fs::read_to_string(fixture_root().join("charsets.txt")).unwrap();
        let tables = text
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
            .collect();
        Self {
            tables,
            decodes: read_decodes(),
        }
    }
}

impl JavaCharsets for TableCharsets {
    fn decode(&self, name: &str, bytes: &[u8]) -> Option<Vec<u16>> {
        if let Some(table) = self.tables.get(name) {
            return Some(bytes.iter().map(|byte| table[usize::from(*byte)]).collect());
        }
        self.decodes
            .get(&(name.to_owned(), bytes.to_vec()))
            .cloned()
    }
}

/// The environment variable naming the file [`RecordingCharsets`] writes.
#[allow(dead_code, reason = "only the RTF tests record charset requests")]
pub(crate) const RECORD_CHARSETS: &str = "FROE_RECORD_CHARSETS";

/// The first phase of `charset-decodes.txt`: wraps [`TableCharsets`] and
/// records every request for a charset without a single-byte table,
/// answering it from the table when it has the entry and with one U+FFFD
/// per byte otherwise, so the parse goes on to its next request (the bytes
/// a parser asks to decode never depend on what an earlier decode gave).
#[allow(dead_code, reason = "only the RTF tests record charset requests")]
pub(crate) struct RecordingCharsets<'a> {
    inner: &'a TableCharsets,
    requests: RefCell<BTreeSet<(String, Vec<u8>)>>,
}

#[allow(dead_code, reason = "only the RTF tests record charset requests")]
impl<'a> RecordingCharsets<'a> {
    /// Records around `inner`.
    pub(crate) fn new(inner: &'a TableCharsets) -> Self {
        Self {
            inner,
            requests: RefCell::new(BTreeSet::new()),
        }
    }

    /// Writes the requests as `<charset> <bytes as hex>` lines to `path`,
    /// the input of `CharsetDecodes.java`.
    pub(crate) fn write(&self, path: &Path) {
        let mut text = String::new();
        for (name, bytes) in self.requests.borrow().iter() {
            write!(text, "{name} ").unwrap();
            for byte in bytes {
                write!(text, "{byte:02x}").unwrap();
            }
            text.push('\n');
        }
        std::fs::write(path, text).unwrap();
    }
}

impl JavaCharsets for RecordingCharsets<'_> {
    fn decode(&self, name: &str, bytes: &[u8]) -> Option<Vec<u16>> {
        if !self.inner.tables.contains_key(name) {
            self.requests
                .borrow_mut()
                .insert((name.to_owned(), bytes.to_vec()));
        }
        self.inner
            .decode(name, bytes)
            .or_else(|| Some(vec![0xfffd; bytes.len()]))
    }
}

/// `tests/fixtures/tika`.
pub(crate) fn fixture_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tika")
}

/// How froe's answer compares with the image's.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// The same text, or a failure where the image fails.
    Agrees,
    /// froe refuses.
    Refused(String),
    /// froe answers differently: the test fails.
    Differs(String),
}

/// The files of one corpus directory under `tests/fixtures/tika/`, by
/// path relative to it (`/`-separated), without its `README.md`.
pub(crate) struct Corpus {
    /// Each file's bytes by relative path.
    files: BTreeMap<String, Vec<u8>>,
}

#[allow(dead_code, reason = "each test uses the accessors it needs")]
impl Corpus {
    /// Reads `<directory>.pack.zip`, or the loose directory when there is
    /// no pack.
    pub(crate) fn load(directory: &str) -> Self {
        let pack = fixture_root().join(format!("{directory}.pack.zip"));
        let files = if pack.exists() {
            let outer = froe::tika::zip::read_archive(&std::fs::read(&pack).unwrap()).unwrap();
            let [(_, inner)] = <[_; 1]>::try_from(outer).expect("one inner archive");
            froe::tika::zip::read_archive(&inner)
                .unwrap()
                .into_iter()
                .collect()
        } else {
            let mut files = BTreeMap::new();
            read_loose(&fixture_root().join(directory), "", &mut files);
            files
        };
        assert!(!files.is_empty(), "no files for {directory}");
        Self { files }
    }

    /// The paths ending in `.<extension>`, sorted.
    pub(crate) fn inputs(&self, extension: &str) -> Vec<&str> {
        let suffix = format!(".{extension}");
        self.files
            .keys()
            .filter(|name| name.ends_with(&suffix))
            .map(String::as_str)
            .collect()
    }

    /// A file's bytes, when it exists.
    pub(crate) fn file(&self, name: &str) -> Option<&[u8]> {
        self.files.get(name).map(Vec::as_slice)
    }

    /// The file beside `input` with `extension` instead of its own.
    pub(crate) fn sibling(&self, input: &str, extension: &str) -> Option<&[u8]> {
        let stem = input.rsplit_once('.').map_or(input, |(stem, _)| stem);
        self.file(&format!("{stem}.{extension}"))
    }

    /// The trimmed text of the file beside `input` with `extension`.
    pub(crate) fn sibling_text(&self, input: &str, extension: &str) -> Option<String> {
        self.sibling(input, extension)
            .map(|bytes| String::from_utf8_lossy(bytes).trim().to_owned())
    }

    /// The `.expected` file beside `input`.
    pub(crate) fn expected(&self, input: &str) -> Expected {
        read_expected(self.sibling(input, "expected").expect("a .expected file"))
    }
}

/// Every file under `directory` but `README.md`, recursively, keyed by
/// `prefix` and its path relative to `directory`.
fn read_loose(directory: &Path, prefix: &str, files: &mut BTreeMap<String, Vec<u8>>) {
    for entry in std::fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        let name = format!("{prefix}{}", path.file_name().unwrap().to_string_lossy());
        if path.is_dir() {
            read_loose(&path, &format!("{name}/"), files);
        } else if name != "README.md" {
            files.insert(name, std::fs::read(&path).unwrap());
        }
    }
}

/// Parses `content` as `media_type` with `write_limit` and the caller's
/// `metadata` (as Oak parses every value of a multi-valued binary property
/// with one `Metadata`), and compares with what Oak indexes given
/// `expected`.
pub(crate) fn judge_with(
    content: &[u8],
    media_type: &str,
    expected: &Expected,
    write_limit: Option<usize>,
    charsets: &dyn JavaCharsets,
    metadata: &mut Metadata,
) -> Verdict {
    let result = parse(
        content,
        media_type,
        metadata,
        Options {
            write_limit,
            charsets,
        },
    );
    let oak = oak_value(expected, write_limit);
    match (result, oak) {
        (Err(ExtractionError::Unsupported { reason }), _) => Verdict::Refused(reason),
        (Err(ExtractionError::Failed { .. }), None) => Verdict::Agrees,
        (Ok(text), Some(units)) if text.encode_utf16().eq(units.iter().copied()) => Verdict::Agrees,
        (found, oak) => Verdict::Differs(format!(
            "froe {found:?}\n oak {:?}",
            oak.map(|units| String::from_utf16_lossy(&units))
        )),
    }
}

/// What Oak indexes: `None` for `TextExtractionError`. A limit the
/// recorded text exceeds stops the parse there, error or not.
fn oak_value(expected: &Expected, write_limit: Option<usize>) -> Option<Vec<u16>> {
    match write_limit {
        Some(limit) if expected.units.len() > limit => Some(expected.units[..limit].to_vec()),
        _ if expected.failed => None,
        _ => Some(expected.units.clone()),
    }
}
