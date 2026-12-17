//! `froe query` over the probe store of plan 0013's probe follow-up 2 and
//! CLI follow-up: what the pinned image's Oak 1.90.0 answered for each
//! statement (`froe::query::blob_store` and `froe::query::value_factory`
//! describe the probe), over a store froe writes with the same shape.
//!
//! The probe's repository: `/t/a` and `/t/b` with `mix:referenceable` and
//! a `jcr:uuid`; `/t/a` holds a 20000-byte binary in a `FileDataStore`
//! (`big`), a multi-valued binary of an inline and that external value
//! (`bigs`), an inline `small`, a `PATH` `/t/b` (`pathp`), a `NAME`
//! `jcr:title` (`namep`) and the STRING `[<uuid of b>]` (`s`); `/t/b` holds
//! the STRING `/t/b` (`s`).
//!
//! * External binaries: a string read throws `IllegalStateException`
//!   whatever the data store; content comparisons read the data store; a
//!   result column's `getString()` throws, its stream (JSON) is the
//!   record's content.
//! * Identifier paths `[uuid]`: never resolved, as the query's
//!   `NamePathMapper` has no `IdentifierManager` (an existing node's
//!   identifier matches nothing).
//! * Bind values: `ValueFactory`'s checks and texts, names and paths bound
//!   in their Oak form.

use std::path::{Path, PathBuf};
use std::process::Command;

use froe::PropertyType;
use froe::writer::record_writer::{
    ChildNodesToWrite, PropertyToWrite, PropertyValuesToWrite, RecordWriter, SegmentSink,
    sort_properties_for_template,
};
use froe::writer::store_writer::WritableRepository;

/// The probe's `jcr:uuid` of `/t/b`.
const UUID_B: &str = "37287c29-137e-442f-a733-ca4c3324f8fd";
/// The probe's `jcr:uuid` of `/t/a`.
const UUID_A: &str = "bcc89871-04d2-408f-8442-620ece98f34a";
/// The probe binary's SHA-256, its data store record name.
const DIGEST: &str = "024a11bc12d8709eed579a08725b40e62e958c70c085f7948132ca93df5760a8";
/// What the image's `getString()` threw over the probe binary's record.
const TOO_LONG: &str = "java.lang.IllegalStateException: String is too long: \
                        2325599249768739249; possibly trying to read a BLOB using getString; \
                        can not convert BLOB to String\n";

/// The probe binary: 20000 bytes `a`–`z` repeated, the first `0xFF`.
fn big() -> Vec<u8> {
    let mut big: Vec<u8> = (0..20000_u32)
        .map(|i| b'a' + u8::try_from(i % 26).expect("a letter"))
        .collect();
    big[0] = 0xFF;
    big
}

/// RFC 4648 base64 with padding.
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let word = chunk.iter().enumerate().fold(0_u32, |word, (at, byte)| {
            word | u32::from(*byte) << (16 - 8 * at)
        });
        for at in 0..4 {
            if at <= chunk.len() {
                out.push(char::from(ALPHABET[(word >> (18 - 6 * at) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// A value to write.
enum V {
    Text(&'static str),
    Owned(String),
    Inline(Vec<u8>),
    External(String),
}

/// A node to write: its primary type, mixins, properties and children.
#[derive(Default)]
struct N {
    primary: Option<&'static str>,
    mixins: Vec<String>,
    properties: Vec<(&'static str, PropertyType, Vec<V>, bool)>,
    children: Vec<(&'static str, N)>,
}

impl N {
    fn typed(primary: &'static str) -> Self {
        Self {
            primary: Some(primary),
            ..Self::default()
        }
    }

    fn single(mut self, name: &'static str, property_type: PropertyType, value: V) -> Self {
        self.properties
            .push((name, property_type, vec![value], false));
        self
    }

    fn multiple(mut self, name: &'static str, property_type: PropertyType, values: Vec<V>) -> Self {
        self.properties.push((name, property_type, values, true));
        self
    }

    fn names(self, name: &'static str, values: &[&'static str]) -> Self {
        self.multiple(
            name,
            PropertyType::Name,
            values.iter().map(|value| V::Text(value)).collect(),
        )
    }

    fn child(mut self, name: &'static str, node: N) -> Self {
        self.children.push((name, node));
        self
    }

    fn write<S: SegmentSink>(&self, writer: &mut RecordWriter<S>) -> froe::RecordIdentifier {
        let mut properties = Vec::new();
        for (name, property_type, values, multiple) in &self.properties {
            let records: Vec<_> = values
                .iter()
                .map(|value| match value {
                    V::Text(text) => writer.write_string(text),
                    V::Owned(text) => writer.write_string(text),
                    V::Inline(bytes) => writer.write_binary_content(bytes),
                    V::External(identifier) => writer.write_external_binary_identifier(identifier),
                })
                .collect::<Result<_, _>>()
                .expect("values");
            properties.push(PropertyToWrite {
                name: (*name).to_owned(),
                property_type: *property_type,
                values: if *multiple {
                    PropertyValuesToWrite::Multiple(records)
                } else {
                    PropertyValuesToWrite::Single(records[0])
                },
            });
        }
        sort_properties_for_template(&mut properties);
        let children: Vec<(String, froe::RecordIdentifier)> = self
            .children
            .iter()
            .map(|(name, node)| ((*name).to_owned(), node.write(writer)))
            .collect();
        let children = match children.len() {
            0 => ChildNodesToWrite::Zero,
            1 => {
                let (name, node) = children.into_iter().next().expect("one");
                ChildNodesToWrite::One { name, node }
            }
            _ => ChildNodesToWrite::Many(children),
        };
        writer
            .write_node(self.primary, &self.mixins, &children, &properties)
            .expect("node")
    }
}

fn node_type(name: &'static str, mixin: bool) -> N {
    N::typed("rep:NodeType")
        .single("jcr:nodeTypeName", PropertyType::Name, V::Text(name))
        .single(
            "jcr:isMixin",
            PropertyType::Boolean,
            V::Text(if mixin { "true" } else { "false" }),
        )
        .names("rep:mixinSubtypes", &[])
}

/// The probe store and its data store, removed on drop.
struct ProbeStore {
    root: PathBuf,
}

impl ProbeStore {
    fn new(name: &str) -> Self {
        Self::with_inline(name, b"abc")
    }

    fn with_inline(name: &str, bytes: &[u8]) -> Self {
        let root =
            std::env::temp_dir().join(format!("froe-query-probe-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let record = root
            .join("datastore")
            .join(&DIGEST[0..2])
            .join(&DIGEST[2..4])
            .join(&DIGEST[4..6]);
        std::fs::create_dir_all(&record).expect("data store");
        std::fs::write(record.join(DIGEST), big()).expect("record");
        let store = root.join("segmentstore");
        std::fs::create_dir_all(&store).expect("store");
        let external = format!("{DIGEST}#20000");
        let referenceable = |node: N, uuid: &'static str| N {
            mixins: vec!["mix:referenceable".to_owned()],
            ..node.single("jcr:uuid", PropertyType::String, V::Text(uuid))
        };
        let a = referenceable(N::typed("nt:unstructured"), UUID_A)
            .single("big", PropertyType::Binary, V::External(external.clone()))
            .multiple(
                "bigs",
                PropertyType::Binary,
                vec![V::Inline(b"xyz".to_vec()), V::External(external)],
            )
            .single("small", PropertyType::Binary, V::Inline(bytes.to_vec()))
            .single("pathp", PropertyType::Path, V::Text("/t/b"))
            .single("namep", PropertyType::Name, V::Text("jcr:title"))
            .single("s", PropertyType::String, V::Owned(format!("[{UUID_B}]")));
        let b = referenceable(N::typed("nt:unstructured"), UUID_B).single(
            "s",
            PropertyType::String,
            V::Text("/t/b"),
        );
        let types = N::typed("rep:NodeTypes")
            .child(
                "nt:base",
                node_type("nt:base", false)
                    .names("rep:supertypes", &[])
                    .names("rep:primarySubtypes", &["nt:unstructured"])
                    .names("rep:namedSingleValuedProperties", &["jcr:primaryType"]),
            )
            .child(
                "nt:unstructured",
                node_type("nt:unstructured", false)
                    .names("rep:supertypes", &["nt:base"])
                    .names("rep:primarySubtypes", &[])
                    .names("rep:namedSingleValuedProperties", &[]),
            )
            .child(
                "mix:referenceable",
                node_type("mix:referenceable", true)
                    .names("rep:supertypes", &[])
                    .names("rep:primarySubtypes", &[])
                    .names("rep:namedSingleValuedProperties", &["jcr:uuid"]),
            );
        let namespaces = N::typed("rep:Unstructured")
            .single(
                "jcr",
                PropertyType::String,
                V::Text("http://www.jcp.org/jcr/1.0"),
            )
            .single(
                "nt",
                PropertyType::String,
                V::Text("http://www.jcp.org/jcr/nt/1.0"),
            )
            .single(
                "mix",
                PropertyType::String,
                V::Text("http://www.jcp.org/jcr/mix/1.0"),
            )
            .single("rep", PropertyType::String, V::Text("internal"));
        let tree = N::default().child(
            "root",
            N::typed("rep:root")
                .child(
                    "jcr:system",
                    N::typed("rep:system")
                        .child("jcr:nodeTypes", types)
                        .child("rep:namespaces", namespaces),
                )
                .child("t", N::typed("nt:unstructured").child("a", a).child("b", b)),
        );
        let repository = WritableRepository::open(&store).expect("open");
        let generation = repository.writing_generation().expect("generation");
        let mut writer = repository.record_writer(generation);
        let head = tree.write(&mut writer);
        writer.finish().expect("finish");
        let previous = repository.head();
        assert!(repository.compare_and_set_head(previous, head));
        repository.close().expect("close");
        Self { root }
    }

    fn store(&self) -> PathBuf {
        self.root.join("segmentstore")
    }

    fn data_store(&self) -> PathBuf {
        self.root.join("datastore")
    }
}

impl Drop for ProbeStore {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// `froe query` with `options`: exit code, standard output, standard error.
fn run(store: &Path, options: &[&str], statement: &str) -> (i32, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_froe"))
        .arg("query")
        .args(options)
        .arg("--")
        .arg(store)
        .arg(statement)
        .output()
        .expect("run froe query");
    (
        output.status.code().expect("an exit code"),
        String::from_utf8(output.stdout).expect("UTF-8"),
        String::from_utf8(output.stderr).expect("UTF-8"),
    )
}

const FROM: &str =
    "SELECT [jcr:path] FROM [nt:unstructured] AS x WHERE ISDESCENDANTNODE(x, '/t') AND ";

/// The image's rows for `FROM` + `condition`: `jcr:path` and each path.
fn rows(paths: &[&str]) -> (i32, String, String) {
    let mut out = String::from("jcr:path\n");
    for path in paths {
        out.push_str(path);
        out.push('\n');
    }
    (0, out, String::new())
}

fn thrown(stderr: &str) -> (i32, String, String) {
    (3, "jcr:path\n".to_owned(), stderr.to_owned())
}

// Probe follow-up 2, item 1: what the image answered over the external
// binary with its FileDataStore (the probe's `ext-*` cases).
#[test]
fn external_binaries_are_read_as_the_image_reads_them() {
    let probe = ProbeStore::new("external");
    let data_store = probe.data_store();
    let data_store = data_store.to_str().expect("UTF-8");
    let with = ["--data-store", data_store];
    let condition = |condition: &str| format!("{FROM}{condition}");
    for (case, statement, binds, expected) in [
        (
            "ext-eq-string",
            condition("x.[big] = 'hello'"),
            vec![],
            rows(&[]),
        ),
        (
            "ext-like",
            condition("x.[big] LIKE 'h%'"),
            vec![],
            thrown(TOO_LONG),
        ),
        (
            "ext-lower",
            condition("LOWER(x.[big]) = 'x'"),
            vec![],
            thrown(TOO_LONG),
        ),
        (
            "ext-eq-binary",
            condition("x.[big] = CAST('hello' AS BINARY)"),
            vec![],
            rows(&[]),
        ),
        (
            "ext-gt-binary",
            condition("x.[big] > CAST('a' AS BINARY)"),
            vec![],
            rows(&["/t/a"]),
        ),
        (
            "ext-gt-string",
            condition("x.[big] > 'a'"),
            vec![],
            rows(&["/t/a"]),
        ),
        (
            "ext-in",
            condition("x.[big] IN ('a', 'b')"),
            vec![],
            rows(&[]),
        ),
        ("ext-eq-long", condition("x.[big] = 5"), vec![], rows(&[])),
        (
            "ext-multi-eq",
            condition("x.[bigs] = 'xyz'"),
            vec![],
            rows(&["/t/a"]),
        ),
        (
            "ext-length",
            condition("LENGTH(x.[big]) = 20000"),
            vec![],
            rows(&["/t/a"]),
        ),
        (
            "ext-bind-string",
            condition("x.[big] = $v"),
            vec!["v=hello"],
            rows(&[]),
        ),
        (
            "ext-bind-binary",
            condition("x.[big] = $v"),
            vec!["v=Binary:hello"],
            rows(&[]),
        ),
        (
            "ext-order",
            "SELECT [jcr:path] FROM [nt:unstructured] AS x WHERE ISDESCENDANTNODE(x, '/t') \
             ORDER BY x.[big]"
                .to_owned(),
            vec![],
            rows(&["/t/b", "/t/a"]),
        ),
    ] {
        let mut options = with.to_vec();
        for bind in &binds {
            options.extend(["--bind", bind]);
        }
        assert_eq!(
            run(&probe.store(), &options, &statement),
            expected,
            "{case}"
        );
    }
}

// Probe follow-up 2, item 1: external binaries as result columns, and
// without `--data-store`.
#[test]
fn external_binary_columns_are_read_as_the_image_reads_them() {
    let probe = ProbeStore::new("external-columns");
    let data_store = probe.data_store();
    let data_store = data_store.to_str().expect("UTF-8");
    let with = ["--data-store", data_store];
    let condition = |condition: &str| format!("{FROM}{condition}");
    // A result column: `getString()` throws; the stream is the record.
    let column = "SELECT x.[big], x.[small] FROM [nt:unstructured] AS x \
                  WHERE ISDESCENDANTNODE(x, '/t') AND x.[big] IS NOT NULL";
    assert_eq!(
        run(&probe.store(), &with, column),
        (3, "x.big\tx.small\n".to_owned(), TOO_LONG.to_owned())
    );
    let (code, out, err) = run(
        &probe.store(),
        &["--format", "json", "--data-store", data_store],
        column,
    );
    let encoded = base64(&big());
    assert_eq!(
        (code, out, err),
        (
            0,
            format!(
                "{{\"columns\":[\"x.big\",\"x.small\"]}}\n{{\"values\":[{{\"type\":\"Binary\",\
                 \"value\":{{\"base64\":\"{encoded}\"}}}},{{\"type\":\"Binary\",\"value\":\
                 {{\"base64\":\"YWJj\"}}}}]}}\n"
            ),
            String::new()
        )
    );
    // A multi-valued column: `Row.getValues()` itself throws.
    let multi = "SELECT x.[bigs] FROM [nt:unstructured] AS x \
                 WHERE ISDESCENDANTNODE(x, '/t') AND x.[bigs] IS NOT NULL";
    for format in ["text", "json"] {
        let (code, _, err) = run(
            &probe.store(),
            &["--format", format, "--data-store", data_store],
            multi,
        );
        assert_eq!((code, err.as_str()), (3, TOO_LONG), "{format}");
    }
    // Without the data store: a string read and the length need none;
    // content is refused, as an S3 or Azure store's would be.
    assert_eq!(
        run(&probe.store(), &[], &condition("x.[big] LIKE 'h%'")),
        thrown(TOO_LONG)
    );
    assert_eq!(
        run(&probe.store(), &[], &condition("LENGTH(x.[big]) = 20000")),
        rows(&["/t/a"])
    );
    let (code, _, err) = run(&probe.store(), &[], &condition("x.[big] = 'hello'"));
    assert_eq!(code, 4);
    assert!(err.starts_with("R-query-external-blob: "), "{err}");
}

// Exercise a real long binary's 4 KiB block boundaries. The first ends
// inside a supplementary code point, the second inside the malformed
// encoding of a surrogate (one replacement in Java). EOF cuts off a pair.
#[test]
fn long_binary_rows_preserve_java_text_and_base64_across_blocks() {
    let mut binary = vec![b'a'; 4095];
    binary.extend("😀".as_bytes());
    binary.resize(8191, b'b');
    binary.extend([0xed, 0xa0, 0x80, b'\n', b'\t', b'\\', b'"', 0x1b]);
    binary.extend(vec![b'c'; 70_000]);
    binary.extend([0xf0, 0x90]);
    let probe = ProbeStore::with_inline("long", &binary);
    let statement = "SELECT x.[small] FROM [nt:unstructured] AS x WHERE x.[small] IS NOT NULL";
    let (code, out, err) = run(&probe.store(), &[], statement);
    assert_eq!((code, err), (0, String::new()));
    let expected = format!(
        "{}😀{}�\\n\\t\\\\\"\\u001B{}�",
        "a".repeat(4095),
        "b".repeat(4092),
        "c".repeat(70_000)
    );
    assert_eq!(out, format!("x.small\n{expected}\n"));
    let (code, out, err) = run(&probe.store(), &["--format", "json"], statement);
    assert_eq!((code, err), (0, String::new()));
    assert_eq!(
        out,
        format!(
            "{{\"columns\":[\"x.small\"]}}\n{{\"values\":[{{\"type\":\"Binary\",\"value\":{{\"base64\":\"{}\"}}}}]}}\n",
            base64(&binary)
        )
    );
    for (format, size) in [
        ("text", expected.len()),
        ("json", out.lines().nth(1).unwrap().len()),
    ] {
        let limited = |limit: usize| {
            run(
                &probe.store(),
                &["--format", format, "--max-row-bytes", &limit.to_string()],
                statement,
            )
        };
        assert_eq!(limited(size).0, 0);
        let (code, partial, err) = limited(size - 1);
        assert_eq!(code, 1);
        assert!(err.contains(&format!("--max-row-bytes {}", size - 1)));
        assert_eq!(partial.lines().count(), 1);
    }

    // The first column has spilled before reading the second one throws.
    let late_failure =
        "SELECT x.[small], x.[big] FROM [nt:unstructured] AS x WHERE x.[small] IS NOT NULL";
    assert_eq!(
        run(&probe.store(), &[], late_failure),
        (3, "x.small\tx.big\n".to_owned(), TOO_LONG.to_owned())
    );
    let (code, partial, err) = run(&probe.store(), &["--format", "json"], late_failure);
    assert_eq!(code, 4);
    assert!(err.starts_with("R-query-external-blob: "));
    assert_eq!(partial, "{\"columns\":[\"x.small\",\"x.big\"]}\n");
}

// A missing temporary directory affects only rows that cross the memory
// threshold. The sink must stop instead of buffering the rest in memory.
#[cfg(unix)]
#[test]
fn a_row_that_cannot_spill_stops_before_printing_its_first_field() {
    let probe = ProbeStore::with_inline("spill", &vec![b'a'; 70_000]);
    let query = |field: &str| {
        Command::new(env!("CARGO_BIN_EXE_froe"))
            .env("TMPDIR", probe.root.join("absent"))
            .arg("query")
            .arg(probe.store())
            .arg(format!(
                "SELECT x.[s], x.[{field}] FROM [nt:unstructured] AS x WHERE x.[small] IS NOT NULL"
            ))
            .output()
            .expect("run query")
    };
    assert!(query("namep").status.success());
    let failure = query("small");
    assert_eq!(failure.status.code(), Some(1));
    assert_eq!(failure.stdout, b"x.s\tx.small\n");
}

// Probe follow-up 2, item 2: `[uuid]` of an existing node is no path to
// the query (the probe's `id-*` cases).
#[test]
fn identifier_paths_resolve_to_nothing_as_in_the_image() {
    let probe = ProbeStore::new("identifiers");
    let id = format!("[{UUID_B}]");
    let condition = |condition: String| format!("{FROM}{condition}");
    for (case, statement, binds, expected) in [
        (
            "id-cast-path",
            condition(format!("x.[pathp] = CAST('{id}' AS PATH)")),
            vec![],
            rows(&[]),
        ),
        (
            "id-cast-name",
            condition(format!("x.[namep] = CAST('{id}' AS NAME)")),
            vec![],
            rows(&[]),
        ),
        (
            "id-literal-path",
            condition(format!("x.[pathp] = '{id}'")),
            vec![],
            rows(&[]),
        ),
        (
            "id-literal-name",
            condition(format!("x.[namep] = '{id}'")),
            vec![],
            rows(&[]),
        ),
        (
            "id-literal-path-ne",
            condition(format!("x.[pathp] <> '{id}'")),
            vec![],
            rows(&["/t/a"]),
        ),
        (
            "id-like-path",
            condition(format!("x.[pathp] LIKE '{id}'")),
            vec![],
            rows(&[]),
        ),
        (
            "id-in-path",
            condition(format!("x.[pathp] IN ('{id}', '/t/b')")),
            vec![],
            rows(&["/t/a"]),
        ),
        (
            "id-bind-path-on-path",
            condition("x.[pathp] = $v".to_owned()),
            vec![format!("v=Path:{id}")],
            rows(&[]),
        ),
        (
            "id-bind-path-on-string",
            condition("x.[s] = $v".to_owned()),
            vec![format!("v=Path:{id}")],
            rows(&["/t/a"]),
        ),
        (
            "id-bind-path-on-name",
            condition("x.[namep] = $v".to_owned()),
            vec![format!("v=Path:{id}")],
            rows(&[]),
        ),
        (
            "id-bind-string-on-path",
            condition("x.[pathp] = $v".to_owned()),
            vec![format!("v=String:{id}")],
            rows(&[]),
        ),
        (
            "id-bind-path-on-idstring",
            condition("x.[s] = $v".to_owned()),
            vec!["v=Path:/t/b".to_owned()],
            rows(&["/t/b"]),
        ),
    ] {
        let mut options = Vec::new();
        for bind in &binds {
            options.extend(["--bind", bind.as_str()]);
        }
        assert_eq!(
            run(&probe.store(), &options, &statement),
            expected,
            "{case}"
        );
    }
    assert_eq!(
        run(&probe.store(), &[], &condition(format!("NAME(x) = '{id}'"))),
        (
            3,
            String::new(),
            format!(
                "javax.jcr.query.InvalidQueryException: java.lang.IllegalArgumentException: Not \
                 a valid JCR name: {id}\n"
            )
        )
    );
}

// CLI follow-up: bind values pass `ValueFactory`'s checks with its texts,
// and names and paths bind in their Oak form (the probe's `vf-*` cases).
#[test]
fn bind_values_pass_the_value_factory_as_in_the_image() {
    let probe = ProbeStore::new("binds");
    let expanded = format!("{FROM}x.[namep] = $v");
    assert_eq!(
        run(
            &probe.store(),
            &["--bind", "v=Name:{http://www.jcp.org/jcr/1.0}title"],
            &expanded
        ),
        rows(&["/t/a"])
    );
    assert_eq!(
        run(
            &probe.store(),
            &["--bind", "v=Path:/t/./b/../b"],
            &format!("{FROM}x.[pathp] = $v")
        ),
        rows(&["/t/a"])
    );
    for (bind, stderr) in [
        (
            "v=Name:a:",
            "javax.jcr.ValueFormatException: Invalid name: a:",
        ),
        (
            "v=Name:{http://unknown.example/x}a",
            "javax.jcr.ValueFormatException: Invalid name: {http://unknown.example/x}a",
        ),
        (
            "v=Path:/..",
            "javax.jcr.ValueFormatException: Invalid path: /..",
        ),
        (
            "v=Reference:x",
            "javax.jcr.ValueFormatException: Invalid reference value x",
        ),
        (
            "v=WeakReference:-1-0-0-0-0",
            "javax.jcr.ValueFormatException: Invalid weak reference value -1-0-0-0-0",
        ),
        (
            "v=URI:a b",
            "javax.jcr.ValueFormatException: Invalid value a b for type URI",
        ),
    ] {
        assert_eq!(
            run(&probe.store(), &["--bind", bind], &expanded),
            (3, String::new(), format!("{stderr}\n")),
            "{bind}"
        );
    }
}

// The deepest statement froe answers, the 3999-operator `OR` chain over
// distinct properties (QL §13.5: the image answered it), recurses deeper
// than a process's main thread allows in a debug build: `froe query`
// answers it on a thread of `froe::query::STACK_SIZE`; on the main
// thread the process dies of a stack overflow.
#[test]
fn the_deepest_or_chain_answers_on_the_query_thread() {
    let probe = ProbeStore::new("deepest-or");
    let mut statement = String::from("SELECT [jcr:path] FROM [nt:base] WHERE [p0] = 1");
    for property in 1..=3999 {
        use std::fmt::Write as _;
        write!(statement, " OR [p{property}] = 1").expect("a String takes the text");
    }
    assert_eq!(run(&probe.store(), &[], &statement), rows(&[]));
}

// A 10-step nested `XPath` path union (1024 statements / 1023 unions, which
// the image answered cold and warm) answers end-to-end on `froe query`'s
// sized query thread.
#[test]
fn the_deepest_xpath_union_answers_on_the_query_thread() {
    let probe = ProbeStore::new("deepest-xpath");
    let statement = format!("/jcr:root/content/t{}", "/(a|b)".repeat(10));
    assert_eq!(
        run(&probe.store(), &["--language", "xpath"], &statement),
        (
            0,
            "jcr:path\tjcr:score\tjcr:primaryType\n".to_owned(),
            String::new()
        )
    );
}
