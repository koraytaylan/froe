//! `MappingCharFilter` and its factory (`analysis/charfilter/` of Lucene
//! 4.7.2), with `NormalizeCharMap` and `RollingCharBuffer`.
//!
//! Lucene stores the map in an FST, but all the filter asks of it is the
//! longest key that prefixes the input, and it reads one unit ahead only
//! while the FST arc it stands on has targets — exactly what a trie whose
//! nodes know their children answers, so the trie stands in for the FST.
//! The rule file format and the rule pattern's matching are in
//! `mapping_rules`.

use std::collections::BTreeMap;
use std::sync::Arc;

use super::super::arguments::Arguments;
use super::super::error::{AnalysisError, AnalysisResult, JavaException};
use super::super::factory::CharFilterFactory;
use super::super::image_files::{HostDependent, file_exists};
use super::super::reader::{CharStream, OffsetCorrections, chain_correction};
use super::super::resources::ResourceLoader;
use super::super::version::Version;
use super::super::word_lists::{get_lines, split_file_names};
use super::mapping_rules::{parse_rule, quoted};

/// A trie node of the map.
#[derive(Default)]
struct Node {
    children: BTreeMap<u16, usize>,
    output: Option<Vec<u16>>,
}

/// `NormalizeCharMap`: the keys' trie, built from `Builder`'s sorted pairs.
#[derive(Default)]
pub(crate) struct NormalizeCharMap {
    nodes: Vec<Node>,
}

impl NormalizeCharMap {
    /// `Builder.build()` over the pairs; `None` when there are none, which
    /// is when the FST builder returns `null`.
    fn build(pairs: &BTreeMap<Vec<u16>, Vec<u16>>) -> Option<Self> {
        if pairs.is_empty() {
            return None;
        }
        let mut map = Self {
            nodes: vec![Node::default()],
        };
        for (key, value) in pairs {
            let mut node = 0;
            for &unit in key {
                let next = map.nodes.len();
                node = *map.nodes[node].children.entry(unit).or_insert(next);
                if node == next {
                    map.nodes.push(Node::default());
                }
            }
            map.nodes[node].output = Some(value.clone());
        }
        Some(map)
    }

    /// The child of `node` along `unit`.
    fn child(&self, node: usize, unit: u16) -> Option<usize> {
        self.nodes[node].children.get(&unit).copied()
    }
}

/// `ArrayUtil.oversize(minimum, 2)` on a 64-bit JVM.
fn oversize_chars(minimum: usize) -> usize {
    let extra = (minimum >> 3).max(3);
    (minimum + extra + 3) & 0x7fff_fffc
}

/// `RollingCharBuffer`: a ring over the input that keeps what has not been
/// freed, growing when full.
struct RollingCharBuffer {
    buffer: Vec<u16>,
    next_write: usize,
    next_position: i32,
    count: usize,
    end: bool,
}

impl RollingCharBuffer {
    fn new() -> Self {
        Self {
            buffer: vec![0; 512],
            next_write: 0,
            next_position: 0,
            count: 0,
            end: false,
        }
    }

    /// `get(pos)`: the unit at an absolute position, reading the next
    /// chunk when `pos` is the next unread one; `None` is Java's `-1`.
    fn get(&mut self, position: i32, input: &mut dyn CharStream) -> AnalysisResult<Option<u16>> {
        if position != self.next_position {
            let back = (self.next_position - position) as usize;
            let index = if self.next_write >= back {
                self.next_write - back
            } else {
                self.next_write + self.buffer.len() - back
            };
            return Ok(Some(self.buffer[index]));
        }
        if self.end {
            return Ok(None);
        }
        if self.count == self.buffer.len() {
            let mut grown = vec![0u16; oversize_chars(1 + self.count)];
            let tail = self.buffer.len() - self.next_write;
            grown[..tail].copy_from_slice(&self.buffer[self.next_write..]);
            grown[tail..self.buffer.len()].copy_from_slice(&self.buffer[..self.next_write]);
            self.next_write = self.buffer.len();
            self.buffer = grown;
        }
        if self.next_write == self.buffer.len() {
            self.next_write = 0;
        }
        let to_read = self.buffer.len() - self.count.max(self.next_write);
        let Some(read) =
            input.read(&mut self.buffer[self.next_write..self.next_write + to_read])?
        else {
            self.end = true;
            return Ok(None);
        };
        let unit = self.buffer[self.next_write];
        self.next_write += read;
        self.count += read;
        self.next_position += read as i32;
        Ok(Some(unit))
    }

    /// `freeBefore(pos)`.
    fn free_before(&mut self, position: i32) {
        self.count = (self.next_position - position) as usize;
    }
}

/// `MappingCharFilter`.
pub(crate) struct MappingCharFilter {
    input: Box<dyn CharStream>,
    map: Arc<NormalizeCharMap>,
    buffer: RollingCharBuffer,
    replacement: Option<Vec<u16>>,
    replacement_pointer: usize,
    input_offset: i32,
    corrections: OffsetCorrections,
}

impl MappingCharFilter {
    fn new(map: Arc<NormalizeCharMap>, input: Box<dyn CharStream>) -> Self {
        Self {
            input,
            map,
            buffer: RollingCharBuffer::new(),
            replacement: None,
            replacement_pointer: 0,
            input_offset: 0,
            corrections: OffsetCorrections::default(),
        }
    }

    /// The longest key at the current input offset: its length and output.
    fn longest_match(&mut self, first: u16) -> AnalysisResult<Option<(i32, Vec<u16>)>> {
        let Some(mut node) = self.map.child(0, first) else {
            return Ok(None);
        };
        let mut found = None;
        let mut lookahead = 1;
        loop {
            if let Some(output) = &self.map.nodes[node].output {
                found = Some((lookahead, output.clone()));
            }
            if self.map.nodes[node].children.is_empty() {
                break;
            }
            let Some(unit) = self
                .buffer
                .get(self.input_offset + lookahead, self.input.as_mut())?
            else {
                break;
            };
            let Some(next) = self.map.child(node, unit) else {
                break;
            };
            node = next;
            lookahead += 1;
        }
        Ok(found)
    }

    /// Records a match's length change in the correction map.
    fn record(&mut self, matched: i32, replaced: i32) {
        let difference = matched - replaced;
        if difference == 0 {
            return;
        }
        let previous = self.corrections.last_cumulative_difference();
        if difference > 0 {
            self.corrections.add(
                self.input_offset - difference - previous,
                previous + difference,
            );
        } else {
            let output_start = self.input_offset - previous;
            for extra in 0..-difference {
                self.corrections
                    .add(output_start + extra, previous - extra - 1);
            }
        }
    }

    /// `read()`.
    fn read_one(&mut self) -> AnalysisResult<Option<u16>> {
        loop {
            if let Some(replacement) = &self.replacement
                && self.replacement_pointer < replacement.len()
            {
                let unit = replacement[self.replacement_pointer];
                self.replacement_pointer += 1;
                return Ok(Some(unit));
            }
            let first = self.buffer.get(self.input_offset, self.input.as_mut())?;
            let matched = match first {
                Some(unit) => self.longest_match(unit)?,
                None => None,
            };
            let Some((length, output)) = matched else {
                if first.is_some() {
                    self.input_offset += 1;
                    self.buffer.free_before(self.input_offset);
                }
                return Ok(first);
            };
            self.input_offset += length;
            self.record(length, output.len() as i32);
            self.replacement = Some(output);
            self.replacement_pointer = 0;
        }
    }
}

impl CharStream for MappingCharFilter {
    fn read(&mut self, buffer: &mut [u16]) -> AnalysisResult<Option<usize>> {
        let mut count = 0;
        for slot in buffer.iter_mut() {
            let Some(unit) = self.read_one()? else {
                break;
            };
            *slot = unit;
            count += 1;
        }
        Ok((count > 0).then_some(count))
    }

    fn read_unit(&mut self) -> AnalysisResult<Option<u16>> {
        self.read_one()
    }

    fn correct_offset(&self, offset: i32) -> i32 {
        chain_correction(self.corrections.correct(offset), self.input.as_ref())
    }

    fn close(&mut self) -> AnalysisResult<()> {
        self.input.close()
    }
}

/// `MappingCharFilterFactory`.
pub(crate) struct MappingCharFilterFactory {
    mapping: Option<String>,
    map: Option<Arc<NormalizeCharMap>>,
}

impl MappingCharFilterFactory {
    /// `MappingCharFilterFactory(args)`.
    pub(crate) fn construct(
        arguments: &mut Arguments,
        _version: Version,
    ) -> Result<Box<dyn CharFilterFactory>, JavaException> {
        let mapping = arguments.get("mapping");
        arguments.ensure_consumed()?;
        Ok(Box::new(Self { mapping, map: None }))
    }
}

/// The files `inform` reads. Java reads `mapping` whole when
/// `new File(mapping).exists()`, and split at commas otherwise. The two
/// agree unless splitting changes the name, and then the image's file
/// system decides ([`file_exists`]).
fn mapping_files(mapping: &str) -> AnalysisResult<Vec<String>> {
    let files: Vec<String> = split_file_names(mapping)
        .iter()
        .map(|file| super::super::java::trim_str(file).to_owned())
        .collect();
    if files.len() == 1 && files[0] == mapping {
        return Ok(files);
    }
    let units: Vec<u16> = mapping.encode_utf16().collect();
    match file_exists(&units) {
        Ok(true) => Ok(vec![mapping.to_owned()]),
        Ok(false) => Ok(files),
        Err(HostDependent(path)) => Err(AnalysisError::Unsupported(format!(
            "whether {mapping} exists: {path} is on the deployment's file system rather than in the JDK or the bundles the image ships"
        ))),
    }
}

impl CharFilterFactory for MappingCharFilterFactory {
    fn create(&self, input: Box<dyn CharStream>) -> AnalysisResult<Box<dyn CharStream>> {
        Ok(match &self.map {
            Some(map) => Box::new(MappingCharFilter::new(Arc::clone(map), input)),
            None => input,
        })
    }

    fn inform(&mut self, loader: &ResourceLoader<'_>) -> AnalysisResult<()> {
        let Some(mapping) = &self.mapping else {
            return Ok(());
        };
        let mut lines = Vec::new();
        for file in mapping_files(mapping)? {
            lines.extend(get_lines(loader, &file)?);
        }
        let mut pairs: BTreeMap<Vec<u16>, Vec<u16>> = BTreeMap::new();
        for line in &lines {
            let (key, value) = parse_rule(line, mapping)?;
            if key.is_empty() {
                return Err(
                    JavaException::illegal_argument("cannot match the empty string").into(),
                );
            }
            if pairs.contains_key(&key) {
                return Err(JavaException::with_units(
                    "java.lang.IllegalArgumentException",
                    &quoted("match \"", &key, "\" was already added"),
                )
                .into());
            }
            pairs.insert(key, value);
        }
        self.map = NormalizeCharMap::build(&pairs).map(Arc::new);
        Ok(())
    }

    fn is_resource_loader_aware(&self) -> bool {
        true
    }
}
