//! The edit probe: a JSP in the booted Sling that runs a froe batch as the
//! JCR and Jackrabbit API calls froe's semantics are specified from
//! (`probe/edit_probe.jsp`), and reads back what Oak wrote.
//!
//! A froe batch is translated line by line into probe lines — one call
//! each, fields base64-encoded so no value needs escaping — exactly as the
//! specifications describe the equivalent JCR sequence: an `add-node`
//! flattened into `addNode`, `addMixin` and `setProperty` calls, a save
//! boundary as `save()` before the call that commits on its own, an
//! access-control edit as the policy read, edited and set again, a
//! user-management call on the authorizable an ID names.

use super::*;

/// The probe's source.
const EDIT_PROBE: &str = include_str!("probe/edit_probe.jsp");

/// The edit probe's script folder and resource.
const EDIT_SCRIPT_FOLDER: &str = "/apps/froe/edit";
pub(crate) const EDIT_RESOURCE: &str = "/content/froe-edit-probe";

pub(crate) fn base64(bytes: &[u8]) -> String {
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

pub(crate) fn unbase64(text: &str) -> String {
    let mut bits = 0u32;
    let mut count = 0;
    let mut bytes = Vec::new();
    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => continue,
        };
        bits = (bits << 6) | u32::from(value);
        count += 6;
        if count >= 8 {
            count -= 8;
            bytes.push((bits >> count) as u8);
        }
    }
    String::from_utf8(bytes).expect("the probe answers in UTF-8")
}

/// One probe line: the call and its fields.
pub(crate) fn probe_line(op: &str, fields: &[&str]) -> String {
    let mut line = op.to_owned();
    for field in fields {
        line.push('\t');
        line.push_str(&base64(field.as_bytes()));
    }
    line
}

use froe::writer::content_edit::{
    AccessControlEntry, BinarySource, NodeSpec, NodeTypeSource, Operation, Password, PolicyAction,
    PrincipalEntry, PrincipalPolicyAction, TypedProperty, TypedValue, UserAction, VersionAction,
    parse_operation,
};

/// A value as the probe's `ValueFactory.createValue(text, type)` takes it.
fn value_text(value: &TypedValue) -> String {
    match value {
        TypedValue::Binary(BinarySource::Inline(bytes)) => base64(bytes),
        TypedValue::Binary(_) => panic!("the interop batches carry inline binaries only"),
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
    }
}

/// `type`, `multiple` and the values of a property, as probe fields.
fn property_fields(property: &TypedProperty) -> Vec<String> {
    let mut fields = vec![
        (property.property_type() as u8).to_string(),
        if property.is_multiple() { "1" } else { "0" }.to_owned(),
    ];
    fields.extend(property.values().iter().map(value_text));
    fields
}

/// Restrictions joined by U+001E, each name, type, arity and values
/// joined by U+001D.
fn restrictions_field(restrictions: &[(String, TypedProperty)]) -> String {
    restrictions
        .iter()
        .map(|(name, property)| {
            let mut parts = vec![name.clone()];
            parts.extend(property_fields(property));
            parts.join("\u{1d}")
        })
        .collect::<Vec<_>>()
        .join("\u{1e}")
}

fn entry_field(entry: &AccessControlEntry) -> String {
    [
        entry.principal.clone(),
        if entry.allow { "1" } else { "0" }.to_owned(),
        entry.privileges.join(","),
        restrictions_field(&entry.restrictions),
    ]
    .join("\u{1f}")
}

fn principal_entry_field(entry: &PrincipalEntry) -> String {
    [
        entry
            .effective_path
            .as_ref()
            .map_or_else(|| "\u{0}".to_owned(), |path| path.as_str().to_owned()),
        entry.privileges.join(","),
        restrictions_field(&entry.restrictions),
    ]
    .join("\u{1f}")
}

fn line_of(op: &str, fields: &[String]) -> String {
    let borrowed: Vec<&str> = fields.iter().map(String::as_str).collect();
    probe_line(op, &borrowed)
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
        let mut fields = vec![path.to_owned(), name.clone()];
        fields.extend(property_fields(property));
        out.push(line_of("set", &fields));
    }
    for (name, child) in &spec.children {
        add(&format!("{path}/{name}"), child, out);
    }
}

fn password(password: Option<&Password>) -> String {
    match password {
        None => String::new(),
        Some(Password::Plain(text)) => text.clone(),
        Some(Password::Hash(_)) => panic!("the probe takes plaintext passwords only"),
    }
}

fn user_line(id: &str, action: &UserAction) -> String {
    let id = id.to_owned();
    let optional = |value: &Option<String>| value.clone().unwrap_or_default();
    match action {
        UserAction::CreateUser {
            password: secret,
            principal,
            intermediate_path,
            ..
        } => line_of(
            "create-user",
            &[
                id,
                password(secret.as_ref()),
                optional(principal),
                optional(intermediate_path),
            ],
        ),
        UserAction::CreateSystemUser {
            intermediate_path, ..
        } => line_of("create-system-user", &[id, optional(intermediate_path)]),
        UserAction::CreateGroup {
            principal,
            intermediate_path,
            ..
        } => line_of(
            "create-group",
            &[id, optional(principal), optional(intermediate_path)],
        ),
        UserAction::AddMembers(members) => line_of("add-members", &[id, members.join("\u{1f}")]),
        UserAction::RemoveMembers(members) => {
            line_of("remove-members", &[id, members.join("\u{1f}")])
        }
        UserAction::SetPassword(secret) => line_of("set-password", &[id, password(Some(secret))]),
        UserAction::Disable(reason) => line_of(
            "disable-user",
            &[id, reason.clone().unwrap_or_else(|| "\u{0}".to_owned())],
        ),
        UserAction::GrantImpersonation(principal) => {
            line_of("grant-impersonation", &[id, principal.clone()])
        }
        UserAction::RevokeImpersonation(principal) => {
            line_of("revoke-impersonation", &[id, principal.clone()])
        }
        UserAction::SetProperty {
            relative_path,
            property,
        } => {
            let mut fields = vec![id, relative_path.clone()];
            fields.extend(property_fields(property));
            line_of("set-authorizable-property", &fields)
        }
        UserAction::RemoveProperty { relative_path } => {
            line_of("remove-authorizable-property", &[id, relative_path.clone()])
        }
        UserAction::Remove => line_of("remove-authorizable", &[id]),
    }
}

fn policy_line(path: &str, action: &PolicyAction) -> String {
    let path = path.to_owned();
    match action {
        PolicyAction::AddEntry(entry) => line_of("add-ace", &[path, entry_field(entry)]),
        PolicyAction::RemoveEntry(entry) => line_of("remove-ace", &[path, entry_field(entry)]),
        PolicyAction::OrderEntry { entry, before } => line_of(
            "order-ace",
            &[
                path,
                entry_field(entry),
                before.as_ref().map(entry_field).unwrap_or_default(),
            ],
        ),
        PolicyAction::SetEntries(entries) => line_of(
            "set-acl",
            &[
                path,
                entries
                    .iter()
                    .map(entry_field)
                    .collect::<Vec<_>>()
                    .join("\u{1b}"),
            ],
        ),
        PolicyAction::RemovePolicy => line_of("remove-acl", &[path]),
    }
}

fn principal_policy_line(principal: &str, action: &PrincipalPolicyAction) -> String {
    let principal = principal.to_owned();
    match action {
        PrincipalPolicyAction::AddEntry(entry) => line_of(
            "add-principal-entry",
            &[principal, principal_entry_field(entry)],
        ),
        PrincipalPolicyAction::RemoveEntry(entry) => line_of(
            "remove-principal-entry",
            &[principal, principal_entry_field(entry)],
        ),
        PrincipalPolicyAction::OrderEntry { entry, before } => line_of(
            "order-principal-entry",
            &[
                principal,
                principal_entry_field(entry),
                before
                    .as_ref()
                    .map(principal_entry_field)
                    .unwrap_or_default(),
            ],
        ),
        PrincipalPolicyAction::SetEntries(entries) => line_of(
            "set-principal-policy",
            &[
                principal,
                entries
                    .iter()
                    .map(principal_entry_field)
                    .collect::<Vec<_>>()
                    .join("\u{1b}"),
            ],
        ),
        PrincipalPolicyAction::RemovePolicy => line_of("remove-principal-policy", &[principal]),
    }
}

fn version_line(path: &str, action: &VersionAction) -> String {
    let path = path.to_owned();
    match action {
        VersionAction::Checkin => line_of("checkin", &[path]),
        VersionAction::Checkout => line_of("checkout", &[path]),
        VersionAction::Checkpoint => line_of("checkpoint", &[path]),
        VersionAction::Restore { version } => line_of("restore", &[path, version.clone()]),
        VersionAction::AddLabel {
            version,
            label,
            move_label,
        } => line_of(
            "add-version-label",
            &[
                path,
                version.clone(),
                label.clone(),
                if *move_label { "1" } else { "0" }.to_owned(),
            ],
        ),
        VersionAction::RemoveLabel { label } => {
            line_of("remove-version-label", &[path, label.clone()])
        }
        VersionAction::RemoveVersion { version } => {
            line_of("remove-version", &[path, version.clone()])
        }
    }
}

/// The probe lines one froe operation stands for.
fn operation_lines(operation: &Operation, out: &mut Vec<String>) {
    match operation {
        Operation::Test { .. } | Operation::TestHead { .. } => {}
        Operation::Set {
            path,
            name,
            property,
        } => {
            let mut fields = vec![path.as_str().to_owned(), name.clone()];
            fields.extend(property_fields(property));
            out.push(line_of("set", &fields));
        }
        Operation::RemoveProperty { path, name } => {
            out.push(probe_line("remove-property", &[path.as_str(), name]));
        }
        Operation::AddNode { path, node } => add(path.as_str(), node, out),
        Operation::RemoveNode { path } => out.push(probe_line("remove-node", &[path.as_str()])),
        Operation::Move { from, to } => {
            out.push(probe_line("move", &[from.as_str(), to.as_str()]));
        }
        Operation::Copy { from, to } => {
            out.push(probe_line("copy", &[from.as_str(), to.as_str()]));
        }
        Operation::Rename { path, name } => {
            out.push(probe_line("rename", &[path.as_str(), name]));
        }
        Operation::OrderBefore { path, before } => out.push(probe_line(
            "order-before",
            &[path.as_str(), before.as_deref().unwrap_or("")],
        )),
        Operation::SetMixins { path, mixins } => out.push(probe_line(
            "set-mixins",
            &[path.as_str(), &mixins.join(",")],
        )),
        Operation::SetPrimaryType { path, primary_type } => out.push(probe_line(
            "set-primary-type",
            &[path.as_str(), primary_type],
        )),
        Operation::Lock { path, deep } => out.push(probe_line(
            "lock",
            &[path.as_str(), if *deep { "1" } else { "0" }],
        )),
        Operation::Unlock { path } => out.push(probe_line("unlock", &[path.as_str()])),
        Operation::RegisterNamespace { prefix, uri } => {
            out.push(probe_line("register-namespace", &[prefix, uri]));
        }
        Operation::UnregisterNamespace { prefix } => {
            out.push(probe_line("unregister-namespace", &[prefix]));
        }
        Operation::RegisterNodeTypes {
            source:
                NodeTypeSource::Cnd {
                    text,
                    reregister_existing,
                },
        } => out.push(probe_line(
            "register-cnd",
            &[text, if *reregister_existing { "1" } else { "0" }],
        )),
        Operation::RegisterNodeTypes { .. } => {
            panic!("the probe registers node types from CND only")
        }
        Operation::UnregisterNodeTypes { names } => {
            out.push(probe_line("unregister-node-types", &[&names.join(",")]));
        }
        Operation::RegisterPrivilege {
            name,
            is_abstract,
            aggregates,
        } => out.push(probe_line(
            "register-privilege",
            &[
                name,
                if *is_abstract { "1" } else { "0" },
                &aggregates.join(","),
            ],
        )),
        Operation::Version { path, action } => out.push(version_line(path.as_str(), action)),
        Operation::AccessControl { path, action } => out.push(policy_line(
            path.as_ref().map_or("", |path| path.as_str()),
            action,
        )),
        Operation::PrincipalPolicy { principal, action } => {
            out.push(principal_policy_line(principal, action));
        }
        Operation::UserManagement { id, action } => out.push(user_line(id, action)),
    }
}

/// The probe lines a froe batch stands for, between the version calls
/// `before` and `after` the save (the hand-derived automatic-versioning
/// sequence, `write-versioning.md` §5.5), each `(op, path)`.
pub(crate) fn probe_batch(
    lines: &str,
    before: &[(&str, String)],
    after: &[(&str, String)],
) -> String {
    // Explicit version operations come first in a batch and commit on
    // their own; the check-outs follow them, then the content.
    let mut out: Vec<String> = Vec::new();
    let mut checked_out = false;
    for line in lines.lines().filter(|line| !line.trim().is_empty()) {
        let operation = parse_operation(line).expect("the interop batch parses");
        if !checked_out && !operation.is_version_operation() {
            out.extend(before.iter().map(|(op, path)| probe_line(op, &[path])));
            checked_out = true;
        }
        operation_lines(&operation, &mut out);
    }
    if !checked_out {
        out.extend(before.iter().map(|(op, path)| probe_line(op, &[path])));
    }
    if !after.is_empty() {
        out.push("save".to_owned());
        out.extend(after.iter().map(|(op, path)| probe_line(op, &[path])));
    }
    out.join("\n")
}

/// Uploads the probe and creates the resource that runs it.
pub(crate) fn install_edit_probe(port: u16) {
    sling_post_fields(
        port,
        EDIT_SCRIPT_FOLDER,
        &[("jcr:primaryType", "sling:Folder")],
    );
    let file =
        std::env::temp_dir().join(format!("froe-edit-probe-{}-POST.jsp", std::process::id()));
    std::fs::write(&file, EDIT_PROBE).expect("write the probe source");
    let output = Command::new("curl")
        .args(["-s", "-u", "admin:admin", "-w", "\nHTTP %{http_code}", "-F"])
        .arg(format!("POST.jsp=@{}", file.display()))
        .arg(format!("http://localhost:{port}{EDIT_SCRIPT_FOLDER}"))
        .output()
        .expect("upload the probe");
    let response = String::from_utf8_lossy(&output.stdout);
    assert!(
        response.contains("\nHTTP 2"),
        "installing the edit probe failed:\n{response}"
    );
    let _ = std::fs::remove_file(&file);
    sling_post_fields(
        port,
        EDIT_RESOURCE,
        &[
            ("jcr:primaryType", "nt:unstructured"),
            ("sling:resourceType", "froe/edit"),
        ],
    );
}

/// One request to the probe: `parameter` carries `body`.
fn probe_request(port: u16, parameter: &str, body: &str) -> String {
    let file =
        std::env::temp_dir().join(format!("froe-edit-{parameter}-{}.txt", std::process::id()));
    std::fs::write(&file, body).expect("write the probe request");
    let output = Command::new("curl")
        .args([
            "-s",
            "-u",
            "admin:admin",
            "-w",
            "\nHTTP %{http_code}",
            "--max-time",
            "900",
            // Sling decodes parameters as ISO-8859-1 unless told.
            "--data-urlencode",
            "_charset_=UTF-8",
            "--data-urlencode",
        ])
        .arg(format!("{parameter}@{}", file.display()))
        .arg(format!("http://localhost:{port}{EDIT_RESOURCE}.html"))
        .output()
        .expect("run the edit probe");
    let _ = std::fs::remove_file(&file);
    let response = String::from_utf8_lossy(&output.stdout).into_owned();
    let (body, status) = response
        .rsplit_once("\nHTTP ")
        .unwrap_or_else(|| panic!("the probe did not answer:\n{response}"));
    assert!(
        status.trim() == "200",
        "the edit probe broke (HTTP {}):\n{}",
        status.trim(),
        &body[..body.len().min(4000)]
    );
    body.to_owned()
}

/// What Oak did with one probe batch.
#[derive(Debug, Default)]
pub(crate) struct OakRun {
    /// `None` when the batch saved, else the exception chain.
    pub(crate) refusal: Option<String>,
    /// What the user manager reported without failing: `kind id detail`.
    pub(crate) reports: Vec<String>,
    /// The authorizables the batch created: ID and path.
    pub(crate) created: Vec<(String, String)>,
}

/// Runs probe lines through Oak's session.
pub(crate) fn oak_run(port: u16, probe_lines: &str) -> OakRun {
    let body = probe_request(port, "batch", probe_lines);
    let mut run = OakRun::default();
    let mut saved = false;
    for line in body
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.is_empty())
    {
        let fields: Vec<&str> = line.split('\t').collect();
        match fields[0] {
            "saved" => saved = true,
            "refused" => run.refusal = Some(fields[1..].join("\t")),
            "report" => run.reports.push(fields[1..].join(" ")),
            "created" => run.created.push((unbase64(fields[1]), unbase64(fields[2]))),
            _ => panic!("the probe answered an unknown line: {line}\n{body}"),
        }
    }
    assert!(
        saved != run.refusal.is_some(),
        "the probe neither saved nor refused:\n{body}"
    );
    run
}

/// Applies a froe batch through Oak's session, which must save it.
pub(crate) fn oak_apply(port: u16, lines: &str) {
    let run = oak_run(port, &probe_batch(lines, &[], &[]));
    if let Some(refusal) = run.refusal {
        panic!("Oak refused the batch: {refusal}\n{lines}");
    }
}

/// Oak's current values of `(path, property)` items, read from its node
/// store (hidden items included); `None` for an absent one.
pub(crate) fn oak_read(port: u16, items: &[(String, String)]) -> Vec<Option<Vec<String>>> {
    if items.is_empty() {
        return Vec::new();
    }
    let request = items
        .iter()
        .map(|(path, property)| {
            format!(
                "{}\t{}",
                base64(path.as_bytes()),
                base64(property.as_bytes())
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let body = probe_request(port, "read", &request);
    let answers: Vec<Option<Vec<String>>> = body
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.is_empty())
        .map(|line| {
            let mut fields = line.split('\t');
            match fields.next() {
                Some("absent") => None,
                Some("value" | "values") => Some(fields.map(unbase64).collect()),
                _ => panic!("the probe answered an unknown read line: {line}"),
            }
        })
        .collect();
    assert_eq!(
        answers.len(),
        items.len(),
        "the probe skipped a read:\n{body}"
    );
    answers
}

/// What the version API says of each versionable path.
pub(crate) fn oak_versions(port: u16, paths: &[String]) -> Vec<String> {
    probe_request(port, "versions", &paths.join("\n"))
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The JVM facts the specifications assume, as `key=value` lines; `names`
/// are put through `toLowerCase` and a `HashMap`.
pub(crate) fn oak_environment(port: u16, names: &str) -> Vec<String> {
    probe_request(port, "environment", names)
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}
