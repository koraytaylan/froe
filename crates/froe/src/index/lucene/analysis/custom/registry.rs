//! Lucene's analysis SPI as the `oak-lucene` 1.90.0 bundle registers it:
//! 16 tokenizers, 85 token filters and 4 char filters, by the lower-cased
//! simple class name less its `…Factory` suffix, in the order of the
//! bundle's `META-INF/services` files — which is the order Java's
//! "does not exist" message lists them in.
//!
//! Every entry carries its constructor: the stemmers and language
//! normalizers through `language` (`filters/language_filters.rs`), the rest
//! ported in this module. An entry without one would still be found, as in
//! Java, and constructing it would be refused as unsupported.

use super::arguments::Arguments;
use super::error::{AnalysisError, AnalysisResult, JavaException};
use super::factory::{CharFilterFactory, TokenFilterFactory, TokenizerFactory};
use super::version::Version;

/// A constructor: the Java factory's `(Map<String,String>)` constructor,
/// after `AbstractAnalysisFactory` has taken `luceneMatchVersion`.
pub(crate) type Constructor<Factory> =
    fn(&mut Arguments, Version) -> Result<Box<Factory>, JavaException>;

/// One registered factory.
pub(crate) struct Entry<Factory: ?Sized + 'static> {
    /// The SPI name.
    pub(crate) name: &'static str,
    /// The factory's fully qualified class name.
    pub(crate) class_name: &'static str,
    /// Its constructor, when this part of the port carries it.
    pub(crate) construct: Option<Constructor<Factory>>,
}

/// The SPI interface a registry serves.
pub(crate) struct Registry<Factory: ?Sized + 'static> {
    /// The SPI interface's class name, for the messages.
    pub(crate) interface: &'static str,
    /// The entries, in service-file order.
    pub(crate) entries: &'static [Entry<Factory>],
}

impl<Factory: ?Sized> Registry<Factory> {
    /// `AnalysisSPILoader.lookupClass(name)`: by `toLowerCase(Locale.ROOT)`.
    pub(crate) fn lookup(&self, name: &str) -> Result<&'static Entry<Factory>, JavaException> {
        let lowered = name.to_lowercase();
        self.entries
            .iter()
            .find(|entry| entry.name == lowered)
            .ok_or_else(|| {
                let names: Vec<&str> = self.entries.iter().map(|entry| entry.name).collect();
                JavaException::illegal_argument(format!(
                    "A SPI class of type {} with name '{name}' does not exist. You need to add the corresponding JAR file supporting this SPI to your classpath.The current classpath supports the following names: [{}]",
                    self.interface,
                    names.join(", ")
                ))
            })
    }

    /// `AnalysisSPILoader.newInstance(name, args)`: the lookup, then the
    /// constructor, whose exception arrives wrapped twice.
    pub(crate) fn new_instance(
        &self,
        name: &str,
        arguments: &mut Arguments,
    ) -> AnalysisResult<(Box<Factory>, &'static str)> {
        let entry = self.lookup(name)?;
        let Some(construct) = entry.construct else {
            return Err(AnalysisError::Unsupported(format!(
                "the {} factory, which is not ported",
                entry.class_name
            )));
        };
        let version = super::version_argument(arguments, entry.class_name)
            .map_err(|cause| self.wrap(name, entry, cause))?;
        let factory = construct(arguments, version).map_err(|cause| {
            cause
                .into_refusal()
                .unwrap_or_else(|cause| self.wrap(name, entry, cause).into())
        })?;
        Ok((factory, entry.class_name))
    }

    /// The `IllegalArgumentException` over an `InvocationTargetException`
    /// that reflection makes of a constructor's exception.
    fn wrap(&self, name: &str, entry: &Entry<Factory>, cause: JavaException) -> JavaException {
        JavaException::illegal_argument(format!(
            "SPI class of type {} with name '{name}' cannot be instantiated. This is likely due to a misconfiguration of the java class '{}': ",
            self.interface, entry.class_name
        ))
        .caused_by(
            JavaException::without_message("java.lang.reflect.InvocationTargetException")
                .caused_by(cause),
        )
    }
}

/// The tokenizers.
pub(crate) static TOKENIZERS: Registry<dyn TokenizerFactory> = Registry {
    interface: "org.apache.lucene.analysis.util.TokenizerFactory",
    entries: super::tokenizers::ENTRIES,
};

/// The token filters.
pub(crate) static TOKEN_FILTERS: Registry<dyn TokenFilterFactory> = Registry {
    interface: "org.apache.lucene.analysis.util.TokenFilterFactory",
    entries: super::filters::ENTRIES,
};

/// The char filters.
pub(crate) static CHAR_FILTERS: Registry<dyn CharFilterFactory> = Registry {
    interface: "org.apache.lucene.analysis.util.CharFilterFactory",
    entries: super::char_filters::ENTRIES,
};
