//! `HyphenationTree`: Liang's patterns in a ternary tree, character
//! classes, the exception list, and `hyphenate`.

use std::collections::HashMap;

use super::super::super::super::error::JavaException;
use super::ternary::{TernaryTree, Vector, load, store, to_char};

/// One item of a hyphenated exception: text, or a `Hyphen`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ExceptionItem {
    /// A `String`.
    Text(Vec<u16>),
    /// A `Hyphen`; only its no-break text is ever read.
    Hyphen {
        /// `Hyphen.noBreak`.
        no_break: Option<Vec<u16>>,
    },
}

/// `HyphenationTree`.
pub(crate) struct HyphenationTree {
    tree: TernaryTree,
    values: Vector<i8>,
    stop_list: HashMap<Vec<u16>, Vec<ExceptionItem>>,
    class_map: TernaryTree,
    interletter_values: TernaryTree,
}

impl HyphenationTree {
    /// `new HyphenationTree()`.
    pub(super) fn new() -> Self {
        let mut values = Vector::new();
        values.alloc(1);
        Self {
            tree: TernaryTree::new(),
            values,
            stop_list: HashMap::new(),
            class_map: TernaryTree::new(),
            interletter_values: TernaryTree::new(),
        }
    }

    /// The end of `loadPatterns`: every tree trimmed.
    pub(super) fn finish(&mut self) -> Result<(), JavaException> {
        self.tree.trim_to_size()?;
        self.values.trim_to_size();
        self.class_map.trim_to_size()?;
        self.interletter_values = TernaryTree::new();
        Ok(())
    }

    /// `packValues(values)`: two digits a byte, high nibble first, each
    /// digit stored plus one, zero-terminated.
    fn pack_values(&mut self, values: &[u16]) -> Result<usize, JavaException> {
        let count = values.len();
        let size = if count & 1 == 1 {
            (count >> 1) + 2
        } else {
            (count >> 1) + 1
        };
        let offset = self.values.alloc(size);
        for (index, &unit) in values.iter().enumerate() {
            let slot = (index >> 1) + offset;
            #[allow(clippy::cast_possible_truncation)]
            let value = ((i32::from(unit) - 0x30 + 1) & 0x0F) as i8;
            if index & 1 == 1 {
                let packed = load(&self.values.array, slot)? | value;
                store(&mut self.values.array, slot, packed)?;
            } else {
                #[allow(clippy::cast_possible_truncation)]
                let packed = (i32::from(value) << 4) as i8;
                store(&mut self.values.array, slot, packed)?;
            }
        }
        store(&mut self.values.array, size - 1 + offset, 0)?;
        Ok(offset)
    }

    /// `getValues(k)`, with its sign-extending `>>>` on a byte: digits seven
    /// and up in the high nibble come out negative.
    fn get_values(&self, at: u16) -> Result<Vec<i8>, JavaException> {
        let mut units: Vec<u16> = Vec::new();
        let mut index = usize::from(at);
        let mut value = self.values.get(index)?;
        index += 1;
        while value != 0 {
            #[allow(clippy::cast_sign_loss)]
            let high = ((i32::from(value) as u32) >> 4) as i32;
            units.push(to_char(i64::from(high - 1)));
            let low = to_char(i64::from(i32::from(value) & 0x0F));
            if low == 0 {
                break;
            }
            units.push(low.wrapping_sub(1));
            value = self.values.get(index)?;
            index += 1;
        }
        #[allow(clippy::cast_possible_truncation)]
        Ok(units.into_iter().map(|unit| unit as i8).collect())
    }

    /// `searchPatterns(word, index, il)`.
    fn search_patterns(
        &self,
        word: &[u16],
        index: usize,
        levels: &mut [i8],
    ) -> Result<(), JavaException> {
        let tree = &self.tree;
        let mut at = index;
        let mut unit = load(word, at)?;
        let mut node = tree.root;
        while node > 0 && usize::from(node) < tree.sc.len() {
            let position = usize::from(node);
            if tree.sc[position] == 0xFFFF {
                if compare_prefix(word, at, &tree.kv.array, usize::from(tree.lo[position]))? == 0 {
                    self.raise(tree.eq[position], index, levels)?;
                }
                return Ok(());
            }
            let difference = i32::from(unit) - i32::from(tree.sc[position]);
            if difference == 0 {
                if unit == 0 {
                    break;
                }
                at += 1;
                unit = load(word, at)?;
                node = tree.eq[position];
                let mut probe = node;
                while probe > 0 && usize::from(probe) < tree.sc.len() {
                    let probe_at = usize::from(probe);
                    if tree.sc[probe_at] == 0xFFFF {
                        break;
                    }
                    if tree.sc[probe_at] == 0 {
                        self.raise(tree.eq[probe_at], index, levels)?;
                        break;
                    }
                    probe = tree.lo[probe_at];
                }
            } else {
                node = if difference < 0 {
                    tree.lo[position]
                } else {
                    tree.hi[position]
                };
            }
        }
        Ok(())
    }

    /// Raises `levels` from `index` on to a pattern's values.
    fn raise(&self, values_at: u16, index: usize, levels: &mut [i8]) -> Result<(), JavaException> {
        for (offset, value) in self.get_values(values_at)?.into_iter().enumerate() {
            let at = index + offset;
            if at < levels.len() && value > levels[at] {
                levels[at] = value;
            }
        }
        Ok(())
    }

    /// `hyphenate(w, offset, len, remainCharCount, pushCharCount)`: the
    /// hyphenation points of the term, bracketed by zero and the letter
    /// count, or `None`.
    pub(crate) fn hyphenate(
        &self,
        term: &[u16],
        remain: usize,
        push: usize,
    ) -> Result<Option<Vec<i32>>, JavaException> {
        let total = term.len();
        let mut word = vec![0_u16; total + 3];
        let mut ignored = 0;
        let mut letters = total;
        let mut end_of_letters = false;
        for index in 1..=total {
            let key = [term[index - 1], 0];
            let class = self.class_map.find(&key, 0)?;
            if class < 0 {
                if index == 1 + ignored {
                    ignored += 1;
                } else {
                    end_of_letters = true;
                }
                letters -= 1;
            } else if end_of_letters {
                return Ok(None);
            } else {
                word[index - ignored] = to_char(i64::from(class));
            }
        }
        if letters < remain + push {
            return Ok(None);
        }
        let mut result = vec![0_i32; letters + 1];
        let mut found = 0;
        let offset = |value: usize| i32::try_from(value + ignored).unwrap_or(i32::MAX);
        if let Some(items) = self.stop_list.get(&word[1..=letters]) {
            let mut position = 0;
            for item in items {
                if let ExceptionItem::Text(text) = item {
                    position += text.len();
                    if position >= remain && position + push < letters {
                        store(&mut result, found, offset(position))?;
                        found += 1;
                    }
                }
            }
        } else {
            word[0] = u16::from(b'.');
            word[letters + 1] = u16::from(b'.');
            word[letters + 2] = 0;
            let mut levels = vec![0_i8; letters + 3];
            for index in 0..=letters {
                self.search_patterns(&word, index, &mut levels)?;
            }
            for index in 0..letters {
                if levels[index + 1] & 1 == 1 && index >= remain && index + push <= letters {
                    store(&mut result, found, offset(index))?;
                    found += 1;
                }
            }
        }
        if found == 0 {
            return Ok(None);
        }
        let mut points = Vec::with_capacity(found + 2);
        points.push(0);
        points.extend_from_slice(&result[..found]);
        points.push(i32::try_from(letters).unwrap_or(i32::MAX));
        Ok(Some(points))
    }

    /// `addClass(chargroup)`: every unit of the group maps to its first.
    pub(super) fn add_class(&mut self, group: &[u16]) -> Result<(), JavaException> {
        let Some(&equivalent) = group.first() else {
            return Ok(());
        };
        for &unit in group {
            self.class_map.insert_units(&[unit, 0], 0, equivalent)?;
        }
        Ok(())
    }

    /// `addException(word, hyphenatedword)`.
    pub(super) fn add_exception(&mut self, word: Vec<u16>, items: Vec<ExceptionItem>) {
        self.stop_list.insert(word, items);
    }

    /// `addPattern(pattern, ivalue)`: the packed values shared between
    /// patterns with equal ones.
    pub(super) fn add_pattern(
        &mut self,
        pattern: &[u16],
        interletter: &[u16],
    ) -> Result<(), JavaException> {
        let mut at = self.interletter_values.find_string(interletter)?;
        if at <= 0 {
            let packed = self.pack_values(interletter)?;
            at = i32::try_from(packed).unwrap_or(i32::MAX);
            self.interletter_values
                .insert_string(interletter, to_char(i64::from(at)))?;
        }
        self.tree.insert_string(pattern, to_char(i64::from(at)))
    }
}

/// `hstrcmp(s, si, t, ti)`: zero when `t` is a prefix of `s`.
fn compare_prefix(
    word: &[u16],
    mut at: usize,
    keys: &[u16],
    mut key_at: usize,
) -> Result<i32, JavaException> {
    loop {
        let (left, right) = (load(word, at)?, load(keys, key_at)?);
        if left != right {
            if right == 0 {
                return Ok(0);
            }
            return Ok(i32::from(left) - i32::from(right));
        }
        if left == 0 {
            return Ok(0);
        }
        at += 1;
        key_at += 1;
    }
}
