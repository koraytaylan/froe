//! Step tables of the multi-byte charsets (spec part B, §2.3.4–2.3.17),
//! read from the `trie` and `gb18030` runs of
//! `tests/fixtures/clean-room/wp4b-charsets/MultiByteProbe.java`.
//!
//! For every state a charset's decoder can be in (the initial one, and for
//! the shifting families the states their shifts and escapes reach), the
//! probe decoded every byte sequence the decoder takes as one step and
//! recorded, per byte after a known prefix, what the step does: wait for
//! more input (a row for the next byte follows), map to units, report
//! malformed or unmappable input of some length, or consume a shift or
//! escape. It also recorded, per cell, whether a decoder with no output
//! room reports overflow before anything else. The probe's header
//! describes the row syntax this module parses.
//!
//! Written clean-room; no JDK or prior-port source consulted.

use std::collections::HashMap;

/// What one byte does after a known prefix of a step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Cell {
    /// The step is incomplete: the next byte's row. `full_first`: with no
    /// output room the decoder reports overflow instead of waiting.
    Need { row: u32, full_first: bool },
    /// The step maps to `count` units (one, or two in `units`).
    Map { units: [u16; 2], count: u8 },
    /// Malformed (`malformed`) or unmappable input of `length` bytes at the
    /// step's start; `full_first`: with no output room, overflow instead.
    Error {
        malformed: bool,
        length: u8,
        full_first: bool,
    },
    /// The step is a shift or escape: consumed with no output.
    Shift { full_first: bool },
    /// A GB18030 four-byte form, looked up in the linear table.
    Linear,
}

/// A row: the cells of the 256 next bytes.
pub(super) type Row = [Cell; 256];

/// One charset's step tables.
pub(super) struct Trie {
    rows: Vec<Row>,
    /// Each state's first row, by the probe's state name.
    roots: HashMap<String, u32>,
    /// GB18030's four-byte forms: (first linear index, count, cell), the
    /// cell's code point counting up over the run.
    linear: Vec<(u32, u32, Cell)>,
}

impl Trie {
    /// The row with this index.
    pub(super) fn row(&self, index: u32) -> &Row {
        &self.rows[index as usize]
    }

    /// The first row of the state the probe called `name`.
    ///
    /// # Panics
    ///
    /// If the tables have no such state: a bug in the family's definition.
    pub(super) fn root(&self, name: &str) -> u32 {
        *self
            .roots
            .get(name)
            .unwrap_or_else(|| panic!("no step table for state {name}"))
    }

    /// The cell of GB18030's four-byte form with this linear index.
    pub(super) fn linear(&self, index: u32) -> Cell {
        let at = self.linear.partition_point(|&(first, _, _)| first <= index);
        let (first, count, cell) = self.linear[at - 1];
        assert!(
            index < first + count,
            "linear index {index} outside the table"
        );
        match cell {
            Cell::Map { units, count: 1 } => units_of(code_point(units, 1) + (index - first)),
            Cell::Map { units, count: 2 } => units_of(code_point(units, 2) + (index - first)),
            other => other,
        }
    }

    /// Parses the probe's rows for `charset` from `text`.
    ///
    /// # Panics
    ///
    /// If the text is not well-formed probe output: the data is part of the
    /// crate, so this is a build defect.
    pub(super) fn parse(text: &str, charset: &str) -> Self {
        let prefix = format!("trie/{charset}/");
        let linear_prefix = format!("linear/{charset}/");
        // First pass: every row's place ("state/pathhex") and token text.
        let mut places: Vec<(&str, &str)> = Vec::new();
        let mut linear = Vec::new();
        // Every charset's row texts, for rows written "~<place>": the same
        // text as the row at that place (of another charset).
        let mut texts: HashMap<&str, &str> = HashMap::new();
        for line in text.lines() {
            let mut fields = line.split('\t');
            let (Some(id), Some(_), Some(result)) = (fields.next(), fields.next(), fields.next())
            else {
                continue;
            };
            if let Some(place) = id.strip_prefix("trie/") {
                texts.insert(place, result);
            }
            if let Some(place) = id.strip_prefix(&prefix) {
                let result = match result.strip_prefix('~') {
                    Some(earlier) => texts
                        .get(earlier)
                        .unwrap_or_else(|| panic!("{id} refers to unknown {earlier}")),
                    None => result,
                };
                places.push((place, result));
            } else if let Some(first) = id.strip_prefix(&linear_prefix) {
                let (count, token) = result
                    .split_once(' ')
                    .unwrap_or_else(|| panic!("linear row {line}"));
                let first: u32 = first.parse().expect("a linear index");
                let count: u32 = count.parse().expect("a run length");
                linear.push((first, count, parse_cell(token, &HashMap::new(), "")));
            }
        }
        assert!(!places.is_empty(), "no step tables for {charset}");
        let mut index: HashMap<&str, u32> = HashMap::new();
        let mut aliases: Vec<(&str, &str)> = Vec::new();
        let mut next = 0;
        for &(place, result) in &places {
            if let Some(target) = result.strip_prefix('=') {
                aliases.push((place, target));
            } else {
                index.insert(place, next);
                next += 1;
            }
        }
        for (place, target) in aliases {
            let row = *index
                .get(target)
                .unwrap_or_else(|| panic!("{charset}: {place} refers to unknown {target}"));
            index.insert(place, row);
        }
        let mut rows = Vec::with_capacity(next as usize);
        for &(place, result) in &places {
            if result.starts_with('=') {
                continue;
            }
            rows.push(parse_row(result, place, &index));
        }
        let mut roots = HashMap::new();
        for (&place, &row) in &index {
            if let Some(state) = place.strip_suffix('/') {
                roots.insert(state.to_owned(), row);
            }
        }
        Self {
            rows,
            roots,
            linear,
        }
    }
}

/// The code point of one unit or a surrogate pair.
fn code_point(units: [u16; 2], count: u8) -> u32 {
    if count == 1 {
        u32::from(units[0])
    } else {
        0x1_0000 + ((u32::from(units[0]) - 0xD800) << 10) + (u32::from(units[1]) - 0xDC00)
    }
}

/// The mapped cell of a code point (as the probe's runs count: a value
/// below 0x10000 is one unit, surrogates included).
fn units_of(point: u32) -> Cell {
    if point < 0x1_0000 {
        Cell::Map {
            units: [point as u16, 0],
            count: 1,
        }
    } else {
        let offset = point - 0x1_0000;
        Cell::Map {
            units: [
                0xD800 + (offset >> 10) as u16,
                0xDC00 + (offset & 0x3FF) as u16,
            ],
            count: 2,
        }
    }
}

/// Parses one row at `place` ("state/pathhex").
fn parse_row(text: &str, place: &str, index: &HashMap<&str, u32>) -> Row {
    let (state, path) = place.split_once('/').expect("a place is state/path");
    let mut row = [Cell::Linear; 256];
    let mut at = 0;
    for token in text.split(' ') {
        let (cell, count, counting) = split_run(token);
        let child = |byte: usize| format!("{state}/{path}{byte:02x}");
        for k in 0..count {
            assert!(at < 256, "row {place} is longer than 256 cells");
            let mut parsed = parse_cell(cell, index, &child(at));
            if counting && k > 0 {
                let Cell::Map { units, count } = parsed else {
                    panic!("row {place}: a counting run of {cell}");
                };
                parsed = units_of(code_point(units, count) + k);
            }
            row[at] = parsed;
            at += 1;
        }
    }
    assert_eq!(at, 256, "row {place} has {at} cells");
    row
}

/// Splits a token into its cell and run: `tok*n` (n equal cells) or
/// `tok+n` (n mapped cells counting up).
fn split_run(token: &str) -> (&str, u32, bool) {
    let digits = token.len() - token.bytes().rev().take_while(u8::is_ascii_digit).count();
    if digits > 0 && digits < token.len() {
        let marker = token.as_bytes()[digits - 1];
        if marker == b'*' || marker == b'+' {
            let count = token[digits..].parse().expect("a run length");
            return (&token[..digits - 1], count, marker == b'+');
        }
    }
    (token, 1, false)
}

/// Parses one cell; `child` is the place of the row a `>` cell without a
/// reference leads to.
fn parse_cell(token: &str, index: &HashMap<&str, u32>, child: &str) -> Cell {
    let (body, reference) = match token.split_once('@') {
        Some((body, reference)) => (body, Some(reference)),
        None => (token, None),
    };
    let full_first = body.contains('!');
    // The probe found no cell whose squeezed or ended decode differs from
    // the rules the driver applies ("?[...]", "e[...]") and no other step
    // ("x[...]"); such a cell would need modelling first.
    assert!(!body.contains('['), "unexpected cell {token}");
    let base = body.trim_end_matches('!');
    match base.as_bytes().first() {
        Some(b'>') => {
            let target = reference.unwrap_or(child);
            let row = *index
                .get(target)
                .unwrap_or_else(|| panic!("no row {target}"));
            Cell::Need { row, full_first }
        }
        Some(b'm' | b'u') => Cell::Error {
            malformed: base.starts_with('m'),
            length: base[1..].parse().unwrap_or_else(|_| panic!("cell {token}")),
            full_first,
        },
        Some(b's') if base == "s" => Cell::Shift { full_first },
        Some(b'L') if base == "L" => Cell::Linear,
        _ => {
            let unit = |at: usize| {
                u16::from_str_radix(&base[at..at + 4], 16)
                    .unwrap_or_else(|_| panic!("cell {token}"))
            };
            match base.len() {
                4 => Cell::Map {
                    units: [unit(0), 0],
                    count: 1,
                },
                8 => Cell::Map {
                    units: [unit(0), unit(4)],
                    count: 2,
                },
                _ => panic!("cell {token}"),
            }
        }
    }
}
