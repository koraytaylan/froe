"""Writes inputs.tsv for Oracle.java: analyzer TAB caller TAB text."""

import sys

TEXTS = {
    "classic": ["x", '"x"', "x y", "+x -y"],
    "standard": ["x", '"x"', "x y"],
    "phrase": ["x"],
    "suggest": ["x"],
}


def lines():
    specs = []
    for stage in ["none", "reset", "increment", "end", "close"]:
        for kind in ["io", "runtime"]:
            for count in [0, 1, 2]:
                if stage == "none" and kind == "runtime":
                    continue
                specs.append(f"fail:{stage}:{kind}:{count}")
    specs.append("fail:open:runtime:2")
    for spec in specs:
        for caller, texts in TEXTS.items():
            for text in texts:
                yield f"{spec}\t{caller}\t{text}"
    for increments in ["0,1", "0,0", "0,2", "0,1,1", "0,1,0", "1,0,2", "0", "2,0"]:
        for caller, texts in TEXTS.items():
            for text in texts[:2]:
                yield f"incs:{increments}\t{caller}\t{text}"
    for text in ["a", "a-cc", "a-cc-dd", "cc-dd", "a-cc-a", '"a cc dd"', '"a cc"',
                 "a cc dd", "field:a-cc-dd^2", "+a-cc-dd x"]:
        for caller in ["classic", "standard"]:
            yield f"syn-ngram\t{caller}\t{text}"
    for text in ["a", "a cc", "a cc dd", "a-cc-dd", "cc dd"]:
        for caller in ["phrase", "suggest"]:
            yield f"syn-ngram\t{caller}\t{text}"
    # The stream itself: the NGram filter's CodepointCountFilter carries the
    # dropped "a"'s increment to "bb".
    for text in ["a", "a-cc", "cc-a", "a-a"]:
        yield f"syn-ngram\ttokens\t{text}"


def main():
    with open(sys.argv[1], "w", encoding="utf-8") as out:
        for line in lines():
            out.write(line + "\n")


if __name__ == "__main__":
    main()
