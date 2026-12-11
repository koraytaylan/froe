//! The query model every track compiles against: the pinned image's
//! settings, property values, the statement's abstract syntax tree, the
//! selector filter and the engine–index contract
//! (`docs/plans/0013-oak-exact-query/ARCHITECTURE.md` § Interfaces).
//!
//! `define-the-query-model` (task 1306 of plan 0013) writes these types.
//! Until then only the placeholder [`values::PropertyValue`] exists, so
//! that [`super::QueryRequest`] and [`super::QueryRow`] can name the type
//! at the path the model gives it.

/// Property values as the query engine handles them (QL §11).
pub mod values {
    /// A property value as the query engine handles it: a type, its values
    /// and whether it is an array.
    ///
    /// A placeholder with no content: `define-the-query-model` (task 1306)
    /// replaces this inline module with `values.rs` and gives the type its
    /// frozen fields (`property_type`, `values`, `is_array`). It must keep
    /// at least `Debug`, `Clone` and `PartialEq`, which the public request
    /// and row types derive.
    #[derive(Debug, Clone, PartialEq)]
    pub struct PropertyValue {
        _placeholder: (),
    }
}
