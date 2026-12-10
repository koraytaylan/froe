//! What JDK 21's built-in class loaders find for a resource name, over the
//! recorded class table: the platform loader (boot and platform modules)
//! that Felix boot-delegates to, and the application loader the system
//! bundle reaches.
//!
//! Spec: `docs/clean-room/spec-jdk-classloading.md` §2.2. Public
//! references: the `java.lang.ClassLoader` Javadoc (run-time built-in
//! class loaders), `java.lang.Module.getResourceAsStream` and JEP 261
//! (resources in a module's packages are encapsulated; `.class` files and
//! resources outside every package are not). Probe corpus:
//! `crates/froe/tests/fixtures/clean-room/wp14-jdk-classloading/`
//! (`resources.tsv.gz`). Written clean-room; no JDK (`HotSpot` included)
//! or prior-port source consulted.

use super::tables::{Loader, tables};
use super::{CLASS_FILE_HEAD, JDK_FILES};

/// Every module holds its descriptor, outside any package.
const MODULE_INFO: &str = "module-info.class";

/// `ClassLoader.getResourceAsStream(name)` of the built-in loaders whose
/// modules are `loaders`: the bytes, or `None` for Java's `null`. The name
/// is taken as it is: a leading `/` is not dropped, and a directory is
/// never found.
pub(super) fn builtin_resource(name: &str, loaders: &[Loader]) -> Option<&'static [u8]> {
    if name.is_empty() || name.ends_with('/') {
        return None;
    }
    let package = name.rfind('/').map_or("", |at| &name[..at]);
    let tables = tables();
    match tables.jdk_packages.get(&package.replace('/', ".")) {
        // A package of a module: only a class file of a class it holds.
        // (The open packages hold no other file.)
        Some((loader, _open)) => {
            let class = name.strip_suffix(".class")?;
            (loaders.contains(loader) && tables.jdk_classes.contains_key(class))
                .then_some(CLASS_FILE_HEAD)
        }
        // Outside every package: a module's own file.
        None if name == MODULE_INFO => Some(CLASS_FILE_HEAD),
        None => JDK_FILES
            .iter()
            .find(|(file, _)| *file == name)
            .map(|(_, bytes)| *bytes),
    }
}

#[cfg(test)]
mod tests;
