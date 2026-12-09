//! The `content_edit` phase: `froe apply` against Oak's own JCR commit of
//! the same batch (plan 0011, task 1112).
//!
//! Both sides start from the very same stopped store. A booted Sling first
//! builds the edited subtree through Oak's JCR session — so every index
//! over it is Oak's own — and installs an *edit probe*: a JSP that applies
//! a batch through `javax.jcr.Session` calls and one `save()`, with a
//! `save()` and then `Workspace.copy` for a copy (a save boundary),
//! exactly the calls froe's semantics are specified from. That store is extracted; froe applies the batch to one
//! copy, and Oak applies it through the probe to another.
//!
//! The comparison is restricted to what the batch can reach: every digest
//! line that names the edited subtree, the index storage included, with
//! `:count_*` removed (drawn from a random generator on both sides) and
//! the copy's fresh identifiers matched through the copy rather than byte
//! for byte (random on both sides too). A booting Sling writes content of
//! its own under `/var`, which no line about the edited subtree names.

use std::fmt::Write as _;

use super::*;

/// The subtree every edit stays inside.
const EDITED: &str = "/content/froe-edits";

/// The word the edited title carries, which the async lane must find.
const FULLTEXT_WORD: &str = "froeinteropword";

/// The edit probe's script folder and resource.
const EDIT_SCRIPT_FOLDER: &str = "/apps/froe/edit";
const EDIT_RESOURCE: &str = "/content/froe-edit-probe";

/// The probe: one batch line per JCR call, fields base64-encoded so no
/// value needs escaping. Rename and `setMixins` are Oak's `JackrabbitNode`
/// methods, called reflectively so the script needs no extra import.
const EDIT_PROBE: &str = concat!(
    "<%@page session=\"false\" import=\"javax.jcr.*,java.util.*,java.io.*\"%>",
    "<%@taglib prefix=\"sling\" uri=\"http://sling.apache.org/taglibs/sling/1.0\"%>",
    "<sling:defineObjects/><%\n",
    "response.setContentType(\"text/plain\");\n",
    "Session s = resourceResolver.adaptTo(Session.class);\n",
    "ValueFactory vf = s.getValueFactory();\n",
    "Base64.Decoder d = Base64.getDecoder();\n",
    "String batch = request.getParameter(\"batch\");\n",
    "try {\n",
    " for (String line : batch.split(\"\\n\")) {\n",
    "  if (line.isEmpty()) continue;\n",
    "  String[] f = line.split(\"\\t\", -1);\n",
    "  String[] a = new String[f.length];\n",
    "  for (int i = 1; i < f.length; i++) a[i] = new String(d.decode(f[i]), \"UTF-8\");\n",
    "  String op = f[0];\n",
    "  if (op.equals(\"set\")) {\n",
    "   Node n = s.getNode(a[1]); int type = Integer.parseInt(a[3]); boolean multi = a[4].equals(\"1\");\n",
    "   Value[] vs = new Value[f.length - 5];\n",
    "   for (int i = 5; i < f.length; i++) {\n",
    "    vs[i - 5] = type == PropertyType.BINARY\n",
    "      ? vf.createValue(vf.createBinary(new ByteArrayInputStream(d.decode(a[i]))))\n",
    "      : vf.createValue(a[i], type);\n",
    "   }\n",
    "   if (multi) n.setProperty(a[2], vs, type); else n.setProperty(a[2], vs[0]);\n",
    "  } else if (op.equals(\"remove-property\")) { s.getNode(a[1]).getProperty(a[2]).remove();\n",
    "  } else if (op.equals(\"add-node\")) {\n",
    "   int slash = a[1].lastIndexOf('/');\n",
    "   Node parent = s.getNode(slash == 0 ? \"/\" : a[1].substring(0, slash));\n",
    "   if (a[2].isEmpty()) parent.addNode(a[1].substring(slash + 1));\n",
    "   else parent.addNode(a[1].substring(slash + 1), a[2]);\n",
    "  } else if (op.equals(\"add-mixin\")) { s.getNode(a[1]).addMixin(a[2]);\n",
    "  } else if (op.equals(\"remove-node\")) { s.getNode(a[1]).remove();\n",
    "  } else if (op.equals(\"move\")) { s.move(a[1], a[2]);\n",
    "  } else if (op.equals(\"copy\")) { s.save(); s.getWorkspace().copy(a[1], a[2]);\n",
    "  } else if (op.equals(\"rename\")) { Node n = s.getNode(a[1]);\n",
    "   n.getClass().getMethod(\"rename\", String.class).invoke(n, a[2]);\n",
    "  } else if (op.equals(\"order-before\")) { Node n = s.getNode(a[1]);\n",
    "   n.getParent().orderBefore(n.getName(), a[2].isEmpty() ? null : a[2]);\n",
    "  } else if (op.equals(\"set-mixins\")) { Node n = s.getNode(a[1]);\n",
    "   String[] mixins = a[2].isEmpty() ? new String[0] : a[2].split(\",\");\n",
    "   n.getClass().getMethod(\"setMixins\", String[].class).invoke(n, (Object) mixins);\n",
    "  } else if (op.equals(\"set-primary-type\")) { s.getNode(a[1]).setPrimaryType(a[2]);\n",
    "  } else if (op.equals(\"lock\")) { s.save();\n",
    "   s.getWorkspace().getLockManager().lock(a[1], a[2].equals(\"1\"), false, Long.MAX_VALUE, null);\n",
    "  } else if (op.equals(\"unlock\")) { s.save();\n",
    "   javax.jcr.lock.LockManager locks = s.getWorkspace().getLockManager();\n",
    "   locks.addLockToken(a[1]); locks.unlock(a[1]);\n",
    "  } else { throw new RepositoryException(\"unknown probe operation \" + op); }\n",
    " }\n",
    " s.save();\n",
    " out.println(\"saved\");\n",
    "} catch (Throwable e) {\n",
    " s.refresh(false);\n",
    " response.setStatus(500);\n",
    " out.println(e);\n",
    "}\n",
    "%>"
);

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut encoded = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let triple = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for index in 0..4 {
            if index <= chunk.len() {
                encoded.push(ALPHABET[((triple >> (18 - 6 * index)) & 0x3F) as usize] as char);
            } else {
                encoded.push('=');
            }
        }
    }
    encoded
}

fn probe_line(op: &str, fields: &[&str]) -> String {
    let mut line = op.to_owned();
    for field in fields {
        line.push('\t');
        line.push_str(&base64(field.as_bytes()));
    }
    line
}

/// The probe lines a froe batch stands for: the same JCR calls in the
/// same order, an `add-node` flattened into `addNode`, `addMixin` and
/// `setProperty` calls and its children's, as froe's semantics assume.
fn probe_batch(lines: &str) -> String {
    use froe::writer::content_edit::{
        BinarySource, NodeSpec, Operation, TypedProperty, TypedValue, parse_operation,
    };

    fn set(path: &str, name: &str, property: &TypedProperty, out: &mut Vec<String>) {
        let mut line = probe_line(
            "set",
            &[
                path,
                name,
                &(property.property_type() as u8).to_string(),
                if property.is_multiple() { "1" } else { "0" },
            ],
        );
        for value in property.values() {
            let text = match value {
                TypedValue::Binary(BinarySource::Inline(bytes)) => base64(bytes),
                TypedValue::Binary(_) => panic!("the interop batch carries inline binaries only"),
                TypedValue::String(text)
                | TypedValue::Date(text)
                | TypedValue::Name(text)
                | TypedValue::Path(text)
                | TypedValue::Reference(text)
                | TypedValue::WeakReference(text)
                | TypedValue::Uri(text)
                | TypedValue::Decimal(text) => text.clone(),
                TypedValue::Long(number) => number.to_string(),
                TypedValue::Double(number) => number.to_string(),
                TypedValue::Boolean(truth) => truth.to_string(),
            };
            line.push('\t');
            line.push_str(&base64(text.as_bytes()));
        }
        out.push(line);
    }
    fn add(path: &str, spec: &NodeSpec, out: &mut Vec<String>) {
        out.push(probe_line(
            "add-node",
            &[path, spec.primary_type.as_deref().unwrap_or("")],
        ));
        for mixin in &spec.mixins {
            out.push(probe_line("add-mixin", &[path, mixin]));
        }
        for (name, property) in &spec.properties {
            set(path, name, property, out);
        }
        for (name, child) in &spec.children {
            add(&format!("{path}/{name}"), child, out);
        }
    }

    let mut out = Vec::new();
    for line in lines.lines().filter(|line| !line.trim().is_empty()) {
        match parse_operation(line).expect("the interop batch parses") {
            Operation::Test { .. } | Operation::TestHead { .. } => {}
            Operation::Set {
                path,
                name,
                property,
            } => set(path.as_str(), &name, &property, &mut out),
            Operation::RemoveProperty { path, name } => {
                out.push(probe_line("remove-property", &[path.as_str(), &name]));
            }
            Operation::AddNode { path, node } => add(path.as_str(), &node, &mut out),
            Operation::RemoveNode { path } => out.push(probe_line("remove-node", &[path.as_str()])),
            Operation::Move { from, to } => {
                out.push(probe_line("move", &[from.as_str(), to.as_str()]));
            }
            Operation::Copy { from, to } => {
                out.push(probe_line("copy", &[from.as_str(), to.as_str()]));
            }
            Operation::Rename { path, name } => {
                out.push(probe_line("rename", &[path.as_str(), &name]));
            }
            Operation::OrderBefore { path, before } => {
                out.push(probe_line(
                    "order-before",
                    &[path.as_str(), before.as_deref().unwrap_or("")],
                ));
            }
            Operation::SetMixins { path, mixins } => out.push(probe_line(
                "set-mixins",
                &[path.as_str(), &mixins.join(",")],
            )),
            Operation::SetPrimaryType { path, primary_type } => out.push(probe_line(
                "set-primary-type",
                &[path.as_str(), &primary_type],
            )),
            Operation::Lock { path, deep } => out.push(probe_line(
                "lock",
                &[path.as_str(), if deep { "1" } else { "0" }],
            )),
            Operation::Unlock { path } => out.push(probe_line("unlock", &[path.as_str()])),
            _ => panic!("the probe replays content operations only"),
        }
    }
    out.join("\n")
}

/// Uploads a script to `folder` and creates the resource that runs it.
fn install_script(
    port: u16,
    folder: &str,
    script_name: &str,
    source: &str,
    resource: &str,
    resource_type: &str,
) {
    sling_post_fields(port, folder, &[("jcr:primaryType", "sling:Folder")]);
    let file = std::env::temp_dir().join(format!(
        "froe-edit-probe-{}-{script_name}",
        std::process::id()
    ));
    std::fs::write(&file, source).expect("write the probe source");
    let output = Command::new("curl")
        .args(["-s", "-u", "admin:admin", "-w", "\nHTTP %{http_code}", "-F"])
        .arg(format!("{script_name}=@{}", file.display()))
        .arg(format!("http://localhost:{port}{folder}"))
        .output()
        .expect("upload the probe");
    let response = String::from_utf8_lossy(&output.stdout);
    assert!(
        response.contains("\nHTTP 2"),
        "installing {script_name} failed:\n{response}"
    );
    let _ = std::fs::remove_file(&file);
    sling_post_fields(
        port,
        resource,
        &[
            ("jcr:primaryType", "nt:unstructured"),
            ("sling:resourceType", resource_type),
        ],
    );
}

/// Applies a froe batch through Oak's JCR session.
fn oak_apply(port: u16, lines: &str) {
    let batch = probe_batch(lines);
    let file = std::env::temp_dir().join(format!("froe-edit-batch-{}.txt", std::process::id()));
    std::fs::write(&file, &batch).expect("write the probe batch");
    let output = Command::new("curl")
        .args([
            "-s",
            "-u",
            "admin:admin",
            "-w",
            "\nHTTP %{http_code}",
            "--data-urlencode",
        ])
        .arg(format!("batch@{}", file.display()))
        .arg(format!("http://localhost:{port}{EDIT_RESOURCE}.html"))
        .output()
        .expect("run the edit probe");
    let _ = std::fs::remove_file(&file);
    let response = String::from_utf8_lossy(&output.stdout);
    assert!(
        response.contains("saved") && response.contains("HTTP 200"),
        "Oak refused the batch:\n{response}"
    );
}

/// The subtree both sides start from, built by Oak.
fn setup_batch() -> String {
    format!(
        concat!(
            r#"{{"op":"add-node","path":"{e}","primaryType":"nt:unstructured","children":{{"#,
            r#""page":{{"primaryType":"nt:unstructured","properties":{{"jcr:title":{{"type":"String","value":"Original"}},"obsolete":{{"type":"String","value":"gone soon"}},"tags":{{"type":"String","values":["a","b"]}}}}}},"#,
            r#""a":{{"primaryType":"nt:unstructured"}},"b":{{"primaryType":"nt:unstructured"}},"c":{{"primaryType":"nt:unstructured"}},"#,
            r#""target":{{"primaryType":"nt:unstructured","mixins":["mix:referenceable"]}},"#,
            r#""src":{{"primaryType":"nt:unstructured","mixins":["mix:referenceable"],"properties":{{"jcr:title":{{"type":"String","value":"source"}}}},"children":{{"inner":{{"primaryType":"nt:unstructured","properties":{{"note":{{"type":"String","value":"inside"}}}}}}}}}},"#,
            r#""old":{{"primaryType":"nt:unstructured","children":{{"kept":{{"primaryType":"nt:unstructured","properties":{{"jcr:title":{{"type":"String","value":"moved along"}}}}}}}}}},"#,
            r#""doomed":{{"primaryType":"nt:folder","children":{{"leaf":{{"primaryType":"nt:folder"}}}}}}"#,
            r#"}}}}"#,
        ),
        e = EDITED
    )
}

/// The batch both sides apply: every operation and every value type. The
/// copy comes first — Oak commits a workspace copy on its own — and its
/// source points a reference at itself, so the remap is exercised.
fn edit_batch(target: &str, source: &str) -> String {
    let e = EDITED;
    let mut batch = String::new();
    let mut line = |text: String| {
        batch.push_str(&text);
        batch.push('\n');
    };
    line(format!(
        r#"{{"op":"copy","from":"{e}/src","to":"{e}/src-copy"}}"#
    ));
    line(format!(
        r#"{{"op":"test","path":"{e}/page","property":"jcr:title","equals":{{"type":"String","value":"Original"}}}}"#
    ));
    let page = format!("{e}/page");
    for (name, value) in [
        (
            "jcr:title",
            format!(r#"{{"type":"String","value":"Edited {FULLTEXT_WORD}"}}"#),
        ),
        ("count", r#"{"type":"Long","value":42}"#.to_owned()),
        ("ratio", r#"{"type":"Double","value":2.5}"#.to_owned()),
        ("flag", r#"{"type":"Boolean","value":true}"#.to_owned()),
        (
            "when",
            r#"{"type":"Date","value":"2024-01-02T03:04:05.006Z"}"#.to_owned(),
        ),
        (
            "kind",
            r#"{"type":"Name","value":"nt:unstructured"}"#.to_owned(),
        ),
        ("where", format!(r#"{{"type":"Path","value":"{e}/a"}}"#)),
        (
            "site",
            r#"{"type":"URI","value":"https://example.com/x"}"#.to_owned(),
        ),
        ("amount", r#"{"type":"Decimal","value":"1.50"}"#.to_owned()),
        ("tags", r#"{"type":"String","values":["x","y"]}"#.to_owned()),
        // Oak accepts a lock property on a node that is not lockable.
        (
            "jcr:lockOwner",
            r#"{"type":"String","value":"me"}"#.to_owned(),
        ),
        (
            "data",
            r#"{"type":"Binary","value":{"base64":"ZnJvZSBpbnRlcm9w"}}"#.to_owned(),
        ),
        (
            "link",
            format!(r#"{{"type":"Reference","value":"{target}"}}"#),
        ),
        (
            "soft",
            format!(r#"{{"type":"WeakReference","value":"{target}"}}"#),
        ),
    ] {
        line(format!(
            r#"{{"op":"set","path":"{page}","property":"{name}","value":{value}}}"#
        ));
    }
    line(format!(
        r#"{{"op":"set","path":"{e}/src/inner","property":"self","value":{{"type":"Reference","value":"{source}"}}}}"#
    ));
    line(format!(
        r#"{{"op":"remove-property","path":"{page}","property":"obsolete"}}"#
    ));
    line(format!(
        r#"{{"op":"set-mixins","path":"{page}","mixins":["mix:title"]}}"#
    ));
    line(format!(
        r#"{{"op":"add-node","path":"{e}/new","primaryType":"nt:unstructured","mixins":["mix:title"],"properties":{{"jcr:title":{{"type":"String","value":"brand new"}}}},"children":{{"child":{{"primaryType":"nt:unstructured"}}}}}}"#
    ));
    line(format!(r#"{{"op":"remove-node","path":"{e}/doomed"}}"#));
    line(format!(
        r#"{{"op":"move","from":"{e}/old","to":"{e}/moved-old"}}"#
    ));
    line(format!(r#"{{"op":"rename","path":"{e}/c","name":"z"}}"#));
    line(format!(
        r#"{{"op":"order-before","path":"{e}/z","before":"a"}}"#
    ));
    batch
}

/// Every digest line about the edited subtree, `:count_*` removed and the
/// identifiers in `renames` replaced.
fn edited_lines(store: &Path, renames: &[(String, String)]) -> Vec<String> {
    let needle = EDITED.trim_start_matches('/');
    digest_store(store)
        .lines()
        // The head's content only: a booted Sling's async lane takes a
        // checkpoint of its own, which the other side does not have.
        .filter(|line| line.contains(needle) && !line.starts_with("#checkpoint"))
        .map(|line| {
            let mut fields: Vec<&str> = line.split('\t').collect();
            fields.retain(|field| !field.starts_with(":count_"));
            let mut line = fields.join("\t");
            for (from, to) in renames {
                line = line.replace(from.as_str(), to.as_str());
            }
            line
        })
        .collect()
}

fn property_text(store: &Path, path: &str) -> String {
    let output = froe(&["get", store.to_str().unwrap(), path]);
    let value = output.trim();
    value
        .split("\"value\":\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .unwrap_or_else(|| panic!("no string value in {value}"))
        .to_owned()
}

/// The JCR-SQL2 statements both stores must answer alike, each through a
/// synchronous index the batch changed.
fn statements(target: &str) -> Vec<String> {
    vec![
        format!("SELECT * FROM [nt:base] WHERE [jcr:title] = 'Edited {FULLTEXT_WORD}'"),
        format!("SELECT * FROM [nt:base] WHERE [jcr:uuid] = '{target}'"),
        format!("SELECT * FROM [mix:title] WHERE ISDESCENDANTNODE('{EDITED}')"),
        format!("SELECT * FROM [mix:referenceable] WHERE ISDESCENDANTNODE('{EDITED}')"),
    ]
}

fn answers(port: u16, target: &str) -> Vec<Vec<String>> {
    statements(target)
        .iter()
        .map(|statement| {
            let mut rows = sling_query(port, statement);
            rows.sort();
            rows
        })
        .collect()
}

/// Boots Sling over `store` in a fresh volume and runs `act` against it.
fn with_booted<T>(
    store: &Path,
    container: &str,
    port: u16,
    act: impl FnOnce(u16) -> T,
    extract_to: Option<&Path>,
) -> T {
    let volume = PodmanVolume::new(&format!("{container}-volume"));
    let bootstrap_name = format!("{container}-bootstrap");
    let bootstrap = PodmanContainer::run_detached(&bootstrap_name, port, &volume.name);
    // Until Sling has laid out the segment store the volume is replaced
    // into (mounted at /opt/sling/launcher) — a fixed sleep is too short
    // on a slow machine.
    let deadline = Instant::now() + Duration::from_secs(180);
    while !podman_attempt(&[
        "exec",
        &bootstrap_name,
        "sh",
        "-c",
        "ls /opt/sling/launcher/repository/segmentstore/data*.tar",
    ])
    .0
    {
        assert!(
            Instant::now() < deadline,
            "the bootstrap Sling never created its segment store"
        );
        std::thread::sleep(Duration::from_secs(2));
    }
    std::thread::sleep(Duration::from_secs(5));
    drop(bootstrap);
    store_into_volume(store, &volume.name);
    let sling = PodmanContainer::run_detached(container, port, &volume.name);
    wait_for_sling(port, container);
    assert_oak_consumed_store_as_written(container, "content_edit");
    let result = act(port);
    assert_oak_did_not_reindex(container, "content_edit");
    assert_oak_reported_no_index_failure(container, "content_edit");
    if let Some(destination) = extract_to {
        sling.stop();
        store_from_volume(&volume.name, destination);
    }
    drop(sling);
    result
}

/// Phase: froe's edit against Oak's own commit of the same batch.
#[test]
#[ignore = "requires podman and the apache/sling:14 image; run `generate` first"]
pub(crate) fn content_edit() {
    let work = work_root().join("content-edit");
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).expect("create the phase's work directory");

    // The common start: Oak builds the subtree and installs both probes.
    let start = work.join("start");
    with_booted(
        &oak_store(),
        "froe-content-edit-setup",
        8095,
        |port| {
            sling_install_query_probe(port);
            install_script(
                port,
                EDIT_SCRIPT_FOLDER,
                "POST.jsp",
                EDIT_PROBE,
                EDIT_RESOURCE,
                "froe/edit",
            );
            oak_apply(port, &setup_batch());
        },
        Some(&start),
    );
    let target = property_text(&start, &format!("{EDITED}/target/@jcr:uuid"));
    let source = property_text(&start, &format!("{EDITED}/src/@jcr:uuid"));
    let batch = edit_batch(&target, &source);
    let batch_file = work.join("edits.jsonl");
    std::fs::write(&batch_file, &batch).expect("write the batch");

    // froe's side.
    let froe_store = work.join("froe");
    copy_store(&start, &froe_store);
    let head_before = froe_head(&froe_store);
    eprintln!("  froe apply --yes");
    let report = froe(&[
        "apply",
        froe_store.to_str().unwrap(),
        batch_file.to_str().unwrap(),
        "--yes",
    ]);
    eprintln!("{report}");
    assert_ne!(
        froe_head(&froe_store),
        head_before,
        "froe apply did not move the head"
    );
    assert_check_passes_at_head(&froe_store, "content_edit");

    // Oak's side, with its answers recorded before it stops.
    let oak_store_edited = work.join("oak");
    let oak_answers = with_booted(
        &start,
        "froe-content-edit-oak",
        8096,
        |port| {
            oak_apply(port, &batch);
            answers(port, &target)
        },
        Some(&oak_store_edited),
    );

    assert_the_edits_render_identically(&froe_store, &oak_store_edited);

    // Oak booted on froe's result: no reindex, no index failure, the same
    // answers through the synchronous indexes, and the async lane indexing
    // the edited text by itself.
    let froe_answers = with_booted(
        &froe_store,
        "froe-content-edit-froe",
        8097,
        |port| {
            let answers = answers(port, &target);
            assert_the_lane_finds(port, &format!("{EDITED}/page"));
            answers
        },
        None,
    );
    assert_eq!(
        froe_answers, oak_answers,
        "Oak answers differently over froe's edit than over its own"
    );
    assert!(
        froe_answers.iter().all(|rows| !rows.is_empty()),
        "a statement found nothing: {froe_answers:?}"
    );

    assert_refusals_leave_the_head(&froe_store, &work, &target);
    eprintln!("  content_edit phase passed");
}

/// Every digest line about the edited subtree matches between the two
/// stores, the copy's fresh identifier matched through the copy.
fn assert_the_edits_render_identically(froe_store: &Path, oak_store_edited: &Path) {
    // The copy's fresh identifier, matched through the copy.
    let copy_path = format!("{EDITED}/src-copy/@jcr:uuid");
    let renames = vec![(
        property_text(oak_store_edited, &copy_path),
        property_text(froe_store, &copy_path),
    )];
    let ours = edited_lines(froe_store, &[]);
    let theirs = edited_lines(oak_store_edited, &renames);
    assert!(
        ours.len() > 20,
        "the comparison covers too little: {ours:?}"
    );
    let mut difference = String::new();
    for line in &theirs {
        if !ours.contains(line) {
            let _ = writeln!(difference, "  only in Oak's:  {line}");
        }
    }
    for line in &ours {
        if !theirs.contains(line) {
            let _ = writeln!(difference, "  only in froe's: {line}");
        }
    }
    assert!(
        difference.is_empty(),
        "froe's edit differs from Oak's commit of the same batch:\n{difference}"
    );
}

/// The async lane indexes the edited title within a few cycles.
fn assert_the_lane_finds(port: u16, path: &str) {
    let statement = format!("SELECT * FROM [nt:base] WHERE CONTAINS(*, '{FULLTEXT_WORD}')");
    for _ in 0..60 {
        if sling_query(port, &statement).iter().any(|row| row == path) {
            return;
        }
        std::thread::sleep(Duration::from_secs(2));
    }
    panic!("the async lane never indexed the edited text: {statement}");
}

/// Each refusal class refuses with the head unmoved.
fn assert_refusals_leave_the_head(store: &Path, work: &Path, target: &str) {
    let cases = [
        (r#"{"op":"set","path":"/jcr:system/rep:permissionStore","property":"p","value":{"type":"String","value":"v"}}"#.to_owned(), "R-permission-store"),
        (format!(r#"{{"op":"remove-node","path":"{EDITED}/target"}}"#), "ReferenceEditor"),
        (
            format!(r#"{{"op":"add-node","path":"{EDITED}/dup","primaryType":"nt:unstructured","mixins":["mix:referenceable"],"properties":{{"jcr:uuid":{{"type":"String","value":"{target}"}}}}}}"#),
            "is protected",
        ),
        (r#"{"op":"set","path":"/oak:index/uuid","property":"reindex","value":{"type":"Boolean","values":[true]}}"#.to_owned(), "IllegalStateException"),
    ];
    for (index, (line, expected)) in cases.iter().enumerate() {
        let head = froe_head(store);
        let file = work.join(format!("refused-{index}.jsonl"));
        std::fs::write(&file, format!("{line}\n")).expect("write the refused batch");
        let output = Command::new(froe_bin())
            .args([
                "apply",
                store.to_str().unwrap(),
                file.to_str().unwrap(),
                "--yes",
            ])
            .output()
            .expect("run froe apply");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{line} was applied");
        assert!(
            stderr.contains(expected),
            "{line}: expected {expected}, got {stderr}"
        );
        assert_eq!(froe_head(store), head, "{line} moved the head");
    }
}
