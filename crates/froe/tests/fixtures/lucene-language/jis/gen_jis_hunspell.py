"""Writes the x-JISAutoDetect Hunspell pairs and their judge inputs.

Usage: python3 -I gen_jis_hunspell.py <resources dir> <inputs dir>

Each dictionary is a count line, ASCII words, and EUC-JP words whose first
byte falls just before a multiple of 8,192 bytes, so that the read that
brings it in ends inside them; `gen_jis.py` covers the decoding itself.
"""

import os
import sys

RESOURCES = sys.argv[1]
INPUTS = sys.argv[2]

AFFIX = b"SET x-JISAutoDetect\nFLAG long\nSFX Aa Y 1\nSFX Aa 0 s .\n"

# name: (bytes of ASCII words before the payload, payload as EUC-JP text)
PAIRS = {
    "jis-two-bytes": (8190, "あい"),
    "jis-three-bytes": (8189, "あい"),
    "jis-whole-read": (8100, "あい"),
    "jis-second-read": (16382, "あいう"),
    "jis-cut-lead": (8191, "あい"),
}


def ascii_words(length):
    """ASCII lines, `length` bytes in all, after the count line."""
    out = bytearray()
    index = 0
    while len(out) < length:
        word = b"w%d\n" % index
        if len(out) + len(word) > length:
            word = b"x" * (length - len(out) - 1) + b"\n"
        out += word
        index += 1
    return bytes(out)


def main():
    for name, (before, payload) in PAIRS.items():
        count = b"2\n"
        words = ascii_words(before - len(count))
        dic = count + words + payload.encode("euc_jp") + b"/Aa\nzz/Aa\n"
        with open(os.path.join(RESOURCES, name + ".dic"), "wb") as out:
            out.write(dic)
        with open(os.path.join(RESOURCES, name + ".aff"), "wb") as out:
            out.write(AFFIX)
    # The tokens: the payload read as EUC-JP and as Shift_JIS, bare and
    # with the suffix.
    tokens = []
    for text in ["あい", "あいう"]:
        euc = text.encode("euc_jp")
        sjis = euc.decode("shift_jis", errors="replace")
        for form in [text, sjis]:
            tokens += [form, form + "s"]
    tokens += ["zz", "zzs"]
    escaped = "\t".join("".join("\\u%04x" % ord(c) if ord(c) > 0x7E else c for c in t) for t in tokens)
    with open(os.path.join(INPUTS, "jis-hunspell.txt"), "w", encoding="utf-8") as out:
        out.write(escaped + "\n")


main()
