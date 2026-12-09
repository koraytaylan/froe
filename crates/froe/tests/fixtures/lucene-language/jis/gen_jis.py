"""Writes the x-JISAutoDetect cases JisJudge.java reads, deterministically.

Usage: python3 -I gen_jis.py <count> <seed> > cases.tsv

Each case is ASCII filler that puts the first non-ASCII byte near a multiple
of 8,192 bytes from the reader's start (after `skip` bytes read singly, as
the affix file's SET line is), then Japanese text in EUC-JP, Shift_JIS or
ISO-2022-JP, raw bytes, or a lone lead byte, then more filler and a second
payload in another encoding. Short payloads at a read's end are the ones
whose detection the split decides.
"""

import random
import sys

COUNT = int(sys.argv[1])
RNG = random.Random(int(sys.argv[2]))

HIRAGANA = [chr(c) for c in range(0x3041, 0x3094)]
KATAKANA = [chr(c) for c in range(0x30A1, 0x30F7)]
HALFWIDTH = [chr(c) for c in range(0xFF61, 0xFFA0)]
KANJI = list("日本語漢字東京大阪学校先生電車時間")
ASCII = list("abcxyz019 -")


def text():
    pools = [HIRAGANA, KATAKANA, HALFWIDTH, KANJI, ASCII]
    weights = [4, 2, 2, 2, 1]
    length = RNG.choice([1, 1, 1, 2, 2, 3, 5, 12])
    return "".join(RNG.choice(RNG.choices(pools, weights)[0]) for _ in range(length))


def encoded(encoding):
    while True:
        try:
            return text().encode(encoding)
        except UnicodeEncodeError:
            continue


def payload():
    kind = RNG.choice(["euc", "euc", "sjis", "sjis", "iso", "raw", "lead", "esc"])
    if kind == "euc":
        return encoded("euc_jp")
    if kind == "sjis":
        return encoded("shift_jis")
    if kind == "iso":
        return encoded("iso2022_jp")
    if kind == "raw":
        return bytes(RNG.randrange(0x80, 0x100) for _ in range(RNG.choice([1, 2, 3, 4])))
    if kind == "lead":
        return bytes([RNG.choice([0x8E, 0x8F, 0xA4, 0xE0, 0xEA, 0xEF, 0x81, 0x9F])])
    return RNG.choice([b"\x1b", b"\x1b$", b"\x1b$B", b"\x1b$B$\"", b"\x1b(J", b"\x1b(B"])


def main():
    for _ in range(COUNT):
        skip = RNG.choice([0, 0, 1, 20, 37])
        block = RNG.choice([0, 0, 1, 1, 2])
        if RNG.random() < 0.8:
            filler = skip + 8192 * (block + 1) + RNG.randrange(-8, 3)
        else:
            filler = RNG.randrange(0, 20000)
        filler = max(filler, skip)
        segments = [f"a{filler}", "x" + payload().hex()]
        if RNG.random() < 0.6:
            segments.append(f"a{RNG.choice([1, 5, 100, 9000])}")
            segments.append("x" + payload().hex())
        if RNG.random() < 0.5:
            segments.append("x0a")
        print(f"case\t{skip}\t{','.join(segments)}")


main()
