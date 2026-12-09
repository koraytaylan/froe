//! Oak's document model: from a node state to the exact set of Lucene
//! fields.
//!
//! `docs/analysis/lucene-oak-documents.md`: the indexing rules, the
//! property definitions, the field construction and its order, the
//! aggregates, the facets and the binary text.
//!
//! # What is here
//!
//! [`rules`] for the indexing rules and their property definitions,
//! [`applied_rule`] for a rule as it applies to a node's type,
//! [`name_pattern`] for `isRegexp` names, [`aggregate`] for the node
//! aggregates, [`document_maker`] for the maker itself, [`facets`] for the
//! facet fields and [`binaries`] for the text a binary property
//! contributes; [`relative_includes`] for what a rule hands the synchronous
//! editor's aggregate matchers; [`image_tika`] for what the pinned image's
//! Tika extracts on the synchronous path; [`old_format`] for the rules Oak
//! synthesizes for a definition without `indexRules`.

pub mod aggregate;
pub mod applied_rule;
pub mod binaries;
pub mod config_util;
pub mod custom_analyzers;
pub mod definition_settings;
pub mod document_maker;
pub mod extraction;
pub mod facets;
pub mod format_version;
pub mod image_tika;
pub mod name_pattern;
pub mod old_format;
pub(crate) mod registered_types;
pub mod relative_includes;
pub mod rules;
