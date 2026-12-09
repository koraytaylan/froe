//! The three factory kinds of Lucene's analysis SPI, as the port builds
//! them: constructed from arguments, told about resources, then asked for
//! a component per field.

use super::error::AnalysisResult;
use super::reader::CharStream;
use super::resources::ResourceLoader;
use super::stream::TokenStream;

/// `TokenizerFactory`.
pub(crate) trait TokenizerFactory {
    /// `create(reader)`: a fresh tokenizer, its reader handed over next.
    fn create(&self) -> AnalysisResult<Box<dyn TokenStream>>;

    /// `ResourceLoaderAware.inform`, for the factories that implement it.
    fn inform(&mut self, _loader: &ResourceLoader<'_>) -> AnalysisResult<()> {
        Ok(())
    }

    /// Whether the Java factory implements `ResourceLoaderAware`.
    fn is_resource_loader_aware(&self) -> bool {
        false
    }
}

/// `TokenFilterFactory`.
pub(crate) trait TokenFilterFactory {
    /// `create(input)`.
    fn create(&self, input: Box<dyn TokenStream>) -> AnalysisResult<Box<dyn TokenStream>>;

    /// `ResourceLoaderAware.inform`, for the factories that implement it.
    fn inform(&mut self, _loader: &ResourceLoader<'_>) -> AnalysisResult<()> {
        Ok(())
    }

    /// Whether the Java factory implements `ResourceLoaderAware`.
    fn is_resource_loader_aware(&self) -> bool {
        false
    }
}

/// `CharFilterFactory`.
pub(crate) trait CharFilterFactory {
    /// `create(input)`.
    fn create(&self, input: Box<dyn CharStream>) -> AnalysisResult<Box<dyn CharStream>>;

    /// `ResourceLoaderAware.inform`, for the factories that implement it.
    fn inform(&mut self, _loader: &ResourceLoader<'_>) -> AnalysisResult<()> {
        Ok(())
    }

    /// Whether the Java factory implements `ResourceLoaderAware`.
    fn is_resource_loader_aware(&self) -> bool {
        false
    }
}
