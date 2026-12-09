"""Writes the hand-made PDFs of tests/fixtures/tika/pdf-text/cases/: small,
uncompressed documents for the PDFTextStripper paths agent E's corpus does
not reach (thread beads, marked content with /ActualText, crop boxes and
rotation, Form XObjects, diacritics, ligatures, paragraph and list
detection, operator errors, inline images, Type 3 fonts).

Usage: python3 pdf_text_cases.py <output directory>
Then run PdfTextHooks.java over the directory and pdf_text_digests.py over
its output (see pdf-text/README.md).
"""
import os
import sys

HELVETICA = b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"
TIMES = b"<< /Type /Font /Subtype /Type1 /BaseFont /Times-Roman >>"
COURIER = b"<< /Type /Font /Subtype /Type1 /BaseFont /Courier /Encoding /WinAnsiEncoding >>"


def stream(body, extra=b""):
    """A stream object with /Length."""
    return b"<< /Length %d %s>>\nstream\n%s\nendstream" % (len(body), extra, body)


def write_pdf(path, objects, root=1):
    """Objects numbered from 1; a classic xref table."""
    out = bytearray(b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n")
    offsets = []
    for number, body in enumerate(objects, start=1):
        offsets.append(len(out))
        out += b"%d 0 obj\n%s\nendobj\n" % (number, body)
    xref = len(out)
    out += b"xref\n0 %d\n0000000000 65535 f \n" % (len(objects) + 1)
    for offset in offsets:
        out += b"%010d 00000 n \n" % offset
    out += b"trailer\n<< /Size %d /Root %d 0 R >>\nstartxref\n%d\n%%%%EOF\n" % (len(objects) + 1, root, xref)
    with open(path, "wb") as handle:
        handle.write(out)


def simple(path, contents, fonts=b"/F1 4 0 R", font_objects=(HELVETICA,), page_extra=b"", extra_objects=()):
    """One page: 1 catalog, 2 pages, 3 page, 4.. fonts, then contents, then extras."""
    content_number = 4 + len(font_objects)
    objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << %s >> >> /Contents %d 0 R %s>>"
        % (fonts, content_number, page_extra),
    ]
    objects += list(font_objects)
    objects.append(stream(contents))
    objects += list(extra_objects)
    write_pdf(path, objects)


def lines(*rows):
    """BT with one Td/Tj per row: (x, y, text)."""
    body = b"BT /F1 12 Tf\n"
    last = (0, 0)
    for x, y, text in rows:
        body += b"1 0 0 1 %g %g Tm (%s) Tj\n" % (x, y, text)
        last = (x, y)
    return body + b"ET"


def cases(directory):
    """Every case, by file name."""
    def out(name):
        return os.path.join(directory, name)

    # Thread beads: two beads, text inside each and outside both.
    contents = lines((80, 700, b"First bead line"), (80, 686, b"continues here"),
                     (350, 700, b"Second bead"), (80, 300, b"Outside all beads"),
                     (360, 686, b"more second"))
    objects = [
        b"<< /Type /Catalog /Pages 2 0 R /Threads [6 0 R] >>",
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R /B [7 0 R 8 0 R] >>",
        HELVETICA,
        stream(contents),
        b"<< /Type /Thread /F 7 0 R >>",
        b"<< /Type /Bead /T 6 0 R /N 8 0 R /V 8 0 R /P 3 0 R /R [70 670 300 720] >>",
        b"<< /Type /Bead /T 6 0 R /N 7 0 R /V 7 0 R /P 3 0 R /R [340 670 560 720] >>",
    ]
    write_pdf(out("beads.pdf"), objects)

    # Beads with a crop box, then a page with fewer beads (lists persist).
    objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [3 0 R 9 0 R] /Count 2 >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /CropBox [20 30 600 780] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R /B [7 0 R 8 0 R 10 0 R] >>",
        HELVETICA,
        stream(lines((80, 700, b"crop bead one"), (350, 700, b"crop bead two"), (80, 100, b"crop outside"))),
        b"<< /Type /Thread >>",
        b"<< /Type /Bead /R [70 670 300 720] >>",
        b"<< /Type /Bead /R [340 670 560 720] >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R >> >> /Contents 11 0 R /B [12 0 R] >>",
        b"<< /Type /Bead >>",
        stream(lines((80, 700, b"second page in bead"), (80, 200, b"second page outside"))),
        b"<< /Type /Bead /R [60 650 400 730] >>",
    ]
    write_pdf(out("beads-crop.pdf"), objects)

    # Rotation and crop boxes.
    for rotate in (90, 180, 270):
        simple(out("rotate-%d.pdf" % rotate),
               lines((72, 720, b"Rotated heading"), (72, 700, b"first line of text"),
                     (72, 686, b"second line"), (90, 640, b"indented paragraph"), (72, 626, b"after")),
               page_extra=b"/Rotate %d /CropBox [10 20 500 760] " % rotate)
    simple(out("rotated-matrix.pdf"),
           b"BT /F1 12 Tf 0 1 -1 0 300 100 Tm (vertical by matrix) Tj 0 -14 Td (next column) Tj ET\n"
           b"BT /F1 10 Tf -1 0 0 -1 500 500 Tm (upside down) Tj ET")

    # Marked content with /ActualText, nested, unbalanced EMC.
    simple(out("actual-text.pdf"),
           b"BT /F1 12 Tf 72 700 Td /Span << /ActualText (replacement) >> BDC (abc) Tj EMC ( tail) Tj\n"
           b"0 -20 Td /Span << /ActualText <FEFF00660069> >> BDC (f) Tj (i) Tj EMC\n"
           b"0 -20 Td /P << /MCID 0 >> BDC /Span << /ActualText (inner) >> BDC (x) Tj EMC (y) Tj EMC EMC EMC\n"
           b"0 -20 Td /Span BMC (plain) Tj EMC /Tag /Props BDC (named) Tj EMC ET",
           page_extra=b"",
           extra_objects=())

    # Form XObjects: matrix, own resources, nesting, inherited resources.
    form_inner = b"BT /F2 9 Tf 0 0 Td (inner form text) Tj ET"
    form_outer = b"BT /F1 11 Tf 0 0 Td (outer form text) Tj ET q 1 0 0 1 0 -20 cm /Inner Do Q"
    objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R >> /XObject << /Outer 6 0 R >> >> /Contents 5 0 R >>",
        HELVETICA,
        stream(b"BT /F1 12 Tf 72 720 Td (page text) Tj ET q 2 0 0 2 72 600 cm /Outer Do Q BT 72 400 Td (after) Tj ET /Outer Do"),
        stream(form_outer, b"/Type /XObject /Subtype /Form /BBox [0 0 300 100] /Matrix [1 0 0 1 10 10] /Resources << /Font << /F1 4 0 R >> /XObject << /Inner 7 0 R >> >> "),
        stream(form_inner, b"/Type /XObject /Subtype /Form /BBox [0 0 300 100] /Resources << /Font << /F2 8 0 R >> >> /Group << /S /Transparency >> "),
        TIMES,
    ]
    write_pdf(out("forms.pdf"), objects)

    # Diacritics: separate accent glyphs over and after letters.
    # /Widths keep PDFBox off the substitute font (Differences make the
    # font non-standard).
    widths = b" ".join([b"556"] * 102)
    accents = (b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /FirstChar 32 /LastChar 133 /Widths [%s] "
               b"/Encoding << /Differences [128 /dieresis /acute /grave /circumflex /tilde /cedilla] >> >>" % widths)
    simple(out("diacritics.pdf"),
           b"BT /F1 12 Tf 72 700 Td (u) Tj -5 0 Td (\\200) Tj 20 0 Td (e) Tj -5 0 Td (\\201) Tj\n"
           b"20 0 Td (\\202) Tj 2 0 Td (a) Tj 30 0 Td (n\\204) Tj 30 0 Td (c) Tj -4 0 Td (\\205) Tj\n"
           b"0 -30 Td (word \\203 alone) Tj ET",
           font_objects=(accents,))

    # A ToUnicode CMap mapping to ligatures and presentation forms.
    cmap = (b"/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapName /Lig def "
            b"1 begincodespacerange <00> <FF> endcodespacerange 6 beginbfchar "
            b"<20> <0020> <41> <FB01> <42> <FB02> <43> <0041> <44> <FB00> <45> <00200301> endbfchar "
            b"endcmap CMapName currentdict /CMap defineresource pop end end")
    ligature = b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /ToUnicode 6 0 R >>"
    objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>",
        ligature,
        stream(b"BT /F1 12 Tf 72 700 Td (CABCDC CA) Tj 0 -20 Td (CE) Tj ET"),
        stream(cmap),
    ]
    write_pdf(out("ligatures.pdf"), objects)

    # Paragraphs: drops, indents, hanging indents, list items.
    simple(out("paragraphs.pdf"),
           lines((72, 720, b"First paragraph starts here"), (72, 706, b"and continues on a line"),
                 (90, 692, b"indented new paragraph"), (72, 678, b"back to margin"),
                 (72, 620, b"after a large drop"), (72, 606, b"1. first item"), (72, 592, b"2. second item"),
                 (90, 578, b"continuation of item"), (90, 564, b"more continuation"),
                 (72, 550, b"a) lettered"), (72, 536, b"b) lettered"), (60, 522, b"outdented line"),
                 (72, 508, b"- dash item"), (72, 494, b"- another")))

    # Word separation: TJ kerning, Tc, Tw, Tz, Ts, TL, T*, ', ".
    simple(out("spacing.pdf"),
           b"BT /F1 12 Tf 72 720 Td [(Kern)-50(ed)-300(apart)-1000(far)] TJ\n"
           b"0 -20 Td 3 Tc (spaced out) Tj 0 Tc 0 -20 Td 10 Tw (word spacing here) Tj 0 Tw\n"
           b"0 -20 Td 50 Tz (squeezed text) Tj 200 Tz ( wide) Tj 100 Tz\n"
           b"0 -20 Td 5 Ts (risen) Tj 0 Ts (base) Tj 14 TL T* (next line) Tj (quote) ' 2 1 (dquote) \"\n"
           b"0 -20 TD (TD moved) Tj ET\n"
           b"BT /F1 0 Tf 72 500 Td (zero size) Tj /F1 -12 Tf 0 -20 Td (negative size) Tj ET")

    # Operator errors and oddities.
    simple(out("operators.pdf"),
           b"(outside BT) Tj BT /F1 12 Tf 72 720 Td (start) Tj 1 Td (one operand) Tj 0 -20 Td\n"
           b"/Missing 12 Tf (missing font) Tj /F1 Tf (no size) Tj 0 -20 Td (after) Tj Q Q Q q\n"
           b"BI /W 2 /H 2 /BPC 8 /CS /G ID \x00\x01\x02\x03 EI (after image) Tj unknownop ET ET\n"
           b"BT 12 TL /F1 12 Tf 72 600 Td (T) Tj [(J) 5 (array) /Name (mixed)] TJ (\\(escaped\\)) Tj ET\n"
           b"q 1 0 0 1 0 0 cm 1 2 3 cm BT /F1 12 Tf 72 500 Td (cm short) Tj ET Q /NoSuchXObject Do")

    # Text without a font set, and a content array split mid-token.
    objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << >> /Contents [4 0 R 5 0 R 6 0 R] >>",
        stream(b"BT 12 0 0 12 72 700 Tm (default font) T"),
        stream(b"j 0 -2 Td (second stream) Tj"),
        stream(b"ET"),
    ]
    write_pdf(out("content-array.pdf"), objects)

    # Overlapping duplicate text (suppressDuplicateOverlappingText is off).
    simple(out("overlap.pdf"),
           b"BT /F1 12 Tf 72 700 Td (Bold) Tj ET BT /F1 12 Tf 72.5 700 Td (Bold) Tj ET\n"
           b"BT /F1 12 Tf 72 680 Td (Same) Tj -30 0 Td (Back) Tj 60 0 Td (Fwd) Tj ET",
           fonts=b"/F1 4 0 R /F2 5 0 R", font_objects=(HELVETICA, COURIER))

    # Font changes within a line, by name and by size.
    simple(out("fonts.pdf"),
           b"BT /F1 12 Tf 72 700 Td (Hel) Tj /F2 12 Tf (Cour) Tj /F2 8 Tf (small) Tj /F1 12 Tf (back) Tj ET",
           fonts=b"/F1 4 0 R /F2 5 0 R", font_objects=(HELVETICA, COURIER))

    # A Type 3 font.
    type3 = (b"<< /Type /Font /Subtype /Type3 /FontBBox [0 0 750 750] /FontMatrix [0.001 0 0 0.001 0 0] "
             b"/CharProcs << /a 6 0 R /b 6 0 R >> /Encoding << /Type /Encoding /Differences [97 /a /b] >> "
             b"/FirstChar 97 /LastChar 98 /Widths [600 700] /Resources << >> >>")
    objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>",
        type3,
        stream(b"BT /F1 20 Tf 72 700 Td (abba ab) Tj 0 -30 Td (ba) Tj ET"),
        stream(b"600 0 0 0 750 750 d1 0 0 750 750 re f"),
    ]
    write_pdf(out("type3.pdf"), objects)

    # Inherited resources and media box, no contents, empty contents.
    objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [3 0 R 6 0 R 7 0 R] /Count 3 /Resources << /Font << /F1 4 0 R >> >> /MediaBox [0 0 300 300] /Rotate 90 >>",
        b"<< /Type /Page /Parent 2 0 R /Contents 5 0 R >>",
        HELVETICA,
        stream(b"BT /F1 12 Tf 20 250 Td (inherited) Tj ET"),
        b"<< /Type /Page /Parent 2 0 R >>",
        b"<< /Type /Page /Parent 2 0 R /Contents 8 0 R /Rotate 0 >>",
        stream(b""),
    ]
    write_pdf(out("inherited.pdf"), objects)


if __name__ == "__main__":
    os.makedirs(sys.argv[1], exist_ok=True)
    cases(sys.argv[1])
