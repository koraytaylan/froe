//! `TernaryTree` and `CharVector`: FOP's ternary search tree over `char`
//! arrays, with its 16-bit node pointers, block-wise growth and the
//! balancing and compaction `trimToSize` does.

use super::super::super::super::error::JavaException;
use std::cmp::Ordering;

/// `TernaryTree.BLOCK_SIZE` and the vectors' default block size.
pub(super) const BLOCK_SIZE: usize = 2048;

/// The `sc` mark of a compressed branch.
const COMPRESSED: u16 = 0xFFFF;

/// `ArrayIndexOutOfBoundsException` for `index` into `length`.
pub(super) fn out_of_bounds(index: usize, length: usize) -> JavaException {
    JavaException::array_index_out_of_bounds(format!(
        "Index {index} out of bounds for length {length}"
    ))
}

/// `array[index]`, throwing as Java does.
pub(super) fn load<Value: Copy>(array: &[Value], index: usize) -> Result<Value, JavaException> {
    array
        .get(index)
        .copied()
        .ok_or_else(|| out_of_bounds(index, array.len()))
}

/// `array[index] = value`, throwing as Java does.
pub(super) fn store<Value>(
    array: &mut [Value],
    index: usize,
    value: Value,
) -> Result<(), JavaException> {
    let length = array.len();
    let slot = array
        .get_mut(index)
        .ok_or_else(|| out_of_bounds(index, length))?;
    *slot = value;
    Ok(())
}

/// `(char) value`: the low sixteen bits.
pub(super) const fn to_char(value: i64) -> u16 {
    value as u16
}

/// `CharVector` (and, over bytes, `ByteVector`): an array grown one block
/// at a time, `alloc` reserving a run at its end.
#[derive(Clone)]
pub(super) struct Vector<Value> {
    block_size: usize,
    /// `getArray()`.
    pub(super) array: Vec<Value>,
    length: usize,
}

impl<Value: Copy + Default> Vector<Value> {
    /// `new CharVector()`.
    pub(super) fn new() -> Self {
        Self {
            block_size: BLOCK_SIZE,
            array: vec![Value::default(); BLOCK_SIZE],
            length: 0,
        }
    }

    /// `alloc(size)`: the index of `size` fresh slots, the array grown by
    /// one block when they reach its end — only one, as in Java.
    pub(super) fn alloc(&mut self, size: usize) -> usize {
        let index = self.length;
        let capacity = self.array.len();
        if self.length + size >= capacity {
            self.array
                .resize(capacity + self.block_size, Value::default());
        }
        self.length += size;
        index
    }

    /// `get(index)`.
    pub(super) fn get(&self, index: usize) -> Result<Value, JavaException> {
        load(&self.array, index)
    }

    /// `trimToSize()`.
    pub(super) fn trim_to_size(&mut self) {
        if self.length < self.array.len() {
            self.array.truncate(self.length);
        }
    }
}

/// `strlen(a, start)`: units up to the end or the first zero.
pub(super) fn string_length(array: &[u16], start: usize) -> usize {
    array
        .get(start..)
        .map_or(0, |rest| rest.iter().take_while(|&&unit| unit != 0).count())
}

/// `strcmp(a, startA, b, startB)` over zero-terminated runs.
pub(super) fn compare(
    left: &[u16],
    mut left_at: usize,
    right: &[u16],
    mut right_at: usize,
) -> Result<i32, JavaException> {
    loop {
        let (a, b) = (load(left, left_at)?, load(right, right_at)?);
        if a != b {
            return Ok(i32::from(a) - i32::from(b));
        }
        if a == 0 {
            return Ok(0);
        }
        left_at += 1;
        right_at += 1;
    }
}

/// `strcpy(dst, di, src, si)`.
fn copy(
    destination: &mut [u16],
    mut at: usize,
    source: &[u16],
    mut from: usize,
) -> Result<(), JavaException> {
    loop {
        let unit = load(source, from)?;
        if unit == 0 {
            break;
        }
        store(destination, at, unit)?;
        at += 1;
        from += 1;
    }
    store(destination, at, 0)
}

/// `TernaryTree`.
#[derive(Clone)]
pub(super) struct TernaryTree {
    pub(super) lo: Vec<u16>,
    pub(super) hi: Vec<u16>,
    pub(super) eq: Vec<u16>,
    pub(super) sc: Vec<u16>,
    pub(super) kv: Vector<u16>,
    pub(super) root: u16,
    freenode: u16,
    length: usize,
}

impl TernaryTree {
    /// `new TernaryTree()`.
    pub(super) fn new() -> Self {
        Self {
            lo: vec![0; BLOCK_SIZE],
            hi: vec![0; BLOCK_SIZE],
            eq: vec![0; BLOCK_SIZE],
            sc: vec![0; BLOCK_SIZE],
            kv: Vector::new(),
            root: 0,
            freenode: 1,
            length: 0,
        }
    }

    fn grow_for(&mut self, length: usize) {
        if usize::from(self.freenode) + length > self.eq.len() {
            self.resize_nodes(self.eq.len() + BLOCK_SIZE);
        }
    }

    /// `insert(String key, char val)`.
    pub(super) fn insert_string(&mut self, key: &[u16], value: u16) -> Result<(), JavaException> {
        self.grow_for(key.len() + 1);
        let mut terminated = key.to_vec();
        terminated.push(0);
        self.root = self.insert_at(self.root, &terminated, 0, value)?;
        Ok(())
    }

    /// `insert(char[] key, int start, char val)`, sized by `strlen(key)`
    /// from index zero whatever `start` is.
    pub(super) fn insert_units(
        &mut self,
        key: &[u16],
        start: usize,
        value: u16,
    ) -> Result<(), JavaException> {
        self.grow_for(string_length(key, 0) + 1);
        self.root = self.insert_at(self.root, key, start, value)?;
        Ok(())
    }

    fn take_node(&mut self) -> Result<u16, JavaException> {
        if self.freenode == u16::MAX {
            return Err(JavaException::array_index_out_of_bounds(
                "TernaryTree node limit exceeded",
            ));
        }
        let node = self.freenode;
        self.freenode += 1;
        Ok(node)
    }

    fn alloc_leaf(&mut self, key: &[u16], start: usize, value: u16) -> Result<u16, JavaException> {
        let length = string_length(key, start);
        let node = self.take_node()?;
        let at = usize::from(node);
        store(&mut self.eq, at, value)?;
        self.length += 1;
        store(&mut self.hi, at, 0)?;
        if length > 0 {
            store(&mut self.sc, at, COMPRESSED)?;
            let pointer = to_char(i64::try_from(self.kv.alloc(length + 1)).unwrap_or(i64::MAX));
            store(&mut self.lo, at, pointer)?;
            copy(&mut self.kv.array, usize::from(pointer), key, start)?;
        } else {
            store(&mut self.sc, at, 0)?;
            store(&mut self.lo, at, 0)?;
        }
        Ok(node)
    }

    fn split_compressed(
        &mut self,
        at: usize,
        length: usize,
        value: u16,
    ) -> Result<bool, JavaException> {
        let split = self.take_node()?;
        let split_at = usize::from(split);
        let (pointer, data) = (load(&self.lo, at)?, load(&self.eq, at)?);
        store(&mut self.lo, split_at, pointer)?;
        store(&mut self.eq, split_at, data)?;
        store(&mut self.lo, at, 0)?;
        if length > 0 {
            let pointer = load(&self.lo, split_at)?;
            store(&mut self.sc, at, self.kv.get(usize::from(pointer))?)?;
            store(&mut self.eq, at, split)?;
            let pointer = pointer.wrapping_add(1);
            store(&mut self.lo, split_at, pointer)?;
            if self.kv.get(usize::from(pointer))? == 0 {
                store(&mut self.lo, split_at, 0)?;
                store(&mut self.sc, split_at, 0)?;
                store(&mut self.hi, split_at, 0)?;
            } else {
                store(&mut self.sc, split_at, COMPRESSED)?;
            }
            Ok(false)
        } else {
            store(&mut self.sc, split_at, COMPRESSED)?;
            store(&mut self.hi, at, split)?;
            store(&mut self.sc, at, 0)?;
            store(&mut self.eq, at, value)?;
            self.length += 1;
            Ok(true)
        }
    }

    fn insert_at(
        &mut self,
        mut node: u16,
        key: &[u16],
        mut start: usize,
        value: u16,
    ) -> Result<u16, JavaException> {
        enum Link {
            Lo(usize),
            Eq(usize),
            Hi(usize),
        }
        let mut root = node;
        let mut parent: Option<Link> = None;
        loop {
            if node == 0 {
                let created = self.alloc_leaf(key, start, value)?;
                match parent {
                    Some(Link::Lo(at)) => store(&mut self.lo, at, created)?,
                    Some(Link::Eq(at)) => store(&mut self.eq, at, created)?,
                    Some(Link::Hi(at)) => store(&mut self.hi, at, created)?,
                    None => root = created,
                }
                return Ok(root);
            }
            let at = usize::from(node);
            if load(&self.sc, at)? == COMPRESSED
                && self.split_compressed(at, string_length(key, start), value)?
            {
                return Ok(root);
            }
            let unit = load(key, start)?;
            let split_unit = load(&self.sc, at)?;
            match unit.cmp(&split_unit) {
                Ordering::Less => {
                    parent = Some(Link::Lo(at));
                    node = load(&self.lo, at)?;
                }
                Ordering::Equal if unit == 0 => {
                    store(&mut self.eq, at, value)?;
                    return Ok(root);
                }
                Ordering::Equal => {
                    parent = Some(Link::Eq(at));
                    node = load(&self.eq, at)?;
                    start += 1;
                }
                Ordering::Greater => {
                    parent = Some(Link::Hi(at));
                    node = load(&self.hi, at)?;
                }
            }
        }
    }

    /// `find(String key)`.
    pub(super) fn find_string(&self, key: &[u16]) -> Result<i32, JavaException> {
        let mut terminated = key.to_vec();
        terminated.push(0);
        self.find(&terminated, 0)
    }

    /// `find(char[] key, int start)`: the value stored for the
    /// zero-terminated key, or -1.
    pub(super) fn find(&self, key: &[u16], start: usize) -> Result<i32, JavaException> {
        let mut node = self.root;
        let mut at = start;
        while node != 0 {
            let index = usize::from(node);
            if load(&self.sc, index)? == COMPRESSED {
                let pointer = usize::from(load(&self.lo, index)?);
                return if compare(key, at, &self.kv.array, pointer)? == 0 {
                    Ok(i32::from(load(&self.eq, index)?))
                } else {
                    Ok(-1)
                };
            }
            let unit = load(key, at)?;
            let difference = i32::from(unit) - i32::from(load(&self.sc, index)?);
            match difference.cmp(&0) {
                Ordering::Equal if unit == 0 => return Ok(i32::from(load(&self.eq, index)?)),
                Ordering::Equal => {
                    at += 1;
                    node = load(&self.eq, index)?;
                }
                Ordering::Less => node = load(&self.lo, index)?,
                Ordering::Greater => node = load(&self.hi, index)?,
            }
        }
        Ok(-1)
    }

    /// `redimNodeArrays(newsize)`.
    fn resize_nodes(&mut self, size: usize) {
        self.lo.resize(size, 0);
        self.hi.resize(size, 0);
        self.eq.resize(size, 0);
        self.sc.resize(size, 0);
    }

    /// `balance()`: every key re-inserted median first.
    fn balance(&mut self) -> Result<(), JavaException> {
        let count = self.length;
        let mut keys: Vec<Option<Vec<u16>>> = vec![None; count];
        let mut values = vec![0_u16; count];
        let mut iterator = KeyIterator::new(self)?;
        let mut index = 0;
        while iterator.has_more_elements() {
            store(&mut values, index, iterator.value(self)?)?;
            let key = iterator.next_element(self)?;
            store(&mut keys, index, Some(key))?;
            index += 1;
        }
        *self = Self::new();
        self.insert_balanced(&keys, &values, 0, count)
    }

    fn insert_balanced(
        &mut self,
        keys: &[Option<Vec<u16>>],
        values: &[u16],
        offset: usize,
        count: usize,
    ) -> Result<(), JavaException> {
        if count < 1 {
            return Ok(());
        }
        let middle = count >> 1;
        let Some(key) = &keys[middle + offset] else {
            return Err(JavaException::null_pointer());
        };
        self.insert_string(key, values[middle + offset])?;
        self.insert_balanced(keys, values, offset, middle)?;
        self.insert_balanced(keys, values, offset + middle + 1, count - middle - 1)
    }

    /// `trimToSize()`: balanced, the node arrays cut to the nodes used and
    /// the key strings compacted with duplicates shared.
    pub(super) fn trim_to_size(&mut self) -> Result<(), JavaException> {
        self.balance()?;
        self.resize_nodes(usize::from(self.freenode));
        let mut compacted = Vector::new();
        compacted.alloc(1);
        let mut map = Self::new();
        self.compact(&mut compacted, &mut map, self.root)?;
        self.kv = compacted;
        self.kv.trim_to_size();
        Ok(())
    }

    fn compact(
        &mut self,
        compacted: &mut Vector<u16>,
        map: &mut Self,
        root: u16,
    ) -> Result<(), JavaException> {
        let mut stack = Vec::new();
        if root != 0 {
            stack.push(root);
        }
        while let Some(node) = stack.pop() {
            let at = usize::from(node);
            if load(&self.sc, at)? == COMPRESSED {
                let pointer = usize::from(load(&self.lo, at)?);
                let mut found = map.find(&self.kv.array, pointer)?;
                if found < 0 {
                    let index = compacted.alloc(string_length(&self.kv.array, pointer) + 1);
                    copy(&mut compacted.array, index, &self.kv.array, pointer)?;
                    let value = to_char(i64::try_from(index).unwrap_or(i64::MAX));
                    map.insert_units(&compacted.array, index, value)?;
                    found = i32::try_from(index).unwrap_or(i32::MAX);
                }
                store(&mut self.lo, at, to_char(i64::from(found)))?;
            } else {
                let hi = load(&self.hi, at)?;
                if hi != 0 {
                    stack.push(hi);
                }
                if load(&self.sc, at)? != 0 {
                    let eq = load(&self.eq, at)?;
                    if eq != 0 {
                        stack.push(eq);
                    }
                }
                let lo = load(&self.lo, at)?;
                if lo != 0 {
                    stack.push(lo);
                }
            }
        }
        Ok(())
    }
}

/// `TernaryTree.Iterator.Item`.
#[derive(Clone, Copy)]
struct Item {
    parent: u16,
    child: u16,
}

/// `TernaryTree.Iterator`: the keys in order, with their values.
struct KeyIterator {
    current: i32,
    current_key: Vec<u16>,
    stack: Vec<Item>,
    key_stack: Vec<u16>,
}

impl KeyIterator {
    fn new(tree: &TernaryTree) -> Result<Self, JavaException> {
        let mut iterator = Self {
            current: i32::from(tree.root),
            current_key: Vec::new(),
            stack: Vec::new(),
            key_stack: Vec::new(),
        };
        iterator.run(tree)?;
        Ok(iterator)
    }

    const fn has_more_elements(&self) -> bool {
        self.current != -1
    }

    fn value(&self, tree: &TernaryTree) -> Result<u16, JavaException> {
        match usize::try_from(self.current) {
            Ok(at) => load(&tree.eq, at),
            Err(_) => Ok(0),
        }
    }

    fn next_element(&mut self, tree: &TernaryTree) -> Result<Vec<u16>, JavaException> {
        let key = self.current_key.clone();
        self.current = self.up(tree)?;
        self.run(tree)?;
        Ok(key)
    }

    fn up(&mut self, tree: &TernaryTree) -> Result<i32, JavaException> {
        if self.stack.is_empty() {
            return Ok(-1);
        }
        let current = usize::try_from(self.current).unwrap_or_default();
        if self.current != 0 && load(&tree.sc, current)? == 0 {
            return Ok(i32::from(load(&tree.lo, current)?));
        }
        loop {
            let Some(mut item) = self.stack.pop() else {
                return Ok(-1);
            };
            item.child = item.child.wrapping_add(1);
            let parent = usize::from(item.parent);
            match item.child {
                1 => {
                    let split = load(&tree.sc, parent)?;
                    if split == 0 {
                        item.child += 1;
                        self.stack.push(item);
                        return Ok(i32::from(load(&tree.hi, parent)?));
                    }
                    self.stack.push(item);
                    self.key_stack.push(split);
                    return Ok(i32::from(load(&tree.eq, parent)?));
                }
                2 => {
                    self.stack.push(item);
                    self.key_stack.pop();
                    return Ok(i32::from(load(&tree.hi, parent)?));
                }
                _ => {
                    if self.stack.is_empty() {
                        return Ok(-1);
                    }
                }
            }
        }
    }

    fn run(&mut self, tree: &TernaryTree) -> Result<(), JavaException> {
        if self.current == -1 {
            return Ok(());
        }
        loop {
            let mut leaf = false;
            while self.current != 0 {
                let at = usize::try_from(self.current).unwrap_or_default();
                let split = load(&tree.sc, at)?;
                if split == COMPRESSED {
                    leaf = true;
                    break;
                }
                self.stack.push(Item {
                    parent: to_char(i64::from(self.current)),
                    child: 0,
                });
                if split == 0 {
                    leaf = true;
                    break;
                }
                self.current = i32::from(load(&tree.lo, at)?);
            }
            if leaf {
                break;
            }
            self.current = self.up(tree)?;
            if self.current == -1 {
                return Ok(());
            }
        }
        let mut key = self.key_stack.clone();
        let at = usize::try_from(self.current).unwrap_or_default();
        if load(&tree.sc, at)? == COMPRESSED {
            let mut pointer = usize::from(load(&tree.lo, at)?);
            loop {
                let unit = tree.kv.get(pointer)?;
                if unit == 0 {
                    break;
                }
                key.push(unit);
                pointer += 1;
            }
        }
        self.current_key = key;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ternary_tree_rejects_freenode_overflow_and_handles_deep_chains_iteratively() {
        let mut tree = TernaryTree::new();
        tree.freenode = u16::MAX;
        assert!(tree.insert_string(&[u16::from(b'a')], 1).is_err());

        // Insert 3000 sorted keys to form a deep unbalanced chain, then run compact
        // directly and trim_to_size without overflowing the stack.
        let mut deep = TernaryTree::new();
        for i in 0..3000u16 {
            let key: Vec<u16> = format!("{i:04}").encode_utf16().collect();
            deep.insert_string(&key, i + 1).expect("insert");
        }
        let mut compacted = Vector::new();
        compacted.alloc(1);
        let mut map = TernaryTree::new();
        deep.compact(&mut compacted, &mut map, deep.root)
            .expect("compact unbalanced deep tree");
        deep.kv = compacted;
        deep.trim_to_size().expect("trim_to_size");
        let probe: Vec<u16> = "2999".encode_utf16().collect();
        assert_eq!(deep.find_string(&probe).expect("find"), 3000);
    }
}
