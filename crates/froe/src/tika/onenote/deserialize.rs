//! `OneNotePtr`'s structural parse of an [MS-ONESTORE] file: the file node
//! lists with their fragments, each file node by its `FileNodeID`, the
//! global identification tables that resolve compact IDs, and the object
//! declarations whose property sets the walk reads
//! (`OneNoteParser.createOneNoteDocumentFromDirectFileResource`).
//!
//! The whole tree is read before anything is written, so every exception
//! here only decides that the parse fails. The checks Tika makes — and the
//! ones it does not make — are kept as they are: a reserved bit that must
//! be 1, a node size that may rewind the cursor, references that are only
//! checked against the file's size when they are followed.

use std::collections::HashMap;

use super::properties::PropertyReader;
use super::store::{
    ChunkReference, Cursor, ExtendedGuid, Fault, FileAccess, FileNode, FileNodeList, Guid, Outcome,
    Revision,
};
use crate::tika::Undecidable;

/// `FileNodeListHeader.UNIT_MAGIC_CONSTANT`.
const LIST_MAGIC: i64 = 0xA456_7AB1_F5F7_F4C4_u64 as i64;
/// `OneNotePtr.FOOTER_CONST`.
const FOOTER_MAGIC: i64 = 0x8BC2_15C3_8233_BA4B_u64 as i64;
/// `<ifndf>` in UTF-16LE: the prefix of a file data store reference.
const IFNDF: &[u8] = b"<\0i\0f\0n\0d\0f\0>\0";
/// File node lists nested deeper than this are refused: Tika recurses
/// per level, and where its thread's stack ends is not part of the input.
const MAXIMUM_LIST_DEPTH: usize = 64;
/// How often one fragment chain may come back to a fragment without
/// adding a node before froe calls it the endless loop it is.
const MAXIMUM_IDLE_REVISITS: usize = 3;
/// Entries Tika would hold in memory from one count before froe refuses:
/// past this, whether the image runs out of heap depends on its heap.
pub(super) const MAXIMUM_ENTRIES: i64 = 500_000;

/// The file node IDs (`FndStructureConstants`).
mod id {
    pub(super) const OBJECT_SPACE_MANIFEST_ROOT: i64 = 0x04;
    pub(super) const OBJECT_SPACE_MANIFEST_LIST_REFERENCE: i64 = 0x08;
    pub(super) const OBJECT_SPACE_MANIFEST_LIST_START: i64 = 0x0c;
    pub(super) const REVISION_MANIFEST_LIST_REFERENCE: i64 = 0x10;
    pub(super) const REVISION_MANIFEST_LIST_START: i64 = 0x14;
    pub(super) const REVISION_MANIFEST_START_4: i64 = 0x1b;
    pub(super) const REVISION_MANIFEST_START_6: i64 = 0x1e;
    pub(super) const REVISION_MANIFEST_START_7: i64 = 0x1f;
    pub(super) const GLOBAL_ID_TABLE_START: i64 = 0x21;
    pub(super) const GLOBAL_ID_TABLE_ENTRY: i64 = 0x24;
    pub(super) const GLOBAL_ID_TABLE_ENTRY_2: i64 = 0x25;
    pub(super) const GLOBAL_ID_TABLE_ENTRY_3: i64 = 0x26;
    pub(super) const OBJECT_DECLARATION_WITH_REF_COUNT: i64 = 0x2d;
    pub(super) const OBJECT_DECLARATION_WITH_REF_COUNT_2: i64 = 0x2e;
    pub(super) const OBJECT_REVISION_WITH_REF_COUNT: i64 = 0x41;
    pub(super) const OBJECT_REVISION_WITH_REF_COUNT_2: i64 = 0x42;
    pub(super) const ROOT_OBJECT_REFERENCE_2: i64 = 0x59;
    pub(super) const ROOT_OBJECT_REFERENCE_3: i64 = 0x5a;
    pub(super) const REVISION_ROLE_DECLARATION: i64 = 0x5c;
    pub(super) const REVISION_ROLE_AND_CONTEXT_DECLARATION: i64 = 0x5d;
    pub(super) const OBJECT_DECLARATION_FILE_DATA_3: i64 = 0x72;
    pub(super) const OBJECT_DECLARATION_FILE_DATA_3_LARGE: i64 = 0x73;
    pub(super) const OBJECT_INFO_DEPENDENCY_OVERRIDES: i64 = 0x84;
    pub(super) const DATA_SIGNATURE_GROUP_DEFINITION: i64 = 0x8c;
    pub(super) const FILE_DATA_STORE_OBJECT_REFERENCE: i64 = 0x94;
    pub(super) const OBJECT_DECLARATION_2: i64 = 0xa4;
    pub(super) const OBJECT_DECLARATION_2_LARGE: i64 = 0xa5;
    pub(super) const OBJECT_GROUP_LIST_REFERENCE: i64 = 0xb0;
    pub(super) const OBJECT_GROUP_START: i64 = 0xb4;
    pub(super) const READ_ONLY_OBJECT_DECLARATION_2: i64 = 0xc4;
    pub(super) const READ_ONLY_OBJECT_DECLARATION_2_LARGE: i64 = 0xc5;
    pub(super) const CHUNK_TERMINATOR: i64 = 0xff;
}

/// `OneNoteDocument` while it is read: the file, the revisions, and where
/// each declared object sits in the tree.
pub(super) struct Deserializer<'a> {
    /// The file.
    pub(super) file: FileAccess<'a>,
    /// `revisionMap`.
    revisions: HashMap<ExtendedGuid, Revision>,
    /// `currentRevision`.
    current_revision: ExtendedGuid,
    /// `guidToObject`: each object's path of child indexes from the root.
    pub(super) objects: HashMap<ExtendedGuid, Vec<usize>>,
    /// The lists being read, by their start and end, innermost last.
    open_lists: Vec<(i64, i64)>,
    /// Compact IDs and property values held so far, against
    /// [`MAXIMUM_ENTRIES`].
    pub(super) entries: i64,
}

impl<'a> Deserializer<'a> {
    /// A document over `content`.
    pub(super) fn new(content: &'a [u8]) -> Self {
        Self {
            file: FileAccess::new(content),
            revisions: HashMap::new(),
            current_revision: ExtendedGuid::default(),
            objects: HashMap::new(),
            open_lists: Vec::new(),
            entries: 0,
        }
    }

    /// Charges `count` deserialized entries against [`MAXIMUM_ENTRIES`].
    fn charge_entries(&mut self, count: i64) -> Outcome {
        self.entries = self.entries.saturating_add(count);
        if self.entries > MAXIMUM_ENTRIES {
            return Err(Fault::undecidable(
                Undecidable::Heap,
                "OneNoteParser: deserialized entries past what froe holds; whether the image's \
                 heap does is not part of the input",
            ));
        }
        Ok(())
    }

    /// `deserializeFileNodeList`: the fragments of one list, chained by
    /// their next-fragment references.
    pub(super) fn file_node_list(
        &mut self,
        mut cursor: Cursor,
        list: &mut FileNodeList,
        path: &mut Vec<usize>,
    ) -> Outcome {
        let key = (cursor.offset, cursor.end);
        if self.open_lists.contains(&key) {
            // The list is read again inside itself: every pass reaches the
            // same node again, so the recursion ends only in an exception
            // or `StackOverflowError`.
            return Err(Fault::thrown(
                "StackOverflowError: a file node list contains itself",
            ));
        }
        if self.open_lists.len() >= MAXIMUM_LIST_DEPTH {
            return Err(Fault::undecidable(
                Undecidable::StackDepth,
                "OneNoteParser: file node lists nest deeper than froe follows; whether the \
                 image's stack holds them is not part of the input",
            ));
        }
        self.charge_entries(1)?;
        self.open_lists.push(key);
        path.push(0);
        let outcome = self.fragments(&mut cursor, list, path, key);
        path.pop();
        self.open_lists.pop();
        outcome
    }

    /// `internalDeserializeFileNodeList`'s loop over the fragment chain.
    fn fragments(
        &mut self,
        cursor: &mut Cursor,
        list: &mut FileNodeList,
        path: &mut [usize],
        first: (i64, i64),
    ) -> Outcome {
        let mut visited = HashMap::from([(first, list.children.len())]);
        let mut idle_revisits = 0;
        loop {
            let next = self.fragment(cursor, list, path)?;
            if next == ChunkReference::NIL {
                return Ok(());
            }
            let mut following = Cursor::at_file(&self.file);
            following.reposition(&mut self.file, next)?;
            self.charge_entries(1)?;
            *cursor = following;
            let key = (cursor.offset, cursor.end);
            if let Some(&seen_len) = visited.get(&key) {
                if seen_len != list.children.len() {
                    // Every round adds the same nodes again: the list grows
                    // until the heap is exhausted (or an exception ends it).
                    return Err(Fault::thrown(
                        "OutOfMemoryError: a fragment chain loops and grows its list",
                    ));
                }
                idle_revisits += 1;
                if idle_revisits > MAXIMUM_IDLE_REVISITS {
                    return Err(Fault::undecidable(
                        Undecidable::Hang,
                        "OneNoteParser: a fragment chain loops without end; the image's parse \
                         never returns",
                    ));
                }
            } else {
                visited.insert(key, list.children.len());
            }
        }
    }

    /// `deserializeFileNodeListFragment`: the header, the nodes while 24
    /// bytes remain, then the next-fragment reference and the footer at
    /// the fragment's last 20 bytes.
    fn fragment(
        &mut self,
        cursor: &mut Cursor,
        list: &mut FileNodeList,
        path: &mut [usize],
    ) -> Outcome<ChunkReference> {
        self.list_header(cursor)?;
        list.has_header = true;
        while cursor.offset.wrapping_add(24) <= cursor.end {
            list.children.push(FileNode::default());
            let initial = cursor.offset;
            let node = list.children.last_mut().expect("the node just pushed");
            let read = self.file_node(cursor, node, path);
            let node_id = node.id;
            if let Err(fault) = read {
                list.children.pop();
                return Err(fault);
            }
            if initial == cursor.offset || node_id == id::CHUNK_TERMINATOR || node_id == 0 {
                list.children.pop();
                break;
            }
            if let Some(last) = path.last_mut() {
                *last += 1;
            }
        }
        cursor.reposition_offset(&mut self.file, cursor.end.wrapping_sub(20))?;
        let next = cursor.chunk_reference_64x32(&mut self.file)?;
        let footer = cursor.i64(&mut self.file)?;
        if footer != FOOTER_MAGIC {
            return Err(Fault::thrown(format!(
                "Invalid footer constant. Expected {FOOTER_MAGIC} but was {footer}"
            )));
        }
        Ok(next)
    }

    /// `deserializeFileNodeListHeader` and the `FileNodeListHeader` checks.
    fn list_header(&mut self, cursor: &mut Cursor) -> Outcome {
        let magic = cursor.i64(&mut self.file)?;
        let list_id = cursor.u32(&mut self.file)?;
        let _fragment_sequence = cursor.u32(&mut self.file)?;
        if magic != LIST_MAGIC {
            return Err(Fault::thrown(
                "unitMagic must always be: 0xa4567ab1f5f7f4c4",
            ));
        }
        if list_id < 0x10 {
            return Err(Fault::thrown(
                "FileNodeListHeader.fileNodeListId MUST be equal to or greater than 0x00000010",
            ));
        }
        Ok(())
    }

    /// `deserializeFileNode`: the node header, its chunk reference, its
    /// body by ID, its child list, then the cursor back at the node's
    /// start plus its declared size.
    fn file_node(
        &mut self,
        cursor: &mut Cursor,
        node: &mut FileNode,
        path: &mut [usize],
    ) -> Outcome {
        let backup = *cursor;
        let header = cursor.u32(&mut self.file)?;
        node.id = header & 0x3ff;
        if node.id == 0 {
            return Ok(());
        }
        self.charge_entries(1)?;
        node.size = (header >> 10) & 0x1fff;
        cursor.end = backup.offset.wrapping_add(node.size);
        let start_format = (header >> 23) & 0x3;
        let count_format = (header >> 25) & 0x3;
        node.base_type = (header >> 27) & 0xf;
        let reserved = header >> 31;
        node.reference = ChunkReference::NIL;
        if node.base_type == 1 || node.base_type == 2 {
            node.reference = self.variable_chunk_reference(cursor, start_format, count_format)?;
        }
        self.check_reference(cursor, node)?;
        self.node_body(cursor, node, path)?;
        if node.base_type == 2 {
            let mut child = *cursor;
            child.reposition(&mut self.file, node.reference)?;
            let mut child_path = path.to_vec();
            self.file_node_list(child, &mut node.children, &mut child_path)?;
        }
        cursor.offset = backup.offset.wrapping_add(node.size);
        cursor.end = backup.end;
        if reserved != 1 {
            return Err(Fault::thrown("RESERVED_NONZERO"));
        }
        self.check_reference(cursor, node)
    }

    /// A base-type-1 node's non-nil reference is positioned to, which
    /// checks it against the file (and moves the file).
    fn check_reference(&mut self, cursor: &Cursor, node: &FileNode) -> Outcome {
        if node.base_type == 1 && node.reference != ChunkReference::NIL {
            let mut content = *cursor;
            content.reposition(&mut self.file, node.reference)?;
        }
        Ok(())
    }

    /// `deserializeVarFileChunkReference`.
    fn variable_chunk_reference(
        &mut self,
        cursor: &mut Cursor,
        start_format: i64,
        count_format: i64,
    ) -> Outcome<ChunkReference> {
        let file = &mut self.file;
        let start = match start_format {
            0 => cursor.i64(file)?,
            1 => cursor.u32(file)?,
            2 => cursor.u16(file)? << 3,
            _ => cursor.u32(file)? << 3,
        };
        let count = match count_format {
            0 => cursor.u32(file)?,
            1 => cursor.i64(file)?,
            2 => cursor.char(file)? << 3,
            _ => cursor.u16(file)? << 3,
        };
        Ok(ChunkReference { start, count })
    }

    /// The node's body, by its ID.
    fn node_body(
        &mut self,
        cursor: &mut Cursor,
        node: &mut FileNode,
        path: &mut [usize],
    ) -> Outcome {
        match node.id {
            id::OBJECT_SPACE_MANIFEST_ROOT
            | id::OBJECT_SPACE_MANIFEST_LIST_START
            | id::OBJECT_SPACE_MANIFEST_LIST_REFERENCE
            | id::OBJECT_GROUP_LIST_REFERENCE
            | id::OBJECT_GROUP_START
            | id::DATA_SIGNATURE_GROUP_DEFINITION => {
                node.gosid = cursor.extended_guid(&mut self.file)?;
            }
            id::REVISION_MANIFEST_START_4
            | id::REVISION_MANIFEST_START_6
            | id::REVISION_MANIFEST_START_7 => self.revision_manifest_start(cursor, node)?,
            id::GLOBAL_ID_TABLE_START => {
                cursor.char(&mut self.file)?;
            }
            id::GLOBAL_ID_TABLE_ENTRY
            | id::GLOBAL_ID_TABLE_ENTRY_2
            | id::GLOBAL_ID_TABLE_ENTRY_3 => self.global_id_entry(cursor, node.id)?,
            id::OBJECT_REVISION_WITH_REF_COUNT | id::OBJECT_REVISION_WITH_REF_COUNT_2 => {
                self.object_revision(cursor, node.id)?;
            }
            id::ROOT_OBJECT_REFERENCE_2 => {
                node.gosid = self.compact_id(cursor)?;
                let _role = cursor.u32(&mut self.file)?;
            }
            // An extended GUID and an instance or role.
            id::REVISION_MANIFEST_LIST_START | id::ROOT_OBJECT_REFERENCE_3 => {
                node.gosid = cursor.extended_guid(&mut self.file)?;
                let _instance_or_role = cursor.u32(&mut self.file)?;
            }
            id::REVISION_ROLE_DECLARATION | id::REVISION_ROLE_AND_CONTEXT_DECLARATION => {
                node.gosid = cursor.extended_guid(&mut self.file)?;
                let _role = cursor.u32(&mut self.file)?;
                if node.id == id::REVISION_ROLE_AND_CONTEXT_DECLARATION {
                    cursor.extended_guid(&mut self.file)?;
                }
            }
            id::OBJECT_INFO_DEPENDENCY_OVERRIDES => self.dependency_overrides(cursor, node)?,
            id::FILE_DATA_STORE_OBJECT_REFERENCE => self.file_data_store_reference(cursor, node)?,
            id::REVISION_MANIFEST_LIST_REFERENCE => {
                self.revisions.entry(self.current_revision).or_default();
            }
            _ => self.object_declaration(cursor, node, path)?,
        }
        Ok(())
    }

    /// `RevisionManifestStart4FND`, `…6FND` and `…7FND`: the revision
    /// becomes the current one.
    fn revision_manifest_start(&mut self, cursor: &mut Cursor, node: &mut FileNode) -> Outcome {
        let file = &mut self.file;
        node.gosid = cursor.extended_guid(file)?;
        let dependent = cursor.extended_guid(file)?;
        if node.id == id::REVISION_MANIFEST_START_4 {
            let _time_creation = cursor.i64(file)?;
        }
        let _role = cursor.u32(file)?;
        let _odcs_default = cursor.u16(file)?;
        if node.id == id::REVISION_MANIFEST_START_7 {
            cursor.extended_guid(file)?;
        }
        let revision = self.revisions.entry(node.gosid).or_default();
        revision.dependent = dependent;
        self.current_revision = node.gosid;
        Ok(())
    }

    /// The current revision, which Tika dereferences without a check.
    fn current(&mut self) -> Outcome<&mut Revision> {
        self.revisions
            .get_mut(&self.current_revision)
            .ok_or_else(|| Fault::thrown("NullPointerException: no current revision"))
    }

    /// The GUIDs of the current revision's dependent revision.
    fn dependent_ids(&mut self) -> Outcome<&HashMap<i64, Guid>> {
        let dependent = self.current()?.dependent;
        self.revisions
            .get(&dependent)
            .map(|revision| &revision.global_ids)
            .ok_or_else(|| Fault::thrown("NullPointerException: no dependent revision"))
    }

    /// `GlobalIdTableEntryFNDX`, `…Entry2FNDX` and `…Entry3FNDX`.
    fn global_id_entry(&mut self, cursor: &mut Cursor, node_id: i64) -> Outcome {
        if node_id == id::GLOBAL_ID_TABLE_ENTRY {
            let index = cursor.u32(&mut self.file)?;
            let guid = cursor.guid(&mut self.file);
            self.current()?.global_ids.insert(index, guid);
            return Ok(());
        }
        if node_id == id::GLOBAL_ID_TABLE_ENTRY_2 {
            let from = cursor.u32(&mut self.file)?;
            let to = cursor.u32(&mut self.file)?;
            let guid = *self
                .dependent_ids()?
                .get(&from)
                .ok_or_else(|| Fault::thrown("COMPACT_ID_MISSING"))?;
            self.current()?.global_ids.insert(to, guid);
            return Ok(());
        }
        let copy_from = cursor.u32(&mut self.file)?;
        let entries = cursor.u32(&mut self.file)?;
        let copy_to = cursor.u32(&mut self.file)?;
        // The current revision's dependent is looked up before the loop.
        self.current()?;
        self.copy_global_ids(copy_from, entries, copy_to)
    }

    /// `GlobalIdTableEntry3FNDX`'s copy, one entry at a time — so a copy
    /// within one table can read what it wrote.
    fn copy_global_ids(&mut self, copy_from: i64, entries: i64, copy_to: i64) -> Outcome {
        // `int i` counts up to the `long` count.
        let mut index: i32 = 0;
        let mut copied: i64 = 0;
        while i64::from(index) < entries {
            if copied >= MAXIMUM_ENTRIES {
                return Err(Fault::undecidable(
                    Undecidable::Heap,
                    "OneNoteParser: a global ID table copy grows past what froe holds; whether \
                     the image's heap does is not part of the input",
                ));
            }
            let guid = *self
                .dependent_ids()?
                .get(&(copy_from + i64::from(index)))
                .ok_or_else(|| Fault::thrown("COMPACT_ID_MISSING"))?;
            self.current()?
                .global_ids
                .insert(copy_to + i64::from(index), guid);
            index = index.wrapping_add(1);
            copied += 1;
        }
        Ok(())
    }

    /// `ObjectRevisionWithRefCountFNDX` and `…2FNDX`.
    fn object_revision(&mut self, cursor: &mut Cursor, node_id: i64) -> Outcome {
        self.compact_id(cursor)?;
        if node_id == id::OBJECT_REVISION_WITH_REF_COUNT {
            cursor.char(&mut self.file)?;
            return Ok(());
        }
        let references = cursor.u32(&mut self.file)?;
        if references >> 2 != 0 {
            return Err(Fault::thrown("Reserved non-zero"));
        }
        cursor.u32(&mut self.file)?;
        Ok(())
    }

    /// `deserializeCompactID`: resolved through the current revision.
    pub(super) fn compact_id(&mut self, cursor: &mut Cursor) -> Outcome<ExtendedGuid> {
        let number = cursor.char(&mut self.file)?;
        let first = cursor.char(&mut self.file)? as i32;
        let second = cursor.char(&mut self.file)? as i32;
        let third = cursor.char(&mut self.file)? as i32;
        // `Int24.value`, in `int` arithmetic.
        let index = (((third << 8) | second) << 8) | first;
        let guid = *self
            .current()?
            .global_ids
            .get(&i64::from(index))
            .ok_or_else(|| Fault::thrown("COMPACT ID MISSING"))?;
        Ok(ExtendedGuid { guid, number })
    }

    /// `ObjectInfoDependencyOverridesFND`: its data read where the
    /// reference points (or in place), and dropped.
    fn dependency_overrides(&mut self, cursor: &Cursor, node: &FileNode) -> Outcome {
        let mut content = *cursor;
        if node.reference != ChunkReference::NIL {
            content.reposition(&mut self.file, node.reference)?;
        }
        let file = &mut self.file;
        let single_bytes = content.u32(file)?;
        let words = content.u32(file)?;
        let _crc = content.u32(file)?;
        for (count, wide) in [(single_bytes, false), (words, true)] {
            let mut index: i32 = 0;
            while i64::from(index) < count {
                if i64::from(index) >= MAXIMUM_ENTRIES {
                    return Err(Fault::undecidable(
                        Undecidable::Heap,
                        "OneNoteParser: dependency overrides past what froe holds; whether the \
                         image's heap does is not part of the input",
                    ));
                }
                if wide {
                    content.u32(file)?;
                } else {
                    content.char(file)?;
                }
                index = index.wrapping_add(1);
            }
        }
        Ok(())
    }

    /// `FileDataStoreObjectReferenceFND`: a chunk reference and a GUID,
    /// then the `FileDataStoreObject` the node's own reference points to.
    fn file_data_store_reference(&mut self, cursor: &mut Cursor, node: &mut FileNode) -> Outcome {
        cursor.chunk_reference_64(&mut self.file)?;
        cursor.guid(&mut self.file);
        let mut store = *cursor;
        store.reposition(&mut self.file, node.reference)?;
        node.file_data = Some(self.file_data_store_object(&mut store)?);
        Ok(())
    }

    /// `deserializeFileDataStoreObject`: the data's place and length; the
    /// footer GUID is read wherever the file is, not after the data.
    fn file_data_store_object(&mut self, cursor: &mut Cursor) -> Outcome<ChunkReference> {
        let file = &mut self.file;
        cursor.guid(file);
        let length = cursor.i64(file)?;
        let unused = cursor.u32(file)?;
        let reserved = cursor.i64(file)?;
        if cursor.offset.wrapping_add(length).wrapping_add(16) > cursor.end {
            return Err(Fault::thrown("SEGV error"));
        }
        if unused > 0 || reserved > 0 {
            return Err(Fault::thrown("SEGV error"));
        }
        let data = ChunkReference {
            start: cursor.offset,
            count: length,
        };
        cursor.offset = cursor.offset.wrapping_add(length);
        while cursor.offset & 0x7 > 0 {
            cursor.offset += 1;
        }
        cursor.guid(file);
        Ok(data)
    }

    /// The object declarations; any other ID has no body.
    fn object_declaration(
        &mut self,
        cursor: &mut Cursor,
        node: &mut FileNode,
        path: &mut [usize],
    ) -> Outcome {
        match node.id {
            id::OBJECT_DECLARATION_WITH_REF_COUNT
            | id::OBJECT_DECLARATION_WITH_REF_COUNT_2
            | id::OBJECT_DECLARATION_2
            | id::OBJECT_DECLARATION_2_LARGE
            | id::READ_ONLY_OBJECT_DECLARATION_2
            | id::READ_ONLY_OBJECT_DECLARATION_2_LARGE => {
                self.declaration_with_ref_count(cursor, node, path)
            }
            id::OBJECT_DECLARATION_FILE_DATA_3 | id::OBJECT_DECLARATION_FILE_DATA_3_LARGE => {
                self.file_data_declaration(cursor, node.id)
            }
            _ => Ok(()),
        }
    }

    /// The six declarations with a property set or file data: the body, the
    /// reference count, a read-only object's MD5, then the contents.
    fn declaration_with_ref_count(
        &mut self,
        cursor: &mut Cursor,
        node: &mut FileNode,
        path: &mut [usize],
    ) -> Outcome {
        let first_body = matches!(
            node.id,
            id::OBJECT_DECLARATION_WITH_REF_COUNT | id::OBJECT_DECLARATION_WITH_REF_COUNT_2
        );
        let (oid, jcid) = if first_body {
            self.declaration_body(cursor)?
        } else {
            self.declaration_2_body(cursor)?
        };
        if matches!(
            node.id,
            id::OBJECT_DECLARATION_WITH_REF_COUNT
                | id::OBJECT_DECLARATION_2
                | id::READ_ONLY_OBJECT_DECLARATION_2
        ) {
            cursor.char(&mut self.file)?;
        } else {
            cursor.u32(&mut self.file)?;
        }
        if matches!(
            node.id,
            id::READ_ONLY_OBJECT_DECLARATION_2 | id::READ_ONLY_OBJECT_DECLARATION_2_LARGE
        ) {
            cursor.bytes(&mut self.file, 16)?;
        }
        node.gosid = oid;
        self.objects.insert(oid, path.to_vec());
        if jcid.is_object_space_object_property_set() {
            let mut content = *cursor;
            content.reposition(&mut self.file, node.reference)?;
            let mut reader = PropertyReader::new(self, content);
            let streams = reader.object_streams()?;
            node.property_set = Some(reader.property_set(&streams, 0)?);
        } else if !jcid.is_file_data() {
            return Err(Fault::thrown(
                "JCID must be file data when !isObjectSpaceObjectPropSet.",
            ));
        }
        Ok(())
    }

    /// `deserializeObjectDeclarationWithRefCountBody`.
    fn declaration_body(&mut self, cursor: &mut Cursor) -> Outcome<(ExtendedGuid, Jcid)> {
        let oid = self.compact_id(cursor)?;
        let packed = cursor.u32(&mut self.file)?;
        let reserved = cursor.u16(&mut self.file)?;
        let jcid = Jcid {
            index: packed & 0x3ff,
            ..Jcid::default()
        };
        let must_be_zero = (packed >> 10) & 0xf;
        let must_be_zero_too = (packed >> 14) & 0x3;
        if packed >> 18 > 0 || reserved != 0 || must_be_zero_too != 0 || must_be_zero != 0 {
            return Err(Fault::thrown("RESERVED_NONZERO"));
        }
        Ok((oid, jcid))
    }

    /// `deserializeObjectDeclaration2Body`.
    fn declaration_2_body(&mut self, cursor: &mut Cursor) -> Outcome<(ExtendedGuid, Jcid)> {
        let oid = self.compact_id(cursor)?;
        let jcid = Jcid::from_32_bit_index(cursor.u32(&mut self.file)?)?;
        cursor.char(&mut self.file)?;
        Ok((oid, jcid))
    }

    /// `ObjectDeclarationFileData3RefCountFND` and `…LargeRefCountFND`:
    /// the file data reference string, which throws only where it names a
    /// file data store GUID Tika cannot parse.
    fn file_data_declaration(&mut self, cursor: &mut Cursor, node_id: i64) -> Outcome {
        self.compact_id(cursor)?;
        Jcid::from_32_bit_index(cursor.u32(&mut self.file)?)?;
        if node_id == id::OBJECT_DECLARATION_FILE_DATA_3 {
            cursor.char(&mut self.file)?;
        } else {
            cursor.u32(&mut self.file)?;
        }
        let characters = cursor.u32(&mut self.file)?;
        let room = cursor.room();
        if characters > room {
            return Err(Fault::thrown(format!(
                "Data out of bounds - cch {characters} is > room left = {room}"
            )));
        }
        if characters > self.file.size() {
            return Err(Fault::thrown(
                "TikaMemoryLimitException: CCH greater than file size",
            ));
        }
        // `ByteBuffer.allocate((int) cch * 2)`, read where the file is.
        let bytes = self
            .file
            .read_allocated((characters as i32).wrapping_mul(2))?;
        cursor.offset = cursor.offset.wrapping_add(bytes.len() as i64);
        if bytes.len() == 38 * 2 + IFNDF.len() && bytes.starts_with(IFNDF) {
            check_curly_brace_guid(&bytes[IFNDF.len()..])?;
        }
        Ok(())
    }
}

/// `JCID`, as far as the parse branches on it: the index and the five
/// flag bits above it (`IsBinary`, `IsPropertySet`, `IsGraphNode`,
/// `IsFileData`, `IsReadOnly`).
#[derive(Clone, Copy, Debug, Default)]
struct Jcid {
    index: i64,
    flags: i64,
}

impl Jcid {
    /// `IsPropertySet` among [`Jcid::flags`].
    const PROPERTY_SET: i64 = 1 << 1;
    /// `IsFileData` among [`Jcid::flags`].
    const FILE_DATA: i64 = 1 << 3;

    /// `loadFrom32BitIndex`.
    fn from_32_bit_index(full: i64) -> Outcome<Self> {
        if full >> 21 != 0 {
            return Err(Fault::thrown("RESERVED_NONZERO"));
        }
        Ok(Self {
            index: full & 0xffff,
            flags: (full >> 16) & 0x1f,
        })
    }

    /// `IsFileData`.
    fn is_file_data(self) -> bool {
        self.flags & Self::FILE_DATA != 0
    }

    /// `isObjectSpaceObjectPropSet`: `IsPropertySet`, or no flag at all
    /// and a positive index.
    fn is_object_space_object_property_set(self) -> bool {
        self.flags & Self::PROPERTY_SET != 0 || (self.flags == 0 && self.index > 0)
    }
}

/// `GUID.fromCurlyBraceUTF16Bytes` on the 76 bytes after `<ifndf>`: its
/// value is never used, so only whether it throws matters. The UTF-16LE
/// units lose their `{`, `-` and `}`; what remains is parsed two
/// characters at a time with `Integer.parseUnsignedInt(…, 16)` into a
/// 16-entry array. Every character a replacing decoder would produce for
/// malformed input (U+FFFD) or a surrogate fails that parse, so the units
/// can be examined without decoding.
fn check_curly_brace_guid(bytes: &[u8]) -> Outcome {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .filter(|&unit| !matches!(unit, 0x7b | 0x2d | 0x7d))
        .collect();
    if !units.len().is_multiple_of(2) || units.len() > 32 {
        return Err(Fault::thrown(
            "IndexOutOfBoundsException: the file data store GUID has the wrong length",
        ));
    }
    let parses = units.as_chunks::<2>().0.iter().all(|pair| {
        let first_is_sign = pair[0] == u16::from(b'+');
        (first_is_sign || is_hex_digit(pair[0])) && is_hex_digit(pair[1])
    });
    if parses {
        Ok(())
    } else {
        Err(Fault::thrown(
            "NumberFormatException: the file data store GUID is not hexadecimal",
        ))
    }
}

/// `Character.digit(c, 16) >= 0` in the image's JDK 21 (Unicode 15): the
/// decimal digits of every script, Latin and fullwidth `A`–`F`.
fn is_hex_digit(unit: u16) -> bool {
    const RANGES: &[(u16, u16)] = &[
        (0x0030, 0x0039),
        (0x0041, 0x0046),
        (0x0061, 0x0066),
        (0x0660, 0x0669),
        (0x06F0, 0x06F9),
        (0x07C0, 0x07C9),
        (0x0966, 0x096F),
        (0x09E6, 0x09EF),
        (0x0A66, 0x0A6F),
        (0x0AE6, 0x0AEF),
        (0x0B66, 0x0B6F),
        (0x0BE6, 0x0BEF),
        (0x0C66, 0x0C6F),
        (0x0CE6, 0x0CEF),
        (0x0D66, 0x0D6F),
        (0x0DE6, 0x0DEF),
        (0x0E50, 0x0E59),
        (0x0ED0, 0x0ED9),
        (0x0F20, 0x0F29),
        (0x1040, 0x1049),
        (0x1090, 0x1099),
        (0x17E0, 0x17E9),
        (0x1810, 0x1819),
        (0x1946, 0x194F),
        (0x19D0, 0x19D9),
        (0x1A80, 0x1A89),
        (0x1A90, 0x1A99),
        (0x1B50, 0x1B59),
        (0x1BB0, 0x1BB9),
        (0x1C40, 0x1C49),
        (0x1C50, 0x1C59),
        (0xA620, 0xA629),
        (0xA8D0, 0xA8D9),
        (0xA900, 0xA909),
        (0xA9D0, 0xA9D9),
        (0xA9F0, 0xA9F9),
        (0xAA50, 0xAA59),
        (0xABF0, 0xABF9),
        (0xFF10, 0xFF19),
        (0xFF21, 0xFF26),
        (0xFF41, 0xFF46),
    ];
    RANGES
        .iter()
        .any(|&(first, last)| (first..=last).contains(&unit))
}

#[cfg(test)]
mod tests {
    use super::super::parse_onenote;
    use super::{FOOTER_MAGIC, LIST_MAGIC, MAXIMUM_ENTRIES};
    use crate::java_charset::JdkCharsets;
    use crate::tika::{ExtractionError, Metadata, Options, Undecidable};

    #[test]
    fn long_zero_node_fragment_chain_hits_entry_limit_without_quadratic_slowdown() {
        const HEADER_SIZE: usize = 1024;
        const PREFIX_SIZE: usize = 20;
        const FOOTER_SIZE: usize = 20;
        let fragments = usize::try_from(MAXIMUM_ENTRIES).unwrap() + 2;

        let mut bytes = vec![0_u8; HEADER_SIZE + PREFIX_SIZE + fragments * FOOTER_SIZE];
        let root_start = HEADER_SIZE as i64;
        let first_count = (PREFIX_SIZE + FOOTER_SIZE) as u32;
        bytes[172..180].copy_from_slice(&root_start.to_le_bytes());
        bytes[180..184].copy_from_slice(&first_count.to_le_bytes());

        // Shared fragment header + 4-byte `node.id == 0` sentinel at `HEADER_SIZE`.
        bytes[HEADER_SIZE..HEADER_SIZE + 8].copy_from_slice(&LIST_MAGIC.to_le_bytes());
        bytes[HEADER_SIZE + 8..HEADER_SIZE + 12].copy_from_slice(&0x10_u32.to_le_bytes());

        // Each footer at `HEADER_SIZE + PREFIX_SIZE + i * FOOTER_SIZE` points back to
        // `HEADER_SIZE` with `count` increased by 20 so every fragment range `(offset, end)`
        // is distinct and every fragment contains only `node.id == 0`.
        for i in 0..fragments {
            let footer_offset = HEADER_SIZE + PREFIX_SIZE + i * FOOTER_SIZE;
            if i + 1 < fragments {
                let next_count = ((PREFIX_SIZE + (i + 2) * FOOTER_SIZE) as u32).to_le_bytes();
                bytes[footer_offset..footer_offset + 8].copy_from_slice(&root_start.to_le_bytes());
                bytes[footer_offset + 8..footer_offset + 12].copy_from_slice(&next_count);
            } else {
                bytes[footer_offset..footer_offset + 8].copy_from_slice(&(-1_i64).to_le_bytes());
            }
            bytes[footer_offset + 12..footer_offset + 20]
                .copy_from_slice(&FOOTER_MAGIC.to_le_bytes());
        }

        let mut metadata = Metadata::new();
        let options = Options {
            write_limit: None,
            charsets: &JdkCharsets,
        };
        let err = parse_onenote(
            &bytes,
            "application/onenote; format=one",
            &mut metadata,
            options,
        )
        .unwrap_err();
        assert!(
            matches!(
                err,
                ExtractionError::Undecidable {
                    cause: Undecidable::Heap,
                    ..
                }
            ),
            "unexpected error: {err:?}"
        );
    }
}
