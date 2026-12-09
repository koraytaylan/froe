//! The resources `lucene-analyzers-common` 4.7.2 carries on its class
//! path, byte for byte as the image's `oak-lucene` bundle embeds them.
//!
//! The language analyzers read their default stop sets from here, the
//! RSLP stemmers their rules, and Oak's `NodeStateResourceLoader` falls
//! back to the same class path for any resource a factory names that the
//! definition node does not hold — so a factory argument naming
//! `org/apache/lucene/analysis/snowball/english_stop.txt` resolves exactly
//! as it does in Oak.
//!
//! The bytes are `custom`'s copy of every non-class entry of
//! `oak-lucene-1.90.0.jar` (`custom/data/classpath/`), the one copy the
//! crate carries; a name is looked up as `ZipFile.getEntry` finds it.

/// A class-path resource of the bundle, as `ClassLoader.getResourceAsStream`
/// finds it: by its full name, with no leading `/`.
#[must_use]
pub fn classpath(name: &str) -> Option<&'static [u8]> {
    crate::index::lucene::analysis::custom::classpath_resource(name)
}

/// A resource this module's own code reads, which is known to be embedded.
pub(crate) fn bundled(name: &str) -> &'static [u8] {
    classpath(name).unwrap_or_else(|| panic!("bundled resource {name} is embedded"))
}

/// A loader that knows the class path alone — what a factory sees when
/// its definition node holds no resource of the name.
#[derive(Clone, Copy, Debug, Default)]
pub struct ClasspathLoader;

impl super::ResourceLoader for ClasspathLoader {
    fn open(&self, name: &str) -> Option<Vec<u8>> {
        classpath(name).map(<[u8]>::to_vec)
    }
}

#[cfg(test)]
mod tests {
    use super::classpath;

    #[test]
    fn resolves_full_class_path_names_only() {
        assert!(classpath("org/apache/lucene/analysis/snowball/english_stop.txt").is_some());
        assert!(classpath("org/apache/lucene/analysis/gl/galician.rslp").is_some());
        assert!(classpath("english_stop.txt").is_none());
    }
}
