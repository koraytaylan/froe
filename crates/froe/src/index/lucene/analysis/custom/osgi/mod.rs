//! What `oak-lucene`'s bundle class loader answers in the pinned Sling
//! image: Oak's `ClasspathResourceLoader` over
//! `NodeStateAnalyzerFactory.class.getClassLoader()`, which is Felix
//! 7.0.5's `BundleClassLoader` of bundle 115.
//!
//! Felix resolves a class or resource name by its package (a class's up to
//! its last `.`, a resource's up to its last `/` after one leading `/` is
//! dropped):
//!
//! 1. A package under `org.osgi.framework.bootdelegation`
//!    (`sun.*,com.sun.*,jdk.internal.reflect,jdk.internal.reflect.*`, plus
//!    `java.*` always) goes to the parent, JDK 21's platform loader: a class
//!    of any boot-layer module, a `.class` resource (or an open package's,
//!    or a misc resource) of a boot or platform module. A `java.*` name
//!    stops there; the others fall through when not found.
//! 2. A class named `sun.reflect.Generated…` or `jdk.internal.reflect.…`
//!    not found so far is "Unable to load class".
//! 3. An imported package is the exporter's alone: the system bundle's
//!    (the launcher's child-first class loader over Felix's jar, then the
//!    application loader) or a bundle's own entries.
//! 4. Anything else is `oak-lucene`'s own jar, through `ZipFile.getEntry`,
//!    which also finds `name/`: a directory reads as an empty stream.
//!
//! A class file reads as its first four bytes (`CA FE BA BE`): every
//! reader of this port fails on the second byte, so the rest never shows.

mod class_name;
mod tables;

use std::collections::HashMap;

use super::error::JavaException;
use super::resources::classpath_resource;
use class_name::{Checked, Element};
use tables::{ClassMark, Loader, Member, Provider, tables};

/// `oak-lucene`'s bundle id in the image.
const OAK_LUCENE: u32 = 115;
/// `oak-lucene`'s `Bundle.toString()`.
const OAK_LUCENE_BUNDLE: &str = "org.apache.jackrabbit.oak-lucene [115]";
/// What a class file reads as.
const CLASS_FILE_HEAD: &[u8] = &[0xca, 0xfe, 0xba, 0xbe];
/// The non-class files of other bundles: (bundle id, entry, bytes).
const BUNDLE_FILES: &[(u32, &str, &[u8])] = &include!("../data/osgi/files.rs");
/// The JDK's one reachable non-class resource: a misc resource of
/// `java.desktop` (boot loader), outside any package.
const JDK_FILES: &[(&str, &[u8])] = &[(
    "com/sun/java/swing/plaf/gtk/resources/metacity/SwingFallbackTheme/metacity-1/metacity-theme-1.xml",
    include_bytes!(
        "../data/jdk/osgi-files/com/sun/java/swing/plaf/gtk/resources/metacity/SwingFallbackTheme/metacity-1/metacity-theme-1.xml"
    ),
)];

/// Where a class was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Home {
    /// `oak-lucene` itself.
    OakLucene,
    /// Anywhere else.
    Elsewhere,
}

/// A class `Class.forName` returned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LoadedClass {
    /// Its binary name, as asked.
    pub(crate) name: String,
    /// Whether it is an interface.
    interface: bool,
    /// Whether `oak-lucene` defines it (only its classes can extend
    /// Lucene's types).
    home: Home,
}

impl LoadedClass {
    /// `Class.toString()`.
    pub(crate) fn describe(&self) -> String {
        let kind = if self.interface { "interface" } else { "class" };
        format!("{kind} {}", self.name)
    }

    /// Whether `oak-lucene` defines the class.
    pub(crate) fn in_oak_lucene(&self) -> bool {
        self.home == Home::OakLucene
    }
}

/// Why `Class.forName` produced no class.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ClassFailure {
    /// An `Exception`, which `ClasspathResourceLoader.findClass` wraps.
    Exception(JavaException),
    /// An `Error`, which passes every `catch (Exception e)`.
    Error(JavaException),
    /// A class whose static initialiser fails in the image: what the JVM
    /// throws depends on what it was asked before.
    Unsupported(String),
}

impl From<ClassFailure> for super::error::AnalysisError {
    fn from(failure: ClassFailure) -> Self {
        match failure {
            ClassFailure::Exception(exception) | ClassFailure::Error(exception) => {
                Self::Java(exception)
            }
            ClassFailure::Unsupported(what) => Self::Unsupported(what),
        }
    }
}

/// `ClassNotFoundException` with a UTF-16 message.
fn not_found(message: &[u16]) -> ClassFailure {
    ClassFailure::Exception(JavaException::with_units(
        "java.lang.ClassNotFoundException",
        message,
    ))
}

/// `ClasspathResourceLoader.findClass(name, expected)`: `Class.forName`
/// with initialisation, then `asSubclass`, whose exceptions arrive as
/// `RuntimeException("Cannot load class: …")`; an `Error` passes.
pub(crate) fn find_class(
    name: &str,
    accepts: impl Fn(&LoadedClass) -> bool,
) -> Result<LoadedClass, ClassFailure> {
    let wrap = |cause: JavaException| {
        ClassFailure::Exception(
            JavaException::runtime(format!("Cannot load class: {name}")).caused_by(cause),
        )
    };
    match for_name(name) {
        Ok(class) if accepts(&class) => Ok(class),
        Ok(class) => Err(wrap(JavaException::new(
            "java.lang.ClassCastException",
            class.describe(),
        ))),
        Err(ClassFailure::Exception(exception)) => Err(wrap(exception)),
        Err(other) => Err(other),
    }
}

/// `Class.forName(name, true, loader)`.
pub(crate) fn for_name(name: &str) -> Result<LoadedClass, ClassFailure> {
    let units: Vec<u16> = name.encode_utf16().collect();
    match class_name::check(&units) {
        Checked::Rejected(message) => Err(not_found(&message)),
        Checked::Instance => load(name, true),
        Checked::Array(_, Element::Primitive) => Ok(LoadedClass {
            name: name.to_owned(),
            interface: false,
            home: Home::Elsewhere,
        }),
        Checked::Array(_, Element::Class(element)) => {
            load(&String::from_utf16_lossy(&element), false)?;
            Ok(LoadedClass {
                name: name.to_owned(),
                interface: false,
                home: Home::Elsewhere,
            })
        }
    }
}

/// Whether Felix boot-delegates a package.
fn boot_delegated(package: &str) -> bool {
    package.starts_with("java.")
        || package.starts_with("sun.")
        || package.starts_with("com.sun.")
        || package == "jdk.internal.reflect"
        || package.starts_with("jdk.internal.reflect.")
}

/// A JDK class by binary name, from any boot-layer module.
fn jdk_class(name: &str) -> Option<ClassMark> {
    tables().jdk_classes.get(&name.replace('.', "/")).copied()
}

/// A class in a jar's entries.
fn jar_class(entries: &HashMap<String, Member>, name: &str) -> Option<ClassMark> {
    match entries.get(&format!("{}.class", name.replace('.', "/"))) {
        Some(Member::Class(mark)) => Some(*mark),
        _ => None,
    }
}

/// Felix's `findClassOrResourceByDelegation` for a class.
fn load(name: &str, initialize: bool) -> Result<LoadedClass, ClassFailure> {
    let package = name.rfind('.').map_or("", |at| &name[..at]);
    let plain = || not_found(&name.encode_utf16().collect::<Vec<_>>());
    if boot_delegated(package) {
        if let Some(mark) = jdk_class(name) {
            return loaded(name, mark, Home::Elsewhere, initialize);
        }
        if package.starts_with("java.") {
            return Err(plain());
        }
    }
    if name.starts_with("sun.reflect.Generated") || name.starts_with("jdk.internal.reflect.") {
        return Err(ClassFailure::Exception(JavaException::new(
            "java.lang.ClassNotFoundException",
            format!("Unable to load class '{name}'"),
        )));
    }
    let tables = tables();
    let (found, home, bundle) = match tables.wires.get(package) {
        Some(Provider::System) => {
            let found = jar_class(&tables.launcher, name)
                .or_else(|| jdk_class(name))
                .or_else(|| jar_class(&tables.class_path, name));
            return match found {
                Some(mark) => loaded(name, mark, Home::Elsewhere, initialize),
                None => Err(plain()),
            };
        }
        Some(Provider::Bundle(id)) => (
            tables
                .bundles
                .get(id)
                .and_then(|bundle| jar_class(&bundle.entries, name)),
            Home::Elsewhere,
            tables
                .bundles
                .get(id)
                .map(|bundle| format!("{} [{id}]", bundle.symbolic_name)),
        ),
        None => (
            tables
                .bundles
                .get(&OAK_LUCENE)
                .and_then(|bundle| jar_class(&bundle.entries, name)),
            Home::OakLucene,
            Some(OAK_LUCENE_BUNDLE.to_owned()),
        ),
    };
    match found {
        Some(mark) => loaded(name, mark, home, initialize),
        None => Err(ClassFailure::Exception(JavaException::new(
            "java.lang.ClassNotFoundException",
            format!("{name} not found by {}", bundle.unwrap_or_default()),
        ))),
    }
}

/// A found class, initialised when asked.
fn loaded(
    name: &str,
    mark: ClassMark,
    home: Home,
    initialize: bool,
) -> Result<LoadedClass, ClassFailure> {
    let class = |interface| {
        Ok(LoadedClass {
            name: name.to_owned(),
            interface,
            home,
        })
    };
    match mark {
        ClassMark::Class => class(false),
        ClassMark::Interface => class(true),
        _ if !initialize => class(false),
        ClassMark::FailingInitialiser => Err(ClassFailure::Unsupported(format!(
            "class {name}, whose static initialiser fails in the image, so what the JVM throws depends on what it was asked before"
        ))),
        ClassMark::Linkage(missing) => {
            let cause = match load(&missing.replace('/', "."), false) {
                Err(ClassFailure::Exception(cause)) => cause,
                _ => JavaException::new("java.lang.ClassNotFoundException", missing),
            };
            Err(ClassFailure::Error(
                JavaException::new("java.lang.NoClassDefFoundError", missing).caused_by(cause),
            ))
        }
    }
}

/// `Util.getResourcePackage`.
fn resource_package(name: &str) -> String {
    let name = name.strip_prefix('/').unwrap_or(name);
    match name.rfind('/') {
        Some(at) if at > 0 => name[..at].replace('/', "."),
        _ => String::new(),
    }
}

/// A jar entry through `ZipFile.getEntry` (the name, or the name with
/// `/`), read: a directory is empty, a class file its head, a file the
/// bytes `file` carries for it.
fn jar_entry(
    entries: &HashMap<String, Member>,
    name: &str,
    file: impl Fn(&str) -> Option<&'static [u8]>,
) -> Option<&'static [u8]> {
    if name.is_empty() {
        return None;
    }
    match entries
        .get(name)
        .or_else(|| entries.get(&format!("{name}/")))?
    {
        Member::Directory => Some(&[]),
        Member::Class(_) => Some(CLASS_FILE_HEAD),
        Member::File => file(name),
    }
}

/// A bundle's entry.
fn bundle_entry(id: u32, name: &str) -> Option<&'static [u8]> {
    let bundle = tables().bundles.get(&id)?;
    jar_entry(&bundle.entries, name, |file| {
        if id == OAK_LUCENE {
            return classpath_resource(file);
        }
        BUNDLE_FILES
            .iter()
            .find(|(owner, entry, _)| *owner == id && *entry == file)
            .map(|(_, _, bytes)| *bytes)
    })
}

/// `BuiltinClassLoader.findResource` over the modules of these loaders: a
/// package's `.class` files (any file of an open package), or a misc
/// resource outside every package.
fn builtin_resource(name: &str, loaders: &[Loader]) -> Option<&'static [u8]> {
    let tables = tables();
    let package = name
        .rfind('/')
        .map_or(String::new(), |at| name[..at].replace('/', "."));
    if let Some((loader, _)) = tables.jdk_packages.get(&package) {
        let class = name.strip_suffix(".class")?;
        return (loaders.contains(loader) && tables.jdk_classes.contains_key(class))
            .then_some(CLASS_FILE_HEAD);
    }
    JDK_FILES
        .iter()
        .find(|(entry, _)| *entry == name)
        .filter(|_| loaders.contains(&Loader::Boot))
        .map(|(_, bytes)| *bytes)
}

/// `ClassLoader.getResourceAsStream(name)` on `oak-lucene`'s loader: the
/// bytes, or `None` for Java's `null`.
pub(crate) fn resource(name: &str) -> Option<&'static [u8]> {
    let package = resource_package(name);
    if boot_delegated(&package) {
        if let Some(bytes) = builtin_resource(name, &[Loader::Boot, Loader::Platform]) {
            return Some(bytes);
        }
        if package.starts_with("java.") {
            return None;
        }
    }
    let local = name.strip_prefix('/').unwrap_or(name);
    let tables = tables();
    match tables.wires.get(package.as_str()) {
        Some(Provider::System) => jar_entry(&tables.launcher, name, no_file)
            .or_else(|| builtin_resource(name, &[Loader::Boot, Loader::Platform, Loader::App]))
            .or_else(|| jar_entry(&tables.class_path, name, no_file)),
        Some(Provider::Bundle(id)) => bundle_entry(*id, local),
        None => bundle_entry(OAK_LUCENE, local),
    }
}

/// The system bundle's jars carry no file the port needs.
fn no_file(_: &str) -> Option<&'static [u8]> {
    None
}

#[cfg(test)]
mod tests;
