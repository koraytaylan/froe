//! The Thai iterator's word list, `thai-words.txt`, as a trie.
//!
//! The list is the word set of the image's `thai_dict` resource, which the
//! owner allows froe to carry as data (licence:
//! `LICENSES/thai-dictionary.txt`); `extract-thai-words.py` in the probe
//! corpus wrote it.
//!
//! Written clean-room; no JDK or prior-port source consulted.

use std::sync::OnceLock;

/// The words, as a trie over code points.
#[derive(Debug)]
pub(super) struct Dictionary {
    /// Each node's children, `(code point, node)` ascending; node 0 is the
    /// root.
    children: Vec<Vec<(u32, u32)>>,
    /// Whether a word ends at each node.
    word_ends: Vec<bool>,
    /// Every code point some word contains, ascending.
    alphabet: Vec<u32>,
}

static DICTIONARY: OnceLock<Dictionary> = OnceLock::new();

pub(super) fn dictionary() -> &'static Dictionary {
    DICTIONARY.get_or_init(|| Dictionary::parse(include_str!("thai-words.txt")))
}

impl Dictionary {
    fn parse(text: &str) -> Self {
        let mut dictionary = Self {
            children: vec![Vec::new()],
            word_ends: vec![false],
            alphabet: Vec::new(),
        };
        for word in text.lines().filter(|line| !line.starts_with('#')) {
            let mut node = 0;
            for point in word.chars().map(u32::from) {
                node = dictionary.child_or_insert(node, point);
                dictionary.alphabet.push(point);
            }
            assert_ne!(node, 0, "thai-words.txt holds an empty word");
            dictionary.word_ends[node as usize] = true;
        }
        dictionary.alphabet.sort_unstable();
        dictionary.alphabet.dedup();
        dictionary
    }

    fn child_or_insert(&mut self, node: u32, point: u32) -> u32 {
        let children = &self.children[node as usize];
        match children.binary_search_by_key(&point, |&(label, _)| label) {
            Ok(at) => children[at].1,
            Err(at) => {
                let child = self.children.len() as u32;
                self.children[node as usize].insert(at, (point, child));
                self.children.push(Vec::new());
                self.word_ends.push(false);
                child
            }
        }
    }

    /// The node `point` leads to from `node`, if any word goes on that way.
    pub(super) fn child(&self, node: u32, point: u32) -> Option<u32> {
        let children = &self.children[node as usize];
        children
            .binary_search_by_key(&point, |&(label, _)| label)
            .ok()
            .map(|at| children[at].1)
    }

    pub(super) const ROOT: u32 = 0;

    /// Whether a word ends at `node`.
    pub(super) fn is_word_end(&self, node: u32) -> bool {
        self.word_ends[node as usize]
    }

    /// Whether some word contains `point`.
    pub(super) fn in_alphabet(&self, point: u32) -> bool {
        self.alphabet.binary_search(&point).is_ok()
    }
}
