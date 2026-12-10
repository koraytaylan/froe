//! The word iterators' character classes and automata, parsed once from
//! `word-break.txt`.
//!
//! Written clean-room; no JDK or prior-port source consulted.

use std::sync::OnceLock;

/// A deterministic automaton over character classes, row-major.
#[derive(Debug)]
pub(super) struct Automaton {
    pub(super) start: u8,
    /// The non-accepting state every transition of which loops.
    pub(super) dead: u8,
    columns: usize,
    accepting: Vec<bool>,
    next: Vec<u8>,
}

impl Automaton {
    /// The state after `state` reads a code point of class `class`.
    pub(super) fn step(&self, state: u8, class: u8) -> u8 {
        self.next[usize::from(state) * self.columns + usize::from(class)]
    }

    pub(super) fn accepts(&self, state: u8) -> bool {
        self.accepting[usize::from(state)]
    }
}

/// Everything `word-break.txt` holds.
#[derive(Debug)]
pub(super) struct Tables {
    /// Base class runs: `(first code point, class)`, ascending from 0.
    root_classes: Vec<(u32, u8)>,
    /// Thai class runs, the same way; the classes are the Thai
    /// automaton's columns.
    thai_classes: Vec<(u32, u8)>,
    pub(super) root: Automaton,
    pub(super) thai: Automaton,
    /// The Thai automaton's named states and classes (`k` lines).
    pub(super) thai_names: ThaiNames,
}

/// The states and classes of the Thai automaton that the dictionary
/// division refers to by name.
#[derive(Debug, Default)]
pub(super) struct ThaiNames {
    /// The state after one or more code points that never join a word
    /// before them (marks, format characters) at the start.
    pub(super) start_after_extend: u8,
    /// The state inside a run of dictionary letters.
    pub(super) dictionary_run: u8,
    /// The accepting state of a whole `ฯลฯ` token.
    pub(super) token: u8,
    /// The classes that extend whatever precedes them.
    pub(super) extend: Vec<u8>,
    /// The classes that, read right after `ฯ` that follows a dictionary
    /// letter, make the scan divide its run.
    pub(super) trigger: Vec<u8>,
}

static TABLES: OnceLock<Tables> = OnceLock::new();

pub(super) fn tables() -> &'static Tables {
    TABLES.get_or_init(|| Tables::parse(include_str!("word-break.txt")))
}

fn number(field: &str) -> u8 {
    field.parse().expect("word-break.txt holds small numbers")
}

fn run_class(runs: &[(u32, u8)], point: u32) -> u8 {
    let at = runs.partition_point(|&(first, _)| first <= point);
    runs[at - 1].1
}

impl Tables {
    fn parse(text: &str) -> Self {
        let mut root_classes = Vec::new();
        let mut thai_classes = Vec::new();
        let mut root_rows: Vec<Vec<u8>> = Vec::new();
        let mut thai_rows: Vec<Vec<u8>> = Vec::new();
        let mut names = Vec::new();
        for line in text.lines().filter(|line| !line.starts_with('#')) {
            let fields: Vec<&str> = line.split(' ').collect();
            match fields[..] {
                ["c", first, class] => root_classes.push((hex(first), number(class))),
                ["t", first, class] => thai_classes.push((hex(first), number(class))),
                ["r", ..] => root_rows.push(fields[1..].iter().map(|f| number(f)).collect()),
                ["h", ..] => thai_rows.push(fields[1..].iter().map(|f| number(f)).collect()),
                ["k", name, ..] => names.push((name, fields[2..].to_vec())),
                _ => panic!("word-break.txt: unreadable line {line:?}"),
            }
        }
        let values_of = |wanted: &str| -> Vec<u8> {
            names
                .iter()
                .find(|(name, _)| *name == wanted)
                .unwrap_or_else(|| panic!("word-break.txt names no {wanted}"))
                .1
                .iter()
                .map(|f| number(f))
                .collect()
        };
        let root = automaton(
            &root_rows,
            values_of("root.start")[0],
            values_of("root.dead")[0],
        );
        let thai = automaton(
            &thai_rows,
            values_of("thai.start")[0],
            values_of("thai.dead")[0],
        );
        let thai_names = ThaiNames {
            start_after_extend: values_of("thai.start-after-extend")[0],
            dictionary_run: values_of("thai.dictionary-run")[0],
            token: values_of("thai.token")[0],
            extend: values_of("thai.extend"),
            trigger: values_of("thai.trigger"),
        };
        assert_eq!(root_classes.first().map(|run| run.0), Some(0));
        assert_eq!(thai_classes.first().map(|run| run.0), Some(0));
        Self {
            root_classes,
            thai_classes,
            root,
            thai,
            thai_names,
        }
    }

    /// The base class of a code point.
    pub(super) fn root_class(&self, point: u32) -> u8 {
        run_class(&self.root_classes, point)
    }

    /// The Thai class of a code point.
    pub(super) fn thai_class(&self, point: u32) -> u8 {
        run_class(&self.thai_classes, point)
    }
}

fn hex(field: &str) -> u32 {
    u32::from_str_radix(field, 16).expect("word-break.txt holds hex code points")
}

/// Rows are `ACCEPTING NEXT...`, one per state in order.
fn automaton(rows: &[Vec<u8>], start: u8, dead: u8) -> Automaton {
    let columns = rows[0].len() - 1;
    let mut accepting = Vec::with_capacity(rows.len());
    let mut next = Vec::with_capacity(rows.len() * columns);
    for row in rows {
        assert_eq!(row.len(), columns + 1, "word-break.txt: a short row");
        accepting.push(row[0] == 1);
        next.extend_from_slice(&row[1..]);
    }
    assert!(next.iter().all(|&state| usize::from(state) < rows.len()));
    Automaton {
        start,
        dead,
        columns,
        accepting,
        next,
    }
}
