//! `OneNotePtr`'s property sets: an object's streams of compact IDs and
//! its `PropertySet` (`deserializeObjectSpaceObjectPropSet`,
//! `deserializePropertySet`, `deserializePropertyValueFromPropertyID`).
//!
//! Kept quirks: the stream counters are never advanced, so every
//! reference property takes its IDs from the start of its stream; the
//! context-ID stream is read when the *OID* stream says extended streams
//! are present; and an array of property values (type 0x10) stops quietly
//! at the first `IOException`, keeping default values for the rest, while
//! any other exception ends the parse.

use super::deserialize::{Deserializer, MAXIMUM_ENTRIES};
use super::store::{Cursor, ExtendedGuid, Fault, Outcome, PropertyValue};
use crate::tika::Undecidable;

/// Property sets nested deeper than this are refused: Tika recurses per
/// level, and where its thread's stack ends is not part of the input.
const MAXIMUM_PROPERTY_DEPTH: usize = 64;

/// An object's three streams of compact IDs.
#[derive(Debug, Default)]
pub(super) struct ObjectStreams {
    oids: Vec<ExtendedGuid>,
    osids: Vec<ExtendedGuid>,
    context_ids: Vec<ExtendedGuid>,
}

/// One stream's header bits and IDs.
struct Stream {
    ids: Vec<ExtendedGuid>,
    osids_not_present: bool,
    extended_present: bool,
}

/// `OneNotePropertyId`: the property's ID and its type.
#[derive(Clone, Copy)]
struct PropertyId {
    value: i64,
    property_type: i64,
}

impl PropertyId {
    /// `new OneNotePropertyId(pid)`: bit 31 is the inline boolean of a
    /// type-2 property and must be clear on every other type.
    fn new(value: i64) -> Outcome<Self> {
        let property_type = (value >> 26) & 0x1f;
        if property_type != 0x2 && (value >> 31) & 0x1 > 0 {
            return Err(Fault::thrown("Reserved non-zero"));
        }
        Ok(Self {
            value,
            property_type,
        })
    }
}

/// The reader of one object's property set, at its cursor.
pub(super) struct PropertyReader<'d, 'a> {
    store: &'d mut Deserializer<'a>,
    cursor: Cursor,
}

impl<'d, 'a> PropertyReader<'d, 'a> {
    /// A reader at `cursor` (positioned at the object's data).
    pub(super) fn new(store: &'d mut Deserializer<'a>, cursor: Cursor) -> Self {
        Self { store, cursor }
    }

    /// `deserializeObjectSpaceObjectPropSet`: the OID stream, the OSID
    /// stream unless the OID stream's header says it is absent, and the
    /// context-ID stream when the OID stream's header says so.
    pub(super) fn object_streams(&mut self) -> Outcome<ObjectStreams> {
        let oids = self.stream()?;
        let mut streams = ObjectStreams::default();
        if !oids.osids_not_present {
            streams.osids = self.stream()?.ids;
        }
        if oids.extended_present {
            streams.context_ids = self.stream()?.ids;
        }
        streams.oids = oids.ids;
        Ok(streams)
    }

    /// `deserializeObjectSpaceObjectStreamOfOIDsOSIDsOrContextIDs`.
    fn stream(&mut self) -> Outcome<Stream> {
        let header = self.cursor.u32(&mut self.store.file)?;
        let count = header & 0xff_ffff;
        let mut ids = Vec::new();
        for _ in 0..count {
            self.hold(1)?;
            ids.push(self.store.compact_id(&mut self.cursor)?);
        }
        Ok(Stream {
            ids,
            osids_not_present: (header >> 31) & 0x1 != 0,
            extended_present: (header >> 30) & 0x1 != 0,
        })
    }

    /// Counts `entries` more held entries against [`MAXIMUM_ENTRIES`].
    fn hold(&mut self, entries: i64) -> Outcome {
        self.store.entries = self.store.entries.saturating_add(entries);
        if self.store.entries > MAXIMUM_ENTRIES {
            return Err(Fault::undecidable(
                Undecidable::Heap,
                "OneNoteParser: property data past what froe holds; whether the image's heap \
                 does is not part of the input",
            ));
        }
        Ok(())
    }

    /// `deserializePropertySet`: the count, every property ID, then every
    /// value.
    pub(super) fn property_set(
        &mut self,
        streams: &ObjectStreams,
        depth: usize,
    ) -> Outcome<Vec<PropertyValue>> {
        if depth > MAXIMUM_PROPERTY_DEPTH {
            return Err(Fault::undecidable(
                Undecidable::StackDepth,
                "OneNoteParser: property sets nest deeper than froe follows; whether the image's \
                 stack holds them is not part of the input",
            ));
        }
        let count = self.cursor.u16(&mut self.store.file)?;
        self.hold(count)?;
        let mut identifiers = Vec::new();
        for _ in 0..count {
            identifiers.push(self.property_id()?);
        }
        let mut values = Vec::new();
        for identifier in identifiers {
            values.push(self.property_value(identifier, streams, depth)?);
        }
        Ok(values)
    }

    /// `deserializePropertyID`.
    fn property_id(&mut self) -> Outcome<PropertyId> {
        PropertyId::new(self.cursor.u32(&mut self.store.file)?)
    }

    /// `deserializePropertyValueFromPropertyID`.
    fn property_value(
        &mut self,
        identifier: PropertyId,
        streams: &ObjectStreams,
        depth: usize,
    ) -> Outcome<PropertyValue> {
        let mut value = PropertyValue {
            property_id: identifier.value,
            property_type: identifier.property_type,
            ..PropertyValue::default()
        };
        let file = &mut self.store.file;
        match identifier.property_type {
            0x1 => {}
            0x2 => value.scalar = (identifier.value >> 31) & 0x1,
            0x3 => value.scalar = self.cursor.char(file)?,
            0x4 => value.scalar = self.cursor.u16(file)?,
            0x5 => value.scalar = self.cursor.u32(file)?,
            0x6 => value.scalar = self.cursor.i64(file)?,
            0x7 => self.raw_data(&mut value)?,
            0x8..=0xd => self.references(&mut value, streams)?,
            0x10 => self.value_array(&mut value, streams, depth)?,
            0x11 => value.property_set = self.property_set(streams, depth + 1)?,
            other => return Err(Fault::thrown(format!("Invalid type: {other}"))),
        }
        Ok(value)
    }

    /// Type 0x7: four bytes of length, then the data, which must end within
    /// the cursor's end.
    fn raw_data(&mut self, value: &mut PropertyValue) -> Outcome {
        let length = self.cursor.u32(&mut self.store.file)?;
        value.raw_data.start = self.cursor.offset;
        if self.cursor.offset.wrapping_add(length) > self.cursor.end {
            self.cursor.offset = self.cursor.end;
            return Err(Fault::thrown("Offset is past end of file."));
        }
        value.raw_data.count = length;
        self.cursor.offset = self.cursor.offset.wrapping_add(length);
        Ok(())
    }

    /// Types 0x8 to 0xD: one ID (even types) or a counted run (odd types)
    /// from the start of the OID, OSID or context-ID stream.
    fn references(&mut self, value: &mut PropertyValue, streams: &ObjectStreams) -> Outcome {
        let property_type = value.property_type;
        let count = if property_type % 2 == 1 {
            self.cursor.u32(&mut self.store.file)?
        } else {
            1
        };
        let stream = match property_type {
            0x8 | 0x9 => &streams.oids,
            0xa | 0xb => &streams.osids,
            _ => &streams.context_ids,
        };
        if count > stream.len() as i64 {
            return Err(Fault::thrown("SEGV"));
        }
        self.hold(count)?;
        value.compact_ids = stream[..count as usize].to_vec();
        Ok(())
    }

    /// Type 0x10: a count and one property ID, then that many values of
    /// that ID. The list is made whole first (`Stream.generate().limit()`),
    /// so a count that is negative as an `int` throws, and an
    /// `IOException` while reading the values ends the array there.
    fn value_array(
        &mut self,
        value: &mut PropertyValue,
        streams: &ObjectStreams,
        depth: usize,
    ) -> Outcome {
        let count = self.cursor.u32(&mut self.store.file)?;
        let identifier = self.property_id()?;
        let limit = count as i32;
        if limit < 0 {
            return Err(Fault::thrown(format!("IllegalArgumentException: {limit}")));
        }
        self.hold(i64::from(limit))?;
        if depth >= MAXIMUM_PROPERTY_DEPTH {
            return Err(Fault::undecidable(
                Undecidable::StackDepth,
                "OneNoteParser: property arrays nest deeper than froe follows; whether the \
                 image's stack holds them is not part of the input",
            ));
        }
        value.property_set = vec![PropertyValue::default(); limit as usize];
        for index in 0..limit as usize {
            match self.property_value(identifier, streams, depth + 1) {
                Ok(element) => value.property_set[index] = element,
                Err(Fault::Io(_)) => return Ok(()),
                Err(fault) => return Err(fault),
            }
        }
        Ok(())
    }
}
