//! The `Inflater` (`crate::zlib`) and `ZipInputStream` ports against the vectors the
//! image's JDK wrote (`tests/fixtures/tika/zip/`, see its README).

use std::fmt::Write as _;
use std::path::PathBuf;

use super::ZipInputStream;
use crate::checksum::Crc32;
use crate::zlib::{Inflater, Wrapper};

/// A vector file: from `tests/fixtures/tika/zip.zip` (read with this
/// port, so a broken reader fails here too), else from the loose `zip/`
/// directory.
fn fixture(name: &str) -> Vec<u8> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tika");
    let archive = root.join("zip.zip");
    if archive.exists() {
        let entries = super::read_archive(&std::fs::read(archive).unwrap()).unwrap();
        return entries
            .into_iter()
            .find(|(entry, _)| entry == name)
            .unwrap()
            .1;
    }
    std::fs::read(root.join("zip").join(name)).unwrap()
}

/// Records of a `u32` big-endian length and the bytes.
fn records(bytes: &[u8]) -> Vec<Vec<u8>> {
    let mut records = Vec::new();
    let mut offset = 0;
    while offset < bytes.len() {
        let length = u32::from_be_bytes(bytes[offset..offset + 4].try_into().unwrap()) as usize;
        offset += 4;
        records.push(bytes[offset..offset + length].to_vec());
        offset += length;
    }
    records
}

/// `t<k>` truncates, `x<i>:<v>` xors a byte, `+` joins.
fn mutate(base: &[u8], spec: &str) -> Vec<u8> {
    let mut bytes = base.to_vec();
    if spec == "-" {
        return bytes;
    }
    for part in spec.split('+') {
        if let Some(length) = part.strip_prefix('t') {
            bytes.truncate(length.parse().unwrap());
        } else if let Some(change) = part.strip_prefix('x') {
            let (index, value) = change.split_once(':').unwrap();
            bytes[index.parse::<usize>().unwrap()] ^= value.parse::<u8>().unwrap();
        }
    }
    bytes
}

/// `GenInflate.run`: drives an `Inflater` with fixed chunk sizes.
fn run(input: &[u8], wrapper: Wrapper, in_chunk: usize, out_chunk: usize) -> String {
    let mut inflater = Inflater::new(wrapper);
    let mut out = vec![0u8; out_chunk];
    let mut trace_crc = Crc32::new();
    let mut out_crc = Crc32::new();
    let mut trace = String::new();
    let mut pos = 0;
    let mut calls = 0u64;
    let mut total = 0u64;
    let end;
    loop {
        if inflater.needs_input() {
            if pos >= input.len() {
                end = "E";
                break;
            }
            let count = in_chunk.min(input.len() - pos);
            inflater.set_input(&input[pos..pos + count]);
            pos += count;
            write!(trace, "I{count};").unwrap();
        }
        calls += 1;
        let Ok(count) = inflater.inflate(&mut out) else {
            write!(
                trace,
                "X{},{},{};",
                inflater.bytes_read(),
                inflater.bytes_written(),
                inflater.remaining()
            )
            .unwrap();
            end = "X";
            break;
        };
        out_crc.update(&out[..count]);
        total += count as u64;
        write!(trace, "{count},{}", inflater.remaining()).unwrap();
        if inflater.finished() {
            trace.push('F');
        }
        if inflater.needs_dictionary() {
            trace.push('D');
        }
        trace.push(';');
        if trace.len() > 4096 {
            trace_crc.update(trace.as_bytes());
            trace.clear();
        }
        if inflater.finished() {
            end = "F";
            break;
        }
        if inflater.needs_dictionary() {
            end = "D";
            break;
        }
        if calls > 3_000_000 {
            end = "L";
            break;
        }
    }
    trace_crc.update(trace.as_bytes());
    let adler = if end == "D" {
        format!("{:x}", inflater.adler())
    } else {
        "-".to_owned()
    };
    format!(
        "{calls} {:x} {total} {:x} {} {} {} {end} {adler}",
        trace_crc.finish(),
        out_crc.finish(),
        inflater.bytes_read(),
        inflater.bytes_written(),
        inflater.remaining()
    )
}

#[test]
fn inflater_matches_the_images_inflater() {
    let bases = records(&fixture("inflate-bases.bin"));
    let cases = String::from_utf8(fixture("inflate-cases.txt")).unwrap();
    let mut failures = Vec::new();
    let mut count = 0;
    for line in cases.lines() {
        let (case, expected) = line.split_once(" | ").unwrap();
        let fields: Vec<&str> = case.split(' ').collect();
        let base = &bases[fields[1].parse::<usize>().unwrap()];
        let input = mutate(base, fields[5]);
        let in_chunk = fields[3].parse::<usize>().unwrap().min(usize::MAX >> 1);
        let found = run(
            &input,
            if fields[2] == "1" {
                Wrapper::Raw
            } else {
                Wrapper::Zlib
            },
            in_chunk,
            fields[4].parse().unwrap(),
        );
        count += 1;
        if found != expected {
            failures.push(format!("{case}\n java {expected}\n froe {found}"));
        }
    }
    assert!(count > 700, "only {count} cases");
    assert!(
        failures.is_empty(),
        "{} of {count} cases differ:\n{}",
        failures.len(),
        failures[..failures.len().min(8)].join("\n")
    );
}

/// `GenZip.read`: every entry with its fields, then reads of `chunk`
/// bytes, and how the stream ended.
fn read_zip(data: &[u8], chunk: usize) -> String {
    let mut zip = ZipInputStream::new(data);
    let mut result = String::new();
    let mut buffer = vec![0u8; chunk];
    loop {
        let entry = match zip.next_entry() {
            Ok(Some(entry)) => entry,
            Ok(None) => {
                result.push_str("END");
                return result;
            }
            Err(error) => {
                write!(result, "!{}", error.class).unwrap();
                return result;
            }
        };
        let name = entry.name.bytes().fold(String::new(), |mut name, byte| {
            write!(name, "{byte:02x}").unwrap();
            name
        });
        write!(result, "[{name}|{}", entry.method).unwrap();
        let mut crc = Crc32::new();
        let mut total = 0usize;
        let mut reads = 0usize;
        loop {
            match zip.read(&mut buffer) {
                Ok(Some(count)) => {
                    crc.update(&buffer[..count]);
                    total += count;
                    reads += 1;
                }
                Ok(None) => {
                    write!(result, "|{total}|{:x}|{reads}]", crc.finish()).unwrap();
                    break;
                }
                Err(error) => {
                    write!(
                        result,
                        "|{total}|{:x}|{reads}!{}]",
                        crc.finish(),
                        error.class
                    )
                    .unwrap();
                    return result;
                }
            }
        }
    }
}

#[test]
fn zip_input_stream_matches_the_images() {
    let archives = records(&fixture("zip-archives.bin"));
    let cases = String::from_utf8(fixture("zip-cases.txt")).unwrap();
    let mut failures = Vec::new();
    let mut count = 0;
    for line in cases.lines() {
        let (case, expected) = line.split_once(" | ").unwrap();
        let fields: Vec<&str> = case.split(' ').collect();
        let archive = &archives[fields[1].parse::<usize>().unwrap()];
        let input = mutate(archive, fields[3]);
        let found = read_zip(&input, fields[2].parse().unwrap());
        count += 1;
        if found != expected {
            failures.push(format!("{case}\n java {expected}\n froe {found}"));
        }
    }
    assert!(count > 700, "only {count} cases");
    assert!(
        failures.is_empty(),
        "{} of {count} cases differ:\n{}",
        failures.len(),
        failures[..failures.len().min(8)].join("\n")
    );
}
