//! Synchronous and hybrid Lucene definitions over extracted binaries and
//! custom analyzers (`write-index-lifecycle.md` §6.6): the text Oak's
//! Tika extracts, the analyzers an `analyzers` node builds and the
//! `compressingCodec` writer.
//!
//! A synchronous definition's `:data` holds Oak's random `uniqueKey` and
//! commit times, so its files are not compared as digest lines; each
//! index is enumerated by the judge on both sides and compared document by
//! document instead ([`assert_synchronous_indexes_enumerate_identically`]).
//! The enumeration compares live documents; the definitions
//! [`crate::content_edit_lucene_incremental`] updates batch by batch are
//! compared file by file as well.

use super::*;

/// The synchronous definitions the cases add, by name.
pub(crate) const SYNCHRONOUS: &[&str] = &[
    "binaries",
    "limit",
    "standard",
    "german",
    "whitespace",
    "thai",
    "cjk",
    "french",
    "codec",
    "incremental",
    "suggest",
    "facets",
    "regex",
    "nulls",
    "aggregate",
    "order-incremental",
    "order-reindex",
];

/// The definition path of the synchronous definition `name`.
pub(crate) fn synchronous_path(name: &str) -> String {
    format!("/oak:index/froe-edits-sync-{name}")
}

/// The hybrid definition the cases add; its lane builds `:data`.
pub(crate) const HYBRID: &str = "/oak:index/froe-edits-lucene-hybrid";

fn root() -> String {
    format!("{EDITED}/lucene")
}

fn binary(content: &[u8]) -> String {
    typed("Binary", &format!(r#"{{"base64":"{}"}}"#, base64(content)))
}

/// A node holding `content` as `jcr:data` under `mime`, with `extra`
/// properties (JSON members, may be empty).
fn file(name: &str, mime: &str, content: &[u8], extra: &str) -> String {
    let separator = if extra.is_empty() { "" } else { "," };
    format!(
        r#""{name}":{{"primaryType":"nt:unstructured","properties":{{"jcr:mimeType":{},"jcr:data":{}{separator}{extra}}}}}"#,
        string(mime),
        binary(content)
    )
}

/// A node titled `title`.
fn titled(name: &str, title: &str) -> String {
    format!(
        r#""{name}":{{"primaryType":"nt:unstructured","properties":{{"jcr:title":{}}}}}"#,
        string(title)
    )
}

/// A node with no properties of its own (JSON members of children).
fn node(members: &[String]) -> String {
    format!(
        r#""primaryType":"nt:unstructured","children":{{{}}}"#,
        members.join(",")
    )
}

/// The members of a definition including `included` only: `jcr:title`
/// analyzed and property-indexed, every property node-scope indexed (so
/// a binary's text reaches `:fulltext`), and `extra` members and
/// children.
fn definition(included: &str, lanes: Option<&str>, extra: &str, children: &str) -> String {
    let rules = concat!(
        r#""indexRules":{"primaryType":"nt:unstructured","children":{"nt:unstructured":{"primaryType":"nt:unstructured","children":{"properties":{"primaryType":"nt:unstructured","children":{"#,
        r#""title":{"primaryType":"nt:unstructured","properties":{"name":{"type":"String","value":"jcr:title"},"propertyIndex":{"type":"Boolean","value":true},"analyzed":{"type":"Boolean","value":true},"nodeScopeIndex":{"type":"Boolean","value":true}}},"#,
        r#""all":{"primaryType":"nt:unstructured","properties":{"name":{"type":"String","value":".*"},"isRegexp":{"type":"Boolean","value":true},"nodeScopeIndex":{"type":"Boolean","value":true}}}"#,
        r#"}}}}}}"#
    );
    let lanes = lanes.map_or_else(String::new, |lanes| {
        format!(r#","async":{}"#, typed_values("String", lanes))
    });
    let extra = if extra.is_empty() {
        String::new()
    } else {
        format!(",{extra}")
    };
    let children = if children.is_empty() {
        String::new()
    } else {
        format!(",{children}")
    };
    format!(
        r#""primaryType":"oak:QueryIndexDefinition","properties":{{"type":{},"compatVersion":{},"includedPaths":{}{lanes}{extra}}},"children":{{{rules}{children}}}"#,
        string("lucene"),
        typed("Long", "2"),
        typed_values("String", &format!("\"{included}\""))
    )
}

/// An `analyzers` child whose `default` has `members`.
fn analyzers(members: &str) -> String {
    format!(
        r#""analyzers":{{"primaryType":"nt:unstructured","children":{{"default":{{"primaryType":"nt:unstructured",{members}}}}}}}"#
    )
}

/// The members of an analyzer named by class.
fn analyzer_class(class: &str) -> String {
    format!(r#""properties":{{"class":{}}}"#, string(class))
}

/// The members of an analyzer composed from factories: `char_filters`
/// and `filters` are `(name, parameters)` in order.
fn composed(
    char_filters: &[(&str, &[(&str, &str)])],
    tokenizer: &str,
    filters: &[(&str, &[(&str, &str)])],
) -> String {
    let factory = |name: &str, parameters: &[(&str, &str)]| {
        let properties: Vec<String> = parameters
            .iter()
            .map(|(key, value)| format!(r#""{key}":{}"#, string(value)))
            .collect();
        format!(
            r#""{name}":{{"primaryType":"nt:unstructured","properties":{{{}}}}}"#,
            properties.join(",")
        )
    };
    let list = |items: &[(&str, &[(&str, &str)])]| {
        items
            .iter()
            .map(|(name, parameters)| factory(name, parameters))
            .collect::<Vec<_>>()
            .join(",")
    };
    let mut children = vec![format!(
        r#""tokenizer":{{"primaryType":"nt:unstructured","properties":{{"name":{}}}}}"#,
        string(tokenizer)
    )];
    if !char_filters.is_empty() {
        children.push(format!(
            r#""charFilters":{{"primaryType":"nt:unstructured","children":{{{}}}}}"#,
            list(char_filters)
        ));
    }
    if !filters.is_empty() {
        children.push(format!(
            r#""filters":{{"primaryType":"nt:unstructured","children":{{{}}}}}"#,
            list(filters)
        ));
    }
    format!(r#""children":{{{}}}"#, children.join(","))
}

/// One synchronous case: the definition `name` over `root/name`, holding
/// `members`.
fn synchronous_case(
    r: &mut Runner,
    id: &str,
    name: &str,
    extra: &str,
    analyzer: &str,
    members: &[String],
) {
    let included = format!("{}/{name}", root());
    let analyzer = if analyzer.is_empty() {
        String::new()
    } else if analyzer.starts_with("\"tika\"") {
        analyzer.to_owned()
    } else {
        analyzers(analyzer)
    };
    r.run(&Case::saved(
        id,
        &[
            add_with(&included, &node(members)),
            add_with(
                &synchronous_path(name),
                &definition(&included, None, extra, &analyzer),
            ),
        ],
    ));
}

/// Oak builds the cases' starting state: the subtree they add under.
pub(crate) fn setup(port: u16) {
    oak_apply(port, &add(&root(), "nt:unstructured"));
}

/// Runs the Lucene cases on both sides.
pub(crate) fn run(r: &mut Runner) {
    binaries(r);
    analyzer_cases(r);
    synchronous_case(
        r,
        "LU-codec",
        "codec",
        &format!(r#""codec":{}"#, string("compressingCodec")),
        "",
        &[
            titled("t1", "Compressed stored fields zebra"),
            file("rtf", "application/rtf", RTF, ""),
            file("xml", "application/xml", XML, ""),
        ],
    );
    hybrid(r);
    crate::content_edit_lucene_incremental::run(r);
    crate::content_edit_lucene_documents::run(r);
    crate::content_edit_lucene_order::run(r);
    r.run(&Case::refused(
        "LU-bad-analyzer",
        &[
            add_with(
                &format!("{}/bad", root()),
                &node(&[titled("t", "never indexed")]),
            ),
            add_with(
                &synchronous_path("bad"),
                &definition(
                    &format!("{}/bad", root()),
                    None,
                    "",
                    &analyzers(&composed(&[], "NoSuchTokenizer", &[])),
                ),
            ),
        ],
        "NoSuchTokenizer",
        "NoSuchTokenizer",
    ));
}

const RTF: &[u8] = br"{\rtf1\ansi\deff0{\fonttbl{\f0 Times;}}\pard Rich zebra text with caf\'e9 and \b bold\b0 words.\par Second paragraph.\par}";

const XML: &[u8] =
    b"<?xml version=\"1.0\" encoding=\"UTF-8\"?><doc><title>Marked zebra</title><p lang=\"en\">Body caf\xc3\xa9 text</p></doc>";

fn binaries(r: &mut Runner) {
    let big: Vec<u8> = "zebra crossing number "
        .bytes()
        .cycle()
        .take(20_000)
        .collect();
    // Past one 256 KiB bulk segment, which the index pass reads back.
    let huge: Vec<u8> = "okapi crossing number "
        .bytes()
        .cycle()
        .take(300_000)
        .collect();
    synchronous_case(
        r,
        "LU-binaries",
        "binaries",
        "",
        "",
        &[
            file("rtf", "application/rtf", RTF, ""),
            file("xml", "application/xml", XML, ""),
            file("html", "text/html", b"<html><head><title>Page zebra</title></head><body><p>Hello <b>web</b> caf\xc3\xa9</p></body></html>", ""),
            file("plain", "text/plain", "Plain zebra caf\u{e9} text\n".as_bytes(), ""),
            file("latin", "text/plain", b"Latin zebra caf\xe9 na\xefve\n", &format!(r#""jcr:encoding":{}"#, string("ISO-8859-1"))),
            file("charset", "text/plain;charset=UTF-8", "Declared zebra \u{20ac}\n".as_bytes(), ""),
            file("csv", "text/csv", b"a,b\nzebra,1\n", ""),
            file("big", "text/plain", &big, ""),
            file("huge", "text/plain", &huge, ""),
            file("pdf", "application/pdf", &pdf("PDF zebra text"), ""),
            file("odt", "application/vnd.oasis.opendocument.text", &odt("Open document zebra"), ""),
            file("broken", "application/pdf", b"%PDF-1.4 truncated", ""),
            file("picture", "image/png", b"\x89PNG\r\n\x1a\n", ""),
            file("unknown", "application/x-froe-unknown", b"zebra", ""),
        ],
    );
    let long: Vec<u8> = "one two three four five six seven eight nine ten "
        .bytes()
        .cycle()
        .take(2_000)
        .collect();
    synchronous_case(
        r,
        "LU-limit",
        "limit",
        "",
        // Not an analyzer: the `tika` child, which holds the limit.
        &format!(
            r#""tika":{{"primaryType":"nt:unstructured","properties":{{"maxExtractLength":{}}}}}"#,
            typed("Long", "25")
        ),
        &[
            file("long", "text/plain", &long, ""),
            file("rtf", "application/rtf", RTF, ""),
            // A surrogate pair the limit splits.
            file(
                "emoji",
                "text/plain",
                "abcdefghijklmnopqrstuvwx\u{1F600}yz\n".as_bytes(),
                "",
            ),
        ],
    );
}

fn analyzer_cases(r: &mut Runner) {
    synchronous_case(
        r,
        "LU-standard",
        "standard",
        "",
        &composed(
            &[],
            "Standard",
            &[("LowerCase", &[]), ("Stop", &[]), ("PorterStem", &[])],
        ),
        &[
            titled("t1", "The Running Zebras were jumping"),
            titled("t2", "Connections and connected nodes"),
            file("rtf", "application/rtf", RTF, ""),
        ],
    );
    synchronous_case(
        r,
        "LU-german",
        "german",
        "",
        &analyzer_class("org.apache.lucene.analysis.de.GermanAnalyzer"),
        &[
            titled("t1", "Die schönen Häuser und Straßen"),
            titled("t2", "Fußgängerübergänge überqueren"),
        ],
    );
    synchronous_case(
        r,
        "LU-whitespace",
        "whitespace",
        "",
        &composed(
            &[("HTMLStrip", &[])],
            "Whitespace",
            &[
                ("ASCIIFolding", &[]),
                (
                    "WordDelimiter",
                    &[
                        ("generateWordParts", "1"),
                        ("generateNumberParts", "1"),
                        ("catenateWords", "1"),
                        ("splitOnCaseChange", "1"),
                    ],
                ),
                ("LowerCase", &[]),
            ],
        ),
        &[
            titled("t1", "<b>Wi-Fi</b> PowerShot500 café"),
            titled("t2", "naïve O'Neil's e-mail"),
            file(
                "plain",
                "text/plain",
                "Delimited-words CamelCase zebra\n".as_bytes(),
                "",
            ),
        ],
    );
    language_cases(r);
}

/// The analyzers Lucene builds by `class` and a French factory chain.
fn language_cases(r: &mut Runner) {
    synchronous_case(
        r,
        "LU-thai",
        "thai",
        "",
        &analyzer_class("org.apache.lucene.analysis.th.ThaiAnalyzer"),
        &[
            titled("t1", "การที่ได้ต้องแสดงว่างานดี"),
            titled("t2", "ภาษาไทย ง่าย"),
        ],
    );
    synchronous_case(
        r,
        "LU-cjk",
        "cjk",
        "",
        &analyzer_class("org.apache.lucene.analysis.cjk.CJKAnalyzer"),
        &[
            titled("t1", "日本語のテキスト解析"),
            titled("t2", "中文分词 한국어"),
        ],
    );
    synchronous_case(
        r,
        "LU-french",
        "french",
        "",
        &composed(
            &[],
            "Standard",
            &[
                ("Elision", &[]),
                ("LowerCase", &[]),
                ("FrenchLightStem", &[]),
            ],
        ),
        &[
            titled("t1", "L'avion des chevaux"),
            titled("t2", "Les journaux d'aujourd'hui"),
        ],
    );
}

/// A hybrid definition with an `analyzers` node over binaries: froe
/// writes its `:property-index`; the lane builds the rest.
fn hybrid(r: &mut Runner) {
    let included = format!("{}/hybrid", root());
    r.run(&Case::saved(
        "LU-hybrid",
        &[
            add_with(
                &included,
                &node(&[
                    titled("t1", "Hybrid zebra"),
                    file("rtf", "application/rtf", RTF, ""),
                    file("pdf", "application/pdf", &pdf("Hybrid PDF"), ""),
                ]),
            ),
            add_with(
                HYBRID,
                &definition(
                    &included,
                    Some("\"async\",\"nrt\""),
                    "",
                    &analyzers(&composed(&[], "Standard", &[("LowerCase", &[])])),
                ),
            ),
        ],
    ));
}

/// A one-page PDF showing `text` in Helvetica.
fn pdf(text: &str) -> Vec<u8> {
    let stream = format!("BT /F1 12 Tf 72 712 Td ({text}) Tj ET");
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_owned(),
        format!("<< /Length {} >>\nstream\n{stream}\nendstream", stream.len()),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"
            .to_owned(),
    ];
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for (index, object) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n{object}\nendobj\n", index + 1).bytes());
    }
    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
    for offset in offsets {
        out.extend(format!("{offset:010} 00000 n \n").bytes());
    }
    out.extend(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .bytes(),
    );
    out
}

/// An `OpenDocument` text holding one paragraph `text`, stored entries.
fn odt(text: &str) -> Vec<u8> {
    let content = format!(
        concat!(
            r#"<?xml version="1.0" encoding="UTF-8"?>"#,
            r#"<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" office:version="1.2">"#,
            r#"<office:body><office:text><text:h text:outline-level="1">Heading</text:h><text:p>{}</text:p></office:text></office:body></office:document-content>"#
        ),
        text
    );
    stored_zip(&[
        ("mimetype", b"application/vnd.oasis.opendocument.text"),
        ("content.xml", content.as_bytes()),
    ])
}

/// A zip of `entries`, each stored.
fn stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in entries {
        let offset = u32::try_from(out.len()).unwrap();
        let crc = crc32(data);
        let size = u32::try_from(data.len()).unwrap();
        let name_length = u16::try_from(name.len()).unwrap();
        let mut header = Vec::new();
        header.extend(0x0403_4b50_u32.to_le_bytes());
        header.extend(10_u16.to_le_bytes()); // version needed
        header.extend(0_u16.to_le_bytes()); // flags
        header.extend(0_u16.to_le_bytes()); // stored
        header.extend(0_u32.to_le_bytes()); // time and date
        header.extend(crc.to_le_bytes());
        header.extend(size.to_le_bytes());
        header.extend(size.to_le_bytes());
        header.extend(name_length.to_le_bytes());
        header.extend(0_u16.to_le_bytes());
        out.extend(&header);
        out.extend(name.as_bytes());
        out.extend(*data);
        central.extend(0x0201_4b50_u32.to_le_bytes());
        central.extend(20_u16.to_le_bytes());
        central.extend(&header[4..]);
        central.extend([0_u8; 8]); // comment, disk, internal attributes
        central.extend(0_u32.to_le_bytes()); // external attributes
        central.extend(offset.to_le_bytes());
        central.extend(name.as_bytes());
    }
    let central_offset = u32::try_from(out.len()).unwrap();
    let central_size = u32::try_from(central.len()).unwrap();
    let count = u16::try_from(entries.len()).unwrap();
    out.extend(&central);
    out.extend(0x0605_4b50_u32.to_le_bytes());
    out.extend([0_u8; 4]);
    out.extend(count.to_le_bytes());
    out.extend(count.to_le_bytes());
    out.extend(central_size.to_le_bytes());
    out.extend(central_offset.to_le_bytes());
    out.extend(0_u16.to_le_bytes());
    out
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFF_u32;
    for byte in data {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// Each synchronous index the cases built, enumerated by the judge from
/// both stores, holds the same documents with the same fields, terms,
/// postings, stored values, doc values and norms. Returns how many
/// enumerated lines were compared.
pub(crate) fn assert_synchronous_indexes_enumerate_identically(
    froe_store: &Path,
    oak_store: &Path,
    work: &Path,
) -> usize {
    let judge = Judge::compile();
    let directory = work.join("lucene-enumerations");
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).expect("create the enumeration directory");
    let mut compared = 0;
    // Every synchronous definition, the nested one included: the dump
    // selects a nested definition by its full path, as oak-run's
    // `--index-paths` does, so it is enumerated like the root ones.
    let definitions: Vec<(String, String)> = SYNCHRONOUS
        .iter()
        .map(|name| (synchronous_path(name), name.replace('/', "_")))
        .chain(std::iter::once((
            crate::content_edit_lucene_documents::nested_definition(),
            "nested".to_owned(),
        )))
        .collect();
    let dump = |store: &Path, side: &str| {
        let output = directory.join(format!("{side}-dump"));
        let mut arguments = vec![
            "index".to_owned(),
            "dump".to_owned(),
            store.to_str().expect("utf-8").to_owned(),
            "--output".to_owned(),
            output.to_str().expect("utf-8").to_owned(),
        ];
        for (path, _) in &definitions {
            arguments.push("--index".to_owned());
            arguments.push(path.clone());
        }
        let borrowed: Vec<&str> = arguments.iter().map(String::as_str).collect();
        froe(&borrowed);
        crate::phase_lucene_reindex::dumped_index_directories(&output)
    };
    let oak_indexes = dump(oak_store, "oak");
    let froe_indexes = dump(froe_store, "froe");
    for (path, flattened) in &definitions {
        let find = |indexes: &[crate::phase_lucene_reindex::DumpedIndex]| {
            indexes
                .iter()
                .find(|index| &index.index_path == path)
                .unwrap_or_else(|| panic!("{path} was not dumped"))
                .path
                .clone()
        };
        let oak_text = crate::phase_lucene_reindex::enumerate(
            judge,
            &find(&oak_indexes),
            &directory,
            &format!("oak-{flattened}.txt"),
        );
        let froe_text = crate::phase_lucene_reindex::enumerate(
            judge,
            &find(&froe_indexes),
            &directory,
            &format!("froe-{flattened}.txt"),
        );
        let theirs = lucene_enumeration::Enumeration::parse(&oak_text);
        let ours = lucene_enumeration::Enumeration::parse(&froe_text);
        // The order cases' tree is built so that Oak's order is neither by
        // name nor parent-first: without that, agreeing on it says nothing.
        assert!(
            !crate::content_edit_lucene_order::pins_the_order(flattened)
                || !theirs.is_name_sorted_pre_order(),
            "{path}: Oak numbered the documents in a name-sorted pre-order, so the order \
             cases pin nothing"
        );
        match lucene_enumeration::compare("oak", &theirs, "froe", &ours) {
            Ok(lines) => {
                eprintln!(
                    "    {path}: {} documents, {lines} enumerated lines identical",
                    ours.document_count()
                );
                compared += lines;
            }
            Err(difference) => panic!(
                "{path}: froe's synchronous index enumerates differently from Oak's.\n{difference}"
            ),
        }
    }
    compared
}

/// Whether a digest line belongs to a synchronous definition's `:data` or
/// `:suggest-data`, which [`assert_synchronous_indexes_enumerate_identically`]
/// and [`crate::content_edit_lucene_incremental::assert_directories_agree`]
/// compare instead.
pub(crate) fn is_synchronous_index_data(path: &str) -> bool {
    let fds = format!("{}/:data", crate::content_edit_datastore::LUCENE);
    if path == fds || path.starts_with(&format!("{fds}/")) {
        return true;
    }
    if crate::content_edit_lucene_documents::is_nested_index_data(path) {
        return true;
    }
    SYNCHRONOUS.iter().any(|name| {
        [":data", ":suggest-data"].iter().any(|child| {
            let data = format!("{}/{child}", synchronous_path(name));
            path == data || path.starts_with(&format!("{data}/"))
        })
    })
}

/// [`assert_synchronous_indexes_enumerate_identically`], reported.
pub(crate) fn report_synchronous_indexes(froe_store: &Path, oak_store: &Path, work: &Path) {
    let lines = assert_synchronous_indexes_enumerate_identically(froe_store, oak_store, work);
    eprintln!(
        "  {} synchronous Lucene indexes, the nested one included: {lines} enumerated \
         lines identical",
        SYNCHRONOUS.len() + 1
    );
    let files =
        crate::content_edit_lucene_incremental::assert_directories_agree(froe_store, oak_store);
    eprintln!("  incrementally updated Lucene directories: {files} files agree with Oak's");
    let nested =
        crate::content_edit_lucene_documents::assert_nested_directory_agrees(froe_store, oak_store);
    eprintln!("  the nested synchronous definition: {nested} files agree with Oak's");
    let order = crate::content_edit_lucene_order::assert_directories_agree(froe_store, oak_store);
    eprintln!(
        "  the document-order definitions: {order} files agree with Oak's, in Oak's \
         document order"
    );
}
