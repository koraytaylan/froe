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
//! `data/` holds each file under its class-path name below
//! `org/apache/lucene/analysis/`, with the package's `/` turned into `_`.

/// Every embedded resource, by class-path name.
const RESOURCES: &[(&str, &[u8])] = &[
    (
        "org/apache/lucene/analysis/ar/stopwords.txt",
        include_bytes!("data/ar_stopwords.txt"),
    ),
    (
        "org/apache/lucene/analysis/bg/stopwords.txt",
        include_bytes!("data/bg_stopwords.txt"),
    ),
    (
        "org/apache/lucene/analysis/br/stopwords.txt",
        include_bytes!("data/br_stopwords.txt"),
    ),
    (
        "org/apache/lucene/analysis/ca/stopwords.txt",
        include_bytes!("data/ca_stopwords.txt"),
    ),
    (
        "org/apache/lucene/analysis/cjk/stopwords.txt",
        include_bytes!("data/cjk_stopwords.txt"),
    ),
    (
        "org/apache/lucene/analysis/ckb/stopwords.txt",
        include_bytes!("data/ckb_stopwords.txt"),
    ),
    (
        "org/apache/lucene/analysis/cz/stopwords.txt",
        include_bytes!("data/cz_stopwords.txt"),
    ),
    (
        "org/apache/lucene/analysis/el/stopwords.txt",
        include_bytes!("data/el_stopwords.txt"),
    ),
    (
        "org/apache/lucene/analysis/eu/stopwords.txt",
        include_bytes!("data/eu_stopwords.txt"),
    ),
    (
        "org/apache/lucene/analysis/fa/stopwords.txt",
        include_bytes!("data/fa_stopwords.txt"),
    ),
    (
        "org/apache/lucene/analysis/ga/stopwords.txt",
        include_bytes!("data/ga_stopwords.txt"),
    ),
    (
        "org/apache/lucene/analysis/gl/galician.rslp",
        include_bytes!("data/gl_galician.rslp"),
    ),
    (
        "org/apache/lucene/analysis/gl/stopwords.txt",
        include_bytes!("data/gl_stopwords.txt"),
    ),
    (
        "org/apache/lucene/analysis/hi/stopwords.txt",
        include_bytes!("data/hi_stopwords.txt"),
    ),
    (
        "org/apache/lucene/analysis/hy/stopwords.txt",
        include_bytes!("data/hy_stopwords.txt"),
    ),
    (
        "org/apache/lucene/analysis/id/stopwords.txt",
        include_bytes!("data/id_stopwords.txt"),
    ),
    (
        "org/apache/lucene/analysis/lv/stopwords.txt",
        include_bytes!("data/lv_stopwords.txt"),
    ),
    (
        "org/apache/lucene/analysis/pt/portuguese.rslp",
        include_bytes!("data/pt_portuguese.rslp"),
    ),
    (
        "org/apache/lucene/analysis/ro/stopwords.txt",
        include_bytes!("data/ro_stopwords.txt"),
    ),
    (
        "org/apache/lucene/analysis/snowball/danish_stop.txt",
        include_bytes!("data/snowball_danish_stop.txt"),
    ),
    (
        "org/apache/lucene/analysis/snowball/dutch_stop.txt",
        include_bytes!("data/snowball_dutch_stop.txt"),
    ),
    (
        "org/apache/lucene/analysis/snowball/english_stop.txt",
        include_bytes!("data/snowball_english_stop.txt"),
    ),
    (
        "org/apache/lucene/analysis/snowball/finnish_stop.txt",
        include_bytes!("data/snowball_finnish_stop.txt"),
    ),
    (
        "org/apache/lucene/analysis/snowball/french_stop.txt",
        include_bytes!("data/snowball_french_stop.txt"),
    ),
    (
        "org/apache/lucene/analysis/snowball/german_stop.txt",
        include_bytes!("data/snowball_german_stop.txt"),
    ),
    (
        "org/apache/lucene/analysis/snowball/hungarian_stop.txt",
        include_bytes!("data/snowball_hungarian_stop.txt"),
    ),
    (
        "org/apache/lucene/analysis/snowball/italian_stop.txt",
        include_bytes!("data/snowball_italian_stop.txt"),
    ),
    (
        "org/apache/lucene/analysis/snowball/norwegian_stop.txt",
        include_bytes!("data/snowball_norwegian_stop.txt"),
    ),
    (
        "org/apache/lucene/analysis/snowball/portuguese_stop.txt",
        include_bytes!("data/snowball_portuguese_stop.txt"),
    ),
    (
        "org/apache/lucene/analysis/snowball/russian_stop.txt",
        include_bytes!("data/snowball_russian_stop.txt"),
    ),
    (
        "org/apache/lucene/analysis/snowball/spanish_stop.txt",
        include_bytes!("data/snowball_spanish_stop.txt"),
    ),
    (
        "org/apache/lucene/analysis/snowball/swedish_stop.txt",
        include_bytes!("data/snowball_swedish_stop.txt"),
    ),
    (
        "org/apache/lucene/analysis/th/stopwords.txt",
        include_bytes!("data/th_stopwords.txt"),
    ),
    (
        "org/apache/lucene/analysis/tr/stopwords.txt",
        include_bytes!("data/tr_stopwords.txt"),
    ),
];

/// A class-path resource of the bundle, as `ClassLoader.getResourceAsStream`
/// finds it: by its full name, with no leading `/`.
#[must_use]
pub fn classpath(name: &str) -> Option<&'static [u8]> {
    RESOURCES
        .iter()
        .find(|(path, _)| *path == name)
        .map(|(_, bytes)| *bytes)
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
