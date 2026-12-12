//! The fixtures the query specifications name (QL §14 S1, QE §14 F1–F6,
//! QI §8.1–§8.5), built in the pinned image through the edit probe
//! (`probe/edit_probe.jsp`), each stage one JCR save, and each builder
//! followed by the async-lane wait QE §14 prescribes.
//!
//! **Idempotent.** A stage is skipped when its sentinel node exists, so a
//! phase re-run alone rebuilds nothing; QI §8.3's store compares its
//! documents and replaces them in one save when a case asks for others.
//!
//! **Where a specification is silent** the choice is recorded at the
//! builder: QI §8.1's unnamed properties, each its own so no definition
//! changes another case's plan; `nodeScopeIndex` on QE F5's `text`, without
//! which `CONTAINS(*, …)` (QE §14 #28) has no field; QI §8.2–§8.5's content.
//!
//! **Not built here:** the variants a phase makes by editing a definition or
//! restarting (QI §8.1 #12 on `foo`, #15's disabled `nodetype`, §8.2 #3 and
//! #4, §8.3 #14 and #15), and stores over 100 000 nodes (QL §14 #38, QE §14
//! #42, QI §8.1 #18), for which [`build_wide`] is the builder.
//!
//! # Node lines
//!
//! A node is a line, or a part of one between ` // `: its path, then
//! ` @<primary type>` (default `nt:unstructured`) and ` +<mixin>` words, then
//! `;`-separated properties: `name=Type:value`, `name=Type[]:v1|v2`, a bare
//! `name=value` for a `STRING` (when the text before a colon is no type
//! name), or a bare `name` for `Boolean` `true`. A `~` path sets properties
//! on an existing node. No value holds a `;` or ` // `.

use super::*;

// --- Batches through the edit probe ---

/// The trimmed lines of `text` that are not blank.
fn nonblank(text: &str) -> impl Iterator<Item = &str> {
    text.lines().map(str::trim).filter(|line| !line.is_empty())
}

/// A JCR `PropertyType` code by its name.
fn type_code(name: &str) -> Option<u8> {
    "String Binary Long Double Date Boolean Name Path Reference WeakReference URI Decimal"
        .split(' ')
        .position(|known| known == name)
        .map(|index| index as u8 + 1)
}

/// Edit-probe lines that one JCR save applies, and how many nodes they add.
#[derive(Default)]
struct Batch {
    lines: Vec<String>,
    nodes: usize,
}

impl Batch {
    /// One node line (module docs).
    fn add(&mut self, line: &str) -> &mut Self {
        let mut items = line
            .split(';')
            .map(str::trim)
            .filter(|item| !item.is_empty());
        let head = items.next().expect("a node line names a path");
        let (path, existing) = match head.strip_prefix('~') {
            Some(path) => (path, true),
            None => (head, false),
        };
        let mut words = path.split(' ');
        let path = words.next().expect("a path");
        let mut primary_type = "nt:unstructured";
        let mut mixins = Vec::new();
        for word in words {
            match (word.strip_prefix('@'), word.strip_prefix('+')) {
                (Some(name), _) => primary_type = name,
                (_, Some(name)) => mixins.push(name),
                _ => panic!("an unknown word {word:?} in {line:?}"),
            }
        }
        if !existing {
            self.lines
                .push(probe_line("add-node", &[path, primary_type]));
            self.nodes += 1;
        }
        for mixin in mixins {
            self.lines.push(probe_line("add-mixin", &[path, mixin]));
        }
        for item in items {
            self.set(path, item);
        }
        self
    }

    /// Node lines (module docs), each relative to `root` unless it starts with `/` or `~`
    /// (`.` is `root` itself).
    fn block(&mut self, root: &str, block: &str) -> &mut Self {
        let lines = block.lines().flat_map(|line| line.split(" // "));
        for line in lines.map(str::trim).filter(|line| !line.is_empty()) {
            match line.chars().next() {
                Some('/' | '~') => self.add(line),
                Some('.') => self.add(&format!("{root}{}", &line[1..])),
                _ => self.add(&format!("{root}/{line}")),
            };
        }
        self
    }

    /// One property item (module docs) on `path`.
    fn set(&mut self, path: &str, item: &str) {
        let (name, value) = item.split_once('=').unwrap_or((item, "Boolean:true"));
        let typed = value.split_once(':').and_then(|(kind, text)| {
            let (kind, multiple) = kind.strip_suffix("[]").map_or((kind, false), |k| (k, true));
            type_code(kind).map(|code| (code, multiple, text))
        });
        let (code, multiple, text) = typed.unwrap_or((1, false, value));
        let mut values: Vec<String> = match (multiple, text.is_empty()) {
            (true, true) => Vec::new(),
            (true, false) => text.split('|').map(str::to_owned).collect(),
            (false, _) => vec![text.to_owned()],
        };
        if code == 2 {
            values = values.iter().map(|text| base64(text.as_bytes())).collect();
        }
        let code = code.to_string();
        let mut fields = vec![path, name, code.as_str(), if multiple { "1" } else { "0" }];
        fields.extend(values.iter().map(String::as_str));
        self.lines.push(probe_line("set", &fields));
    }

    fn remove(&mut self, path: &str) -> &mut Self {
        self.lines.push(probe_line("remove-node", &[path]));
        self
    }

    /// Runs the lines through Oak's session, which must save them.
    fn apply(&self, port: u16) {
        if let Some(refusal) = oak_run(port, &self.lines.join("\n")).refusal {
            panic!("Oak refused a fixture batch: {refusal}");
        }
    }
}

/// One property of `path` as Oak's node store holds it, values as strings.
fn read(port: u16, path: &str, property: &str) -> Option<Vec<String>> {
    oak_read(port, &[(path.to_owned(), property.to_owned())])
        .pop()
        .flatten()
}

/// Whether Oak's node store holds `path`.
pub(crate) fn exists(port: u16, path: &str) -> bool {
    read(port, path, "jcr:primaryType").is_some()
}

/// Applies `batch` unless `sentinel` exists; returns the nodes it adds.
fn stage(port: u16, sentinel: &str, batch: &Batch) -> usize {
    if exists(port, sentinel) {
        eprintln!("  {sentinel} exists; its stage is already built");
    } else {
        batch.apply(port);
        assert!(exists(port, sentinel), "no {sentinel} after its stage");
    }
    batch.nodes
}

/// Creates `path` as `nt:unstructured` if missing: a parent fixtures
/// share, counted by none.
fn ensure(port: u16, path: &str) {
    if !exists(port, path) {
        Batch::default().add(path).apply(port);
    }
}

/// A `mix:referenceable` node's `jcr:uuid`.
fn uuid(port: u16, path: &str) -> String {
    read(port, path, "jcr:uuid")
        .and_then(|mut values| values.pop())
        .unwrap_or_else(|| panic!("{path} has no jcr:uuid"))
}

/// What a builder built.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Fixture {
    pub(crate) name: &'static str,
    /// The subtrees it owns: every node at or under each is its own.
    pub(crate) roots: Vec<String>,
    /// How many nodes those subtrees hold, roots included.
    pub(crate) nodes: usize,
}

impl Fixture {
    fn new<S: AsRef<str>>(name: &'static str, roots: &[S], nodes: usize) -> Self {
        let roots = roots.iter().map(|root| root.as_ref().to_owned()).collect();
        Self { name, roots, nodes }
    }
}

// --- Probes and the async lane ---

/// The lane QE §14 waits for.
const LANE: &str = "async";

/// How long one lane cycle may take on a loaded host.
const LANE_WAIT: Duration = Duration::from_secs(900);

/// Installs the edit, query and lane probes the builders use.
pub(crate) fn install_fixture_probes(port: u16) {
    install_edit_probe(port);
    install_query_probe(port);
    lucene_reindex_lanes::install_lane_probe(port);
}

fn lane_reference(port: u16) -> String {
    let mut lanes = lucene_reindex_lanes::reference_checkpoints(port);
    lanes
        .remove(LANE)
        .unwrap_or_else(|| panic!("no {LANE:?} lane among {lanes:?}"))
}

fn await_reference_change(port: u16, from: &str) -> String {
    let deadline = Instant::now() + LANE_WAIT;
    loop {
        let now = lane_reference(port);
        if now != from {
            return now;
        }
        assert!(
            Instant::now() < deadline,
            "the {LANE} lane stayed at {from} for {LANE_WAIT:?}"
        );
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// Waits until the `async` lane has indexed every commit made before the
/// call (QE §14), then pauses every lane until Sling stops or the next
/// wait.
///
/// Oak skips a cycle with no visible change
/// (`AsyncIndexUpdate.noVisibleChanges`), and a re-run builds nothing, so
/// each wait follows a visible write. The first cycle to complete may have
/// taken its checkpoint before the fixture's commit; the second began after
/// the first completed, so after the commit.
///
/// That second cycle may have begun before the second nudge, which a later
/// cycle would then index while Oak answers, adding a document to
/// `/oak:index/lucene` and so changing `maxDoc` (and scores) between Oak's
/// answer and the store froe reads (observed in the languages phase: #20
/// scored with `maxDocs` 8279 in Oak, 8280 in the copy). Paused, no cycle
/// runs, so the store Oak answers from is the store copied. A lane an
/// earlier wait paused on the same Sling is resumed first.
pub(crate) fn wait_for_the_async_lane(port: u16) {
    lucene_reindex_lanes::resume_lanes(port);
    let mut reference = lane_reference(port);
    for _ in 0..2 {
        Batch::default()
            .add(&format!("~{QUERY_RESOURCE}; froeNudge={reference}"))
            .apply(port);
        reference = await_reference_change(port, &reference);
    }
    eprintln!("  the {LANE} lane moved past the fixture to {reference}");
    let paused = lucene_reindex_lanes::pause_lanes(port);
    eprintln!("  lanes paused at {paused:?}");
}

/// Waits for the async lane, asserts it has written every Lucene definition
/// among `roots`, and names what was built.
fn settle<S: AsRef<str>>(port: u16, name: &'static str, roots: &[S], nodes: usize) -> Fixture {
    wait_for_the_async_lane(port);
    let fixture = Fixture::new(name, roots, nodes);
    for root in &fixture.roots {
        if read(port, root, "type") == Some(vec!["lucene".to_owned()]) {
            let status = read(port, root, ":status/lastUpdated");
            assert!(status.is_some(), "the {LANE} lane has not indexed {root}");
        }
    }
    fixture
}

/// The nodes Oak holds at or under `root`, through the query probe.
pub(crate) fn oak_node_count(port: u16, root: &str) -> usize {
    let statement =
        format!("SELECT [jcr:path] FROM [nt:base] AS s WHERE ISDESCENDANTNODE(s, '{root}')");
    let answer = oak_query(port, &ProbeQuery::sql2(&statement).paths()).expect_success(&statement);
    answer.paths.len() + usize::from(exists(port, root))
}

// --- Definitions ---

/// Property indexes from lines `<name> <property>[; <extra properties>]`;
/// their paths.
fn property_indexes(batch: &mut Batch, spec: &str) -> Vec<String> {
    let mut roots = Vec::new();
    for line in nonblank(spec) {
        let (head, extra) = line.split_once(';').unwrap_or((line, ""));
        let (name, property) = head.split_once(' ').expect("a name and a property");
        let root = format!("/oak:index/{name}");
        batch.add(&format!(
            "{root} @oak:QueryIndexDefinition; type=property; propertyNames=Name[]:{property};{extra}"
        ));
        roots.push(root);
    }
    roots
}

/// Lucene definitions from lines: `index <name>[; <attributes>]` starts one
/// (`compatVersion = 2`), and `<node type>: <property line>` adds a property
/// definition to that rule, `name` defaulting to the line's key. Returns
/// their paths.
fn lucene_indexes(batch: &mut Batch, spec: &str) -> Vec<String> {
    let mut roots: Vec<String> = Vec::new();
    let mut rules: Vec<String> = Vec::new();
    for line in nonblank(spec) {
        if let Some(rest) = line.strip_prefix("index ") {
            let (name, attributes) = rest.split_once(';').unwrap_or((rest, ""));
            let root = format!("/oak:index/{name}");
            batch
                .add(&format!(
                    "{root} @oak:QueryIndexDefinition; type=lucene; compatVersion=Long:2;{attributes}"
                ))
                .add(&format!("{root}/indexRules"));
            roots.push(root);
            continue;
        }
        let root = roots.last().expect("an `index` line comes first");
        let (node_type, property) = line.split_once(": ").expect("a rule line");
        let rule = format!("{root}/indexRules/{node_type}");
        if !rules.contains(&rule) {
            batch.add(&rule).add(&format!("{rule}/properties"));
            rules.push(rule.clone());
        }
        let key = property.split(';').next().expect("a key").trim();
        let name = if property.contains("name=") {
            String::new()
        } else {
            format!("; name={key}")
        };
        batch.add(&format!("{rule}/properties/{property}{name}"));
    }
    roots
}

/// One Lucene definition ([`lucene_indexes`]); its path.
fn lucene_index(batch: &mut Batch, spec: &str) -> String {
    lucene_indexes(batch, spec).pop().expect("one definition")
}

// --- QL §14 S1 ---

/// QL §14 S1: `/content/t` with `a`–`e` and `a/jcr:content`, `/content/t2/a`
/// and the `sling:Folder` `/content/f`.
pub(crate) fn ql_s1(port: u16) -> Fixture {
    let mut batch = Batch::default();
    batch.block(
        "",
        "/content/t // /content/t/a; p=a; n=Long:1; d=Date:2020-01-01T00:00:00.000Z
         /content/t/b; p=b; n=Long:2; tags=String[]:x|y
         /content/t/c; p=c; n=Long:10; title=Hello World // /content/t/d; p=String[]:a|c
         /content/t/e // /content/t/a/jcr:content; title=inner
         /content/t2 // /content/t2/a; p=a // /content/f @sling:Folder",
    );
    let nodes = stage(port, "/content/t", &batch);
    let roots = ["/content/t", "/content/t2", "/content/f"];
    settle(port, "QL S1", &roots, nodes)
}

// --- QE §14 F1–F6 ---

const QE: &str = "/content/qe";

/// QE F1: `/content/qe/t` with `b` (a `sling:Folder`), `a`, `c` created in
/// that order, and `a/a1`, `a/a2`.
pub(crate) fn qe_f1(port: u16) -> Fixture {
    ensure(port, QE);
    let mut batch = Batch::default();
    batch.block("/content/qe/t", ".\nb @sling:Folder\na\nc\na/a1\na/a2");
    let nodes = stage(port, "/content/qe/t", &batch);
    settle(port, "QE F1", &["/content/qe/t"], nodes)
}

/// QE F2: `/content/qe/p/n00…n29` with `kind` (`x` even, `y` odd), `num`
/// LONG = index (`n05` STRING `'5'`, `n07` without, `n09` `[1, 2]`, `n10`
/// `[1]`) and a mixed-case `title`.
pub(crate) fn qe_f2(port: u16) -> Fixture {
    const TITLES: [&str; 5] = ["b", "B", "a", "\u{e9}", "z"];
    ensure(port, QE);
    let mut batch = Batch::default();
    batch.add("/content/qe/p");
    for index in 0..30 {
        let kind = if index % 2 == 0 { "x" } else { "y" };
        let num = match index {
            5 => "; num=String:5".to_owned(),
            7 => String::new(),
            9 | 10 => format!("; num=Long[]:1{}", if index == 9 { "|2" } else { "" }),
            _ => format!("; num=Long:{index}"),
        };
        let title = TITLES[index % 5];
        batch.add(&format!(
            "/content/qe/p/n{index:02}; kind={kind}{num}; title={title}"
        ));
    }
    let nodes = stage(port, "/content/qe/p", &batch);
    settle(port, "QE F2", &["/content/qe/p"], nodes)
}

/// QE F3, over F2: `qeId = 'id-NN'` on `n00…n29`, and the property index
/// `qeKind` and the unique `qeId`, both reindexed.
pub(crate) fn qe_f3(port: u16) -> Fixture {
    assert!(exists(port, "/content/qe/p/n29"), "QE F3 is built over F2");
    let mut batch = Batch::default();
    for index in 0..30 {
        batch.add(&format!("~/content/qe/p/n{index:02}; qeId=id-{index:02}"));
    }
    let spec = "qeKind kind; reindex\nqeId qeId; unique; reindex";
    let roots = property_indexes(&mut batch, spec);
    let nodes = stage(port, "/oak:index/qeKind", &batch);
    settle(port, "QE F3", &roots, nodes)
}

/// QE F4: `/content/qe/r/target` (`mix:referenceable`), `r1` and `r2` with
/// a `REFERENCE` `ref` to it, `r3` with a `WEAKREFERENCE` `weak`.
pub(crate) fn qe_f4(port: u16) -> Fixture {
    ensure(port, QE);
    let mut target = Batch::default();
    target.block("/content/qe/r", ".\ntarget +mix:referenceable");
    let mut nodes = stage(port, "/content/qe/r/target", &target);
    let id = uuid(port, "/content/qe/r/target");
    let mut referrers = Batch::default();
    referrers.block(
        "/content/qe/r",
        &format!("r1; ref=Reference:{id}\nr2; ref=Reference:{id}\nr3; weak=WeakReference:{id}"),
    );
    nodes += stage(port, "/content/qe/r/r1", &referrers);
    settle(port, "QE F4", &["/content/qe/r"], nodes)
}

/// QE F5: `/content/qe/l/d1…d6` and `qeLucene` as stated; `text` also
/// `nodeScopeIndex` (#28) and `useInSpellcheck` (#33).
pub(crate) fn qe_f5(port: u16) -> Fixture {
    ensure(port, QE);
    let mut batch = Batch::default();
    batch.block(
        "/content/qe/l",
        ". // d1; text=alpha; num=Long:3; kind=x // d2; text=alpha beta; num=Long:1; kind=y
         d3; text=beta; kind=x // d4; text=alpha alpha; num=Long:2; kind=y
         d5; text=alpha; num=Long:1; kind=x // d6; text=alpha beta; num=Long:5; kind=y",
    );
    let definition = lucene_index(
        &mut batch,
        "index qeLucene; async=async; evaluatePathRestrictions
         nt:unstructured: text; analyzed; nodeScopeIndex; useInSpellcheck
         nt:unstructured: num; propertyIndex; ordered; type=Long
         nt:unstructured: kind; propertyIndex",
    );
    let nodes = stage(port, "/content/qe/l", &batch);
    let roots = ["/content/qe/l", definition.as_str()];
    settle(port, "QE F5", &roots, nodes)
}

/// `parent` (created first) and `count` children `<prefix>0000…`, saved
/// every 5 000 nodes; for F6 and the read-limit stores.
pub(crate) fn build_wide(port: u16, parent: &str, prefix: &str, count: usize) -> usize {
    let mut nodes = 0;
    let mut batch = Batch::default();
    batch.add(parent);
    let mut sentinel = parent.to_owned();
    for index in 0..count {
        sentinel = format!("{parent}/{prefix}{index:04}");
        batch.add(&sentinel);
        if batch.nodes == 5000 {
            nodes += stage(port, &sentinel, &batch);
            batch = Batch::default();
        }
    }
    if batch.nodes > 0 {
        nodes += stage(port, &sentinel, &batch);
    }
    nodes
}

/// QE F6: 1 200 children under `/content/qe/big`, so the counter samples
/// them.
pub(crate) fn qe_f6(port: u16) -> Fixture {
    ensure(port, QE);
    let nodes = build_wide(port, "/content/qe/big", "c", 1200);
    settle(port, "QE F6", &["/content/qe/big"], nodes)
}

// --- QI §8.1 property, node-type and reference indexes ---

/// QI §8.1's definitions, in creation order: name, property, extra.
///
/// Unnamed in QI: `bar`/`barx` (#7), `dfoo` (#8), `uid` (#9), `vp`/`vip`
/// (#10), `deep` (#11), `ec` (#12), `tg` (#14); #13 and #15 are over `foo`.
const QI81_DEFINITIONS: &str = "
    foo foo
    bar bar; includedPaths=String[]:/content/inc
    barEx barx; includedPaths=String[]:/content/inc; excludedPaths=String[]:/content/inc/ex
    decl dfoo; declaringNodeTypes=Name[]:nt:unstructured
    uid uid; unique
    vp vp; valuePattern=a.*
    vip vip; valueIncludedPrefixes=String[]:ab
    deep deep
    ec ec; entryCount=Long:1000000; keyCount=Long:100
    a foo
    b foo
    tagged tg; tags=String[]:t
    tagPolicy tg; tags=String[]:t2; selectionPolicy=tag
    gone tg; useIfExists=/content/missing
    off foo; type=disabled
    ord foo; type=ordered";

/// QI §8.1's content roots.
const QI81_ROOTS: [&str; 4] = [
    "/content/t1",
    "/content/inc",
    "/content/other",
    "/content/r",
];

/// `/content/t1`: 30 `foo = 'x'` at depths 3–5 (one of them
/// `page/jcr:content`, for #8's relative condition), 5 `foo = 'y'`, a
/// multi-valued and an empty `foo`, each other case's nodes, and #11's 150
/// hits on one key at depths 4–6.
fn qi81_t1(batch: &mut Batch) {
    const PARENTS: [&str; 3] = ["a", "b/m", "c/m/n"];
    batch.block(
        "/content/t1",
        ".\na\nb\nc\nb/m\nc/m\nc/m/n\ndeep\ndeep/m\ndeep/m/n",
    );
    for index in 0..34 {
        let (parent, key) = (PARENTS[index % 3], if index < 29 { "x" } else { "y" });
        batch.add(&format!("/content/t1/{parent}/{key}{index:02}; foo={key}"));
    }
    for index in 0..150 {
        let parent = ["deep", "deep/m", "deep/m/n"][index % 3];
        batch.add(&format!("/content/t1/{parent}/k{index:03}; deep=k"));
    }
    batch.block(
        "/content/t1",
        "multi; foo=String[]:x|y // empty; foo= // page // page/jcr:content; foo=x; dfoo=x
         a/d1; dfoo=x // u // u/ua; uid=a // u/ub; uid=b // u/uc; uid=c // u/ue; uid=
         v // v/v1; vp=abc; vip=abc // v/v2; vp=zzz; vip=azz // ec1; ec=x // tg1; tg=x
         folders // folders/f1 @sling:Folder // folders/f2 @sling:OrderedFolder
         folders/f3 @nt:folder",
    );
}

/// QI §8.1's store: the definitions, `/content/t1` (with 3 000 nodes under
/// `/content/t1/a/bulk` for the counter, #6), `/content/inc` and
/// `/content/other` (#7), and #17's references under `/content/r`.
pub(crate) fn qi_property_indexes(port: u16) -> Fixture {
    let mut batch = Batch::default();
    let definitions = property_indexes(&mut batch, QI81_DEFINITIONS);
    qi81_t1(&mut batch);
    batch.block(
        "",
        "/content/inc // /content/inc/n1; bar=v; barx=v // /content/inc/ex
         /content/inc/ex/n2; bar=v; barx=v // /content/other; bar=v; barx=v
         /content/r // /content/r/target +mix:referenceable",
    );
    let mut nodes = stage(port, "/content/t1", &batch);
    nodes += build_wide(port, "/content/t1/a/bulk", "b", 3000);
    let id = uuid(port, "/content/r/target");
    let mut referrers = Batch::default();
    referrers.block(
        "/content/r",
        &format!(
            "a; ref1=Reference:{id}; ref2=Reference:{id}\n\
             b; ref1=Reference:{id}\n\
             w; weak=WeakReference:{id}"
        ),
    );
    nodes += stage(port, "/content/r/a", &referrers);
    let mut roots = definitions;
    roots.extend(QI81_ROOTS.map(String::from));
    settle(port, "QI 8.1", &roots, nodes)
}

// --- QI §8.2 Lucene planning ---

/// One of QI §8.2's 200 nodes: every tenth nested two levels; `status`
/// (with a literal `%`, #9), `count`, `price` (`0.0`, `-1.5`, `2.5`, #10),
/// `title`, `marker`, each missing on some.
fn qtest_node(index: usize) -> String {
    const STATUS: [&str; 5] = ["a", "b", "ab", "a%b", "c"];
    const PRICE: [&str; 4] = ["0.0", "-1.5", "2.5", "1.0"];
    const TITLE: [&str; 4] = ["alpha beta", "beta gamma", "alpha", "gamma delta alpha"];
    let path = if index % 10 == 9 {
        format!("/content/q/g{}/h/n{index}", (index / 10) % 4)
    } else {
        format!("/content/q/n{index}")
    };
    let properties = [
        Some(format!("title={}", TITLE[index % 4])),
        (!index.is_multiple_of(13)).then(|| format!("status={}", STATUS[index % 5])),
        (!index.is_multiple_of(11)).then(|| format!("count=Long:{}", (index * 7) % 23)),
        (index % 3 != 2).then(|| format!("price=Double:{}", PRICE[index % 4])),
        index.is_multiple_of(2).then(|| "marker=m".to_owned()),
    ];
    let properties: Vec<String> = properties.into_iter().flatten().collect();
    format!("{path}; {}", properties.join("; "))
}

/// QI §8.2's store: `qtest` and 200 nodes under `/content/q`; and, for
/// #14's more than 400 equal-scoring hits, 450 alike under `/content/qmany`.
pub(crate) fn qi_lucene_planning(port: u16) -> Fixture {
    let mut batch = Batch::default();
    let definition = lucene_index(
        &mut batch,
        "index qtest; async=async; evaluatePathRestrictions
         nt:unstructured: status; propertyIndex; ordered
         nt:unstructured: count; propertyIndex; ordered; type=Long
         nt:unstructured: price; propertyIndex; type=Double
         nt:unstructured: title; analyzed; nodeScopeIndex
         nt:unstructured: marker; propertyIndex; nullCheckEnabled",
    );
    batch.add("/content/q");
    for group in 0..4 {
        batch.block(&format!("/content/q/g{group}"), ".\nh");
    }
    for index in 0..200 {
        batch.add(&qtest_node(index));
    }
    batch.add("/content/qmany");
    for index in 0..450 {
        batch.add(&format!("/content/qmany/m{index:03}; title=shared words"));
    }
    let nodes = stage(port, "/content/q", &batch);
    let roots = ["/content/q", "/content/qmany", definition.as_str()];
    settle(port, "QI 8.2", &roots, nodes)
}

/// One QI §8.2 variant: the probe lines `before`, a definition, and
/// content under `root`, built and indexed.
fn lucene_variant(port: u16, name: &'static str, before: &[String], spec: [&str; 3]) -> Fixture {
    let [definition, root, content] = spec;
    let mut batch = Batch::default();
    batch.lines.extend_from_slice(before);
    let definition = lucene_index(&mut batch, definition);
    batch.block(root, content);
    let nodes = stage(port, root, &batch);
    settle(port, name, &[root, definition.as_str()], nodes)
}

/// QI §8.2 #5: `my:type` and its subtype `my:sub`, a rule for `my:type`
/// with `jcr:primaryType {propertyIndex}` (`qtype`), nodes of both types.
pub(crate) fn qi_lucene_node_type(port: u16) -> Fixture {
    let types = "<my = 'https://froe.invalid/ns/my'>\n\
                 [my:type] > nt:unstructured\n[my:sub] > my:type\n";
    let register = [probe_line("register-cnd", &[types, "1"])];
    lucene_variant(
        port,
        "QI 8.2 #5",
        &register,
        [
            "index qtype; async=async\nmy:type: primaryType; name=jcr:primaryType; propertyIndex",
            "/content/qtypes",
            ".\nt1 @my:type\nt2 @my:sub\nt3 @my:type",
        ],
    )
}

/// QI §8.2 #15: `qrel`, a rule on `nt:base` with `status`, over parents and
/// their `jcr:content` children.
pub(crate) fn qi_lucene_relative(port: u16) -> Fixture {
    lucene_variant(
        port,
        "QI 8.2 #15",
        &[],
        [
            "index qrel; async=async; includedPaths=String[]:/content/qrel
         nt:base: status; propertyIndex",
            "/content/qrel",
            ".\np1; status=a\np1/jcr:content; status=a\np2\np2/jcr:content; status=a\n\
         p3\np3/jcr:content; status=b",
        ],
    )
}

/// QI §8.2 #16: `qsync` (`async = [async, sync]`, `status {propertyIndex,
/// sync}`); the phase restarts before comparing.
pub(crate) fn qi_lucene_sync(port: u16) -> Fixture {
    lucene_variant(
        port,
        "QI 8.2 #16",
        &[],
        [
            "index qsync; async=String[]:async|sync; includedPaths=String[]:/content/qsync
         nt:unstructured: status; propertyIndex; sync",
            "/content/qsync",
            ".\ns0; status=a\ns1; status=b\ns2; status=a",
        ],
    )
}

// --- QI §8.3 full-text parsing ---

/// A QI §8.3 document: `text` and an optional `title`.
pub(crate) type FulltextDocument<'a> = (&'a str, Option<&'a str>);

/// Default `n1…n8`, reaching cases 1–9 and 13.
pub(crate) const FULLTEXT_DOCUMENTS: [FulltextDocument<'static>; 8] = [
    ("hello world", Some("Foo bar")),
    ("world hello", None),
    ("a", None),
    ("a b", None),
    ("b c", None),
    ("a and b", None),
    ("foo-bar a:b x/y x=y", Some("fao")),
    ("foo foo bar x<5 c", Some("Foo")),
];

/// Whether `/content/ft` holds exactly `documents`.
fn holds_documents(port: u16, documents: &[FulltextDocument<'_>]) -> bool {
    let items: Vec<(String, String)> = (1..=documents.len() + 1)
        .flat_map(|index| {
            ["jcr:primaryType", "text", "title"]
                .map(|property| (format!("/content/ft/n{index}"), property.to_owned()))
        })
        .collect();
    let answers = oak_read(port, &items);
    let value = |index: usize| answers[index].as_ref().map(|values| values.join("|"));
    answers[3 * documents.len()].is_none()
        && documents.iter().enumerate().all(|(index, (text, title))| {
            value(3 * index + 1).as_deref() == Some(*text)
                && value(3 * index + 2).as_deref() == *title
        })
}

/// QI §8.3's store: `ftTest` (`includedPaths = [/content/ft]`, `text` and
/// `title^2.0` analyzed and node-scoped) and `documents` as
/// `/content/ft/n1…`, replacing other documents in one save.
pub(crate) fn qi_fulltext(port: u16, documents: &[FulltextDocument<'_>]) -> Fixture {
    const DEFINITION_NODES: usize = 6;
    let mut batch = Batch::default();
    if !exists(port, "/oak:index/ftTest") {
        lucene_index(
            &mut batch,
            "index ftTest; async=String[]:async; includedPaths=String[]:/content/ft
             nt:unstructured: text; analyzed; nodeScopeIndex
             nt:unstructured: title; analyzed; nodeScopeIndex; boost=Double:2.0",
        );
    }
    if exists(port, "/content/ft") {
        batch.remove("/content/ft");
    }
    let start = batch.nodes;
    batch.add("/content/ft");
    for (index, (text, title)) in documents.iter().enumerate() {
        let title = title.map_or_else(String::new, |title| format!("; title={title}"));
        batch.add(&format!("/content/ft/n{}; text={text}{title}", index + 1));
    }
    let content_nodes = batch.nodes - start;
    if holds_documents(port, documents) {
        eprintln!("  /content/ft already holds these documents");
    } else {
        batch.apply(port);
    }
    let roots = ["/content/ft", "/oak:index/ftTest"];
    settle(port, "QI 8.3", &roots, DEFINITION_NODES + content_nodes)
}

// --- QI §8.4 Lucene search semantics ---

/// QI §8.4's documents: `apple`s (#1, #2, #7), `pear`/`plum` (#4, #5), a
/// phrase pair (#6), prefixes (#8), `dp` (#9), sort nodes (#10, #11),
/// `cherry`s for the first segment (#3), and 120 `banana`s (#12).
const SCORING_CONTENT: &str = ". // s1; text=apple // s2; text=apple pie
    s3; text=apple orchard in the valley // o1; text=pear plum; kind=k // o2; text=pear; kind=k
    o3; text=plum // p1; text=red green // p2; text=green red
    w1; text=application // w2; text=apply // c1; text=cherry // c2; text=cherry
    deep; text=orchard // deep/s4; text=apple
    z1; dp=Double:-1.0 // z2; dp=Double:0.0 // z3; dp=Double:2.5
    h1; text=sorted; title=b; n=Long:-3; d=Double:-0.0
    h2; text=sorted; title=A; n=Long:0; d=Double:2.5
    h3; text=sorted; title=\u{1f600}x; n=Long:7; d=Double:-1.5
    h4; text=sorted; title=\u{fffd} // h5; text=sorted; n=Long:-1; d=Double:0.0
    many";

/// The first stage's batch.
fn scoring_base() -> Batch {
    let mut batch = Batch::default();
    lucene_index(
        &mut batch,
        "index scoring; async=async; evaluatePathRestrictions; includedPaths=String[]:/content/sc
         nt:unstructured: text; analyzed; nodeScopeIndex
         nt:unstructured: title; propertyIndex; ordered
         nt:unstructured: n; propertyIndex; ordered; type=Long
         nt:unstructured: d; propertyIndex; ordered; type=Double
         nt:unstructured: dp; propertyIndex; type=Double
         nt:unstructured: kind; propertyIndex",
    );
    batch.block("/content/sc", SCORING_CONTENT);
    for index in 0..120 {
        batch.add(&format!("/content/sc/many/m{index:03}; text=banana"));
    }
    batch
}

const SCORING_ROOTS: [&str; 2] = ["/content/sc", "/oak:index/scoring"];

/// QI §8.4's store, first cycle: `scoring` (`includedPaths =
/// [/content/sc]`) and its documents.
pub(crate) fn qi_scoring(port: u16) -> Fixture {
    let nodes = stage(port, "/content/sc", &scoring_base());
    settle(port, "QI 8.4", &SCORING_ROOTS, nodes)
}

/// QI §8.4 #3, after [`qi_scoring`]: `c3`, `c4` scoring as `c1`, `c2`, in a
/// second cycle and so a second segment.
pub(crate) fn qi_scoring_second_segment(port: u16) -> Fixture {
    assert!(
        exists(port, "/content/sc"),
        "QI 8.4 #3 follows the first cycle"
    );
    let mut batch = Batch::default();
    batch.block("/content/sc", "c3; text=cherry\nc4; text=cherry");
    let nodes = scoring_base().nodes + stage(port, "/content/sc/c3", &batch);
    settle(port, "QI 8.4 #3", &SCORING_ROOTS, nodes)
}

/// QI §8.4 #2, after [`qi_scoring_second_segment`]: `s2` deleted without a
/// reindex, so its segment keeps the deleted document.
pub(crate) fn qi_scoring_delete(port: u16) -> Fixture {
    assert!(exists(port, "/content/sc/c3"), "QI 8.4 #2 follows #3");
    if exists(port, "/content/sc/s2") {
        Batch::default().remove("/content/sc/s2").apply(port);
    }
    settle(
        port,
        "QI 8.4 #2",
        &SCORING_ROOTS,
        scoring_base().nodes + 2 - 1,
    )
}

// --- QI §8.5 auxiliary features ---

/// QI §8.5's subtrees of `/content/aux`, one per definition.
const AUX_SUBTREES: [&str; 10] = [
    "e1", "excerpt", "spell", "suggest", "facets", "stat", "similar", "vectors", "hybrid", "escape",
];

/// QI §8.5's definitions: E1 `auxPlain` (`jcr:content` aggregate), E2–E5
/// `auxExcerpt` (`functionName = lucene`: N1/X1), S1 `auxSpell`, S2 `auxSuggest`,
/// F1–F3, F5 `auxFacets`, F4 `auxStat`, M1–M2 `auxSimilar`/`auxVectors`, H1
/// `auxHybrid`, E2–E4 `auxEscape` (names no other rule or case uses). `auxSpell`
/// is `nodeScopeIndex`: Oak re-checks a suggestion on `:fulltext` (QI §6.4).
const AUX_DEFINITIONS: &str = "
    index auxPlain; async=async; includedPaths=String[]:/content/aux/e1
    nt:file: title; name=jcr:title; propertyIndex; analyzed; nodeScopeIndex
    index auxExcerpt; async=async; includedPaths=String[]:/content/aux/excerpt; functionName=lucene
    nt:unstructured: title; name=jcr:title; analyzed; useInExcerpt
    index auxSpell; async=async; includedPaths=String[]:/content/aux/spell
    nt:unstructured: title; name=jcr:title; analyzed; useInSpellcheck; nodeScopeIndex
    index auxSuggest; async=async; includedPaths=String[]:/content/aux/suggest
    nt:unstructured: title; name=jcr:title; analyzed; useInSuggest
    index auxFacets; async=async; includedPaths=String[]:/content/aux/facets
    nt:unstructured: tags; propertyIndex; facets
    nt:unstructured: a; propertyIndex; type=Long
    nt:unstructured: b; propertyIndex; type=Long
    index auxStat; async=async; includedPaths=String[]:/content/aux/stat
    nt:unstructured: tags; propertyIndex; facets
    index auxSimilar; async=async; includedPaths=String[]:/content/aux/similar
    nt:unstructured: text; analyzed; useInExcerpt; nodeScopeIndex
    index auxVectors; async=async; includedPaths=String[]:/content/aux/vectors
    nt:unstructured: fv; useInSimilarity; similarityRerank; nodeScopeIndex
    index auxHybrid; async=String[]:async|nrt; includedPaths=String[]:/content/aux/hybrid
    nt:unstructured: title; name=jcr:title; propertyIndex
    index auxEscape; async=async; includedPaths=String[]:/content/aux/escape
    oak:Unstructured: note; analyzed; useInExcerpt";

/// The definitions' extra nodes.
const AUX_DEFINITION_EXTRAS: &str = "/oak:index/auxPlain/aggregates
    /oak:index/auxPlain/aggregates/nt:file // /oak:index/auxSuggest/suggestion; suggestUpdateFrequencyMinutes=Long:0
    /oak:index/auxPlain/aggregates/nt:file/include0; path=jcr:content
    /oak:index/auxStat/facets; secure=statistical; sampleSize=Long:5";

/// QI §8.5's content: per line a subtree, a property and `|`-separated
/// values, one node each.
const AUX_CONTENT: &str = "
    excerpt jcr:title the quick/brown fox|a fox and a hound|no animal here
    spell jcr:title apple|apply|apricot pie
    suggest jcr:title quick brown fox|quiet bronze|brown quail
    similar text red apples and green pears|green pears and yellow bananas|red apples, red cherries|blue whales in deep water
    vectors fv 0.11,0.21,0.31,0.41,0.51,0.61|0.12,0.22,0.32,0.42,0.52,0.62|0.13,0.21,0.31,0.41,0.51,0.61|0.91,0.81,0.71,0.61,0.51,0.41|0.11,0.21,0.31,0.41,0.51,0.69
    hybrid jcr:title fox|hound";

/// QI §8.5's content: E1's text `nt:file` (over 300 characters),
/// [`AUX_CONTENT`], E2's `note` with `/&<>"'`, 30 faceted nodes in and out
/// of a path with twelve tied labels, one with `"` and a control character
/// (F1–F3), `a`/`b` (F5), and 50 hits for the statistical mode (F4).
fn aux_generated(batch: &mut Batch) {
    let text = "the quick brown fox jumps over the lazy dog.".repeat(8);
    batch.block(
        "/content/aux",
        "e1\ne1/file @nt:file +mix:title; jcr:title=Fox notes",
    );
    batch.add(&format!(
        "/content/aux/e1/file/jcr:content @nt:resource; jcr:data=Binary:{text}; \
         jcr:mimeType=text/plain"
    ));
    for line in nonblank(AUX_CONTENT) {
        let mut fields = line.splitn(3, ' ');
        let mut field = || fields.next().expect("a subtree, a property and values");
        let (subtree, property, values) = (field(), field(), field());
        batch.add(&format!("/content/aux/{subtree}"));
        for (index, value) in (1..).zip(values.split('|')) {
            batch.add(&format!(
                "/content/aux/{subtree}/n{index}; {property}={value}"
            ));
        }
    }
    let block = r#"escape // escape/n1 @oak:Unstructured; note=a/b & the <quick> "fox" isn't c/d
        facets // facets/in // facets/out // stat"#;
    batch.block("/content/aux", block);
    for index in 0..30 {
        let side = if index < 20 { "in" } else { "out" };
        let extra = if index == 0 { "|q\"uote\u{1}" } else { "" };
        let tags = format!("t{:02}|t{:02}{extra}", index % 12, (index + 5) % 12);
        let (a, b) = (index % 3, index % 4);
        let path = format!("/content/aux/facets/{side}/f{index:02}");
        batch.add(&format!(
            "{path}; tags=String[]:{tags}; a=Long:{a}; b=Long:{b}"
        ));
    }
    for index in 0..50 {
        let tag = index % 4;
        batch.add(&format!(
            "/content/aux/stat/s{index:02}; tags=String[]:s{tag}"
        ));
    }
}

/// QI §8.5's store: one definition per feature over its own subtree of
/// `/content/aux`, though `includedPaths` does not confine planning (the phase
/// names the index there). Indexing a multi-valued facet, Oak adds `facets`,
/// `facets/tags {multivalued}` to `auxFacets` and `facets/tags` to `auxStat`
/// (`NodeStateFacetsConfig`): three nodes the fixture holds and no batch adds.
pub(crate) fn qi_auxiliary(port: u16) -> Fixture {
    ensure(port, "/content/aux");
    let mut batch = Batch::default();
    let mut roots = lucene_indexes(&mut batch, AUX_DEFINITIONS);
    batch.block("", AUX_DEFINITION_EXTRAS);
    aux_generated(&mut batch);
    let nodes = stage(port, "/content/aux/e1", &batch) + 3;
    roots.extend(AUX_SUBTREES.map(|subtree| format!("/content/aux/{subtree}")));
    settle(port, "QI 8.5", &roots, nodes)
}

// --- The build test ---

/// Oak's node count over the fixture's roots must be what it built and what
/// the specification makes it.
fn check(port: u16, fixture: &Fixture, expected: usize) {
    let counted = fixture
        .roots
        .iter()
        .map(|r| oak_node_count(port, r))
        .sum::<usize>();
    eprintln!(
        "  {}: Oak holds {counted} nodes, the builder {}, expected {expected}",
        fixture.name, fixture.nodes
    );
    assert_eq!(fixture.nodes, expected, "{fixture:?}");
    assert_eq!(counted, expected, "{fixture:?}");
}

/// Every fixture builds in the pinned image and holds its nodes; a second
/// run of a builder builds nothing more.
#[test]
#[ignore = "requires podman and the pinned apache/sling image"]
fn query_fixtures_build() {
    const PORT: u16 = 8111;
    const CONTAINER: &str = "froe-query-fixtures";
    let volume = PodmanVolume::new(&format!("{CONTAINER}-volume"));
    bootstrap_volume(&format!("{CONTAINER}-bootstrap"), PORT, &volume.name);
    let feature = work_root().join(format!("{CONTAINER}.slingosgifeature"));
    write_feature(&feature, NO_PROPERTY_INDEX_CLEANER);
    let sling = PodmanContainer::run_detached_with_feature(CONTAINER, PORT, &volume.name, &feature);
    wait_for_sling(PORT, CONTAINER);
    install_fixture_probes(PORT);

    // Counted by hand from each specification and the choices above.
    check(PORT, &ql_s1(PORT), 10);
    check(PORT, &qe_f1(PORT), 6);
    check(PORT, &qe_f2(PORT), 31);
    check(PORT, &qe_f3(PORT), 2);
    check(PORT, &qe_f4(PORT), 5);
    check(PORT, &qe_f5(PORT), 7 + 7);
    check(PORT, &qe_f6(PORT), 1201);
    check(PORT, &qe_f2(PORT), 31);
    // t1 213 and bulk 3 001, inc 4, other 1, r 5, sixteen definitions.
    let fixture = qi_property_indexes(PORT);
    check(PORT, &fixture, 213 + 3001 + 4 + 1 + 5 + 16);
    // qtest 9; q 1 + 8 + 200; qmany 451.
    check(PORT, &qi_lucene_planning(PORT), 9 + 209 + 451);
    check(PORT, &qi_lucene_node_type(PORT), 5 + 4);
    check(PORT, &qi_lucene_relative(PORT), 5 + 7);
    check(PORT, &qi_lucene_sync(PORT), 5 + 4);
    check(PORT, &qi_fulltext(PORT, &FULLTEXT_DOCUMENTS), 6 + 9);
    let fixture = qi_fulltext(PORT, &[("a b", None), ("b a", Some("a"))]);
    check(PORT, &fixture, 6 + 3);
    // scoring 10; sc 1 + 22 + 121.
    check(PORT, &qi_scoring(PORT), 10 + 144);
    check(PORT, &qi_scoring_second_segment(PORT), 10 + 146);
    check(PORT, &qi_scoring_delete(PORT), 10 + 145);
    // Definitions 57 (ten of 5, auxPlain's aggregate 3, suggestion, facets,
    // auxFacets' two more), Oak's facet nodes 3, content 3+12+33+51+14+2.
    check(PORT, &qi_auxiliary(PORT), 57 + 3 + 115);

    drop(sling);
    drop(volume);
    let _ = std::fs::remove_file(&feature);
}
