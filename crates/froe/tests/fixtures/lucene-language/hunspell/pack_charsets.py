"""Packs CharsetTries.java's output into froe's binary charset tries.

Usage: python3 -I pack_charsets.py <tries.txt> <charsets.bin>

The format (all integers little-endian), read by
src/index/lucene/analysis/language/hunspell/tries.rs:

    b"FROETRIE" u32 row_count u32 charset_count
    row_count x u32: byte offset of each row in the row area
    charset_count x { u8 name_length, name (ASCII),
                      u32 state_count, state_count x u32 root row,
                      u32 run_count, run_count x (u32 start, u32 length, u32 first) }
    the row area: each row is segments covering bytes 0..=255 in order,
        u8 kind, u8 count - 1, then
        kind 0 error            nothing
        kind 1 children         count x u32 row
        kind 2 characters       count x u16
        kind 3 consecutive      u16 first character
        kind 4 several chars    (count is 1) u8 n, n x u16
        kind 5 GB18030 four-byte region   nothing
        kind 6 move to a state  (count is 1) u16 state, u8 n, n x u16

A decoder's states each have a root row (state 0 is the initial one);
characters of kinds 2-4 keep the state, kind 6 moves to another. Rows are
shared between charsets wherever they are identical, children included. Runs are the GB18030 four-byte region's (`gb4`), empty
elsewhere.
"""

import struct
import sys


def parse(path):
    charsets = []
    current = None
    with open(path) as handle:
        for line in handle:
            line = line.rstrip('\n')
            if line.startswith('charset '):
                current = {'name': line[8:], 'nodes': [], 'runs': [], 'states': []}
            elif line.startswith('state '):
                current['states'].append(int(line.split()[2]))
            elif line.startswith('node '):
                _, entries = line.split('\t')
                current['nodes'].append(entries.split(','))
            elif line.startswith('gb4\t'):
                for run in line[4:].split(','):
                    if run:
                        start, length, first = run.split(':')
                        current['runs'].append((int(start), int(length), int(first, 16)))
            elif line == 'end':
                charsets.append(current)
            elif line.startswith('irregular '):
                raise SystemExit('stateful charset in the tries: ' + line)
    return charsets


def minimise(charset):
    """Merges states that behave alike (Moore's partition refinement): a
    state's behaviour is its trie with every move's target replaced by
    the target's class, until the classes stop splitting."""
    nodes, roots = charset['nodes'], charset['states']
    if len(roots) == 1:
        return

    def describe(node, classes, state):
        parts = []
        for entry in nodes[node]:
            if entry.startswith('>'):
                parts.append('(' + describe(int(entry[1:]), classes, state) + ')')
            elif entry.startswith('='):
                target, chars = entry[1:].split(':')
                target = int(target)
                if classes[target] == classes[state] and chars:
                    parts.append(chars)
                else:
                    parts.append('=' + str(classes[target]) + ':' + chars)
            else:
                parts.append(entry)
        return ','.join(parts)

    classes = [0] * len(roots)
    while True:
        keys = {}
        refined = []
        for state, root in enumerate(roots):
            key = (classes[state], describe(root, classes, state))
            refined.append(keys.setdefault(key, len(keys)))
        if len(keys) == len(set(classes)):
            break
        classes = refined
    # Renumber so that the initial state's class is 0, in first-seen order.
    order = {}
    for state in range(len(roots)):
        order.setdefault(classes[state], len(order))
    representative = {}
    for state, root in enumerate(roots):
        representative.setdefault(order[classes[state]], state)

    def rewrite(node, state):
        entries = []
        for entry in nodes[node]:
            if entry.startswith('>'):
                entries.append('>' + str(rewrite(int(entry[1:]), state)))
            elif entry.startswith('='):
                target, chars = entry[1:].split(':')
                target = order[classes[int(target)]]
                if target == order[classes[state]] and chars:
                    entries.append(chars)
                else:
                    entries.append('=' + str(target) + ':' + chars)
            else:
                entries.append(entry)
        nodes.append(entries)
        return len(nodes) - 1

    charset['states'] = [rewrite(roots[representative[c]], representative[c]) for c in range(len(order))]


def segments(entries):
    """(kind, payload list) per segment."""
    out = []
    i = 0
    while i < 256:
        entry = entries[i]
        if entry == '-':
            j = i
            while j < 256 and entries[j] == '-':
                j += 1
            out.append((0, j - i, b''))
        elif entry == 'f':
            j = i
            while j < 256 and entries[j] == 'f':
                j += 1
            out.append((5, j - i, b''))
        elif isinstance(entry, int):
            j = i
            while j < 256 and isinstance(entries[j], int):
                j += 1
            out.append((1, j - i, b''.join(struct.pack('<I', e) for e in entries[i:j])))
        elif entry.startswith('='):
            state, chars = entry[1:].split(':')
            units = [int(u, 16) for u in chars.split('+')] if chars else []
            out.append((6, 1, struct.pack('<HB', int(state), len(units)) + b''.join(struct.pack('<H', u) for u in units)))
            j = i + 1
        elif '+' in entry:
            units = [int(u, 16) for u in entry.split('+')]
            out.append((4, 1, struct.pack('<B', len(units)) + b''.join(struct.pack('<H', u) for u in units)))
            j = i + 1
        else:
            j = i + 1
            while j < 256 and isinstance(entries[j], str) and entries[j] not in ('-', 'f') and '+' not in entries[j] and not entries[j].startswith('='):
                j += 1
            values = [int(e, 16) for e in entries[i:j]]
            # split into consecutive runs (>= 4) and literals
            k = 0
            literal = []
            while k < len(values):
                r = k
                while r + 1 < len(values) and values[r + 1] == values[r] + 1:
                    r += 1
                if r - k + 1 >= 4:
                    if literal:
                        out.append((2, len(literal), b''.join(struct.pack('<H', v) for v in literal)))
                        literal = []
                    out.append((3, r - k + 1, struct.pack('<H', values[k])))
                    k = r + 1
                else:
                    literal.append(values[k])
                    k += 1
            if literal:
                out.append((2, len(literal), b''.join(struct.pack('<H', v) for v in literal)))
        i = j
    return out


def encode(entries):
    data = b''
    for kind, count, payload in segments(entries):
        data += struct.pack('<BB', kind, count - 1) + payload
    return data


def main():
    charsets = parse(sys.argv[1])
    rows = []
    index = {}

    def intern(nodes, node):
        entries = [e for e in nodes[node]]
        for b, entry in enumerate(entries):
            if entry.startswith('>'):
                entries[b] = intern(nodes, int(entry[1:]))
        data = encode(entries)
        if data not in index:
            index[data] = len(rows)
            rows.append(data)
        return index[data]

    sys.setrecursionlimit(10000)
    table = []
    for charset in charsets:
        before = len(charset['states'])
        minimise(charset)
        if before != len(charset['states']):
            print(charset['name'], 'states', before, '->', len(charset['states']))
        roots = [intern(charset['nodes'], root) for root in charset['states']]
        table.append((charset['name'], roots, charset['runs']))
    out = bytearray(b'FROETRIE')
    out += struct.pack('<II', len(rows), len(table))
    offset = 0
    for row in rows:
        out += struct.pack('<I', offset)
        offset += len(row)
    for name, roots, runs in table:
        out += struct.pack('<B', len(name)) + name.encode('ascii') + struct.pack('<I', len(roots))
        out += b''.join(struct.pack('<I', root) for root in roots) + struct.pack('<I', len(runs))
        for run in runs:
            out += struct.pack('<III', *run)
    for row in rows:
        out += row
    with open(sys.argv[2], 'wb') as handle:
        handle.write(out)
    print('rows', len(rows), 'charsets', len(table), 'bytes', len(out))


if __name__ == '__main__':
    main()
