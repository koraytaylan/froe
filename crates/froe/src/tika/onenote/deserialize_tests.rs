use super::super::parse_onenote;
use super::{FOOTER_MAGIC, LIST_MAGIC, MAXIMUM_ENTRIES, id};
use crate::java_charset::JdkCharsets;
use crate::tika::{ExtractionError, Metadata, Options, Undecidable};

const HEADER_SIZE: usize = 1024;

fn push_node(out: &mut Vec<u8>, base_type: u32, node_id: i64, body: &[u8]) {
    let size = u32::try_from(4 + body.len()).expect("node fits in 13-bit size");
    let header = (1_u32 << 31) | (base_type << 27) | (size << 10) | (node_id as u32 & 0x3ff);
    out.extend_from_slice(&header.to_le_bytes());
    out.extend_from_slice(body);
}

fn build_single_fragment_onenote(nodes: &[u8], extra_tail: &[u8]) -> Vec<u8> {
    let fragment_len = 16 + nodes.len() + 20;
    let mut bytes = vec![0_u8; HEADER_SIZE];
    bytes[172..180].copy_from_slice(&(HEADER_SIZE as i64).to_le_bytes());
    bytes[180..184].copy_from_slice(&(fragment_len as u32).to_le_bytes());

    bytes.extend_from_slice(&LIST_MAGIC.to_le_bytes());
    bytes.extend_from_slice(&0x10_u32.to_le_bytes());
    bytes.extend_from_slice(&0_u32.to_le_bytes());
    bytes.extend_from_slice(nodes);
    bytes.extend_from_slice(&(-1_i64).to_le_bytes());
    bytes.extend_from_slice(&0_u32.to_le_bytes());
    bytes.extend_from_slice(&FOOTER_MAGIC.to_le_bytes());
    bytes.extend_from_slice(extra_tail);
    bytes
}

fn assert_undecidable_heap(bytes: &[u8]) {
    let mut metadata = Metadata::new();
    let options = Options {
        write_limit: None,
        charsets: &JdkCharsets,
    };
    let err = parse_onenote(
        bytes,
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

#[test]
fn long_zero_node_fragment_chain_hits_entry_limit_without_quadratic_slowdown() {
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
        bytes[footer_offset + 12..footer_offset + 20].copy_from_slice(&FOOTER_MAGIC.to_le_bytes());
    }

    assert_undecidable_heap(&bytes);
}

#[test]
fn repeated_global_id_copy_nodes_hit_entry_limit() {
    let mut nodes = Vec::new();
    // Self-dependent revision so `0x26` reads from and writes to the same table.
    push_node(&mut nodes, 0, id::REVISION_MANIFEST_START_4, &[0_u8; 54]);
    // Seed compact ID `0` with a GUID.
    push_node(&mut nodes, 0, id::GLOBAL_ID_TABLE_ENTRY, &[0_u8; 20]);

    let mut copy_body = Vec::with_capacity(12);
    copy_body.extend_from_slice(&0_u32.to_le_bytes()); // copy_from
    copy_body.extend_from_slice(&10_000_u32.to_le_bytes()); // entries
    copy_body.extend_from_slice(&1_u32.to_le_bytes()); // copy_to (reads each entry written)

    // 51 * 10,000 = 510,000 > MAXIMUM_ENTRIES (500,000), while only 51 nodes.
    for _ in 0..51 {
        push_node(&mut nodes, 0, id::GLOBAL_ID_TABLE_ENTRY_3, &copy_body);
    }

    let bytes = build_single_fragment_onenote(&nodes, &[]);
    assert_undecidable_heap(&bytes);
}

#[test]
fn repeated_dependency_overrides_nodes_hit_entry_limit() {
    const NODE_COUNT: usize = 51;
    const SINGLE_BYTES: u32 = 10_000;
    // base_type = 1, start_format = 1 (u32), count_format = 0 (u32) -> 8-byte ChunkReference.
    let node_size = 4 + 8;
    let payload_offset = (HEADER_SIZE + 16 + NODE_COUNT * node_size + 20) as u32;
    let payload_len = 12 + SINGLE_BYTES;

    let mut ref_body = Vec::with_capacity(8);
    ref_body.extend_from_slice(&payload_offset.to_le_bytes());
    ref_body.extend_from_slice(&payload_len.to_le_bytes());

    let mut nodes = Vec::new();
    // 51 * 10,000 = 510,000 > MAXIMUM_ENTRIES (500,000), all pointing to one 10 KB chunk.
    for _ in 0..NODE_COUNT {
        let header = (1_u32 << 31)
            | (1_u32 << 27)
            | (1_u32 << 23)
            | ((node_size as u32) << 10)
            | (id::OBJECT_INFO_DEPENDENCY_OVERRIDES as u32 & 0x3ff);
        nodes.extend_from_slice(&header.to_le_bytes());
        nodes.extend_from_slice(&ref_body);
    }

    let mut payload = Vec::with_capacity(payload_len as usize);
    payload.extend_from_slice(&SINGLE_BYTES.to_le_bytes()); // single_bytes
    payload.extend_from_slice(&0_u32.to_le_bytes()); // words
    payload.extend_from_slice(&0_u32.to_le_bytes()); // crc
    payload.resize(payload_len as usize, 0);

    let bytes = build_single_fragment_onenote(&nodes, &payload);
    assert_undecidable_heap(&bytes);
}
