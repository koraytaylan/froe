//! Access control's interop cases (`write-access-control.md` §8): A1 …
//! A13, S1 … S6, P1 and the refusals, each its own batch, so the
//! permission store is derived per batch on both sides.

use super::*;

/// The access-control cases' subtree.
fn root() -> String {
    format!("{EDITED}/ac")
}

fn at(name: &str) -> String {
    format!("{}/{name}", root())
}

/// The test principals: unique to the cases, so nothing Sling writes
/// shares their permission-store nodes.
const A: &str = "froe-ac-a";
const B: &str = "froe-ac-b";
const C: &str = "froe:ac/c";

/// The system user principal-based policies are written for.
pub(crate) const SERVICE: &str = "froe-ac-service";

/// An entry object: `restrictions` is a JSON object's members.
fn entry(principal: &str, allow: bool, privileges: &[&str], restrictions: &str) -> String {
    let restrictions = if restrictions.is_empty() {
        String::new()
    } else {
        format!(r#","restrictions":{{{restrictions}}}"#)
    };
    format!(
        r#"{{"principal":"{principal}","allow":{allow},"privileges":{}{restrictions}}}"#,
        names(privileges)
    )
}

/// `add-ace` (or `remove-ace`) on `path`; `None` is the repository.
fn ace(op: &str, path: Option<&str>, entry: &str) -> String {
    let path = path.map_or_else(|| "null".to_owned(), |path| format!("\"{path}\""));
    format!(r#"{{"op":"{op}","path":{path},{}"#, &entry[1..])
}

fn add_ace(path: &str, entry: &str) -> String {
    ace("add-ace", Some(path), entry)
}

fn order_ace(path: &str, entry: &str, before: Option<&str>) -> String {
    format!(
        r#"{{"op":"order-ace","path":"{path}","entry":{entry},"before":{}}}"#,
        before.unwrap_or("null")
    )
}

fn set_acl(path: &str, entries: &[String]) -> String {
    format!(
        r#"{{"op":"set-acl","path":"{path}","entries":[{}]}}"#,
        entries.join(",")
    )
}

fn remove_acl(path: &str) -> String {
    format!(r#"{{"op":"remove-acl","path":"{path}"}}"#)
}

fn principal_entry(effective_path: Option<&str>, privileges: &[&str]) -> String {
    let path = effective_path.map_or_else(|| "null".to_owned(), |path| format!("\"{path}\""));
    format!(
        r#"{{"op":"add-principal-entry","principal":"{SERVICE}","effectivePath":{path},"privileges":{}}}"#,
        names(privileges)
    )
}

const GLOB_X: &str = r#""rep:glob":{"type":"String","value":"/x"}"#;
const NT_FILE: &str = r#""rep:ntNames":{"type":"Name","values":["nt:file"]}"#;

/// Oak builds the access-control cases' starting state: the nodes, two
/// policies, and the system user principal-based policies go to.
pub(crate) fn setup(port: u16) {
    let plain = r#"{"primaryType":"nt:unstructured"}"#;
    oak_apply(
        port,
        &[
            add_with(
                &root(),
                &format!(
                    r#""primaryType":"nt:unstructured","children":{{"acl":{{"primaryType":"nt:unstructured","children":{{"child":{plain}}}}},"acl2":{plain},"tree":{{"primaryType":"nt:unstructured","children":{{"a":{{"primaryType":"nt:unstructured","children":{{"b":{plain}}}}}}}}},"Aa":{plain},"BB":{plain},"AaAa":{plain},"BBBB":{plain},"AaBB":{plain},"BBAa":{plain},"x":{plain}}}"#
                ),
            ),
            add_ace(&at("tree/a"), &entry(A, true, &["jcr:read"], "")),
            add_ace(&at("tree/a/b"), &entry(A, false, &["jcr:write"], GLOB_X)),
            format!(
                r#"{{"op":"create-system-user","id":"{SERVICE}","intermediatePath":"system/sling/froe"}}"#
            ),
        ]
        .join("\n"),
    );
}

/// Runs the access-control cases on both sides.
pub(crate) fn run(r: &mut Runner) {
    let acl = at("acl");
    r.run(&Case::saved(
        "A1",
        &[
            add_ace(&acl, &entry(A, true, &["jcr:read", "jcr:write"], "")),
            add_ace(&acl, &entry(B, false, &["jcr:removeNode"], GLOB_X)),
            add_ace(&acl, &entry(A, true, &["jcr:read"], NT_FILE)),
        ],
    ));
    r.run(&Case::saved(
        "A2",
        &[add_ace(
            &acl,
            &entry(A, true, &["jcr:versionManagement"], ""),
        )],
    ));
    r.run(&Case::saved(
        "A3",
        &[add_ace(&acl, &entry(A, false, &["jcr:write"], ""))],
    ));
    r.run(&Case::saved(
        "A4",
        &[add_ace(&acl, &entry(B, false, &["jcr:removeNode"], GLOB_X))],
    ));
    let acl2 = at("acl2");
    let first = entry(A, true, &["jcr:read"], "");
    let second = entry(B, false, &["jcr:write"], "");
    let third = entry(C, true, &["jcr:read", "jcr:modifyProperties"], "");
    r.run(&Case::saved(
        "A5-setup",
        &[set_acl(
            &acl2,
            &[first.clone(), second.clone(), third.clone()],
        )],
    ));
    r.run(&Case::saved(
        "A5",
        &[
            order_ace(&acl2, &third, Some(&first)),
            ace("remove-ace", Some(&acl2), &second),
        ],
    ));
    r.run(&Case::saved("A6", &[set_acl(&acl, &[])]));
    r.run(&Case::saved("A7", &[remove_acl(&acl)]));
    r.run(&Case::saved(
        "A8",
        &[
            ace(
                "add-ace",
                None,
                &entry(A, true, &["jcr:namespaceManagement"], ""),
            ),
            add_ace("/", &entry(B, true, &["jcr:read"], "")),
        ],
    ));
    r.run(&Case::saved(
        "A9",
        &[add_ace(&at("acl/child"), &entry(A, true, &["jcr:all"], ""))],
    ));
    r.run(&Case::saved(
        "A10",
        &[add_ace(
            &at("acl/child"),
            &entry(C, true, &["jcr:read"], ""),
        )],
    ));
    r.run(&Case::saved(
        "A11",
        &[
            add_ace(&at("Aa"), &entry(A, true, &["jcr:read"], "")),
            add_ace(&at("BB"), &entry(A, true, &["jcr:read"], "")),
        ],
    ));
    r.run(&Case::saved("A11-promote", &[remove_acl(&at("Aa"))]));
    collisions_and_root(r);
    r.run(&Case::saved("S3", &[copy(&at("tree"), &at("tree-copy"))]));
    r.run(&Case::saved("S1", &[move_to(&at("tree"), &at("moved"))]));
    r.run(&Case::saved("S2", &[rename(&at("moved/a"), "z")]));
    r.run(&Case::saved("S5", &[set_mixins(&at("tree-copy/a"), &[])]));
    r.run(&Case::saved("S4", &[remove(&at("moved"))]));
    r.run(&Case::saved("S6", &[add(&at("acl/rep:policy"), "rep:ACL")]));
    r.run(&Case::saved(
        "P1",
        &[
            principal_entry(Some(EDITED), &["jcr:read"]),
            principal_entry(None, &["jcr:namespaceManagement"]),
        ],
    ));
    refusals(r);
}

/// A12 and A13: orders Oak decides deterministically — a hash node's
/// collision children, and the diff order of two removals under `""`.
fn collisions_and_root(r: &mut Runner) {
    // Four colliding paths share one hash node: removing it promotes the
    // first collision child in Oak's enumeration order and re-attaches
    // the others below it.
    let colliding = ["AaAa", "BBBB", "AaBB", "BBAa"];
    let lines: Vec<String> = colliding
        .iter()
        .map(|name| add_ace(&at(name), &entry(A, true, &["jcr:read"], "")))
        .collect();
    r.run(&Case::saved("A12", &lines));
    r.run(&Case::saved(
        "A12-promote",
        &[remove_acl(&at("AaAa")), remove_acl(&at("BBBB"))],
    ));
    r.run(&Case::saved(
        "A12-promote-again",
        &[remove_acl(&at("AaBB"))],
    ));
    // The root's policy and the repository policy both lose a principal:
    // both removals go under the key "", and Oak keeps the later one.
    r.run(&Case::saved(
        "A13",
        &[
            ace("remove-ace", Some("/"), &entry(B, true, &["jcr:read"], "")),
            ace(
                "remove-ace",
                None,
                &entry(A, true, &["jcr:namespaceManagement"], ""),
            ),
        ],
    ));
}

/// Refusals against a store holding a policy: both sides refuse.
fn refusals(r: &mut Runner) {
    let acl2 = at("acl2");
    let policy = format!("{acl2}/rep:policy");
    let stars = "*".repeat(21);
    let cases: Vec<(&str, String)> = vec![
        (
            "AC-refused-principal-name",
            set(&format!("{policy}/allow"), "rep:principalName", &string(B)),
        ),
        ("AC-refused-remove-policy", remove(&policy)),
        (
            "AC-refused-add-entry",
            add(&format!("{policy}/allow9"), "rep:GrantACE"),
        ),
        (
            "AC-refused-move-entry",
            move_to(&format!("{policy}/allow"), &at("allow")),
        ),
        (
            "AC-refused-privilege",
            add_ace(&acl2, &entry(A, true, &["jcr:nonsense"], "")),
        ),
        (
            "AC-refused-repository-glob",
            ace("add-ace", None, &entry(A, true, &["jcr:read"], GLOB_X)),
        ),
        (
            "AC-refused-glob-stars",
            add_ace(
                &acl2,
                &entry(
                    A,
                    true,
                    &["jcr:read"],
                    &format!(r#""rep:glob":{}"#, string(&stars)),
                ),
            ),
        ),
        (
            "AC-refused-repo-mixin",
            set_mixins(
                &acl2,
                &["rep:AccessControllable", "rep:RepoAccessControllable"],
            ),
        ),
        (
            "AC-refused-no-mixin",
            add(&format!("{}/rep:policy", at("x")), "rep:ACL"),
        ),
    ];
    for (id, line) in cases {
        r.run(&Case::refused(id, &[line], "", ""));
    }
}
