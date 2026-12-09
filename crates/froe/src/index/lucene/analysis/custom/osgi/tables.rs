//! The class and resource tables recorded from the pinned image, parsed on
//! first use.
//!
//! `data/osgi/bundles.txt` lists `oak-lucene`'s resolved imports and the
//! entries its class loader can reach in the bundles they are wired to;
//! `data/jdk/osgi-classes.txt` lists the JDK classes it reaches by boot
//! delegation or through the system bundle. Both were generated from what
//! the running framework itself answered for every candidate name
//! (`tests/fixtures/lucene-custom-analysis/gen-osgi/`).

use std::collections::HashMap;
use std::sync::OnceLock;

/// The bundle tables.
const BUNDLES: &str = include_str!("../data/osgi/bundles.txt");
/// The JDK class table.
const JDK_CLASSES: &str = include_str!("../data/jdk/osgi-classes.txt");

/// What loading a class the tables know does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ClassMark {
    /// A class (`Class.toString()` says `class`).
    Class,
    /// An interface or annotation (`interface`).
    Interface,
    /// Its static initialiser fails in the image, and what a later lookup
    /// throws depends on what the JVM tried before.
    FailingInitialiser,
    /// Linking it fails for want of this class (internal name).
    Linkage(&'static str),
}

/// One entry of a jar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Member {
    /// A directory entry: an empty stream.
    Directory,
    /// A class file.
    Class(ClassMark),
    /// Any other file, whose bytes the port carries.
    File,
}

/// Who provides an imported package.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Provider {
    /// The system bundle: the framework's class loader.
    System,
    /// A bundle, by id.
    Bundle(u32),
}

/// The class loader a JDK module is defined to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Loader {
    /// The bootstrap loader.
    Boot,
    /// The platform loader.
    Platform,
    /// The application loader.
    App,
}

/// A bundle: its symbolic name and the entries the tables carry.
pub(crate) struct Bundle {
    /// `Bundle-SymbolicName`.
    pub(crate) symbolic_name: &'static str,
    /// Entry name (directories with their trailing `/`) to entry.
    pub(crate) entries: HashMap<String, Member>,
}

/// Everything parsed.
pub(crate) struct Tables {
    /// `oak-lucene`'s wired imports, by package.
    pub(crate) wires: HashMap<&'static str, Provider>,
    /// The bundles, by id.
    pub(crate) bundles: HashMap<u32, Bundle>,
    /// The framework class loader's own jars (Felix, the launcher), in the
    /// system bundle's packages.
    pub(crate) launcher: HashMap<String, Member>,
    /// The application class path's jars, in the system bundle's packages.
    pub(crate) class_path: HashMap<String, Member>,
    /// JDK packages (dotted) to their loader and whether they are open.
    pub(crate) jdk_packages: HashMap<String, (Loader, bool)>,
    /// JDK classes by internal name.
    pub(crate) jdk_classes: HashMap<String, ClassMark>,
}

/// The parsed tables.
pub(crate) fn tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| {
        let mut tables = Tables {
            wires: HashMap::new(),
            bundles: HashMap::new(),
            launcher: HashMap::new(),
            class_path: HashMap::new(),
            jdk_packages: HashMap::new(),
            jdk_classes: HashMap::new(),
        };
        parse_bundles(&mut tables);
        parse_jdk(&mut tables);
        tables
    })
}

/// A class mark after the entry name: nothing, `i`, `u` or `e:<missing>`.
fn class_mark(mark: Option<&'static str>) -> ClassMark {
    match mark {
        None => ClassMark::Class,
        Some("i") => ClassMark::Interface,
        Some("u") => ClassMark::FailingInitialiser,
        Some(other) => ClassMark::Linkage(other.strip_prefix("e:").unwrap_or(other)),
    }
}

/// Where the entries of the current `source` go.
enum Target {
    Bundle(u32),
    Launcher,
    ClassPath,
}

fn parse_bundles(tables: &mut Tables) {
    let mut target = Target::Launcher;
    let mut directory = "";
    for line in BUNDLES.lines().filter(|line| !line.starts_with('#')) {
        if let Some(rest) = line.strip_prefix("wire ") {
            let (package, provider) = rest.split_once(' ').unwrap_or((rest, "0"));
            let provider = match provider.parse::<u32>().unwrap_or(0) {
                0 => Provider::System,
                id => Provider::Bundle(id),
            };
            tables.wires.insert(package, provider);
        } else if let Some(rest) = line.strip_prefix("source ") {
            target = match rest {
                "launcher" => Target::Launcher,
                "classpath" => Target::ClassPath,
                _ => {
                    let (id, symbolic_name) = rest.split_once(' ').unwrap_or((rest, ""));
                    let id = id.parse::<u32>().unwrap_or(0);
                    tables.bundles.insert(
                        id,
                        Bundle {
                            symbolic_name,
                            entries: HashMap::new(),
                        },
                    );
                    Target::Bundle(id)
                }
            };
        } else if let Some(rest) = line.strip_prefix("@ ") {
            directory = rest;
        } else {
            let (simple, mark) = match line.split_once(' ') {
                Some((simple, mark)) => (simple, Some(mark)),
                None => (line, None),
            };
            let member = if simple.ends_with('/') {
                Member::Directory
            } else if mark == Some("=") {
                Member::File
            } else {
                Member::Class(class_mark(mark))
            };
            let name = format!("{directory}{simple}");
            let entries = match target {
                Target::Bundle(id) => match tables.bundles.get_mut(&id) {
                    Some(bundle) => &mut bundle.entries,
                    None => continue,
                },
                Target::Launcher => &mut tables.launcher,
                Target::ClassPath => &mut tables.class_path,
            };
            entries.insert(name, member);
        }
    }
}

fn parse_jdk(tables: &mut Tables) {
    let mut directory = "";
    for line in JDK_CLASSES.lines().filter(|line| !line.starts_with('#')) {
        if let Some(rest) = line.strip_prefix('@') {
            let (flags, path) = rest.split_once(' ').unwrap_or((rest, ""));
            let loader = match flags.as_bytes().first() {
                Some(b'b') => Loader::Boot,
                Some(b'p') => Loader::Platform,
                _ => Loader::App,
            };
            directory = path;
            let package = path.trim_end_matches('/');
            let dotted = package.replace('/', ".");
            tables
                .jdk_packages
                .insert(dotted, (loader, flags.contains('o')));
        } else {
            let (simple, mark) = match line.split_once(' ') {
                Some((simple, mark)) => (simple, Some(mark)),
                None => (line, None),
            };
            tables
                .jdk_classes
                .insert(format!("{directory}{simple}"), class_mark(mark));
        }
    }
}
