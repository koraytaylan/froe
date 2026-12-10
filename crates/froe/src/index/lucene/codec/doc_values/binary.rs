//! `Lucene45DocValuesConsumer.addBinaryField`: the `BINARY` fields
//! `AnalyzingInfixSuggester` writes.

use std::io::Write;

use crate::error::Result;

use super::{
    BINARY, BINARY_FIXED_UNCOMPRESSED, BINARY_VARIABLE_UNCOMPRESSED, BLOCK_SIZE, DocValuesConsumer,
    NumericStream, PACKED_VERSION_CURRENT, write_monotonic_blocks,
};

impl<Sink: Write> DocValuesConsumer<Sink> {
    /// `addBinaryField` for a `BINARY` field, one entry per document
    /// (`None` where a document has no value): fixed-length when every
    /// entry has one length, otherwise with a monotonic address stream.
    /// Oak's own documents carry none; `AnalyzingInfixSuggester` writes its
    /// `text` field this way.
    pub fn add_binary(&mut self, field_number: i32, values: &[Option<Vec<u8>>]) -> Result<()> {
        self.metadata.write_vint(field_number)?;
        self.metadata.write_byte(BINARY)?;
        let mut minimum = i32::MAX;
        let mut maximum = i32::MIN;
        let start = self.data.position();
        let mut missing = false;
        for value in values {
            let length = value.as_ref().map_or_else(
                || {
                    missing = true;
                    0
                },
                |bytes| i32::try_from(bytes.len()).unwrap_or(i32::MAX),
            );
            minimum = minimum.min(length);
            maximum = maximum.max(length);
            if let Some(bytes) = value {
                self.data.write_bytes(bytes)?;
            }
        }
        self.metadata.write_vint(if minimum == maximum {
            BINARY_FIXED_UNCOMPRESSED
        } else {
            BINARY_VARIABLE_UNCOMPRESSED
        })?;
        if missing {
            self.metadata.write_long(self.data.position() as i64)?;
            let mut presence = values.iter().map(|value| value.as_ref().map(|_| 1i64));
            let mut stream = IteratorStream {
                values: &mut presence,
            };
            Self::write_missing_bitset(&mut self.data, &mut stream)?;
        } else {
            self.metadata.write_long(-1)?;
        }
        self.metadata.write_vint(minimum)?;
        self.metadata.write_vint(maximum)?;
        self.metadata.write_vlong(values.len() as i64)?;
        self.metadata.write_long(start as i64)?;
        if minimum != maximum {
            self.metadata.write_long(self.data.position() as i64)?;
            self.metadata.write_vint(PACKED_VERSION_CURRENT)?;
            self.metadata.write_vint(BLOCK_SIZE as i32)?;
            let mut address = 0i64;
            let addresses: Vec<i64> = values
                .iter()
                .map(|value| {
                    address += value.as_ref().map_or(0, |bytes| bytes.len() as i64);
                    address
                })
                .collect();
            write_monotonic_blocks(&mut self.data, &addresses)?;
        }
        Ok(())
    }
}

/// A [`NumericStream`] over a one-pass iterator, for the missing bitset of
/// an in-memory field.
struct IteratorStream<'a> {
    values: &'a mut dyn Iterator<Item = Option<i64>>,
}

impl NumericStream for IteratorStream<'_> {
    fn walk(&mut self, visit: &mut dyn FnMut(Option<i64>) -> Result<()>) -> Result<()> {
        for value in &mut *self.values {
            visit(value)?;
        }
        Ok(())
    }
}
