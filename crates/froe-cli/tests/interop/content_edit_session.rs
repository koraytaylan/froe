//! The session layer's interop cases (`write-session-semantics.md` §11,
//! I-1a … I-10a) and the value constraints `spec-java-regex.md` evaluates.

use super::*;

/// The session cases' subtree.
fn root() -> String {
    format!("{EDITED}/s")
}

/// The test types: an orderable mixin, value-constrained properties and
/// an autocreated child with default values.
const CND: &str = "<froet='https://froe.invalid/ns/session'>
[froet:ordered] mixin orderable
[froet:constrained] > nt:unstructured
  - froet:long (LONG) < '[0,10]'
  - froet:longOpen (LONG) < '(,5)'
  - froet:double (DOUBLE) < '(1.5,2.5]'
  - froet:date (DATE) < '[2020-01-01T00:00:00.000Z,)'
  - froet:path (PATH) < '/content/froe-edits/s/a/*', '/content/froe-edits/s/b'
  - froet:name (NAME) < 'nt:unstructured', 'nt:folder'
  - froet:bool (BOOLEAN) < 'true'
  - froet:boolUpper (BOOLEAN) < 'TRUE'
  - froet:pattern (STRING) < 'froe(-[a-z]+)*'
  - froet:spaced (LONG) < '[ 1 , 3 ]'
  - froet:typed (LONG)
[froet:withChild] > nt:unstructured
  - froet:defaulted (STRING) = 'dflt' autocreated
  - froet:defaultLong (LONG) = '7' autocreated
  + froet:auto (nt:unstructured) = nt:unstructured autocreated";

/// Four names whose keys share a bucket of a 16-bucket `HashMap`.
pub(crate) fn colliding_names() -> Vec<String> {
    let mut buckets: Vec<Vec<String>> = vec![Vec::new(); 16];
    for number in 0.. {
        let name = format!("g{number}");
        let bucket = &mut buckets[java_bucket(&name)];
        bucket.push(name);
        if bucket.len() == 5 {
            return bucket.clone();
        }
    }
    unreachable!()
}

fn children(names: &[String]) -> String {
    names
        .iter()
        .map(|name| format!(r#""{name}":{{"primaryType":"nt:unstructured"}}"#))
        .collect::<Vec<_>>()
        .join(",")
}

fn folder(names: &[String]) -> String {
    format!(
        r#"{{"primaryType":"sling:Folder","children":{{{}}}}}"#,
        children(names)
    )
}

fn numbered(prefix: &str, count: usize) -> Vec<String> {
    (0..count)
        .map(|index| format!("{prefix}{index:02}"))
        .collect()
}

/// Oak builds the session cases' starting state.
pub(crate) fn setup(port: u16) {
    let s = root();
    let four = numbered("c", 4);
    let members = [
        r#""a":{"primaryType":"nt:unstructured","children":{"x":{"primaryType":"nt:unstructured"}}}"#
            .to_owned(),
        r#""b":{"primaryType":"nt:unstructured"}"#.to_owned(),
        format!(r#""folder":{}"#, folder(&four)),
        format!(r#""folder2":{}"#, folder(&four)),
        format!(r#""folder3":{}"#, folder(&four)),
        format!(r#""folder4":{}"#, folder(&numbered("n", 40))),
        format!(r#""folder5":{}"#, folder(&colliding_names())),
        r#""plain":{"primaryType":"nt:unstructured"}"#.to_owned(),
        r#""plain2":{"primaryType":"nt:unstructured"}"#.to_owned(),
        r#""plain3":{"primaryType":"nt:unstructured"}"#.to_owned(),
        r#""mixed":{"primaryType":"nt:unstructured","mixins":["mix:created","mix:title","mix:referenceable","mix:lockable"],"properties":{"jcr:title":{"type":"String","value":"mixed"}}}"#.to_owned(),
        r#""file":{"primaryType":"nt:file","children":{"jcr:content":{"primaryType":"nt:resource","mixins":["mix:title"],"properties":{"jcr:data":{"type":"Binary","value":{"base64":"ZnJvZQ=="}}}}}}"#.to_owned(),
        r#""strict":{"primaryType":"nt:unstructured","properties":{"x":{"type":"String","value":"y"}}}"#.to_owned(),
        r#""omix":{"primaryType":"sling:Folder","mixins":["froet:ordered"],"children":{"a":{"primaryType":"nt:unstructured"},"b":{"primaryType":"nt:unstructured"},"c":{"primaryType":"nt:unstructured"}}}"#.to_owned(),
        r#""src":{"primaryType":"nt:unstructured","children":{"inner":{"primaryType":"nt:unstructured"}}}"#.to_owned(),
        r#""reftarget":{"primaryType":"nt:unstructured","mixins":["mix:referenceable"]}"#.to_owned(),
        r#""lockA":{"primaryType":"nt:unstructured","mixins":["mix:lockable"]}"#.to_owned(),
        r#""lockB":{"primaryType":"nt:unstructured","mixins":["mix:lockable"],"children":{"inner":{"primaryType":"nt:unstructured","mixins":["mix:lockable"]}}}"#.to_owned(),
        r#""counter":{"primaryType":"nt:unstructured","mixins":["mix:atomicCounter"]}"#.to_owned(),
        r#""counter2":{"primaryType":"nt:unstructured","mixins":["mix:atomicCounter"]}"#.to_owned(),
        r#""nofolder":{"primaryType":"nt:folder"}"#.to_owned(),
        r#""constrained":{"primaryType":"froet:constrained"}"#.to_owned(),
    ];
    oak_apply(
        port,
        &[
            register_cnd(CND),
            add_with(
                &s,
                &format!(
                    r#""primaryType":"nt:unstructured","children":{{{}}}"#,
                    members.join(",")
                ),
            ),
        ]
        .join("\n"),
    );
    let target = oak_read(port, &[(format!("{s}/reftarget"), "jcr:uuid".to_owned())])
        .remove(0)
        .expect("the reference target has an identifier")
        .remove(0);
    oak_apply(
        port,
        &add_with(
            &format!("{s}/refholder"),
            &format!(
                r#""primaryType":"nt:unstructured","properties":{{"ref":{}}}"#,
                typed("Reference", &format!("\"{target}\""))
            ),
        ),
    );
    // Primary-less nodes, which only the node store writes.
    for path in [format!("{s}/typeless"), format!("{s}/nofolder/typeless")] {
        let run = oak_run(port, &probe_line("raw-add", &[&path]));
        assert!(run.refusal.is_none(), "raw-add {path}: {run:?}");
    }
}

/// Runs the session cases on both sides.
pub(crate) fn run(r: &mut Runner) {
    let s = root();
    r.run(&Case::saved(
        "I-1a",
        &[
            add(&format!("{s}/f1"), "nt:folder"),
            add_with(
                &format!("{s}/sf"),
                r#""primaryType":"sling:Folder","children":{"file":{"primaryType":"nt:file","children":{"jcr:content":{"primaryType":"nt:resource","properties":{"jcr:data":{"type":"Binary","value":{"base64":"ZnJvZSBmaWxl"}}}}}}}"#,
            ),
            set_mixins(&format!("{s}/plain"), &["mix:created", "mix:lastModified"]),
        ],
    ));
    r.run(&Case::refused(
        "I-1b",
        &[add_with(
            &format!("{s}/dup"),
            r#""primaryType":"nt:unstructured","mixins":["mix:referenceable"],"properties":{"jcr:uuid":{"type":"String","value":"00000000-0000-4000-8000-000000000001"}}"#,
        )],
        "protected",
        "protected",
    ));
    r.run(&Case::either(
        "I-1c",
        &[set_mixins(&format!("{s}/plain2"), &["mix:etag"])],
    ));
    r.run(&Case::saved(
        "I-1d",
        &[add(&format!("{s}/wc"), "froet:withChild")],
    ));
    r.run(&Case::saved(
        "I-2a",
        &[
            lock(&format!("{s}/mixed"), false),
            set_mixins(&format!("{s}/mixed"), &[]),
        ],
    ));
    r.run(&Case::saved(
        "I-2b",
        &[set_mixins(
            &format!("{s}/file/jcr:content"),
            &["mix:lastModified"],
        )],
    ));
    run_part_2(r);
    run_part_3(r);
}

/// Continues [`run`]: part 2.
fn run_part_2(r: &mut Runner) {
    let s = root();
    r.run(&Case::saved(
        "I-3a",
        &[set_primary_type(&format!("{s}/folder"), "nt:unstructured")],
    ));
    r.run(&Case::either(
        "I-3b",
        &[set_primary_type(&format!("{s}/strict"), "nt:folder")],
    ));
    let marker = string("touched");
    r.run(&Case::saved(
        "I-4a",
        &[
            set(&format!("{s}/folder2/c01"), "p", &marker),
            set(&format!("{s}/folder2/c03"), "p", &marker),
            add(&format!("{s}/folder2/c05"), "nt:unstructured"),
            remove(&format!("{s}/folder2/c02")),
            set_primary_type(&format!("{s}/folder2"), "nt:unstructured"),
        ],
    ));
    r.run(&Case::saved(
        "I-4b",
        &[
            set(&format!("{s}/folder3/c01"), "p", &marker),
            set(&format!("{s}/folder3/c03"), "p", &marker),
            add(&format!("{s}/folder3/c05"), "nt:unstructured"),
            move_to(&format!("{s}/folder3/c00"), &format!("{s}/folder3/c06")),
            set_primary_type(&format!("{s}/folder3"), "nt:unstructured"),
        ],
    ));
    r.run(&Case::saved(
        "I-4c",
        &[
            rename(&format!("{s}/omix/a"), "a2"),
            order_before(&format!("{s}/omix/b"), None),
        ],
    ));
    let mut forty: Vec<String> = numbered("n", 40)
        .iter()
        .rev()
        .map(|name| set(&format!("{s}/folder4/{name}"), "p", &marker))
        .collect();
    forty.push(set_primary_type(&format!("{s}/folder4"), "nt:unstructured"));
    r.run(&Case::saved("I-4d", &forty));
    let mut colliding: Vec<String> = colliding_names()
        .iter()
        .rev()
        .map(|name| set(&format!("{s}/folder5/{name}"), "p", &marker))
        .collect();
    colliding.push(set_primary_type(&format!("{s}/folder5"), "nt:unstructured"));
    r.run(&Case::saved("I-4g", &colliding));
    r.run(&Case::saved(
        "I-5a",
        &[
            set(&format!("{s}/src"), "p", &string("before the copy")),
            add(&format!("{s}/fresh"), "nt:unstructured"),
            copy(&format!("{s}/src"), &format!("{s}/srccopy")),
            move_to(&format!("{s}/srccopy"), &format!("{s}/srcmoved")),
            rename(&format!("{s}/fresh"), "fresh2"),
        ],
    ));
    r.run(&Case::refused(
        "I-5b",
        &[
            remove(&format!("{s}/reftarget")),
            copy(&format!("{s}/src"), &format!("{s}/srccopy2")),
            set(&format!("{s}/plain3"), "p", &marker),
        ],
        "OakIntegrity0001",
        "unable to delete referenced node",
    ));
}

/// Continues [`run`]: part 3.
fn run_part_3(r: &mut Runner) {
    let s = root();
    let marker = string("touched");
    // `WorkspaceCopy.copy` recurses without end: Oak's own failure.
    r.run(&Case::refused(
        "I-5c",
        &[copy(&format!("{s}/src"), &format!("{s}/src/inner/self"))],
        "java.lang.StackOverflowError",
        "java.lang.StackOverflowError",
    ));
    r.run(&Case::saved(
        "I-6a",
        &[
            lock(&format!("{s}/lockA"), false),
            lock(&format!("{s}/lockB"), true),
        ],
    ));
    r.run(&Case::refused(
        "I-6a-indirect",
        &[lock(&format!("{s}/lockB/inner"), false)],
        "LockException",
        "LockException",
    ));
    r.run(&Case::saved(
        "I-6a-unlock",
        &[unlock(&format!("{s}/lockA"))],
    ));
    r.run(&Case::saved(
        "I-6b",
        &[set(&format!("{s}/plain3"), "jcr:lockOwner", &string("me"))],
    ));
    let counter = format!("{s}/counter");
    r.run(&Case::saved(
        "I-7a",
        &[set(&counter, "oak:increment", &typed("Long", "5"))],
    ));
    r.run(&Case::saved(
        "I-7a-again",
        &[set(&counter, "oak:increment", &typed("Long", "3"))],
    ));
    r.run(&Case::saved(
        "I-7a-twice",
        &[
            set(&counter, "oak:increment", &typed("Long", "5")),
            set(&counter, "oak:increment", &typed("Long", "2")),
        ],
    ));
    r.run(&Case::saved(
        "I-7b",
        &[set(&format!("{s}/counter2"), "oak:increment", &string("5"))],
    ));
    // The default `TypeEditor` writes does not satisfy its own mandatory
    // check: it validates the after state it read before writing.
    r.run(&Case::refused(
        "I-8a",
        &[add(&format!("{s}/typeless/child"), "nt:unstructured")],
        "OakConstraint0021",
        "constraint 21",
    ));
    // The session finds no definition on nt:base, which stands in for the
    // missing type (§8.1).
    r.run(&Case::refused(
        "I-8a-set",
        &[set(&format!("{s}/nofolder/typeless"), "p", &marker)],
        "No matching property definition",
        "no matching property definition",
    ));
    r.run(&Case::either(
        "I-8b",
        &[add(
            &format!("{s}/nofolder/typeless/child"),
            "nt:unstructured",
        )],
    ));
    // A typeless node no type gives a default would fail the repository
    // scans the registration cases trigger; both sides drop it.
    r.run(&Case::saved(
        "I-8-cleanup",
        &[remove(&format!("{s}/nofolder/typeless"))],
    ));
    constraint_cases(r);
}

/// I-9a and I-10a: each value its own batch, Oak deciding.
fn constraint_cases(r: &mut Runner) {
    let node = format!("{}/constrained", root());
    let values: &[(&str, &str, &str)] = &[
        ("froet:long", "Long", "0"),
        ("froet:long", "Long", "10"),
        ("froet:long", "Long", "11"),
        ("froet:long", "Long", "-1"),
        ("froet:longOpen", "Long", "4"),
        ("froet:longOpen", "Long", "5"),
        ("froet:double", "Double", "1.5"),
        ("froet:double", "Double", "2.5"),
        ("froet:double", "Double", "2.0"),
        ("froet:date", "Date", "\"2020-01-01T00:00:00.000Z\""),
        ("froet:date", "Date", "\"2019-12-31T23:59:59.999Z\""),
        ("froet:path", "Path", "\"/content/froe-edits/s/a\""),
        ("froet:path", "Path", "\"/content/froe-edits/s/a/x\""),
        ("froet:path", "Path", "\"/content/froe-edits/s/b\""),
        ("froet:path", "Path", "\"/content/froe-edits/s/c\""),
        ("froet:name", "Name", "\"nt:folder\""),
        ("froet:name", "Name", "\"nt:file\""),
        ("froet:bool", "Boolean", "true"),
        ("froet:bool", "Boolean", "false"),
        ("froet:boolUpper", "Boolean", "true"),
        ("froet:pattern", "String", "\"froe-abc-de\""),
        ("froet:pattern", "String", "\"froeX\""),
        ("froet:spaced", "Long", "2"),
        // I-10a: a string converted to the definition's LONG.
        ("froet:typed", "String", "\"12\""),
    ];
    for (index, (property, kind, json)) in values.iter().enumerate() {
        r.run(&Case::either(
            &format!("I-9a-{index:02}"),
            &[set(&node, property, &typed(kind, json))],
        ));
    }
    r.run(&Case::either(
        "I-10a-multiple",
        &[set(
            &node,
            "froet:typed",
            &typed_values("String", "\"1\",\"2\""),
        )],
    ));
}
