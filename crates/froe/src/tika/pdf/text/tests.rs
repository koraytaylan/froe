//! The text engine's units, and the whole engine against the hook logs the
//! image's `PDFBox` writes (`tests/fixtures/tika/pdf-text/`).

#![expect(
    clippy::float_cmp,
    reason = "the tests compare exact Java float results"
)]

use std::collections::BTreeMap;
use std::fmt::Write as _;

use super::matrix::Matrix;
use super::normalize::{list_item_pattern, normalize_word};
use super::strings::{cos_string_text, reverse, trim};
use super::{TextOutput, TextStripper};
use crate::sha256::{Sha256, lower_hex};
use crate::tika::pdf::cos::{Object, Objects, PdfError, PdfResult};
use crate::tika::pdf::page::{Page, pages};
use crate::tika::pdf::parser::load;

/// UTF-16 units of an ASCII or BMP string.
fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

#[test]
fn matrix_multiplication_is_row_major_with_java_floats() {
    let first = Matrix::new(2.0, 0.0, 0.0, 3.0, 10.0, 20.0);
    let second = Matrix::new(1.0, 0.5, 0.0, 1.0, 5.0, 7.0);
    let product = first.multiply(&second).expect("finite");
    assert_eq!(product.scale_x(), 2.0);
    assert_eq!(product.shear_y(), 1.0);
    assert_eq!(product.scale_y(), 3.0);
    assert_eq!(product.translate_x(), 15.0);
    assert_eq!(product.translate_y(), 32.0);
    assert_eq!(first.transform_point(1.0, 1.0), (12.0, 23.0));
}

#[test]
fn matrix_overflow_is_an_illegal_argument() {
    let huge = Matrix::new(f32::MAX, 0.0, 0.0, f32::MAX, 0.0, 0.0);
    assert!(matches!(huge.multiply(&huge), Err(PdfError::Runtime(_))));
}

#[test]
fn matrix_scaling_factors_follow_shear() {
    let rotated = Matrix::new(0.0, 3.0, -4.0, 0.0, 0.0, 0.0);
    assert_eq!(rotated.scaling_factor_x(), 3.0);
    assert_eq!(rotated.scaling_factor_y(), 4.0);
    let plain = Matrix::new(-2.0, 0.0, 0.0, 5.0, 0.0, 0.0);
    assert_eq!(plain.scaling_factor_x(), -2.0);
}

#[test]
fn matrix_from_object_reads_six_numbers_or_identity() {
    let objects = Objects::default();
    let array = Object::Array(std::rc::Rc::new(vec![
        Object::Integer(1),
        Object::Real(crate::tika::pdf::cos::Real::from_f32(0.5)),
        Object::Integer(0),
        Object::Integer(1),
        Object::Integer(3),
        Object::Integer(4),
    ]));
    let matrix = Matrix::from_object(Some(&array), &objects).expect("matrix");
    assert_eq!(matrix.shear_y(), 0.5);
    assert_eq!(matrix.translate_y(), 4.0);
    let short = Object::Array(std::rc::Rc::new(vec![Object::Integer(2)]));
    let identity = Matrix::from_object(Some(&short), &objects).expect("identity");
    assert_eq!(identity.scale_x(), 1.0);
}

#[test]
fn cos_strings_decode_pdf_doc_encoding_and_utf16() {
    assert_eq!(cos_string_text(b"A\x80\xa0"), units("A\u{2022}\u{20ac}"));
    assert_eq!(cos_string_text(b"\xfe\xff\x00A\x00B"), units("AB"));
    assert_eq!(cos_string_text(b"\xff\xfeA\x00"), units("A"));
}

#[test]
fn trim_and_reverse_follow_java() {
    assert_eq!(trim(&units(" \u{1}ab \t")), units("ab").as_slice());
    assert_eq!(reverse(&units("ab\u{1F600}")), units("\u{1F600}ba"));
    assert_eq!(escape_units(&[0x61, 0xD800, 0x5C]), "a\\ud800\\u005c");
}

#[test]
fn list_items_match_the_first_pattern() {
    assert_eq!(list_item_pattern(&units(".")), Some(0));
    assert_eq!(list_item_pattern(&units("x")), None);
    assert_eq!(
        list_item_pattern(&units("12.")),
        list_item_pattern(&units("3."))
    );
}

#[test]
fn right_to_left_words_are_reordered() {
    assert_eq!(
        normalize_word(&units("\u{05D0}\u{05D1}(")),
        units(")\u{05D1}\u{05D0}")
    );
    assert_eq!(normalize_word(&units("abc")), units("abc"));
}

/// A `TextOutput` writing the lines `PdfTextHooks.java` logs, with
/// `PDFTextStripper.inParagraph` kept as the hooks' contract says.
#[derive(Default)]
struct Recording {
    /// The log.
    log: String,
    /// `inParagraph`.
    in_paragraph: bool,
}

impl Recording {
    /// One log line.
    fn line(&mut self, line: &str) {
        self.log.push_str(line);
        self.log.push('\n');
    }

    /// `PdfTextHooks.endPage`.
    fn end_page(&mut self, counts: (usize, usize)) -> PdfResult<()> {
        self.write_paragraph_end()?;
        self.line(&format!("EP {} {}", counts.0, counts.1));
        Ok(())
    }
}

/// `PdfTextHooks.escape`: UTF-16 units outside printable ASCII, and the
/// backslash, as `\uxxxx`.
fn escape(text: &str) -> String {
    escape_units(&units(text))
}

/// [`escape`] of a Java string's units.
fn escape_units(text: &[u16]) -> String {
    let mut escaped = String::new();
    for &unit in text {
        match char::from_u32(u32::from(unit)) {
            Some(character) if (' '..='~').contains(&character) && character != '\\' => {
                escaped.push(character);
            }
            _ => {
                let _ = write!(escaped, "\\u{unit:04x}");
            }
        }
    }
    escaped
}

impl TextOutput for Recording {
    fn start_page(&mut self, _page: &Page) -> PdfResult<()> {
        self.line("SP");
        self.write_paragraph_start()
    }

    fn write_page_start(&mut self) -> PdfResult<()> {
        self.line("GS");
        Ok(())
    }

    fn write_page_end(&mut self) -> PdfResult<()> {
        self.line("GE");
        Ok(())
    }

    fn start_article(&mut self, left_to_right: bool) -> PdfResult<()> {
        self.line(&format!("AS {left_to_right}"));
        Ok(())
    }

    fn end_article(&mut self) -> PdfResult<()> {
        self.line("AE");
        Ok(())
    }

    fn write_paragraph_start(&mut self) -> PdfResult<()> {
        if self.in_paragraph {
            self.write_paragraph_end()?;
            self.in_paragraph = false;
        }
        self.in_paragraph = true;
        self.line("PS");
        Ok(())
    }

    fn write_paragraph_end(&mut self) -> PdfResult<()> {
        if !self.in_paragraph {
            self.write_paragraph_start()?;
        }
        self.in_paragraph = false;
        self.line("PE");
        Ok(())
    }

    fn write_string(&mut self, text: &[u16]) -> PdfResult<()> {
        self.line(&format!("S {}", escape_units(text)));
        Ok(())
    }

    fn write_word_separator(&mut self) -> PdfResult<()> {
        self.line("W");
        Ok(())
    }

    fn write_line_separator(&mut self) -> PdfResult<()> {
        self.line("L");
        Ok(())
    }
}

/// How a document's run ended, short of a log.
enum Outcome {
    /// `PDDocument.load` failed.
    Load,
    /// The hook log.
    Log(String),
    /// A path froe refuses.
    Refused(String),
}

/// `RTE <class>: <message>` for a throwable that ends the document.
fn fatal(error: &PdfError) -> String {
    match error {
        PdfError::Io(message) => format!("RTE java.io.IOException: {}\n", escape(message)),
        PdfError::Runtime(message) => format!("RTE {}\n", escape(message)),
        other => format!("RTE {other:?}\n"),
    }
}

/// `PdfTextHooks.main` for one document.
fn run(bytes: &[u8]) -> Outcome {
    let document = match load(bytes) {
        Ok(document) => document,
        Err(PdfError::Unsupported(message)) => return Outcome::Refused(message),
        Err(_) => return Outcome::Load,
    };
    let mut output = Recording::default();
    let pages = match pages(&document) {
        Ok(pages) => pages,
        Err(PdfError::Unsupported(message)) => return Outcome::Refused(message),
        Err(error) => return Outcome::Log(fatal(&error)),
    };
    let mut stripper = TextStripper::new(&document);
    for page in &pages {
        let result = match stripper.process_page(page, &mut output) {
            Ok(()) => output.end_page(stripper.page_character_counts()),
            Err(PdfError::Io(message)) => {
                output.line(&format!("IOE {}", escape(&message)));
                output.end_page(stripper.page_character_counts())
            }
            Err(error) => Err(error),
        };
        match result {
            Ok(()) => {}
            Err(PdfError::Unsupported(message)) => return Outcome::Refused(message),
            Err(error) => {
                output.log.push_str(&fatal(&error));
                return Outcome::Log(output.log);
            }
        }
    }
    output.line("END");
    Outcome::Log(output.log)
}

/// A text file of `tests/fixtures/tika/pdf-text` (in `pdf-text.pack.zip`).
fn pdf_text_file(name: &str) -> String {
    crate::tika::test_fixtures::text("pdf-text", name)
}

/// A samples file: the full logs of some documents, by name.
fn samples(file: &str) -> BTreeMap<String, String> {
    let text = pdf_text_file(file);
    let mut samples = BTreeMap::new();
    let mut current: Option<String> = None;
    for line in text.lines() {
        if let Some(name) = line.strip_prefix("#FILE ") {
            current = Some(name.to_owned());
            samples.insert(name.to_owned(), String::new());
        } else if let Some(name) = &current {
            let log = samples.get_mut(name).expect("current sample");
            log.push_str(line);
            log.push('\n');
        }
    }
    samples
}

/// The first differing line of two logs, for the failure message.
fn first_difference(expected: &str, actual: &str) -> String {
    let mut actual_lines = actual.lines();
    for (index, expected_line) in expected.lines().enumerate() {
        let actual_line = actual_lines.next().unwrap_or("<end>");
        if actual_line != expected_line {
            return format!(
                "line {}: expected {expected_line:?}, got {actual_line:?}",
                index + 1
            );
        }
    }
    format!("extra line {:?}", actual_lines.next())
}

/// Compares one document's run with its digest line: `Some` refusal
/// message when froe refused it.
fn check(
    bytes: Option<&Vec<u8>>,
    name: &str,
    expected: &str,
    samples: &BTreeMap<String, String>,
) -> Result<Option<String>, String> {
    let bytes = bytes.ok_or_else(|| format!("{name}: no such fixture"))?;
    match (run(bytes), expected) {
        (Outcome::Refused(message), _) => Ok(Some(message)),
        (Outcome::Load, "LOAD") => Ok(None),
        (Outcome::Load, _) => Err(format!("{name}: the load failed")),
        (Outcome::Log(_), "LOAD") => Err(format!("{name}: loaded where PDFBox failed")),
        (Outcome::Log(log), digest) => {
            let mut hasher = Sha256::new();
            hasher.update(log.as_bytes());
            let actual = format!("{} {}", lower_hex(&hasher.finish()), log.lines().count());
            if actual == digest {
                return Ok(None);
            }
            let detail = samples.get(name).map_or_else(
                || {
                    format!(
                        "first lines: {:?}",
                        log.lines().take(12).collect::<Vec<_>>()
                    )
                },
                |sample| first_difference(sample, &log),
            );
            Err(format!("{name}: {detail}"))
        }
    }
}

/// Runs every document of a corpus (the files under `prefix` of the
/// fixture directory `directory`) against its digests; panics on a
/// difference, after printing the counts and the refusals.
fn check_corpus(directory: &str, prefix: &str, digests: &str, samples_file: &str) {
    let digests = pdf_text_file(digests);
    let samples = samples(samples_file);
    let files = crate::tika::test_fixtures::files(directory);
    let mut matched = 0;
    let mut refusals: BTreeMap<String, usize> = BTreeMap::new();
    let mut differences = Vec::new();
    for line in digests.lines() {
        let (name, expected) = line.split_once(' ').expect("digest line");
        let bytes = files.get(&format!("{prefix}{name}"));
        match check(bytes, name, expected, &samples) {
            Ok(None) => matched += 1,
            Ok(Some(message)) => *refusals.entry(message).or_default() += 1,
            Err(difference) => differences.push(difference),
        }
    }
    let refused: usize = refusals.values().sum();
    eprintln!(
        "{directory}: {matched} matched, {refused} refused, {} differ; refusals: {refusals:#?}",
        differences.len()
    );
    assert!(
        differences.is_empty(),
        "{:#?}",
        &differences[..differences.len().min(20)]
    );
}

#[test]
fn hook_logs_match_the_image_over_the_corpus() {
    check_corpus("pdf", "", "digests.txt", "samples.txt");
}

#[test]
fn hook_logs_match_the_image_over_the_cases() {
    check_corpus(
        "pdf-text",
        "cases/",
        "cases-digests.txt",
        "cases-samples.txt",
    );
}
