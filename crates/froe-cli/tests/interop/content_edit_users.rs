//! User management's interop cases (`write-user-management.md` §10, U1 …
//! U15 and the refusals). Oak runs each batch first; the node names,
//! `jcr:created` and password salts it drew are passed to froe, so every
//! line under `/home` compares byte for byte.

use super::*;

fn op(json: &str) -> String {
    format!("{{{json}}}")
}

fn create_user(id: &str, extra: &str) -> String {
    op(&format!(r#""op":"create-user","id":{}{extra}"#, quoted(id)))
}

fn create_system_user(id: &str, extra: &str) -> String {
    op(&format!(
        r#""op":"create-system-user","id":{}{extra}"#,
        quoted(id)
    ))
}

fn create_group(id: &str, extra: &str) -> String {
    op(&format!(
        r#""op":"create-group","id":{}{extra}"#,
        quoted(id)
    ))
}

fn members(kind: &str, group: &str, ids: &[String]) -> String {
    let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
    op(&format!(
        r#""op":"{kind}","group":{},"members":{}"#,
        quoted(group),
        names(&refs)
    ))
}

fn on(kind: &str, id: &str, rest: &str) -> String {
    op(&format!(r#""op":"{kind}","id":{}{rest}"#, quoted(id)))
}

fn ids(prefix: &str, count: usize) -> Vec<String> {
    (0..count)
        .map(|index| format!("{prefix}{index:03}"))
        .collect()
}

/// Oak builds a group with 98 members, which U4 overflows.
pub(crate) fn setup(port: u16) {
    let mut lines = vec![create_group("froe-um-big", "")];
    let people = ids("froe-um-m", 105);
    for id in &people {
        lines.push(create_user(id, ""));
    }
    lines.push(members("add-members", "froe-um-big", &people[..98]));
    oak_apply(port, &lines.join("\n"));
}

/// Runs the user-management cases on both sides.
pub(crate) fn run(r: &mut Runner) {
    r.run(&Case::saved(
        "U1",
        &[
            create_system_user("froe-um-sys1", ""),
            create_system_user("froe-um-sys2", r#","intermediatePath":"system/froe""#),
        ],
    ));
    r.run(&Case::saved(
        "U2",
        &[
            create_user("froe-um-u1", r#","password":"secret1""#),
            create_user(
                "froe-um-u2",
                r#","principal":"froe-um-u2-principal","intermediatePath":"froe/people""#,
            ),
            create_user(
                "froe-um-u3",
                r#","intermediatePath":"/home/users/froe/abs""#,
            ),
        ],
    ));
    r.run(&Case::saved(
        "U3",
        &[
            create_group("froe-um-g1", ""),
            create_user("froe-um-u4", ""),
            members(
                "add-members",
                "froe-um-g1",
                &[
                    "froe-um-u1".to_owned(),
                    "froe-um-u2".to_owned(),
                    "froe-um-u4".to_owned(),
                    "froe-um-none".to_owned(),
                    "FROE-UM-G1".to_owned(),
                ],
            ),
        ],
    ));
    r.run(&Case::saved(
        "U4",
        &[members(
            "add-members",
            "froe-um-big",
            &ids("froe-um-m", 105)[98..],
        )],
    ));
    let many = ids("froe-um-x", 250);
    r.run(&Case::saved(
        "U5",
        &[
            create_group("froe-um-g250", ""),
            members("add-members", "froe-um-g250", &many),
        ],
    ));
    r.run(&Case::saved(
        "U6",
        &[members("remove-members", "froe-um-g250", &many)],
    ));
    run_part_2(r);
    run_part_3(r);
}

/// Continues [`run`]: part 2.
fn run_part_2(r: &mut Runner) {
    r.run(&Case::saved(
        "U7",
        &[on("set-password", "froe-um-u1", r#","password":"secret2""#)],
    ));
    r.run(&Case::saved(
        "U8",
        &[on("disable-user", "froe-um-u1", r#","reason":"left""#)],
    ));
    r.run(&Case::saved(
        "U8-enable",
        &[on("disable-user", "froe-um-u1", r#","reason":null"#)],
    ));
    r.run(&Case::saved(
        "U9",
        &[
            on(
                "grant-impersonation",
                "froe-um-u1",
                r#","principal":"froe-um-p1""#,
            ),
            on(
                "grant-impersonation",
                "froe-um-u1",
                r#","principal":"froe-um-p2""#,
            ),
            on(
                "grant-impersonation",
                "froe-um-u1",
                r#","principal":"froe-um-p3""#,
            ),
        ],
    ));
    r.run(&Case::saved(
        "U9-revoke",
        &[on(
            "revoke-impersonation",
            "froe-um-u1",
            r#","principal":"froe-um-p2""#,
        )],
    ));
    let property =
        |path: &str, value: &str| format!(r#","property":"{path}","value":{}"#, string(value));
    r.run(&Case::saved(
        "U10",
        &[
            on(
                "set-authorizable-property",
                "froe-um-u1",
                &property("profile/email", "u1@example.com"),
            ),
            on(
                "set-authorizable-property",
                "froe-um-u1",
                &property("profile/address/city", "Basel"),
            ),
            on(
                "set-authorizable-property",
                "froe-um-u1",
                &property("nick", "one"),
            ),
        ],
    ));
}

/// Continues [`run`]: part 3.
fn run_part_3(r: &mut Runner) {
    r.run(&Case::saved(
        "U10-remove",
        &[
            on(
                "remove-authorizable-property",
                "froe-um-u1",
                r#","property":"profile/email""#,
            ),
            on(
                "remove-authorizable-property",
                "froe-um-u1",
                r#","property":"profile/absent""#,
            ),
        ],
    ));
    generic_cases(r);
    r.run(&Case::saved(
        "U12-setup",
        &[
            create_system_user("froe-um-sys3", r#","intermediatePath":"system/sling/froe""#),
            members("add-members", "froe-um-g1", &["froe-um-sys3".to_owned()]),
        ],
    ));
    // Oak offers a principal policy only to a saved system user.
    r.run(&Case::saved(
        "U12-entry",
        &[op(
            r#""op":"add-principal-entry","principal":"froe-um-sys3","effectivePath":"/content/froe-edits","privileges":["jcr:read"]"#,
        )],
    ));
    r.run(&Case::saved(
        "U12",
        &[on("remove-authorizable", "froe-um-sys3", "")],
    ));
    r.run(&Case::saved(
        "U13",
        &[
            on("remove-authorizable", "froe-um-u4", ""),
            create_user("froe-um-u4", ""),
        ],
    ));
    r.run(&Case::saved(
        "U14",
        &[
            create_group("froe-um-ga", ""),
            create_group("froe-um-gb", ""),
            members("add-members", "froe-um-ga", &["froe-um-gb".to_owned()]),
            members("add-members", "froe-um-gb", &["froe-um-ga".to_owned()]),
        ],
    ));
    r.run(&Case::saved(
        "U15",
        &[
            create_user("froe-um-Ünïcødé-ΣΑΣ", ""),
            create_user("froe-um-İd", ""),
        ],
    ));
    refusals(r);
}

/// U11: generic operations on user content, where Oak allows them.
fn generic_cases(r: &mut Runner) {
    let u1 = r.authorizable("froe-um-u1");
    let sys1 = r.authorizable("froe-um-sys1");
    let sys2 = r.authorizable("froe-um-sys2");
    let sys1_name = sys1.rsplit('/').next().unwrap_or_default().to_owned();
    let folder = sys2
        .rsplit_once('/')
        .map_or("", |(parent, _)| parent)
        .to_owned();
    r.run(&Case::saved(
        "U11",
        &[
            set(&u1, "froeNote", &string("generic")),
            add(&format!("{u1}/preferences"), "nt:unstructured"),
            move_to(&sys1, &format!("{folder}/{sys1_name}")),
        ],
    ));
    r.run(&Case::saved(
        "U11-rename",
        &[rename(&format!("{folder}/{sys1_name}"), "froe-renamed")],
    ));
}

/// What Oak refuses: each its own batch, the head unmoved.
fn refusals(r: &mut Runner) {
    let admin = admin_path(&r.store);
    let u1 = r.authorizable("froe-um-u1");
    let u2 = r.authorizable("froe-um-u2");
    let sys2 = r.authorizable("froe-um-sys2");
    let cases: Vec<(&str, String)> = vec![
        ("U-refused-case", create_user("FROE-UM-U1", "")),
        (
            "U-refused-principal",
            create_user("froe-um-dup", r#","principal":"froe-um-u2-principal""#),
        ),
        (
            "U-refused-everyone",
            create_user("froe-um-every", r#","principal":"everyone""#),
        ),
        (
            "U-refused-system-path",
            create_system_user("froe-um-sys9", r#","intermediatePath":"elsewhere""#),
        ),
        (
            "U-refused-remove-admin",
            on("remove-authorizable", "admin", ""),
        ),
        (
            "U-refused-disable-admin",
            on("disable-user", "admin", r#","reason":"no""#),
        ),
        (
            "U-refused-into-groups",
            move_to(&u1, "/home/groups/froe-moved"),
        ),
        (
            "U-refused-under-user",
            move_to(&u2, &format!("{u1}/nested")),
        ),
        (
            "U-refused-password",
            set(&u1, "rep:password", &string("plain")),
        ),
        (
            "U-refused-disabled",
            set(&u1, "rep:disabled", &string("why")),
        ),
        ("U-refused-id", remove_property(&u1, "rep:authorizableId")),
        (
            "U-refused-cache",
            add(&format!("{u1}/rep:cache"), "rep:Cache"),
        ),
        (
            "U-refused-token",
            set(&format!("{EDITED}/s/plain3"), "rep:token.key", &string("k")),
        ),
        (
            "U-refused-tokens",
            add(&format!("{sys2}/.tokens"), "rep:Unstructured"),
        ),
        (
            "U-refused-external-names",
            set(
                &u1,
                "rep:externalPrincipalNames",
                &typed_values("String", "\"x\""),
            ),
        ),
        (
            "U-refused-external-id",
            set(
                &format!("{EDITED}/s/plain3"),
                "rep:externalId",
                &string("x;y"),
            ),
        ),
        (
            "U-refused-user-type",
            add("/home/users/froe-typed", "rep:User"),
        ),
        (
            "U-refused-system-password",
            on("set-password", "froe-um-sys2", r#","password":"nope""#),
        ),
    ];
    for (id, line) in cases {
        r.run(&Case::refused(id, &[line], "", ""));
    }
    // `UserValidator` (27): the administrator cannot be moved.
    r.run(&Case::refused(
        "U-refused-move-admin",
        &[move_to(&admin, "/home/users/froe-moved-admin")],
        "OakConstraint0027",
        "OakConstraint0027",
    ));
    // The unique `principalName` index (30) before `UserValidator`'s 21.
    r.run(&Case::refused(
        "U-refused-copy",
        &[copy(&u1, "/home/users/froe-copied")],
        "OakConstraint0030",
        "constraint 30",
    ));
}

/// The administrator's node: the image names user nodes at random, so it
/// is found by its `rep:authorizableId` among the users one folder down.
fn admin_path(store: &Path) -> String {
    let store = store.to_str().expect("a UTF-8 store path");
    let tree = froe(&["tree", store, "/home/users", "--depth", "2"]);
    let mut folder = String::new();
    for line in tree.lines() {
        let indent = line.len() - line.trim_start().len();
        let Some((name, _)) = line.trim().split_once("  [") else {
            continue;
        };
        match indent {
            2 => folder = format!("/home/users/{name}"),
            4 if line.ends_with("[rep:User]") => {
                let path = format!("{folder}/{name}");
                let id = froe(&["get", store, &format!("{path}/@rep:authorizableId")]);
                if id.contains(r#""value":"admin""#) {
                    return path;
                }
            }
            _ => {}
        }
    }
    panic!("no rep:User under /home/users has the ID admin:\n{tree}")
}
