"""Writes lower-case-sigma.inputs.txt: strings holding a capital sigma (U+03A3) among cased and
uncased letters, marks, digits, punctuation, CJK, Thai, kana, surrogates and U+FFFF, for
WordBreakData.java to lower-case and break in the image. Fixed seed; one escaped string per line.

Usage: python3 gen_sigma_inputs.py <output file>"""
import random
import sys

SIGMA = "Σ"
POOLS = {
    "cased": ["Α", "β", "A", "z", "ǅ", "ʰ", "ˤ", "ͅ", "ͺ", "ᴬ",
              "Ⅰ", "ⅰ", "Ⓐ", "ⓩ", "ª", "º", "ⁱ", "ᶛ", "İ", "ß",
              "\U0001d400", "\U00010400", "\U00010428", "ẞ", "ᾈ"],
    "uncased": ["א", "ا", "中", "あ", "カ", "ー", "ㄱ", "가", "ก",
                "า", "เ", "က", "ក", "क", "々", "\U00020000", "ʹ", "ˆ"],
    "mark": ["́", "̀", "ั", "่", "ि", "⃝", "‍", "‌", "­",
             "​", "⁠", "﻿", "ः"],
    "digit": ["1", "9", "١", "۵", "๑", "०", "１", "²", "½", "\U0001d7ce"],
    "punct": ["'", ".", ",", "-", "_", "&", "/", "@", '"', ":", ";", "!", "?", "’", "‧", "٫",
              "‐", "—", "$", "%", "#", "¢", "€", "+", "(", ")", "。", "।"],
    "space": [" ", "\t", "\n", "　", " ", " "],
    "odd": ["\ud800", "\udc00", "\udbff", "￿", "￾", "\x00", "\x7f"],
}
WEIGHTS = {"cased": 6, "uncased": 3, "mark": 2, "digit": 2, "punct": 3, "space": 1, "odd": 1}


def piece(rng):
    kind = rng.choices(list(WEIGHTS), weights=list(WEIGHTS.values()))[0]
    return rng.choice(POOLS[kind])


def escape(text):
    units = text.encode("utf-16-be", "surrogatepass")
    out = []
    for index in range(0, len(units), 2):
        unit = int.from_bytes(units[index:index + 2], "big")
        out.append(chr(unit) if 0x20 <= unit < 0x7f and unit != 0x5c else "\\u%04x" % unit)
    return "".join(out)


def inputs():
    rng = random.Random(7301)
    out = [SIGMA, SIGMA * 2, "Α" + SIGMA, SIGMA + "Α", "Α" + SIGMA + "Α"]
    for kind, pool in POOLS.items():
        for item in pool:
            out += ["Α" + item + SIGMA, "Α" + SIGMA + item, item + SIGMA, SIGMA + item + "Α",
                    "Α" + SIGMA + item + "Α", "Α" + item + SIGMA + item + "Α"]
            for other_kind in ("cased", "digit", "punct", "mark"):
                other = rng.choice(POOLS[other_kind])
                out += ["Α" + item + other + SIGMA, "Α" + SIGMA + other + item + "Β",
                        "1" + item + SIGMA + other + "Β"]
    for _ in range(3000):
        before = [piece(rng) for _ in range(rng.randint(0, 5))]
        after = [piece(rng) for _ in range(rng.randint(0, 5))]
        middle = SIGMA if rng.random() < 0.8 else SIGMA + piece(rng) + SIGMA
        out.append("".join(before) + middle + "".join(after))
    return out


def main():
    with open(sys.argv[1], "w", encoding="ascii") as handle:
        for text in inputs():
            handle.write(escape(text) + "\n")


if __name__ == "__main__":
    main()
