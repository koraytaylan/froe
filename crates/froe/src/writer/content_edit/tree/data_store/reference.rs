//! Verifying external references in consistency checks and explicit edits.

use super::{
    DataStore, Error, ExternalBlobProblem, Result, open_verified_record, record_name,
    verify_record_digest,
};
use crate::writer::content_edit::tree::BinaryFiles;
use std::fs::{File, Metadata};
use std::io::Read as _;
use std::path::PathBuf;

#[cfg(unix)]
mod cache;

#[cfg(all(test, unix))]
thread_local! {
    static CONTENT_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn invalid(details: &str) -> Error {
    Error::InvalidFormat {
        details: details.to_owned(),
    }
}

impl DataStore {
    /// One checker per revision walk. Reopen every reference and validate
    /// its length before considering a previously verified record.
    pub(crate) fn reference_checker(&self) -> impl Fn(&str) -> Result<()> {
        #[cfg(unix)]
        let records = cache::VerifiedRecords::new();
        move |identifier| {
            let Some(mut record) = Record::open(Some(self), identifier)? else {
                return Ok(());
            };
            #[cfg(unix)]
            return records.verify(&mut record);
            // Without reliable file identity, always read the content.
            #[cfg(not(unix))]
            record.verify(None)
        }
    }

    /// Validate a supplied reference, including records created earlier
    /// in the same batch. Do not expose inline data in diagnostics.
    pub(crate) fn verify_reference(
        store: Option<&Self>,
        identifier: &str,
        inputs: Option<&BinaryFiles>,
    ) -> Result<()> {
        if let Some(mut record) = Record::open(store, identifier)? {
            record.verify(inputs)?;
        }
        Ok(())
    }
}

struct Record<'a> {
    name: &'a str,
    path: PathBuf,
    file: File,
    metadata: Metadata,
}

impl<'a> Record<'a> {
    /// An in-memory identifier is already fully verified on return.
    fn open(store: Option<&DataStore>, identifier: &'a str) -> Result<Option<Self>> {
        let (name, declared) = match identifier.split_once('#') {
            Some((name, length)) => {
                if !length.bytes().all(|byte| byte.is_ascii_digit()) {
                    return Err(invalid("invalid external binary length"));
                }
                (
                    name,
                    Some(
                        length
                            .parse::<u64>()
                            .map_err(|_| invalid("invalid external binary length"))?,
                    ),
                )
            }
            None => (identifier, None),
        };
        if let Some(hex) = name.strip_prefix("0x") {
            if !hex.len().is_multiple_of(2) || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return Err(invalid("invalid in-memory binary identifier"));
            }
            verify_length(declared, (hex.len() / 2) as u64)?;
            return Ok(None);
        }
        if record_name(name).is_none() {
            return Err(invalid("external identifier is not a FileDataStore record"));
        }
        let (path, file, metadata) =
            open_verified_record(store, identifier).map_err(|problem| match problem {
                ExternalBlobProblem::NoDataStore(details)
                | ExternalBlobProblem::NotFound(details)
                | ExternalBlobProblem::Unreadable(details) => Error::InvalidFormat { details },
            })?;
        verify_length(declared, metadata.len())?;
        Ok(Some(Self {
            name,
            path,
            file,
            metadata,
        }))
    }

    fn verify(&mut self, inputs: Option<&BinaryFiles>) -> Result<()> {
        #[cfg(all(test, unix))]
        CONTENT_READS.set(CONTENT_READS.get() + 1);
        let Self {
            name,
            path,
            file,
            metadata,
        } = self;
        if name.len() == 64 {
            verify_record_digest(path, file, name, metadata.len())?;
        } else {
            // Legacy SHA-1 records have no SHA-256 name to compare against.
            let mut digest = crate::sha256::Sha256::new();
            let read = super::stream(&mut file.take(metadata.len().saturating_add(1)), |chunk| {
                if inputs.is_some() {
                    digest.update(chunk);
                }
                Ok(())
            })?;
            verify_length(Some(metadata.len()), read)?;
            if let Some(inputs) = inputs {
                // Bind legacy content to both the reviewed plan and its replay.
                inputs.check(path, digest.finish())?;
            }
        }
        Ok(())
    }
}

fn verify_length(declared: Option<u64>, actual: u64) -> Result<()> {
    if let Some(expected) = declared
        && expected != actual
    {
        return Err(invalid(&format!(
            "external binary declares {expected} bytes but contains {actual}"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::record_path;
    use crate::sha256::{Sha256, lower_hex};
    use crate::writer::content_edit::fixture::operations;
    use crate::writer::content_edit::operation_tests::{
        Scratch, set_binary_file, write_edit_fixture,
    };
    use crate::writer::content_edit::{DataStoreOptions, EditOptions, PreparedEdit, apply_edit};

    #[test]
    fn legacy_record_bytes_must_match_the_prepared_edit() {
        let scratch = Scratch::new("legacy-reference");
        let store = scratch.0.join("store");
        let data = scratch.0.join("data");
        write_edit_fixture(&store);
        let name = "a9993e364706816aba3e25717850c26c9cd0d89d";
        let record = record_path(&data, name);
        std::fs::create_dir_all(record.parent().unwrap()).unwrap();
        std::fs::write(&record, b"abc").unwrap();
        let batch = operations(&[&format!(
            r#"{{"op":"set","path":"/content/page","property":"legacy","value":{{"type":"Binary","value":{{"external":"{name}#3"}}}}}}"#
        )]);
        let options = EditOptions {
            data_store: Some(DataStoreOptions::new(&data)),
            ..EditOptions::default()
        };
        let journal = store.join("journal.log");
        let before = std::fs::read(&journal).unwrap();
        let prepared = PreparedEdit::prepare(&store, batch, options).unwrap();
        std::fs::write(record, b"bad").unwrap();
        assert!(prepared.apply().is_err());
        assert_eq!(before, std::fs::read(journal).unwrap());
    }

    #[test]
    fn earlier_staged_references_resolve_and_missing_replay_records_abort() {
        let scratch = Scratch::new("staged-reference");
        let store = scratch.0.join("store");
        let data = scratch.0.join("data");
        std::fs::create_dir(&data).unwrap();
        write_edit_fixture(&store);
        let file = scratch.0.join("file");
        let content = vec![4; 20_000];
        std::fs::write(&file, &content).unwrap();
        let mut digest = Sha256::new();
        digest.update(&content);
        let name = lower_hex(&digest.finish());
        let set = |property: &str| {
            operations(&[&format!(
                r#"{{"op":"set","path":"/content/page","property":"{property}","value":{{"type":"Binary","value":{{"external":"{name}#20000"}}}}}}"#
            )])
        };
        let options = EditOptions {
            data_store: Some(DataStoreOptions::new(&data)),
            ..EditOptions::default()
        };
        let mut batch = vec![set_binary_file("/content/page", "first", &file)];
        batch.extend(set("second"));
        assert!(
            apply_edit(&store, batch, options.clone())
                .unwrap()
                .moved_the_head()
        );
        let journal = store.join("journal.log");
        let before = std::fs::read(&journal).unwrap();
        let retry = PreparedEdit::prepare(&store, set("second"), options.clone()).unwrap();
        assert!(retry.plan().is_empty());
        std::fs::write(record_path(&data, &name), vec![5; 20_000]).unwrap();
        assert!(retry.apply().is_err());
        std::fs::write(record_path(&data, &name), &content).unwrap();
        let prepared = PreparedEdit::prepare(&store, set("third"), options).unwrap();
        std::fs::remove_file(record_path(&data, &name)).unwrap();
        assert!(prepared.apply().is_err());
        assert_eq!(before, std::fs::read(journal).unwrap());
    }
}
