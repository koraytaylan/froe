//! Comparing a property does not create a binary. A file is a source of
//! comparison bytes even in a store that cannot accept new binary writes.

use std::io::{Cursor, Read};
use std::sync::atomic::Ordering;

use super::{BinarySource, EditError, EditResult, EditTree, TypedProperty, TypedValue};
use crate::content::PropertyType;
use crate::writer::content_edit::ContentPath;
use crate::writer::content_edit::tree::{ExternalBlobProblem, ExternalSource, external_source};

impl EditTree<'_> {
    pub(in crate::writer::content_edit::tree) fn matches_expected(
        &self,
        path: &ContentPath,
        actual: &TypedProperty,
        expected: &TypedProperty,
    ) -> EditResult<bool> {
        if expected.property_type() != PropertyType::Binary {
            return Ok(actual == expected);
        }
        if actual.property_type() != PropertyType::Binary
            || actual.is_multiple() != expected.is_multiple()
            || actual.values().len() != expected.values().len()
        {
            return Ok(false);
        }
        self.validate_binary_sources(expected)?;
        for (found, wanted) in actual.values().iter().zip(expected.values()) {
            let (TypedValue::Binary(left), TypedValue::Binary(right)) = (found, wanted) else {
                unreachable!("a typed binary property holds only binary sources")
            };
            if !self.binary_matches(path, left, right)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn binary_matches(
        &self,
        path: &ContentPath,
        left: &BinarySource,
        right: &BinarySource,
    ) -> EditResult<bool> {
        if let (
            BinarySource::External { identifier: first },
            BinarySource::External { identifier: second },
        ) = (left, right)
            && first == second
        {
            return Ok(true);
        }
        if !matches!(left, BinarySource::External { .. })
            && !matches!(right, BinarySource::External { .. })
        {
            return Ok(super::sources_equal(
                self.provider,
                &self.values.binary_files,
                left,
                right,
            )?);
        }
        Ok(super::streams_equal(
            self.comparison_reader(path, left)?,
            self.comparison_reader(path, right)?,
        )?)
    }

    fn comparison_reader<'a>(
        &'a self,
        path: &ContentPath,
        source: &'a BinarySource,
    ) -> EditResult<Box<dyn Read + 'a>> {
        let BinarySource::External { identifier } = source else {
            return Ok(super::source_reader(
                self.provider,
                &self.values.binary_files,
                source,
            )?);
        };
        let external =
            external_source(self.values.data_store(), identifier).map_err(|problem| {
                // Keep raw identifiers out of diagnostics. They can carry inline bytes.
                let reason = match problem {
                    ExternalBlobProblem::NoDataStore(_) => {
                        "name its FileDataStore with --data-store"
                    }
                    ExternalBlobProblem::NotFound(_) => {
                        "the record is missing from the named data store"
                    }
                    ExternalBlobProblem::Unreadable(_) => "the data-store record is unreadable",
                };
                EditError::rule(
                    "R-external-blob-store",
                    path.as_str(),
                    format!("cannot compare external binary content: {reason}"),
                )
            })?;
        match external {
            ExternalSource::InMemory(bytes) => Ok(Box::new(Cursor::new(bytes))),
            ExternalSource::Record(record) => {
                self.values
                    .binary_files
                    .read_external_record
                    .store(true, Ordering::Relaxed);
                Ok(Box::new(
                    record.open_verified().map_err(crate::Error::from)?,
                ))
            }
        }
    }
}

impl super::BinaryFiles {
    pub(in crate::writer::content_edit) fn read_external_record(&self) -> bool {
        self.read_external_record.load(Ordering::Relaxed)
    }

    /// Unpublished data-store writes re-read their own inputs. The files
    /// used by tests must match before the first such write.
    pub(in crate::writer::content_edit) fn recheck_comparisons(
        &self,
        operations: &[crate::writer::content_edit::model::Operation],
    ) -> EditResult<()> {
        use crate::writer::content_edit::model::{Condition, Operation};

        for operation in operations {
            let Operation::Test {
                condition: Condition::PropertyEquals { property, .. },
                ..
            } = operation
            else {
                continue;
            };
            for value in property.values() {
                if let TypedValue::Binary(BinarySource::File(path)) = value {
                    self.recheck_file(path)?;
                }
            }
        }
        Ok(())
    }
}
