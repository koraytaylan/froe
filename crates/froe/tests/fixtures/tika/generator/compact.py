"""Compacts .expected files: a run of identical hex lines keeps its first
line and gets '*<n>' for the n repeats that followed. Verifies losslessness."""
import sys, glob

def expand(lines):
    out, prev = [], None
    for l in lines:
        if l.startswith('*'):
            out.extend([prev] * int(l[1:]))
        else:
            out.append(l); prev = l
    return out

for path in sys.argv[1:]:
    text = open(path).read()
    status, body = text.split('\n', 1)
    lines = body.split('\n')
    result, i = [], 0
    while i < len(lines):
        j = i
        while j + 1 < len(lines) and lines[j + 1] == lines[i] and lines[i] != '':
            j += 1
        result.append(lines[i])
        if j - i >= 2:
            result.append('*%d' % (j - i))
        else:
            result.extend(lines[i + 1:j + 1])
        i = j + 1
    assert expand(result) == lines, path
    new = status + '\n' + '\n'.join(result)
    if new != text:
        open(path, 'w').write(new)
        print('compacted', path, len(text), '->', len(new))
