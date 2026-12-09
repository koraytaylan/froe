"""Turns PdfTextHooks.java output into pdf-text fixtures.

Usage: python3 pdf_text_digests.py <hooks.txt> <digests out> <samples out> [names|all]

<digests out> gets one line per document: "<name> LOAD" when
PDDocument.load failed, else "<name> <sha256 of the log> <line count>",
the log being the document's lines after its "#FILE" line, each ending in
"\n". <samples out> gets the full logs ("#FILE <name>" then the lines) of
the documents named (comma-separated), or of every document with "all".
"""
import hashlib
import sys


def main():
    source, digests_path, samples_path = sys.argv[1], sys.argv[2], sys.argv[3]
    wanted = sys.argv[4] if len(sys.argv) > 4 else ""
    samples = set(wanted.split(",")) if wanted and wanted != "all" else set()
    blocks = []
    with open(source, encoding="utf-8") as handle:
        for line in handle:
            line = line.rstrip("\n")
            if line.startswith("#FILE "):
                blocks.append((line.split()[1], []))
            else:
                blocks[-1][1].append(line)
    with open(digests_path, "w", encoding="utf-8") as digests, \
            open(samples_path, "w", encoding="utf-8") as out:
        for name, lines in blocks:
            text = "".join(line + "\n" for line in lines)
            if lines and lines[0].startswith("LOAD "):
                digests.write(f"{name} LOAD\n")
            else:
                digest = hashlib.sha256(text.encode("utf-8")).hexdigest()
                digests.write(f"{name} {digest} {len(lines)}\n")
            if wanted == "all" or name in samples:
                out.write(f"#FILE {name}\n{text}")


if __name__ == "__main__":
    main()
