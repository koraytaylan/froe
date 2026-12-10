//! Registration and `/jcr:system`'s interop cases
//! (`write-registration-and-blobs.md` §9): namespaces, node types and
//! privileges, item edits below `/jcr:system`, and what Oak refuses.

use std::fmt::Write as _;

use super::*;

/// The registration cases' content subtree.
fn root() -> String {
    format!("{EDITED}/r")
}

const NAMESPACE: &str = "https://froe.invalid/ns/registration";

fn register_namespace(prefix: &str, uri: &str) -> String {
    format!(r#"{{"op":"register-namespace","prefix":"{prefix}","uri":"{uri}"}}"#)
}

fn unregister_namespace(prefix: &str) -> String {
    format!(r#"{{"op":"unregister-namespace","prefix":"{prefix}"}}"#)
}

fn reregister_cnd(cnd: &str) -> String {
    format!(
        r#"{{"op":"register-node-types","cnd":{},"reregisterExisting":true}}"#,
        quoted(cnd)
    )
}

fn unregister_types(types: &[&str]) -> String {
    format!(
        r#"{{"op":"unregister-node-types","names":{}}}"#,
        names(types)
    )
}

fn register_privilege(name: &str, aggregates: &[&str]) -> String {
    format!(
        r#"{{"op":"register-privilege","name":"{name}","abstract":false,"aggregates":{}}}"#,
        names(aggregates)
    )
}

/// A type Oak scans content against, and one with content that violates
/// it, which only the node store can write; and a holder whose residual
/// definitions give a typeless child two defaults, of which the scan
/// takes the first in the in-memory registry's `HashMap` order:
/// `froes:other` (bucket 9 of 16) before `nt:base` (bucket 11).
const SETUP_CND: &str = "<froes='https://froe.invalid/ns/scanned'>
[froes:scanned] > nt:base
  - froes:m (STRING) mandatory
[froes:used] > nt:unstructured
[froes:kid] > nt:unstructured
[froes:other] > nt:unstructured
[froes:holder] > nt:base
  + * (nt:base) = froes:kid
  + * (froes:other) = froes:other";

/// Oak builds the registration cases' starting state.
pub(crate) fn setup(port: u16) {
    let r = root();
    oak_apply(
        port,
        &[
            register_cnd(SETUP_CND),
            add_with(
                &r,
                r#""primaryType":"nt:unstructured","children":{"used":{"primaryType":"froes:used"},"holder":{"primaryType":"froes:holder"}}"#,
            ),
        ]
        .join("\n"),
    );
    let broken = format!("{r}/broken");
    for line in [
        probe_line("raw-add", &[&format!("{r}/holder/typeless")]),
        probe_line("raw-add", &[&broken]),
        probe_line("raw-set", &[&broken, "jcr:primaryType", "froes:scanned"]),
    ] {
        let run = oak_run(port, &line);
        assert!(run.refusal.is_none(), "{line}: {run:?}");
    }
}

/// The big import: every CND feature §9 names, and enough types to cross
/// a `HashMap` capacity boundary of the compiled registry.
fn big_cnd() -> String {
    let mut cnd = format!(
        "<froer='{NAMESPACE}'>
[froer:titled] > mix:title mixin
[froer:thing] > nt:unstructured
  - froer:size (LONG) = '1' mandatory autocreated
  - froer:kind (NAME) = 'nt:base'
  - froer:when (DATE) = '2024-01-02T03:04:05.006Z'
  - froer:limited (STRING) queryops '=, <>' nofulltext < 'a', 'b'
  - froer:dup (STRING)
  - froer:dup (LONG)
  - * (UNDEFINED) multiple
  + froer:sns (nt:unstructured) sns
  + froer:anything
[froer:folder] > sling:Folder orderable
[froer:mixinsOnly] > mix:title, mix:lockable
[froer:primaried] > nt:base
  - froer:item (STRING) primary
"
    );
    for index in 0..90 {
        let _ = writeln!(cnd, "[froer:t{index:03}] > nt:unstructured");
    }
    cnd
}

/// Runs the registration cases on both sides.
pub(crate) fn run(r: &mut Runner) {
    let x = root();
    r.run(&Case::saved(
        "R-1",
        &[
            register_namespace("froer", NAMESPACE),
            register_namespace("froeu", "https://froe.invalid/ns/unused"),
            add_with(
                &format!("{x}/uses"),
                &format!(
                    r#""primaryType":"nt:unstructured","properties":{{"froer:p":{}}}"#,
                    string("namespaced")
                ),
            ),
        ],
    ));
    r.run(&Case::saved(
        "R-2",
        &[
            register_cnd(&big_cnd()),
            add(&format!("{x}/thing"), "froer:thing"),
        ],
    ));
    r.run(&Case::saved(
        "R-3",
        &[
            register_cnd(&format!(
                "<froer='{NAMESPACE}'>\n[froer:sub1] > froer:titled mixin"
            )),
            register_cnd(&format!(
                "<froer='{NAMESPACE}'>\n[froer:sub2] > froer:titled mixin"
            )),
        ],
    ));
    r.run(&Case::saved(
        "R-4",
        &[reregister_cnd(
            "<froes='https://froe.invalid/ns/scanned'>
[froes:scanned] > nt:base
  - froes:m (STRING) mandatory
  - froes:optional (STRING)",
        )],
    ));
    r.run(&Case::saved(
        "R-4-cleanup",
        &[remove(&format!("{x}/broken"))],
    ));
    // The removal scans the repository: the typeless child's default,
    // `froes:other`, is written onto its parent, the holder.
    r.run(&Case::saved(
        "R-5",
        &[
            unregister_types(&["froer:t000"]),
            unregister_namespace("froeu"),
        ],
    ));
    r.run(&Case::saved(
        "R-5-cleanup",
        &[remove(&format!("{x}/holder"))],
    ));
    r.run(&Case::saved(
        "R-6",
        &[
            register_privilege("froer:approve", &[]),
            register_privilege("froer:both", &["froer:approve", "jcr:read"]),
        ],
    ));
    r.run(&Case::saved(
        "R-7",
        &[
            add_with(
                "/jcr:system/froe-residual",
                &format!(
                    r#""primaryType":"nt:unstructured","properties":{{"p":{}}},"children":{{"child":{{"primaryType":"nt:unstructured"}}}}"#,
                    string("residual")
                ),
            ),
            set("/jcr:system/rep:namespaces", "froex", &string("https://froe.invalid/ns/x")),
        ],
    ));
    r.run(&Case::either(
        "R-7-items",
        &[
            remove_property("/jcr:system/rep:namespaces", "froex"),
            set(
                "/jcr:system/rep:namespaces/rep:nsdata",
                "rep:prefixes",
                &typed_values("String", "\"overwritten\""),
            ),
        ],
    ));
    refusals(r);
}

/// What Oak refuses: each its own batch, the head unmoved.
fn refusals(r: &mut Runner) {
    let x = root();
    let cases: Vec<(&str, String)> = vec![
        (
            "R-refused-remap",
            register_namespace("froer", "https://froe.invalid/ns/other"),
        ),
        (
            "R-refused-xml",
            register_namespace("xmlfoo", "https://froe.invalid/ns/xml"),
        ),
        ("R-refused-jcr", unregister_namespace("jcr")),
        (
            "R-refused-mandatory",
            reregister_cnd(
                "<froes='https://froe.invalid/ns/scanned'>\n[froes:used] > nt:unstructured\n  - froes:required (STRING) mandatory",
            ),
        ),
        ("R-refused-used", unregister_types(&["froes:used"])),
        (
            "R-refused-supertype",
            register_cnd(&format!(
                "<froer='{NAMESPACE}'>\n[froer:orphan] > froer:missing"
            )),
        ),
        (
            "R-refused-node-types",
            add("/jcr:system/jcr:nodeTypes/froer:fake", "nt:unstructured"),
        ),
        ("R-refused-rep", register_privilege("rep:x", &[])),
        (
            "R-refused-single",
            register_privilege("froer:single", &["jcr:read"]),
        ),
        (
            "R-refused-prefix-before",
            add_with(
                &format!("{x}/early"),
                &format!(
                    r#""primaryType":"nt:unstructured","properties":{{"froeearly:p":{}}}"#,
                    string("x")
                ),
            ),
        ),
    ];
    for (id, line) in cases {
        r.run(&Case::refused(id, &[line], "", ""));
    }
    permission_store(r);
}

/// The permission store: the session's checks fail first where the
/// image's do (`rep:PermissionStore` defines no residual property, and its
/// children are protected); what passes them fails
/// `PermissionStoreValidator` at the commit (`OakConstraint0041`).
fn permission_store(r: &mut Runner) {
    const STORE: &str = "/jcr:system/rep:permissionStore";
    let session = "ConstraintViolationException";
    r.run(&Case::refused(
        "R-refused-permission-store",
        &[set(STORE, "p", &string("v"))],
        "ConstraintViolationException: No matching property definition: p = v",
        "ConstraintViolationException: no matching property definition",
    ));
    r.run(&Case::refused(
        "R-refused-permission-store-add",
        &[add(
            &format!("{STORE}/default/froe-added"),
            "nt:unstructured",
        )],
        "ConstraintViolationException: Item is protected.",
        session,
    ));
    r.run(&Case::refused(
        "R-refused-permission-store-remove",
        &[remove(STORE)],
        "OakConstraint0041: Attempt to modify permission store.",
        "Constraint 41: Attempt to modify permission store.",
    ));
    r.run(&Case::refused(
        "R-refused-permission-store-type",
        &[set_primary_type(STORE, "nt:unstructured")],
        "OakConstraint0041: Attempt to modify permission store.",
        "Constraint 41: Attempt to modify permission store.",
    ));
}
