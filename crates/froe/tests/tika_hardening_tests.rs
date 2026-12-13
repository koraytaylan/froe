//! Regression tests for Tika parser hardening limits.

use froe::checksum::Crc32;
use froe::java_charset::JdkCharsets;
use froe::tika::zip::read_archive;
use froe::tika::{ExtractionError, Metadata, Options, Undecidable, parse};
use froe::zlib::{CompressionLevel, Deflater, FlushMode, Wrapper};

fn deflate_payload(prefix: &[u8], fill: u8, uncompressed_bytes: usize) -> (Vec<u8>, u32) {
    let mut deflater = Deflater::new(CompressionLevel::BEST_SPEED, Wrapper::Raw);
    let mut crc = Crc32::new();
    let mut compressed = Vec::new();
    let mut out = [0_u8; 16_384];
    if !prefix.is_empty() {
        let take = prefix.len().min(uncompressed_bytes);
        crc.update(&prefix[..take]);
        deflater.set_input(&prefix[..take]);
        while !deflater.needs_input() {
            let n = deflater.deflate(&mut out, FlushMode::None).unwrap();
            compressed.extend_from_slice(&out[..n]);
        }
    }
    let chunk_buf = vec![fill; 65_536];
    let mut remaining = uncompressed_bytes.saturating_sub(prefix.len());
    while remaining > 0 {
        let chunk = remaining.min(chunk_buf.len());
        crc.update(&chunk_buf[..chunk]);
        deflater.set_input(&chunk_buf[..chunk]);
        while !deflater.needs_input() {
            let n = deflater.deflate(&mut out, FlushMode::None).unwrap();
            compressed.extend_from_slice(&out[..n]);
        }
        remaining -= chunk;
    }
    deflater.finish();
    while !deflater.finished() {
        let n = deflater.deflate(&mut out, FlushMode::None).unwrap();
        compressed.extend_from_slice(&out[..n]);
    }
    (compressed, crc.finish())
}

fn push_deflated_entry(zip: &mut Vec<u8>, name: &str, compressed: &[u8], crc: u32, size: u32) {
    zip.extend_from_slice(&0x0403_4b50_u32.to_le_bytes());
    zip.extend_from_slice(&20_u16.to_le_bytes());
    zip.extend_from_slice(&0_u16.to_le_bytes());
    zip.extend_from_slice(&8_u16.to_le_bytes());
    zip.extend_from_slice(&[0_u8; 4]);
    zip.extend_from_slice(&crc.to_le_bytes());
    zip.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
    zip.extend_from_slice(&size.to_le_bytes());
    zip.extend_from_slice(&(name.len() as u16).to_le_bytes());
    zip.extend_from_slice(&0_u16.to_le_bytes());
    zip.extend_from_slice(name.as_bytes());
    zip.extend_from_slice(compressed);
}

fn zip_with_deflated_entries(entries: &[(&str, &[u8], u32, u32)]) -> Vec<u8> {
    let mut zip = Vec::new();
    for &(name, compressed, crc, size) in entries {
        push_deflated_entry(&mut zip, name, compressed, crc, size);
    }
    zip.extend_from_slice(&0x0605_4b50_u32.to_le_bytes());
    zip.extend_from_slice(&[0_u8; 18]);
    zip
}

#[test]
fn deeply_nested_rtf_pict_hits_embedded_depth_limit() {
    let mut payload = b"{\\rtf1 hi}".to_vec();
    for _ in 0..105 {
        let mut outer = format!("{{\\rtf1{{\\pict\\bin{} ", payload.len()).into_bytes();
        outer.extend_from_slice(&payload);
        outer.extend_from_slice(b"}}");
        payload = outer;
    }

    let mut metadata = Metadata::new();
    let options = Options {
        write_limit: None,
        charsets: &JdkCharsets,
    };
    let err = parse(&payload, "application/rtf", &mut metadata, options).unwrap_err();
    assert!(
        matches!(
            err,
            ExtractionError::Undecidable {
                cause: Undecidable::StackDepth,
                ..
            }
        ),
        "unexpected error: {err:?}"
    );
}

#[test]
fn zip_and_odf_deflate_bombs_stop_promptly_at_cap() {
    const BUFFERED_BOMB_SIZE: usize = 100 * 1024 * 1024;
    const STREAMED_BOMB_SIZE: usize = 390 * 1024 * 1024;
    let (text_compressed, text_crc) = deflate_payload(
        b"Hello <meta charset=\"utf-8\">\n",
        b'A',
        BUFFERED_BOMB_SIZE,
    );
    let bomb_zip = zip_with_deflated_entries(&[(
        "bomb.bin",
        &text_compressed,
        text_crc,
        BUFFERED_BOMB_SIZE as u32,
    )]);
    let err = read_archive(&bomb_zip).unwrap_err();
    assert_eq!(err.class, "java.io.IOException");

    let options = Options {
        write_limit: None,
        charsets: &JdkCharsets,
    };
    for entry_name in ["mimetype", "Pictures/bomb.txt", "unhandled.bin"] {
        let odt = zip_with_deflated_entries(&[(
            entry_name,
            &text_compressed,
            text_crc,
            BUFFERED_BOMB_SIZE as u32,
        )]);
        let mut metadata = Metadata::new();
        let err = parse(
            &odt,
            "application/vnd.oasis.opendocument.text",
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
            "{entry_name}: unexpected error: {err:?}"
        );
    }

    let (bin_compressed, bin_crc) = deflate_payload(&[], 0, STREAMED_BOMB_SIZE);
    let odt = zip_with_deflated_entries(&[(
        "Pictures/bomb.bin",
        &bin_compressed,
        bin_crc,
        STREAMED_BOMB_SIZE as u32,
    )]);
    let mut metadata = Metadata::new();
    let err = parse(
        &odt,
        "application/vnd.oasis.opendocument.text",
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
        "Pictures/bomb.bin: unexpected error: {err:?}"
    );
}
