//! Versioning's interop cases (`write-versioning.md` §8.2): each batch
//! with the check-out and check-in sequence §5.5 prescribes, derived by
//! hand, which Oak runs through the version manager and froe's outcome
//! must list.

use super::*;

/// The versioning cases' subtree.
fn root() -> String {
    format!("{EDITED}/v")
}

fn at(name: &str) -> String {
    format!("{}/{name}", root())
}

/// A node type with a property and a child definition per
/// on-parent-version action, and an orderable residual child.
const CND: &str = "<froev='https://froe.invalid/ns/versioning'>
[froev:opv] > nt:unstructured orderable
  - froev:copy (STRING) copy
  - froev:version (STRING) version
  - froev:initialize (STRING) = 'init' initialize
  - froev:compute (STRING) compute
  - froev:ignore (STRING) ignore
  - froev:abort (STRING) abort
  + froev:copyChild (nt:base) = nt:unstructured copy
  + froev:versionChild (nt:base) = nt:unstructured version
  + froev:ignoreChild (nt:base) = nt:unstructured ignore";

fn checkin(path: &str) -> String {
    format!(r#"{{"op":"checkin","path":"{path}"}}"#)
}

fn checkout(path: &str) -> String {
    format!(r#"{{"op":"checkout","path":"{path}"}}"#)
}

fn checkpoint(path: &str) -> String {
    format!(r#"{{"op":"checkpoint","path":"{path}"}}"#)
}

fn restore(path: &str, version: &str) -> String {
    format!(r#"{{"op":"restore","path":"{path}","version":"{version}"}}"#)
}

fn add_label(path: &str, version: &str, label: &str, move_label: bool) -> String {
    format!(
        r#"{{"op":"add-version-label","path":"{path}","version":"{version}","label":"{label}","move":{move_label}}}"#
    )
}

fn remove_label(path: &str, label: &str) -> String {
    format!(r#"{{"op":"remove-version-label","path":"{path}","label":"{label}"}}"#)
}

fn remove_version(path: &str, version: &str) -> String {
    format!(r#"{{"op":"remove-version","path":"{path}","version":"{version}"}}"#)
}

/// A versionable `nt:unstructured` with `children` (JSON members).
fn versionable(children: &str) -> String {
    format!(
        r#"{{"primaryType":"nt:unstructured","mixins":["mix:versionable"],"children":{{{children}}}}}"#
    )
}

/// A versionable `froev:opv` with `properties` (JSON members).
fn opv(properties: &str, children: &str) -> String {
    format!(
        r#"{{"primaryType":"froev:opv","mixins":["mix:versionable"],"properties":{{{properties}}},"children":{{{children}}}}}"#
    )
}

const PLAIN: &str = r#"{"primaryType":"nt:unstructured"}"#;

/// A versionable, lockable `nt:unstructured`.
const LOCKABLE_VERSIONABLE: &str =
    r#"{"primaryType":"nt:unstructured","mixins":["mix:versionable","mix:lockable"]}"#;

/// The versionables `setup` builds, as JSON members of one parent.
fn members() -> Vec<String> {
    let leaf = |name: &str| format!(r#""{name}":{PLAIN}"#);
    vec![
        format!(r#""v3":{}"#, versionable("")),
        format!(r#""v4":{}"#, versionable("")),
        format!(
            r#""v5":{}"#,
            versionable(&format!(
                r#""c":{{"primaryType":"nt:unstructured","children":{{{},{}}}}}"#,
                leaf("g"),
                leaf("g2")
            ))
        ),
        format!(
            r#""v6":{}"#,
            versionable(&format!(r#""inner":{}"#, versionable("")))
        ),
        format!(
            r#""v7":{}"#,
            opv("", &format!(r#""froev:copyChild":{}"#, versionable("")))
        ),
        format!(r#""v8":{}"#, opv("", "")),
        format!(r#""v8i":{}"#, opv("", "")),
        format!(
            r#""v9":{}"#,
            opv(r#""froev:abort":{"type":"String","value":"held"}"#, "")
        ),
        format!(r#""v10a":{}"#, versionable("")),
        format!(r#""v10b":{}"#, versionable("")),
        format!(
            r#""v10c":{{"primaryType":"nt:unstructured","children":{{"x":{},"y":{}}}}}"#,
            versionable(""),
            versionable("")
        ),
        format!(r#""v11a":{}"#, versionable("")),
        format!(r#""v11b":{}"#, versionable("")),
        format!(r#""v12":{}"#, versionable("")),
        format!(r#""v12b":{}"#, versionable("")),
        format!(r#""v13a":{}"#, versionable(&leaf("m"))),
        format!(r#""v13b":{}"#, versionable("")),
        format!(r#""v14src":{}"#, versionable("")),
        format!(r#""v14anc":{}"#, versionable("")),
        format!(r#""v15":{}"#, versionable("")),
        format!(r#""v16":{}"#, versionable("")),
        format!(r#""v18":{}"#, versionable("")),
        format!(r#""v19a":{}"#, versionable("")),
        format!(r#""v19b":{}"#, versionable("")),
        format!(r#""v19c":{}"#, versionable("")),
        format!(r#""v19d":{}"#, versionable("")),
        format!(r#""v20":{}"#, versionable("")),
        format!(r#""v21":{}"#, versionable("")),
        format!(r#""v21u":{}"#, versionable("")),
        format!(r#""v23a":{}"#, versionable("")),
        format!(r#""v23b":{}"#, versionable("")),
        format!(r#""v25":{LOCKABLE_VERSIONABLE}"#),
        format!(r#""v26":{LOCKABLE_VERSIONABLE}"#),
        format!(
            r#""v27":{{"primaryType":"nt:unstructured","mixins":["mix:lockable"],"children":{{"v":{}}}}}"#,
            versionable("")
        ),
        format!(
            r#""v28":{}"#,
            versionable(&format!(r#""w":{}"#, versionable("")))
        ),
        format!(
            r#""v29":{}"#,
            versionable(&format!(r#""w":{}"#, versionable("")))
        ),
    ]
}

/// Oak builds the versionables and the histories the cases start from,
/// by real check-ins.
pub(crate) fn setup(port: u16) {
    let members = members();
    oak_apply(
        port,
        &[
            register_cnd(CND),
            add_with(
                &root(),
                &format!(
                    r#""primaryType":"nt:unstructured","children":{{{}}}"#,
                    members.join(",")
                ),
            ),
        ]
        .join("\n"),
    );
    let mut lines = Vec::new();
    for name in [
        "v4", "v8i", "v10b", "v11b", "v12", "v12b", "v15", "v19b", "v19c", "v23b",
    ] {
        lines.push(probe_line("checkin", &[&at(name)]));
    }
    for _ in 0..2 {
        lines.push(probe_line("checkin", &[&at("v18")]));
        lines.push(probe_line("checkout", &[&at("v18")]));
        lines.push(probe_line("checkin", &[&at("v20")]));
        lines.push(probe_line("checkout", &[&at("v20")]));
    }
    lines.push(probe_line("checkin", &[&at("v18")]));
    lines.push(probe_line("checkin", &[&at("v20")]));
    // A chained restore picks the child's version created at or before
    // the outer one: `v28`'s child is checked in first, `v29`'s last.
    for path in ["v26", "v27/v", "v28/w", "v28", "v29", "v29/w"] {
        lines.push(probe_line("checkin", &[&at(path)]));
    }
    let run = oak_run(port, &lines.join("\n"));
    assert!(
        run.refusal.is_none(),
        "the versioning setup failed: {run:?}"
    );
}

/// Runs the versioning cases on both sides.
pub(crate) fn run(r: &mut Runner) {
    let p = string("changed");
    r.run(&Case::saved(
        "V-1",
        &[add_with(
            &at("v1"),
            r#""primaryType":"nt:unstructured","mixins":["mix:versionable"]"#,
        )],
    ));
    r.run(&Case::saved(
        "V-2",
        &[
            add_with(
                &at("v2r"),
                r#""primaryType":"nt:unstructured","mixins":["mix:referenceable"]"#,
            ),
            add(&at("v2n"), "nt:unstructured"),
        ],
    ));
    r.run(&Case::saved(
        "V-2-mixin",
        &[
            set_mixins(&at("v2r"), &["mix:referenceable", "mix:versionable"]),
            set_mixins(&at("v2n"), &["mix:versionable"]),
        ],
    ));
    r.run(
        &Case::saved("V-3", &[set(&at("v3"), "p", &p)])
            .versioning(&[], &[("checkpoint", &at("v3"))]),
    );
    r.run(
        &Case::saved("V-4", &[set(&at("v4"), "p", &p)])
            .versioning(&[("checkout", &at("v4"))], &[("checkin", &at("v4"))]),
    );
    r.run(
        &Case::saved(
            "V-5",
            &[
                set(&at("v5/c/g"), "p", &p),
                order_before(&at("v5/c/g2"), Some("g")),
            ],
        )
        .versioning(&[], &[("checkpoint", &at("v5"))]),
    );
    r.run(
        &Case::saved("V-6", &[set(&at("v6/inner"), "p", &p)])
            .versioning(&[], &[("checkpoint", &at("v6/inner"))]),
    );
    r.run(
        &Case::saved(
            "V-7",
            &[
                set(&at("v7"), "froev:copy", &p),
                set(&at("v7/froev:copyChild"), "p", &p),
            ],
        )
        .versioning(
            &[],
            &[
                ("checkpoint", &at("v7/froev:copyChild")),
                ("checkpoint", &at("v7")),
            ],
        ),
    );
    run_part_2(r);
    run_part_3(r);
}

/// Continues [`run`]: part 2.
fn run_part_2(r: &mut Runner) {
    let p = string("changed");
    for (suffix, property, versioned) in [
        ("copy", "froev:copy", true),
        ("version", "froev:version", true),
        ("ignore", "froev:ignore", false),
        ("initialize", "froev:initialize", false),
        ("compute", "froev:compute", false),
    ] {
        let case = Case::saved(&format!("V-8-{suffix}"), &[set(&at("v8"), property, &p)]);
        r.run(&if versioned {
            case.versioning(&[], &[("checkpoint", &at("v8"))])
        } else {
            case
        });
    }
    r.run(&Case::saved(
        "V-8-ignore-checked-in",
        &[set(&at("v8i"), "froev:ignore", &p)],
    ));
    r.run(
        &Case::refused(
            "V-9",
            &[set(&at("v9"), "froev:copy", &p)],
            "OakVersion0003",
            "OakVersion0003",
        )
        .versioning(&[], &[("checkpoint", &at("v9"))]),
    );
    // Oak saved the content before its check-in failed; both sides drop it.
    r.run(&Case::saved("V-9-cleanup", &[remove(&at("v9"))]));
    r.run(&Case::saved(
        "V-10",
        &[
            remove(&at("v10a")),
            remove(&at("v10b")),
            remove(&at("v10c")),
        ],
    ));
    r.run(
        &Case::saved(
            "V-11",
            &[set_mixins(&at("v11a"), &[]), set_mixins(&at("v11b"), &[])],
        )
        .versioning(&[("checkout", &at("v11b"))], &[]),
    );
    r.run(&Case::saved(
        "V-12",
        &[
            move_to(&at("v12"), &at("v12moved")),
            rename(&at("v12b"), "v12c"),
        ],
    ));
    r.run(
        &Case::saved("V-13", &[move_to(&at("v13a/m"), &at("v13b/m"))]).versioning(
            &[],
            &[("checkpoint", &at("v13a")), ("checkpoint", &at("v13b"))],
        ),
    );
}

/// Continues [`run`]: part 3.
fn run_part_3(r: &mut Runner) {
    let p = string("changed");
    r.run(
        &Case::saved("V-14", &[copy(&at("v14src"), &at("v14anc/copied"))])
            .versioning(&[], &[("checkpoint", &at("v14anc"))]),
    );
    r.run(
        &Case::saved(
            "V-15",
            &[
                add_with(
                    &at("v15/r"),
                    r#""primaryType":"nt:unstructured","mixins":["mix:referenceable"]"#,
                ),
                add(&at("v15/n"), "nt:unstructured"),
            ],
        )
        .versioning(&[("checkout", &at("v15"))], &[("checkin", &at("v15"))]),
    );
    explicit_cases(r);
    replacement_cases(r);
    r.run(
        &Case::saved(
            "V-20",
            &[restore(&at("v20"), "1.0"), set(&at("v20"), "p", &p)],
        )
        .versioning(&[("checkout", &at("v20"))], &[("checkin", &at("v20"))]),
    );
    index_cases(r);
    r.run(&Case::saved("V-23-checked-out", &[set(&at("v23a"), "p", &p)]).flag("--no-auto-version"));
    r.run(
        &Case::refused("V-23-checked-in", &[set(&at("v23b"), "p", &p)], "", "")
            .flag("--no-auto-version"),
    );
    r.run(&Case::saved("V-23-remove", &[remove(&at("v23b"))]).flag("--no-auto-version"));
    // A version operation after content: the probe saves before it, as
    // froe's save boundary does.
    r.run(
        &Case::saved("V-24", &[set(&at("v3"), "q", &p), checkin(&at("v3"))])
            .flag("--no-auto-version"),
    );
    lock_cases(r);
    chained_restore_cases(r);
    for name in [
        "v1",
        "v2r",
        "v2n",
        "v3",
        "v4",
        "v5",
        "v6",
        "v6/inner",
        "v7",
        "v8",
        "v11b",
        "v12moved",
        "v13a",
        "v13b",
        "v14anc",
        "v14anc/copied",
        "v15",
        "v16",
        "v18",
        "v19c",
        "v20",
        "v21",
        "v25",
        "v26",
        "v27/v",
        "v28",
        "v28/w",
        "v29",
    ] {
        r.versionables.push(at(name));
    }
}

/// `checkNotLocked`: only `checkout` and `restore` ask, and a session
/// holds the token only for a node it locked itself (`v26`); a deep lock
/// on a lockable ancestor (`v27`) locks the versionable below it.
fn lock_cases(r: &mut Runner) {
    let v25 = at("v25");
    r.run(&Case::saved("V-25-lock", &[lock(&v25, false)]));
    r.run(&Case::saved("V-25-checkin", &[checkin(&v25)]));
    r.run(&Case::saved(
        "V-25-label",
        &[add_label(&v25, "1.0", "locked", false)],
    ));
    r.run(&Case::refused(
        "V-25-checkout",
        &[checkout(&v25)],
        "LockException",
        "LockException",
    ));
    r.run(&Case::refused(
        "V-25-restore",
        &[restore(&v25, "1.0")],
        "LockException",
        "LockException",
    ));
    r.run(&Case::saved(
        "V-26",
        &[lock(&at("v26"), false), checkout(&at("v26"))],
    ));
    r.run(&Case::saved("V-27-lock", &[lock(&at("v27"), true)]));
    r.run(&Case::refused(
        "V-27-checkout",
        &[checkout(&at("v27/v"))],
        "LockException",
        "LockException",
    ));
}

/// A restore whose versioned child is gone restores the child from its
/// own history by date (`v28`), or fails when no version is old enough
/// (`v29`); a copy of a labels node out of version storage is a copy.
fn chained_restore_cases(r: &mut Runner) {
    for name in ["v28", "v29"] {
        r.run(
            &Case::saved(
                &format!("V-{}-remove", &name[1..]),
                &[checkout(&at(name)), remove(&at(&format!("{name}/w")))],
            )
            .flag("--no-auto-version"),
        );
    }
    r.run(&Case::saved("V-28-restore", &[restore(&at("v28"), "1.0")]));
    r.run(&Case::refused(
        "V-29-restore",
        &[restore(&at("v29"), "1.0")],
        "OakVersion0004",
        "OakVersion0004",
    ));
    let uuid = r.oak_value(&at("v16"), "jcr:uuid");
    let labels = format!(
        "/jcr:system/jcr:versionStorage/{}/{}/{}/{uuid}/jcr:versionLabels",
        &uuid[0..2],
        &uuid[2..4],
        &uuid[4..6]
    );
    r.run(&Case::saved(
        "V-30-copy-labels",
        &[copy(&labels, &at("labels-copy"))],
    ));
}

/// Cases 16 … 18: explicit version operations.
fn explicit_cases(r: &mut Runner) {
    let v16 = at("v16");
    r.run(&Case::saved("V-16-checkin", &[checkin(&v16)]));
    r.run(&Case::saved("V-16-checkout", &[checkout(&v16)]));
    r.run(&Case::saved("V-16-checkpoint", &[checkpoint(&v16)]));
    r.run(&Case::saved("V-16-checkin-again", &[checkin(&v16)]));
    r.run(&Case::saved(
        "V-16-checkpoint-checked-in",
        &[checkpoint(&v16)],
    ));
    r.run(&Case::saved(
        "V-17-add",
        &[add_label(&v16, "1.0", "first", false)],
    ));
    r.run(&Case::refused(
        "V-17-exists",
        &[add_label(&v16, "1.1", "first", false)],
        "",
        "",
    ));
    r.run(&Case::saved(
        "V-17-move",
        &[add_label(&v16, "1.1", "first", true)],
    ));
    r.run(&Case::refused(
        "V-17-root",
        &[add_label(&v16, "jcr:rootVersion", "root", false)],
        "",
        "",
    ));
    r.run(&Case::saved(
        "V-17-second",
        &[add_label(&v16, "1.0", "second", false)],
    ));
    r.run(&Case::saved("V-17-remove", &[remove_label(&v16, "second")]));
    r.run(&Case::refused(
        "V-17-remove-absent",
        &[remove_label(&v16, "second")],
        "",
        "",
    ));
    let v18 = at("v18");
    r.run(&Case::saved(
        "V-18-label",
        &[add_label(&v18, "1.1", "middle", false)],
    ));
    r.run(&Case::saved("V-18-middle", &[remove_version(&v18, "1.1")]));
    r.run(&Case::refused(
        "V-18-base",
        &[remove_version(&v18, "1.2")],
        "",
        "",
    ));
    r.run(&Case::refused(
        "V-18-root",
        &[remove_version(&v18, "jcr:rootVersion")],
        "",
        "",
    ));
}

/// Case 19: a versionable removed and another moved onto its path in one
/// save (§4.5). A checked-in node moved over a checked-out one makes the
/// save check it in, which fails with an `IllegalStateException` (its
/// `jcr:predecessors` is empty); the reverse checks the moved node out.
fn replacement_cases(r: &mut Runner) {
    r.run(&Case::refused(
        "V-19-checked-in-over-checked-out",
        &[remove(&at("v19a")), move_to(&at("v19b"), &at("v19a"))],
        "IllegalStateException",
        "IllegalStateException",
    ));
    r.run(&Case::saved(
        "V-19-checked-out-over-checked-in",
        &[remove(&at("v19c")), move_to(&at("v19d"), &at("v19c"))],
    ));
}

/// Case 21: synchronous indexes over what versioning copies into frozen
/// nodes.
fn index_cases(r: &mut Runner) {
    let definition = |name: &str, property: &str, unique: bool| {
        add_with(
            &format!("/oak:index/froe-edits-{name}"),
            &format!(
                r#""primaryType":"oak:QueryIndexDefinition","properties":{{"type":{},"propertyNames":{},"unique":{}}}"#,
                string("property"),
                typed_values("Name", &format!("\"{property}\"")),
                typed("Boolean", if unique { "true" } else { "false" })
            ),
        )
    };
    r.run(&Case::saved(
        "V-21-definitions",
        &[
            definition("frozen", "froeFrozenMarker", false),
            definition("frozen-unique", "froeUniqueFrozen", true),
        ],
    ));
    r.run(
        &Case::saved(
            "V-21",
            &[set(&at("v21"), "froeFrozenMarker", &string("frozen"))],
        )
        .versioning(&[], &[("checkpoint", &at("v21"))]),
    );
    r.run(
        &Case::saved(
            "V-21-unique-value",
            &[set(&at("v21u"), "froeUniqueFrozen", &string("once"))],
        )
        .flag("--no-auto-version"),
    );
    r.run(&Case::refused(
        "V-21-unique",
        &[checkin(&at("v21u"))],
        "OakConstraint0030",
        "constraint 30: Uniqueness constraint violated",
    ));
}
