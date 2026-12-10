//! The fonts of `tests/fixtures/tika/pdf-font/*.pdf` against the dumps
//! `GenPdfFont.java` wrote from `PDFBox` 2.0.35 in the image: every value
//! must match bit for bit (a refusal is reported, and fails the run).

use std::collections::BTreeMap;
use std::fmt::Write as _;

use super::descriptor::Descriptor;
use super::{Font, load_font, mapper};
use crate::tika::pdf::cos::{Dictionary, Object, Objects, PdfError, PdfResult};
use crate::tika::pdf::parser::load;

/// The fixtures' files (`tests/fixtures/tika/pdf-font.pack.zip`).
fn fixture_files() -> BTreeMap<String, Vec<u8>> {
    crate::tika::test_fixtures::files("pdf-font")
}

/// The token an error prints as (`?` for a refusal, which matches
/// anything).
fn error_token(error: &PdfError) -> String {
    match error {
        PdfError::Io(_) => "!io".to_owned(),
        PdfError::Runtime(_) => "!rt".to_owned(),
        PdfError::Unsupported(_) | PdfError::Undecidable(..) | PdfError::Handler(_) => {
            "?".to_owned()
        }
    }
}

/// `Float.floatToRawIntBits` as the dump prints it.
fn bits(value: f32) -> String {
    format!("{:08x}", value.to_bits())
}

/// A value, or its error repeated `count` times.
fn tokens<T>(result: PdfResult<T>, count: usize, print: impl Fn(T) -> String) -> String {
    match result {
        Ok(value) => print(value),
        Err(error) => vec![error_token(&error); count].join(" "),
    }
}

/// A string as `u:` and its UTF-16 units, or `null`.
fn string(value: Option<&str>) -> String {
    units_string(
        value
            .map(|value| value.encode_utf16().collect::<Vec<u16>>())
            .as_deref(),
    )
}

/// [`string`] of a Java string's units.
fn units_string(value: Option<&[u16]>) -> String {
    value.map_or_else(
        || "null".to_owned(),
        |value| {
            let mut hex = "u:".to_owned();
            for unit in value {
                let _ = write!(hex, "{unit:04x}");
            }
            hex
        },
    )
}

/// The first page's `/Resources /Font` entries, resolved, in order.
fn page_fonts(objects: &Objects, trailer: &Dictionary) -> Vec<(String, Object)> {
    let dictionary =
        |object: Option<Object>| object.and_then(|object| object.as_dictionary().cloned());
    let root = dictionary(objects.lookup(trailer, "Root").unwrap()).unwrap();
    let pages = dictionary(objects.lookup(&root, "Pages").unwrap()).unwrap();
    let Some(Object::Array(kids)) = objects.lookup(&pages, "Kids").unwrap() else {
        panic!("no kids");
    };
    let page = dictionary(Some(objects.resolve(&kids[0]).unwrap())).unwrap();
    let resources = dictionary(objects.lookup(&page, "Resources").unwrap()).unwrap();
    let fonts = dictionary(objects.lookup(&resources, "Font").unwrap()).unwrap();
    fonts
        .entries()
        .map(|(name, value)| (name.to_owned(), objects.resolve(value).unwrap()))
        .collect()
}

/// The class name `getClass().getSimpleName()` gives.
fn class_name(font: &Font) -> &'static str {
    match &font.kind {
        super::Kind::Type1(_) => {
            let subtype = font.dictionary().get("Subtype").and_then(Object::as_name);
            if subtype == Some("MMType1") {
                "PDMMType1Font"
            } else {
                "PDType1Font"
            }
        }
        super::Kind::Type1C(_) => "PDType1CFont",
        super::Kind::TrueType(_) => "PDTrueTypeFont",
        super::Kind::Type3(_) => "PDType3Font",
        super::Kind::Type0(_) => "PDType0Font",
    }
}

/// The font-level lines (after `class`), as `dumpFont` prints them.
fn header_lines(font: &mut Font) -> Vec<String> {
    let mut lines = vec![
        format!("name {}", string(font.name())),
        format!("vertical {}", u8::from(font.is_vertical())),
        format!("simple {}", u8::from(font.is_simple())),
        format!("type3 {}", u8::from(font.is_type3())),
    ];
    lines.push(format!("space {}", tokens(font.space_width(), 1, bits)));
    lines.push(format!(
        "avg {}",
        tokens(font.average_font_width(), 1, bits)
    ));
    let bounding_box = font.bounding_box();
    lines.push(format!(
        "bbox {}",
        tokens(bounding_box, 1, |values| values.map(bits).join(" "))
    ));
    let descriptor = font.descriptor_metrics();
    lines.push(format!(
        "desc {}",
        tokens(descriptor, 1, |metrics| metrics.map_or_else(
            || "null".to_owned(),
            |(cap, ascent, descent)| format!("{} {} {}", bits(cap), bits(ascent), bits(descent))
        ))
    ));
    lines.push(format!(
        "matrix {}",
        tokens(font.font_matrix(), 1, |values| values.map(bits).join(" "))
    ));
    let units = font.true_type_units_per_em();
    lines.push(format!(
        "upem {}",
        tokens(units, 1, |units| units
            .map_or_else(|| "null".to_owned(), |units| units.to_string()))
    ));
    lines
}

/// A `read` line: the codes `readCode` takes from a sample.
fn read_line(font: &Font, sample: &[u8]) -> String {
    let mut line = "read h:".to_owned();
    for byte in sample {
        let _ = write!(line, "{byte:02x}");
    }
    line.push(' ');
    let mut offset = 0;
    while offset < sample.len() {
        match font.read_code(sample, offset) {
            Ok((code, length)) => {
                let _ = write!(line, "{code}:{length} ");
                offset += length.max(1);
            }
            Err(error) => {
                line.push_str(&error_token(&error));
                return line;
            }
        }
    }
    line.push('.');
    line
}

/// A `c` line, as `perCode` prints it.
fn code_line(font: &mut Font, code: i32) -> String {
    let mut line = format!("c {code} {}", tokens(font.width(code), 1, bits));
    let displacement = font.displacement(code);
    let _ = write!(
        line,
        " {}",
        tokens(displacement, 2, |(x, y)| format!("{} {}", bits(x), bits(y)))
    );
    let _ = write!(
        line,
        " {}",
        tokens(font.to_unicode(code), 1, |value| units_string(
            value.as_deref()
        ))
    );
    let legacy = font.to_unicode_with_glyph_list(code);
    let _ = write!(
        line,
        " {}",
        tokens(legacy, 1, |value| units_string(value.as_deref()))
    );
    if font.is_vertical() {
        let vector = font.position_vector(code);
        let _ = write!(
            line,
            " {}",
            tokens(vector, 2, |(x, y)| format!("{} {}", bits(x), bits(y)))
        );
    }
    line
}

/// Whether our line matches `PDFBox`'s: token by token, `?` matching any
/// token (and, last, the rest of the line), `!io` / `!rt` matching an
/// exception of that kind. (`perCode` prints a doubled space before an
/// exception from `toUnicode`, so tokens are split on runs of spaces.)
fn matches(ours: &str, theirs: &str) -> bool {
    let ours: Vec<&str> = ours.split_whitespace().collect();
    let theirs: Vec<&str> = theirs.split_whitespace().collect();
    for (index, token) in ours.iter().enumerate() {
        if *token == "?" && index + 1 == ours.len() {
            return true;
        }
        let Some(their) = theirs.get(index) else {
            return false;
        };
        let same = *token == "?"
            || token == their
            || (token.starts_with('!') && their.starts_with(&format!("{token}:")));
        if !same {
            return false;
        }
    }
    ours.len() == theirs.len()
}

/// The counts a fixture's comparison ends with.
#[derive(Default)]
struct Tally {
    /// Lines compared.
    lines: usize,
    /// Lines with a refusal.
    refused: usize,
    /// Mismatches, described.
    mismatches: Vec<String>,
    /// The first refused lines, for the log.
    samples: Vec<String>,
}

impl Tally {
    /// Compares one line.
    fn compare(&mut self, context: &str, ours: &str, theirs: &str) {
        self.lines += 1;
        if ours.split(' ').any(|token| token == "?") {
            self.refused += 1;
            if self.samples.len() < 12 {
                self.samples.push(format!("{context}: {ours}  /  {theirs}"));
            }
        }
        if !matches(ours, theirs) {
            self.mismatches
                .push(format!("{context}\n  ours:   {ours}\n  pdfbox: {theirs}"));
        }
    }
}

/// The Type 0 samples `dumpFont` reads.
const SAMPLES: [&[u8]; 4] = [
    &[0, 0, 0, 1, 0, 32, 0, 65, 1, 0, 0x30, 0x42, 0x4e, 0],
    &[0x82, 0xa0, 0x41, 0x88, 0x9f, 0x20, 0xff],
    &[0x41],
    &[],
];

/// Compares one font's block of the dump.
fn compare_font(font: &mut Font, block: &[&str], context: &str, tally: &mut Tally) {
    let mut ours = header_lines(font);
    if !font.is_simple() {
        ours.extend(SAMPLES.iter().map(|sample| read_line(font, sample)));
    }
    let mut index = 0;
    for line in &ours {
        let theirs = block.get(index).copied().unwrap_or("<missing>");
        tally.compare(context, line, theirs);
        index += 1;
    }
    for theirs in &block[index.min(block.len())..] {
        let code: i32 = theirs
            .split(' ')
            .nth(1)
            .and_then(|code| code.parse().ok())
            .unwrap_or(i32::MIN);
        tally.compare(context, &code_line(font, code), theirs);
    }
}

/// Compares one fixture.
fn compare_fixture(name: &str) -> Tally {
    let mut files = fixture_files();
    let bytes = files.remove(&format!("{name}.pdf")).unwrap();
    let dump = String::from_utf8(files.remove(&format!("{name}.txt")).unwrap()).unwrap();
    let document = load(&bytes).unwrap();
    let fonts = page_fonts(&document.objects, &document.trailer);
    let blocks: Vec<Vec<&str>> = dump
        .split("F ")
        .skip(1)
        .map(|block| block.lines().skip(1).collect())
        .collect();
    assert_eq!(blocks.len(), fonts.len(), "{name}: font count");
    let mut tally = Tally::default();
    for ((font_name, object), block) in fonts.iter().zip(&blocks) {
        let context = format!("{name} {font_name}");
        let Some(dictionary) = object.as_dictionary() else {
            tally.compare(&context, "class null", block[0]);
            continue;
        };
        match load_font(dictionary, &document.objects) {
            Ok(mut font) => {
                tally.compare(&context, &format!("class {}", class_name(&font)), block[0]);
                compare_font(&mut font, &block[1..], &context, &mut tally);
            }
            Err(error) => tally.compare(
                &context,
                &format!("class {}", error_token(&error)),
                block[0],
            ),
        }
    }
    tally
}

/// Runs every fixture; fails on any mismatch or refusal (every font of
/// the fixtures, substitutes included, is ported).
#[test]
fn fonts_match_pdfbox() {
    let mut mismatches = Vec::new();
    let mut refused = 0;
    for name in [
        "01-standard14",
        "02-standard14-variants",
        "03-type1-other",
        "04-truetype",
        "05-type0-dejavu",
        "06-type3",
        "07-cid-predefined",
        "08-malformed",
        "09-substitutes",
        "10-type1",
        "11-cff",
    ] {
        let tally = compare_fixture(name);
        let _ = std::io::Write::flush(&mut std::io::stderr());
        eprintln!(
            "{name}: {} lines, {} with refusals, {} mismatches",
            tally.lines,
            tally.refused,
            tally.mismatches.len()
        );
        for sample in &tally.samples {
            eprintln!("  refused {sample}");
        }
        refused += tally.refused;
        mismatches.extend(tally.mismatches);
    }
    assert_eq!(refused, 0, "lines with refusals");
    let shown: Vec<&String> = mismatches.iter().take(40).collect();
    assert!(
        mismatches.is_empty(),
        "{} mismatches:\n{shown:#?}",
        mismatches.len()
    );
}

/// The Java conversions the fixtures do not reach.
#[test]
fn java_conversions() {
    use super::values::{cos_float, int_value};
    assert_eq!(int_value(&Object::Integer(0x1_0000_0005)), Some(5));
    let real = |text: &str| Object::Real(crate::tika::pdf::cos::Real::parse(text).unwrap());
    assert_eq!(int_value(&real("2.5")), Some(2));
    assert_eq!(int_value(&real("-2.5")), Some(-2));
    // "5.0" and "4.99999999" are the same float but not the same int.
    assert_eq!(int_value(&real("5.0")), Some(5));
    assert_eq!(int_value(&real("4.99999999")), Some(4));
    assert_eq!(int_value(&real("1e10")), Some(1_410_065_408));
    assert_eq!(int_value(&Object::Name("x".into())), None);
    assert_eq!(cos_float(-0.0).map(f32::to_bits), Ok(0));
    assert!(matches!(cos_float(f32::NAN), Err(PdfError::Runtime(_))));
    assert_eq!(
        super::values::string_value(b"Arial\x80\xad"),
        "Arial\u{2022}\0"
    );
    // The JDK replaces a high surrogate and the unit after it as one.
    assert_eq!(
        super::values::string_value(b"\xfe\xff\xd8\x00\x00A"),
        "\u{FFFD}"
    );
    assert_eq!(super::char_string(0xD800), vec![0xD800]);
    assert_eq!(super::char_string(0x1_0041), vec![0x41]);
    let swallowed = PdfError::Runtime("java.lang.IllegalArgumentException: x".to_owned());
    assert!(super::is_argument_or_unsupported(&swallowed));
    let number = PdfError::Runtime("NumberFormatException: For input string".to_owned());
    assert!(super::is_argument_or_unsupported(&number));
    let pointer = PdfError::Runtime("NullPointerException: no CMap".to_owned());
    assert!(!super::is_argument_or_unsupported(&pointer));
}

/// A field of `mapper.txt`: `<null>` is `None`.
fn field(value: &str) -> Option<&str> {
    (value != "<null>").then_some(value)
}

/// `FontMapperImpl`'s picks (`mapper.txt`, from `PdfFontSubstitutes.java`
/// in the image) for names, descriptors and `CIDSystemInfo`s.
#[test]
fn mapper_matches_pdfbox() {
    let vectors = String::from_utf8(fixture_files().remove("mapper.txt").unwrap()).unwrap();
    let objects = Objects::default();
    let mut checked = 0;
    for line in vectors.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        let name = field(fields[1]);
        let descriptor = (fields[2] != "<none>").then(|| {
            let mut dictionary = Dictionary::new();
            if let Some(font_name) = field(fields[2]) {
                dictionary.set("FontName", Object::Name(font_name.into()));
            }
            dictionary.set("Flags", Object::Integer(fields[3].parse().unwrap()));
            Descriptor::from_dictionary(&dictionary, &objects)
        });
        let picked = match fields[0] {
            "ttf" => mapper::true_type_font(name, descriptor.as_ref()),
            "box" => mapper::font_box_font(name, descriptor.as_ref()),
            _ => {
                let info = (fields[4] != "<none>").then(|| {
                    let mut dictionary = Dictionary::new();
                    for (key, value) in [("Registry", fields[4]), ("Ordering", fields[5])] {
                        if let Some(value) = field(value) {
                            dictionary.set(key, Object::Name(value.into()));
                        }
                    }
                    dictionary
                });
                mapper::cid_font(name, &objects, info.as_ref())
            }
        };
        assert_eq!(
            picked.map(|mapping| mapping.name),
            Ok(fields[fields.len() - 1]),
            "{line}"
        );
        checked += 1;
    }
    assert_eq!(checked, 2808);
}

/// A factory refusal and a descendant's error, from dictionaries.
#[test]
fn factory_errors() {
    let objects = Objects::default();
    let mut dictionary = Dictionary::new();
    dictionary.set("Subtype", Object::Name("CIDFontType2".into()));
    assert_eq!(
        load_font(&dictionary, &objects).err(),
        Some(PdfError::Io(
            "Type 2 descendant font not allowed".to_owned()
        ))
    );
    let mut descriptor = Dictionary::new();
    descriptor.set("FontFile3", Object::Integer(1));
    dictionary.set("Subtype", Object::Name("Type1".into()));
    dictionary.set("FontDescriptor", Object::Dictionary(descriptor.into()));
    // `PDType1CFont`: a `FontFile3` that is not a stream reads no bytes,
    // so the font takes a substitute.
    let font = load_font(&dictionary, &objects).unwrap();
    assert_eq!(class_name(&font), "PDType1CFont");
}
