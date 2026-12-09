#!/usr/bin/env python3
"""Writes OneNote section files for Tika's OneNoteParser, byte for byte per
[MS-ONESTORE] (2010 format: header, file node lists in fragments, object
spaces, revision manifests with global ID tables, object groups, property
sets) and per [MS-ONESTORE] 2.8 / [MS-FSSHTTPB] (alternative packaging),
plus truncated and mutated copies. Deterministic: every random choice comes
from random.Random seeded per vector.

usage: gen_onenote.py <output directory>
Writes NAME.bin and NAME.type for every vector.
"""

import os
import random
import struct
import sys

TYPE = "application/onenote; format=one"

LIST_MAGIC = 0xA4567AB1F5F7F4C4
FOOTER_MAGIC = 0x8BC215C38233BA4B
ONE_FILE_TYPE = "7B5C52E4-D88C-4DA7-AEB1-5378D02996D3"
ONE_FILE_FORMAT = "109ADD3F-911B-49F5-A5D0-1791EDC8AED8"
ALT_FILE_FORMAT = "638DE92F-A6D4-4BC1-9A36-B3FC2511A5B7"

# Property IDs ([MS-ONE] 2.1.12).
P = dict(
    PageWidth=0x14001C01, PageHeight=0x14001C02, OutlineElementChildLevel=0x0C001C03,
    Bold=0x08001C04, Italic=0x08001C05, Font=0x1C001C0A, FontSize=0x10001C0B,
    FontColor=0x14001C0C, RgOutlineIndentDistance=0x1C001C12,
    ContentChildNodes=0x24001C1F, ElementChildNodes=0x24001C20,
    RichEditTextUnicode=0x1C001C22, NotebookManagementEntityGuid=0x1C001C30,
    LanguageID=0x14001C3B, PictureContainer=0x20001C3F, TopologyCreationTimeStamp=0x18001C65,
    IsTitleText=0x08001CB4, CachedTitleString=0x1C001CF3, CreationTimeStamp=0x14001D09,
    ChildGraphSpaceElementNodes=0x2C001D63, Author=0x1C001D75,
    LastModifiedTimeStamp=0x18001D77, AuthorOriginal=0x20001D78,
    AuthorMostRecent=0x20001D79, LastModifiedTime=0x14001D7A,
    EmbeddedFileContainer=0x20001D9B, EmbeddedFileName=0x1C001D9C, ImageFilename=0x1C001DD7,
    TextRunIndex=0x1C001E12, TextRunFormatting=0x24001E13, Hyperlink=0x08001E14,
    WzHyperlinkUrl=0x1C001E20, ImageAltText=0x1C001E58, ParagraphStyle=0x2000342C,
    TextExtendedAscii=0x1C003498, ParagraphStyleId=0x1C00345A, NoteTagStates=0x04003489,
    SectionDisplayName=0x1C00349B, CachedTitleStringFromPage=0x1C001D3C,
    VersionHistoryGraphSpaceContextNodes=0x3400347B,
)

# JCIDs ([MS-ONE] 2.1.13).
J = dict(
    Section=0x00060007, PageSeries=0x00060008, Page=0x0006000B, Outline=0x0006000C,
    OutlineElement=0x0006000D, RichText=0x0006000E, Image=0x00060011, Title=0x0006002C,
    PageMetaData=0x00020030, SectionMetaData=0x00020031, EmbeddedFile=0x00060035,
    PageManifest=0x00060037, Author=0x00120001, ParagraphStyle=0x0012004D,
    RevisionMetaData=0x00020044,
)

# Edge-case switches, set by main() for single vectors.
EDGE = {"self_reference": None, "file_data_overrun": None}

WORDS = ("alpha beta gamma delta notes meeting agenda budget design review "
         "release plan travel recipe garden kitchen project task draft summary "
         "Überblick café naïve résumé Ελληνικά русский 日本語 中文 한국어 "
         "العربية עברית").split()


def guid_bytes(text):
    """A GUID string in the file's (mixed-endian) byte order."""
    h = text.replace("-", "")
    raw = bytes.fromhex(h)
    return raw[3::-1] + raw[5:3:-1] + raw[7:5:-1] + raw[8:]


def u8(v): return struct.pack("<B", v & 0xFF)
def u16(v): return struct.pack("<H", v & 0xFFFF)
def u32(v): return struct.pack("<I", v & 0xFFFFFFFF)
def u64(v): return struct.pack("<Q", v & 0xFFFFFFFFFFFFFFFF)


class Doc:
    """One OneNote file under construction."""

    def __init__(self, rng):
        self.rng = rng
        self.buf = bytearray(1024)
        self.next_list_id = 0x10

    def place(self, data, align=8):
        while len(self.buf) % align:
            self.buf.append(0)
        offset = len(self.buf)
        self.buf += data
        return offset

    def list_id(self):
        self.next_list_id += 1
        return self.next_list_id

    def ref_formats(self, stp, cb):
        """Chunk reference formats that can express (stp, cb)."""
        stps = [0, 1]
        if stp % 8 == 0 and stp // 8 <= 0xFFFF:
            stps.append(2)
        if stp % 8 == 0:
            stps.append(3)
        cbs = [0, 1]
        if cb % 8 == 0 and cb // 8 <= 0xFF:
            cbs.append(2)
        if cb % 8 == 0 and cb // 8 <= 0xFFFF:
            cbs.append(3)
        return self.rng.choice(stps), self.rng.choice(cbs)

    def node(self, node_id, body=b"", base_type=0, ref=None, formats=None, size_delta=0):
        """A FileNode: header, chunk reference (base types 1 and 2), body."""
        ref_bytes = b""
        stp_format = cb_format = 0
        if base_type in (1, 2):
            stp, cb = ref
            stp_format, cb_format = formats or self.ref_formats(stp & 0xFFFFFFFFFFFFFFFF, cb)
            ref_bytes = ([u64(stp), u32(stp), u16(stp >> 3), u32(stp >> 3)][stp_format]
                         + [u32(cb), u64(cb), u8(cb >> 3), u16(cb >> 3)][cb_format])
        size = 4 + len(ref_bytes) + len(body) + size_delta
        header = (node_id | (size << 10) | (stp_format << 23) | (cb_format << 25)
                  | (base_type << 27) | (1 << 31))
        return u32(header) + ref_bytes + body

    def file_node_list(self, nodes, fragments=None):
        """Places a file node list, split into fragments; its first fragment's
        reference."""
        rng = self.rng
        list_id = self.list_id()
        if fragments is None:
            fragments = 1 if len(nodes) < 3 or rng.random() < 0.6 else rng.randint(2, 3)
        cut = sorted(rng.sample(range(1, len(nodes)), min(fragments - 1, max(len(nodes) - 1, 0))))
        parts = [nodes[a:b] for a, b in zip([0] + cut, cut + [len(nodes)])]
        next_ref = (-1, 0)
        for sequence in reversed(range(len(parts))):
            body = u64(LIST_MAGIC) + u32(list_id) + u32(sequence) + b"".join(parts[sequence])
            ending = rng.choice(["zero", "exact", "terminator", "zero8"])
            if ending == "zero":
                body += b"\0" * 4
            elif ending == "zero8":
                body += b"\0" * rng.randint(4, 12)
            elif ending == "terminator":
                body += u32(0xFF | (4 << 10) | (1 << 31)) + b"\0" * rng.choice([0, 4])
            body += u64(next_ref[0]) + u32(next_ref[1]) + u64(FOOTER_MAGIC)
            while len(body) % 8:
                # Keep compressed references possible: pad before the trailer.
                body = body[:-20] + b"\0" + body[-20:]
            next_ref = (self.place(body), len(body))
        return next_ref

    def header(self, root_ref, legacy=None, file_format=ONE_FILE_FORMAT):
        rng = self.rng
        h = bytearray(1024)
        h[0:16] = guid_bytes(ONE_FILE_TYPE)
        h[16:32] = bytes(rng.getrandbits(8) for _ in range(16))
        h[32:48] = legacy or bytes(16)
        h[48:64] = guid_bytes(file_format)
        h[64:80] = u32(0x2A) + u32(0x2A) + u32(0x2A) + u32(0x2A)
        h[96:100] = u32(rng.randint(0, 5))
        h[104:112] = u64(rng.getrandbits(64))
        h[120:124] = u32(rng.getrandbits(16))
        h[144:148] = u32(rng.getrandbits(32))
        h[172:184] = u64(root_ref[0]) + u32(root_ref[1])
        h[196:204] = u64(len(self.buf))
        h[228:236] = u64(rng.randint(0, 9))
        h[252:256] = u32(0)
        h[280:296] = b"".join(u32(0x1000 + rng.randint(0, 0xFFFF)) for _ in range(4))
        self.buf[0:1024] = h


def ex_guid(guid, n):
    return guid + u32(n)


def compact(index, n):
    return u32((n & 0xFF) | (index << 8))


def utf16(text):
    return text.encode("utf-16-le")


class Objects:
    """The objects of one object group: their global ID table, declarations
    and property sets."""

    def __init__(self, doc):
        self.doc = doc
        self.rng = doc.rng
        self.table = []          # global id table entries (index, guid)
        self.declared = []       # (compact, jcid, propset bytes)
        self.next_index = 0

    def new_id(self):
        rng = self.rng
        guid = bytes(rng.getrandbits(8) for _ in range(16))
        index = self.next_index + rng.choice([0, 0, 0, 7])
        self.next_index = index + 1
        self.table.append((index, guid))
        return (index, rng.randint(0, 40))

    def declare(self, jcid, props, oids=(), osids=None, contexts=None):
        object_id = self.new_id()
        self.declared.append((object_id, jcid, prop_set(props, oids, osids, contexts)))
        return object_id


def prop_set(props, oids=(), osids=None, contexts=None, rng=None):
    """ObjectSpaceObjectPropSet: the OID stream (with the OSID-absent and
    extended-streams bits), optional OSID and context-ID streams, then the
    property set."""
    header = len(oids) | ((1 if osids is None else 0) << 31) | ((1 if contexts is not None else 0) << 30)
    out = u32(header) + b"".join(compact(i, n) for i, n in oids)
    if osids is not None:
        out += u32(len(osids)) + b"".join(compact(i, n) for i, n in osids)
    if contexts is not None:
        out += u32(len(contexts)) + b"".join(compact(i, n) for i, n in contexts)
    return out + property_set(props)


def property_set(props):
    out = u16(len(props)) + b"".join(u32(pid) for pid, _ in props)
    return out + b"".join(value for _, value in props)


def raw(data):
    return u32(len(data)) + data


def rich_text(rng):
    """RichEditTextUnicode data in its variants."""
    words = " ".join(rng.choice(WORDS) for _ in range(rng.randint(1, 9)))
    kind = rng.random()
    if kind < 0.12:
        url = "https://example.com/" + rng.choice(WORDS[:20])
        text = "﷟HYPERLINK" + rng.choice([" ", "\t", "  "]) + '"' + url + '"' + words
    elif kind < 0.16:
        text = '﷟HYPERLINK "x"' + words + '"tail'
    elif kind < 0.22:
        text = words + rng.choice(["\u0001", "\u0085", "\u000b", "￾", "😀", "\r\n"]) + words
    else:
        text = words
    data = utf16(text)
    ending = rng.random()
    if ending < 0.7:
        data += b"\0\0"
    elif ending < 0.8:
        data += b"\0\0" + utf16(" after null") + b"\0\0"
    elif ending < 0.85:
        data = b"\0\0" + data
    elif ending < 0.9:
        data += b"\0"
    return data


def ascii_text(rng):
    words = " ".join(rng.choice(WORDS[:20]) for _ in range(rng.randint(1, 8)))
    if rng.random() < 0.1:
        words += rng.choice(["\t", "\x01", "\x7f"])
    return words.encode("ascii")


def build_page(objects, rng, authors, styles):
    """A page with title, outlines, outline elements and rich text."""
    texts = []
    for _ in range(rng.randint(1, 3)):
        props = []
        if rng.random() < 0.6:
            props.append((P["RichEditTextUnicode"], raw(rich_text(rng))))
        if rng.random() < 0.4 or not props:
            props.append((P["TextExtendedAscii"], raw(ascii_text(rng))))
        props.append((P["TextRunIndex"], raw(u32(3) + u32(7))))
        oids = ()
        if styles and rng.random() < 0.5:
            oids = tuple(rng.sample(styles, min(len(styles), rng.randint(1, 2))))
            props.append((P["TextRunFormatting"], u32(len(oids))))
        if rng.random() < 0.3:
            props.append((P["LanguageID"], u32(1033)))
        rng.shuffle(props)
        texts.append(objects.declare(J["RichText"], props, oids))
    elements = []
    for text in texts:
        props = [(P["ContentChildNodes"], u32(1)),
                 (P["CreationTimeStamp"], u32(rng.randint(0, 2**31))),
                 (P["LastModifiedTime"], u32(rng.randint(0, 2**31)))]
        if rng.random() < 0.3:
            props.append((P["RgOutlineIndentDistance"], raw(u32(1) + struct.pack("<f", 0.5))))
        elements.append(objects.declare(J["OutlineElement"], props, (text,)))
    outline = objects.declare(J["Outline"], [(P["ElementChildNodes"], u32(len(elements))),
                                             (P["OutlineElementChildLevel"], u8(1))], tuple(elements))
    title_text = objects.declare(J["RichText"], [(P["RichEditTextUnicode"], raw(rich_text(rng)))])
    title_element = objects.declare(J["OutlineElement"], [(P["ContentChildNodes"], u32(1))], (title_text,))
    title = objects.declare(J["Title"], [(P["ElementChildNodes"], u32(1))], (title_element,))
    page_props = [(P["ElementChildNodes"], u32(2)),
                  (P["CachedTitleString"], raw(utf16(rng.choice(WORDS)))),
                  (P["PageWidth"], u32(0x4100)), (P["PageHeight"], u32(0x4200))]
    page = objects.declare(J["Page"], page_props, (title, outline))
    meta_props = [(P["CachedTitleStringFromPage"], raw(utf16(rng.choice(WORDS)))),
                  (P["TopologyCreationTimeStamp"], u64(rng.getrandbits(56)))]
    oids = []
    if authors:
        if rng.random() < 0.7:
            meta_props.append((P["AuthorMostRecent"], b""))
            oids.append(rng.choice(authors))
        if rng.random() < 0.5:
            meta_props.append((P["AuthorOriginal"], b""))
            oids.append(rng.choice(authors))
    if rng.random() < 0.7:
        meta_props.append((P["LastModifiedTimeStamp"], u64(rng.randint(0, 2**60))))
    objects.declare(J["PageMetaData"], meta_props, tuple(oids))
    return page


def build_objects(doc, rng):
    objects = Objects(doc)
    authors = []
    for _ in range(rng.choice([0, 1, 1, 2, 3])):
        name = rng.choice(["Ada Lovelace", "Alan Turing", "Grace Hopper", "Ada Lovelace", "Ünal Şahin"])
        authors.append(objects.declare(J["Author"], [(P["Author"], raw(utf16(name)))]))
    styles = []
    for _ in range(rng.randint(0, 2)):
        styles.append(objects.declare(J["ParagraphStyle"], [(P["Font"], raw(utf16("Calibri"))),
                                                           (P["FontSize"], u16(22)),
                                                           (P["Bold"], b"")]))
    pages = [build_page(objects, rng, authors, styles) for _ in range(rng.randint(1, 2))]
    if EDGE["self_reference"] is not None:
        # An object whose property refers to the object itself.
        object_id = objects.new_id()
        props = [(P["ContentChildNodes"], u32(1))]
        if EDGE["self_reference"]:
            # Text before the reference: every round writes it.
            props.insert(0, (P["TextExtendedAscii"], raw(b"looping words of text")))
        objects.declared.append((object_id, J["RichText"], prop_set(props, (object_id,))))
    if rng.random() < 0.3:
        image = objects.declare(J["Image"], [(P["ImageFilename"], raw(utf16("pic.png"))),
                                            (P["ImageAltText"], raw(utf16("alt text"))),
                                            (P["PictureContainer"], b"")], (pages[0],))
        pages.append(image)
    if rng.random() < 0.2:
        # A property array (type 0x10) and a nested property set (0x11).
        array = u32(2) + u32(P["FontSize"]) + u16(1) + u16(2)
        nested = property_set([(P["TextExtendedAscii"], raw(b"nested property text"))])
        pages.append(objects.declare(J["SectionMetaData"],
                                     [(0x40003499, array), (0x44000001, nested)]))
    manifests = [objects.declare(J["PageManifest"], [(P["ContentChildNodes"], u32(1))], (page,))
                 for page in pages]
    series = objects.declare(J["PageSeries"], [(P["ElementChildNodes"], u32(len(manifests)))],
                             tuple(manifests))
    section = objects.declare(J["Section"], [(P["ElementChildNodes"], u32(1)),
                                             (P["SectionDisplayName"], raw(utf16("Section")))],
                              (series,))
    return objects, section


def declaration_node(doc, rng, object_id, jcid, blob):
    """One of the object declarations that carry a property set."""
    ref = (doc.place(blob), len(blob))
    index, n = object_id
    oid = compact(index, n)
    kind = rng.choice([0xA4, 0xA4, 0xA5, 0xC4, 0xC5, 0x2D, 0x2E])
    if kind in (0x2D, 0x2E):
        body = oid + u32(jcid & 0x3FF) + u16(0)
        body += u8(rng.randint(0, 255)) if kind == 0x2D else u32(rng.randint(0, 9))
        if jcid & 0x3FF == 0:
            body = oid + u32(1) + u16(0) + body[10:]
    else:
        body = oid + u32(jcid) + u8(rng.randint(0, 3))
        body += u8(rng.randint(0, 255)) if kind in (0xA4, 0xC4) else u32(rng.randint(0, 9))
        if kind in (0xC4, 0xC5):
            body += bytes(rng.getrandbits(8) for _ in range(16))
    return doc.node(kind, body, 1, ref)


def global_id_nodes(entries):
    nodes = [None]  # placeholder for the start node, set by the caller
    for index, guid in entries:
        nodes.append((0x24, u32(index) + guid))
    return nodes


def object_group(doc, rng, objects, group_id, extra=()):
    nodes = [doc.node(0xB4, ex_guid(group_id, 1))]
    nodes.append(doc.node(rng.choice([0x21, 0x22]), u8(0) if rng.random() < 0.5 else b""))
    for index, guid in objects.table:
        nodes.append(doc.node(0x24, u32(index) + guid))
    nodes.append(doc.node(0x28))
    declarations = list(objects.declared)
    rng.shuffle(declarations)
    for object_id, jcid, blob in declarations:
        nodes.append(declaration_node(doc, rng, object_id, jcid, blob))
    nodes.extend(extra)
    nodes.append(doc.node(0xB8))
    return doc.file_node_list(nodes)


def file_data_store(doc, rng, count):
    nodes = []
    for _ in range(count):
        data = bytes(rng.getrandbits(8) for _ in range(rng.choice([0, 5, 64, 300])))
        if rng.random() < 0.5:
            data = b"embedded text payload " * rng.randint(1, 4)
        overrun = EDGE["file_data_overrun"] or 0
        blob = (bytes(rng.getrandbits(8) for _ in range(16)) + u64(len(data) + overrun) + u32(0)
                + u64(0) + data)
        while len(blob) % 8:
            blob += b"\0"
        blob += bytes(rng.getrandbits(8) for _ in range(16))
        ref = (doc.place(blob), len(blob))
        if overrun:
            # The data's length and the reference's run past the file.
            ref = (ref[0], len(blob) + overrun)
        nodes.append(doc.node(0x94, bytes(rng.getrandbits(8) for _ in range(16)), 1, ref))
    return doc.file_node_list(nodes) if nodes else None


def file_data_3(doc, rng, objects):
    """ObjectDeclarationFileData3RefCountFND with an <ifndf> reference."""
    object_id = objects.new_id()
    guid = "{%08X-%04X-%04X-%04X-%012X}" % (rng.getrandbits(32), rng.getrandbits(16),
                                           rng.getrandbits(16), rng.getrandbits(16),
                                           rng.getrandbits(48))
    variant = rng.random()
    if variant < 0.1:
        guid = guid[:5] + "G" + guid[6:]
    elif variant < 0.2:
        guid = guid[:5] + "+" + guid[6:]
    elif variant < 0.25:
        guid = guid.lower()
    text = "<ifndf>" + guid if rng.random() < 0.8 else "<file>" + "ab" * rng.randint(0, 20)
    data = utf16(text)
    body = compact(*object_id) + u32(0x00080000 | 0x11) + u8(1) + u32(len(text)) + data
    body += u32(4) + utf16(".png")
    return doc.node(0x72, body)


def build_section(seed):
    rng = random.Random(seed)
    doc = Doc(rng)
    revisions = rng.choice([1, 1, 2, 2, 3])
    manifest_nodes = [doc.node(0x14, ex_guid(rng.randbytes(16), 1) + u32(0))]
    rids = []
    previous_table = None
    for revision in range(revisions):
        objects, section = build_objects(doc, rng)
        extra = [file_data_3(doc, rng, objects)] if rng.random() < 0.3 else []
        group = rng.randbytes(16)
        group_ref = object_group(doc, rng, objects, group, extra)
        rid = rng.randbytes(16)
        dependent = rids[-1] if rids and rng.random() < 0.7 else bytes(16)
        start_kind = rng.choice([0x1E, 0x1E, 0x1F, 0x1B])
        body = ex_guid(rid, 1) + ex_guid(dependent, 1 if dependent != bytes(16) else 0)
        if start_kind == 0x1B:
            body += u64(rng.getrandbits(63))
        body += u32(1) + u16(0)
        if start_kind == 0x1F:
            body += ex_guid(rng.randbytes(16), 2)
        manifest_nodes.append(doc.node(start_kind, body))
        if rng.random() < 0.5:
            overrides = u32(2) + u32(1) + u32(0) + b"\1\2" + u32(5)
            manifest_nodes.append(doc.node(0x84, overrides))
        manifest_nodes.append(doc.node(0xB0, ex_guid(group, 1), 2, group_ref))
        manifest_nodes.append(doc.node(0x22))
        if dependent != bytes(16) and rng.random() < 0.5:
            source = previous_table[0][0]
            manifest_nodes.append(doc.node(0x25, u32(source) + u32(900)))
            manifest_nodes.append(doc.node(0x26, u32(source) + u32(1) + u32(901)))
        manifest_nodes.append(doc.node(0x28))
        index, n = section
        root = dict(objects.table)[index]
        manifest_nodes.append(doc.node(0x5A, ex_guid(root, n) + u32(1)))
        if rng.random() < 0.3:
            manifest_nodes.append(doc.node(0x59, compact(index, n) + u32(2)))
        manifest_nodes.append(doc.node(0x1C))
        if rng.random() < 0.3:
            manifest_nodes.append(doc.node(0x5C, ex_guid(rid, 1) + u32(1)))
        if rng.random() < 0.2:
            manifest_nodes.append(doc.node(0x5D, ex_guid(rid, 1) + u32(2) + ex_guid(rng.randbytes(16), 3)))
        rids.append(rid)
        previous_table = objects.table
    revision_list = doc.file_node_list(manifest_nodes)
    space = rng.randbytes(16)
    space_list = doc.file_node_list([doc.node(0x0C, ex_guid(space, 1)),
                                     doc.node(0x10, b"", 2, revision_list)])
    root_nodes = [doc.node(0x04, ex_guid(space, 1)),
                  doc.node(0x08, ex_guid(space, 1), 2, space_list)]
    count = rng.choice([0, 0, 1, 2]) if EDGE["file_data_overrun"] is None else 1
    store = file_data_store(doc, rng, count)
    if store:
        root_nodes.append(doc.node(0x90, b"", 2, store))
    if rng.random() < 0.2:
        root_nodes.append(doc.node(0x8C, ex_guid(rng.randbytes(16), 4)))
    root_ref = doc.file_node_list(root_nodes)
    doc.header(root_ref)
    return bytes(doc.buf)


def alt_packaging(seed):
    """Alternative packaging: header GUIDs, reserved, the packaging start
    stream object header, then content with strings for the dump."""
    rng = random.Random(seed)
    out = bytearray(guid_bytes(ONE_FILE_TYPE) + rng.randbytes(16))
    legacy = rng.randbytes(16)
    out += legacy + guid_bytes(ALT_FILE_FORMAT) + u32(0)
    kind = rng.random()
    if kind < 0.35:
        object_type, compound = 0x7A, rng.choice([0, 1])
    elif kind < 0.5:
        object_type, compound = 0x15, rng.choice([0, 1])   # compound type
    elif kind < 0.7:
        object_type, compound = rng.choice([0x03, 0x08, 0x7B, 0x100, 0x3FFF]), 0
    else:
        object_type, compound = rng.randint(0, 0x3FFF), rng.randint(0, 1)
    header_type = 2 if rng.random() < 0.85 else rng.choice([0, 1, 3])
    length = rng.choice([0, 100, 32767, rng.randint(0, 32767)])
    out += u32(header_type | (compound << 2) | (object_type << 3) | (length << 17))
    out += rng.choice([b"\x00", b"\x02", b"\x08", b"\x80"]) + rng.randbytes(16)
    body = bytearray()
    for _ in range(rng.randint(1, 30)):
        choice = rng.random()
        words = " ".join(rng.choice(WORDS) for _ in range(rng.randint(1, 8)))
        if choice < 0.35:
            body += words.encode("latin-1", "replace")
        elif choice < 0.7:
            body += words.encode("utf-16-le", "replace")
        elif choice < 0.8:
            body += bytes(rng.choice(range(0xA0, 0x100)) for _ in range(rng.randint(5, 20)))
        else:
            body += rng.randbytes(rng.randint(1, 40))
        body += rng.choice([b"\0", b"\x01", b"\n", b"  ", b""])
    out += body
    target = rng.choice([296, 300, 400, 1024, 2000])
    while len(out) < target:
        out += b"\0"
    return bytes(out)


def mutate(data, rng):
    data = bytearray(data)
    kind = rng.random()
    if kind < 0.3:
        return bytes(data[:rng.randint(0, len(data) - 1)])
    if kind < 0.6:
        for _ in range(rng.randint(1, 4)):
            position = rng.randrange(len(data))
            data[position] = rng.getrandbits(8)
        return bytes(data)
    if kind < 0.8:
        position = rng.randrange(1024, len(data)) if len(data) > 1028 else rng.randrange(len(data))
        value = rng.choice([0, 1, 0xFF, 0xFFFF, 0x7FFFFFFF, 0xFFFFFFFF, rng.getrandbits(32)])
        data[position:position + 4] = u32(value)[:len(data) - position]
        return bytes(data)
    # Shift: drop or duplicate a span after the header.
    start = rng.randrange(1024, len(data)) if len(data) > 1100 else 0
    span = rng.randint(1, 16)
    if rng.random() < 0.5:
        del data[start:start + span]
    else:
        data[start:start] = data[start:start + span]
    return bytes(data)


def write(directory, name, data):
    with open(os.path.join(directory, name + ".bin"), "wb") as out:
        out.write(data)
    with open(os.path.join(directory, name + ".type"), "w") as out:
        out.write(TYPE)


def main():
    directory = sys.argv[1]
    os.makedirs(directory, exist_ok=True)
    sections = []
    for seed in range(140):
        data = build_section(20261209 + seed)
        sections.append(data)
        write(directory, "s%03d" % seed, data)
    rng = random.Random(77)
    for index in range(240):
        source = sections[rng.randrange(len(sections))]
        write(directory, "m%03d" % index, mutate(source, rng))
    for seed in range(90):
        write(directory, "a%03d" % seed, alt_packaging(4242 + seed))
    # Hand-made edge cases.
    legacy_one = bytearray(sections[0])
    legacy_one[32] = 1
    write(directory, "e000-legacy-not-alt", bytes(legacy_one))
    write(directory, "e001-short", sections[0][:295])
    write(directory, "e002-header-only", sections[0][:1024])
    write(directory, "e003-one-byte", b"\x01")
    # Strings either side of the dump's 1,000,000-byte buffer boundary,
    # and one across it; zeros elsewhere.
    for name, crossing, offset in (("e004-alt-large", b"crossing the buffer boundary words", 999_985),):
        big = bytearray(alt_packaging(99)[:72]) + u32(0)
        big += b"\0" * (999_800 - len(big))
        big += b"before the boundary words\0" + "wide words before it\0".encode("utf-16-le")
        big += b"\0" * (offset - len(big)) + crossing + b"\1\0"
        big += b"after the boundary words\0" + "wide words after it".encode("utf-16-le") + b"\0" * 64
        write(directory, name, bytes(big))
    for name, key, value in (("e006-self-reference", "self_reference", False),
                             ("e007-self-reference-text", "self_reference", True),
                             ("e008-file-data-past-end", "file_data_overrun", 4000),
                             ("e009-file-data-too-long", "file_data_overrun", 10**7)):
        EDGE[key] = value
        write(directory, name, build_section(31337))
        EDGE[key] = None
    hello = b"hello garbage\n"
    write(directory, "e005-garbage", hello)


if __name__ == "__main__":
    main()
