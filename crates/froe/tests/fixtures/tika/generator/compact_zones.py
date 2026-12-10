"""Compacts TzDump.java's output into crates/froe/src/tika/javatime/zones.txt.

    python3 compact_zones.py <TzDump output> <zones.txt>

TzDump prints, per distinct ZoneInfo, `z<n>\t<rawOffset> <dstSavings>
<willGMTOffsetChange> T <transitions in base 36> O <offsets> P <params>`,
then `--`, then `<id>\t<id>\t z<n>` per zone ID. zones.txt holds one line
per distinct zone:

    =<n>\t<rawOffset>\t<dstSavings>\t<0|1>\t<offsets>\t<params>\t<transitions>

the offsets and params comma-separated, each transition the base-36 change
of its time (seconds, from 0 for the first; every time is a whole second) and two hexadecimal digits
(the DST offset index, then the offset index); then one line per ID:
`<id>\t<n>`.
"""
import sys


def base36(value):
    digits = '0123456789abcdefghijklmnopqrstuvwxyz'
    if value < 0:
        return '-' + base36(-value)
    out = ''
    while True:
        value, rem = divmod(value, 36)
        out = digits[rem] + out
        if value == 0:
            return out


def main():
    lines = open(sys.argv[1]).read().split('\n')
    out = []
    ids = False
    for line in lines:
        if not line:
            continue
        if line == '--':
            ids = True
            continue
        if not ids:
            if not line.startswith('z'):
                continue
            name, body = line.split('\t')
            head, rest = body.split(' T', 1)
            raw, dst, change = head.split(' ')
            transitions, rest = rest.split(' O', 1)
            offsets, params = rest.split(' P', 1)
            previous = 0
            encoded = []
            for token in transitions.split():
                value = int(token, 36)
                time = value >> 12
                assert time % 1000 == 0, time
                time //= 1000
                encoded.append(base36(time - previous) + '%02x' % (value & 0xff))
                previous = time
            out.append('=%s\t%s\t%s\t%d\t%s\t%s\t%s' % (
                name[1:], raw, dst, change == 'true', ','.join(offsets.split()),
                ','.join(params.split()), ' '.join(encoded)))
        else:
            parts = line.split('\t')
            if len(parts) != 3 or parts[0] != parts[1]:
                continue
            out.append('%s\t%s' % (parts[0], parts[2][1:]))
    open(sys.argv[2], 'w').write('\n'.join(line.rstrip('\t') for line in out) + '\n')


main()
