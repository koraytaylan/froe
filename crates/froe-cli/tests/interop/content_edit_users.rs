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
    // Last: the final case empties the groups root.
    cut_path_flushes(r);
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
    hash_order_cases(r);
    refusals(r);
}

/// The IDs `{prefix}{n}` for each suffix.
fn suffixed(prefix: &str, suffixes: &[u32]) -> Vec<String> {
    suffixes.iter().map(|n| format!("{prefix}{n}")).collect()
}

/// U16 – U18 (`write-user-management.md` §3.2, §4.3): the orders a Java
/// hash collection or the session's child order decides. The ID sets are
/// chosen so that `HashMap`/`HashSet` buckets treeify: nine of the sixty
/// `froe-um-tb` content IDs share a bucket of 128, twelve of the 150
/// `froe-um-tc` ones a bucket of 256, and ten of the thirty `froe-um-imp`
/// principal names a bucket of 64 (the crowded IDs come first).
fn hash_order_cases(r: &mut Runner) {
    // A group with 100 values on its node, then overflow nodes `0` (99)
    // and `1` (98).
    let tie = ids("froe-um-t", 300);
    r.run(&Case::saved(
        "U16-setup",
        &[
            create_group("froe-um-tie", ""),
            members("add-members", "froe-um-tie", &tie[..100]),
            members("add-members", "froe-um-tie", &tie[100..200]),
            members("add-members", "froe-um-tie", &tie[200..]),
            members("remove-members", "froe-um-tie", &tie[100..101]),
            members("remove-members", "froe-um-tie", &tie[200..202]),
        ],
    ));
    // The removal touches `0`, but the addition's `getAuthorizable` query
    // flushes the root first: `getChildren()` yields the stored order, and
    // of the two tied at 98, `0` takes the new member.
    r.run(&Case::saved(
        "U16",
        &[
            members("remove-members", "froe-um-tie", &tie[101..102]),
            members(
                "add-members",
                "froe-um-tie",
                &["froe-um-tie-new".to_owned()],
            ),
        ],
    ));
    let mut sixty = vec![10, 72, 119, 1190, 1192, 1424, 1601, 1701, 1725];
    sixty.extend([0, 1, 2, 3, 4, 5, 6, 7, 9, 11, 12, 13, 14, 16, 18, 19]);
    sixty.extend((20..34).chain([36, 37, 38, 39, 41, 42, 43, 44, 45, 46, 50]));
    sixty.extend([52, 53, 55, 56, 57, 58, 59, 61, 62, 65]);
    let mut many = vec![
        95, 492, 541, 750, 781, 892, 1005, 1359, 1931, 2426, 2640, 3161,
    ];
    many.extend([0, 1, 2, 3, 5, 6, 7, 9]);
    many.extend((10..37).chain([38, 39, 40, 42, 43, 45, 46, 48, 49]));
    many.extend((51..61).chain([62, 63, 64, 67, 68, 69]));
    many.extend((70..77).chain([78, 80, 81, 82, 83, 84, 85, 87, 88, 89, 90, 91]));
    many.extend([93, 98, 99, 100, 101, 102, 103, 104, 105, 106, 107, 108]);
    many.extend([110, 111, 113, 114, 117, 118, 120, 124, 125, 126, 127, 128]);
    many.extend([130, 131, 134, 139, 140, 141, 144, 146, 147, 149, 150, 153]);
    many.extend([154, 156, 157, 161, 164, 165, 167, 168, 170, 172, 173, 174]);
    many.extend([175, 176, 179, 180, 181, 183, 186, 189, 191, 192, 195]);
    r.run(&Case::saved(
        "U17",
        &[
            create_group("froe-um-tb", ""),
            members("add-members", "froe-um-tb", &suffixed("froe-um-tb", &sixty)),
            create_group("froe-um-tc", ""),
            members("add-members", "froe-um-tc", &suffixed("froe-um-tc", &many)),
        ],
    ));
    let mut thirty = vec![1001, 1023, 1045, 1067, 1089, 1100, 1122, 1144, 1166, 1188];
    thirty.extend(0..20);
    let principals = suffixed("froe-um-imp", &thirty);
    let mut users = vec![create_user("froe-um-imp-target", "")];
    users.extend(principals.iter().map(|id| create_user(id, "")));
    r.run(&Case::saved("U18-setup", &users));
    let mut grants: Vec<String> = principals
        .iter()
        .map(|id| {
            on(
                "grant-impersonation",
                "froe-um-imp-target",
                &format!(r#","principal":{}"#, quoted(id)),
            )
        })
        .collect();
    for position in [0, 5, 12] {
        grants.push(on(
            "revoke-impersonation",
            "froe-um-imp-target",
            &format!(r#","principal":{}"#, quoted(&principals[position])),
        ));
    }
    r.run(&Case::saved("U18", &grants));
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
    cut_path(r);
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

fn cut_path(r: &mut Runner) {
    // An absolute path cut inside a character (§2.3): the folder keeps a
    // lone surrogate, stored as `?` under the hash of the Java string among
    // the users root's children; `VersionEditor`'s lookup by the stored
    // form misses it and mirrors it as an empty `?abc`, which `TypeEditor`
    // types `rep:User` and refuses (21).
    r.run(&Case::refused(
        "U-cut-path",
        &[create_user(
            "froe-um-cut",
            r#","intermediatePath":"/home/users😀abc""#,
        )],
        "OakConstraint0021",
        "constraint 21",
    ));
    // Nothing was stored: a later batch finds no such user on either side.
    r.run(&Case::refused(
        "U-cut-path-lookup",
        &[on("disable-user", "froe-um-cut", r#","reason":"gone""#)],
        "",
        "",
    ));
}

/// A cut path past a root flush (§2.3), on the groups root: a handful of
/// folders, so a leaf map. Every `getAuthorizable` is a query, which
/// flushes the session's root first; the cut folder's entry is then
/// stored under the Java string's hash, which nothing finds, until a
/// later write rebuilds the leaf from the stored key.
fn cut_path_flushes(r: &mut Runner) {
    let groups = child_names(&r.store, "/home/groups");
    assert!(
        groups.len() < 32,
        "the groups root is a leaf map here: {groups:?}"
    );
    // The second creation's lookup flushes: a second folder is made under
    // the Java string, and `VersionEditor` mirrors it into the first,
    // which the rebuilt leaf now finds as "?abc".
    r.run(&Case::refused(
        "U-cut-second",
        &[
            create_group("froe-um-cut1", r#","intermediatePath":"/home/groups😀abc""#),
            create_group("froe-um-cut2", r#","intermediatePath":"/home/groups😀abc""#),
        ],
        "OakConstraint0001",
        "constraint 1: the primary type null does not exist",
    ));
    // A creation after the cut: its lookup flushes, the cut folder written
    // under the Java string's hash. Which outcome follows depends on the
    // second group's folder, and a default folder is the random node
    // name's first character, so each case names its folder (JspRun
    // F1-F3). An existing folder is one changed child, a diff record over
    // the flushed leaf: nothing finds the cut folder, and `VersionEditor`
    // mirrors it into an empty "?abc" (21).
    r.run(&Case::refused(
        "U-cut-flushed-existing",
        &[
            create_group("froe-um-cut6", r#","intermediatePath":"/home/groups😀abc""#),
            create_group(
                "froe-um-cut7",
                &format!(r#","intermediatePath":"/home/groups/{}""#, groups[0]),
            ),
        ],
        "OakConstraint0021",
        "constraint 21",
    ));
    // A new folder: the commit's write rebuilds the leaf, so the cut
    // folder is found by "?abc" and the batch saves.
    r.run(&Case::saved(
        "U-cut-flushed",
        &[
            create_group("froe-um-cut3", r#","intermediatePath":"/home/groups😀abc""#),
            create_group(
                "froe-um-cut4",
                r#","intermediatePath":"/home/groups/froe-cut-new""#,
            ),
        ],
    ));
    // The cut folder as the groups root's only child: the template stores
    // and compares its stored name, so the commit finds it. The objects
    // Oak returned are disconnected after the save; the probe reports the
    // path each had when created.
    let mut lines: Vec<String> = child_names(&r.store, "/home/groups")
        .iter()
        .map(|name| remove(&format!("/home/groups/{name}")))
        .collect();
    lines.push(create_group(
        "froe-um-cut5",
        r#","intermediatePath":"/home/groups😀abc""#,
    ));
    r.run(&Case::saved("U-cut-alone", &lines));
}

/// The names of `path`'s children in froe's store.
fn child_names(store: &Path, path: &str) -> Vec<String> {
    let store = store.to_str().expect("a UTF-8 store path");
    froe(&["tree", store, path, "--depth", "1"])
        .lines()
        .filter(|line| line.starts_with("  ") && !line.starts_with("   "))
        .filter_map(|line| {
            line.trim()
                .split_once("  [")
                .map(|(name, _)| name.to_owned())
        })
        .collect()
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
