# Clean-room spec: `java.awt.geom` as froe needs it (AffineTransform width mapping, Path2D segment counting)

Behavioural specification for re-implementing, without reading OpenJDK
source, the two small pieces of `java.awt.geom` that froe's PDF font code
reproduces. The reference JVM is the pinned image
`apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9`
(Temurin 21.0.10+7, linux/amd64). Origin of the code being replaced:
`java/awt/geom/AffineTransform.java` and `java/awt/geom/Path2D.java`
(GPLv2 + Classpath Exception, Oracle). The PDFBox/FontBox callers around
them are Apache-2.0 and may be read freely.

## 1. Scope

| Surface | froe consumer | Needed |
|---|---|---|
| `new AffineTransform(float m00, m10, m01, m11, m02, m12)` (via `Matrix.createAffineTransform()` of a font matrix), then `scale(1000, 1000)`, then `transform(new Point2D.Float(w, 0), dst)` and `(float) dst.getX()` | `tika/pdf/font/type1.rs`, `tika/pdf/font/type1c.rs` (PDFBox `PDType1Font` / `PDType1CFont` `getWidthFromFont`: glyph width in text-space units × 1000), reached through `tika/pdf/font/mapper.rs` | one function: `(width: f32, font matrix: [f32; 6]) -> f32` |
| `GeneralPath` (`Path2D.Float`) segment bookkeeping: `moveTo`, `lineTo`, `curveTo`, `closePath`, `getCurrentPoint() != null`, `append(PathIterator, connect=false)` of another path and of the path itself | `tika/pdf/font/charstring.rs` (FontBox `Type1CharString.render` / `seac`), only to decide whether `seac` throws | the segment *count* and the *kind of the last segment*; coordinates are never needed |

Nothing else of `java.awt.geom` is used (no inverse, no concatenation, no
shapes, no bounds).

## 2. Required behaviour

### 2.1 Width through the font matrix

Inputs: a `float` width `w` and a font matrix of six `float`s
`[a, b, c, d, e, f]` in PDF order (`a`=m00, `b`=m10, `c`=m01, `d`=m11,
`e`=m02, `f`=m12). All six are widened to `double` exactly.

Mathematically the result is the x coordinate of the point `(w, 0)`
mapped by the matrix after both scale factors are multiplied by 1000
(public Javadoc formula: `x' = m00·x + m01·y + m02`). Java does **not**
evaluate that general formula; it omits terms according to which matrix
entries are *exactly* zero or one, and that is observable for signed
zeros, NaN and infinities. Required behaviour (every row probed, WP16:
`width/hand/*`, `width/entry/*`, `width/product/*` and the seeded corpus,
reproduced bit for bit; a NaN's bits come from the host CPU, so only
"NaN" is compared):

Classify the **original** matrix (comparisons are Java `double ==`: `-0.0`
equals `0.0`, NaN equals nothing):

- *translate present* ⇔ not (`e == 0` and `f == 0`).
- If `b == 0` and `c == 0`:
  - if `a == 1` and `d == 1`: class **I** (no scale, no shear);
  - otherwise class **S** (scale only).
- Else if `a == 0` and `d == 0`: class **H** (shear only).
- Else class **SH** (scale and shear).

Apply the scale by 1000 (both axes):

- **SH**: `a ← a·1000`, `d ← d·1000`, `b ← b·1000`, `c ← c·1000`
  (class stays SH: a non-zero `b`/`c` cannot become zero).
- **H**: `b ← b·1000`, `c ← c·1000`; `a` and `d` stay as they are (zero).
- **S**: `a ← a·1000`, `d ← d·1000`; if afterwards `a == 1` and `d == 1`
  exactly, the class becomes **I**. (No `float` `a` makes `(double) a ·
  1000` exactly 1: WP16 searched ±100,000 ulps around `0.001f`. And I maps
  `w` to `w`, which `w · 1` equals bit for bit, so this edge is not
  observable.)
- **I**: `a` and `d` are *set* to 1000 (not multiplied); class becomes
  **S**.

Map `(w, 0)` with `y = +0.0`, evaluating left to right in `double`, in
round-to-nearest:

| Class | x' (translate absent) | x' (translate present) |
|---|---|---|
| SH | `w·a + y·c` | `(w·a + y·c) + e` |
| H | `y·c` (the width is ignored) | `y·c + e` |
| S | `w·a` | `w·a + e` |
| I | `w` | `w + e` |

The result is `(float) x'` (IEEE round-to-nearest-even narrowing; NaN
stays NaN, overflow gives ±Infinity).

Consequences froe depends on (examples to pin in tests):
- identity-like matrix `[0.001,0,0,0.001,0,0]`, `w = 500`: result is
  `(float)(500 · (double)0.001f · 1000)`, not `500 · 1`;
- `[1,0,0,1,5,0]`, `w = 2` → `2005`;
- `[0,1,1,0,0,0]`, `w = 2` → `+0.0` (class H ignores the width);
- `[0.002,0,0.5,0.001,0,0]`, `w = 2` → `4.0`;
- a NaN in `a` → NaN; a NaN in `c` (classes H/SH) → NaN even though
  `y = 0`; `-0.0` results survive only where no `+0.0` term is added.

Note that the translation `e` *is* added to a width (PDFBox transforms a
point, not a vector); that is intended.

### 2.2 Path segment bookkeeping (`Path2D`)

Model a path as (number of segments, kind of last segment), with kinds
MOVE, DRAW (line or cubic), CLOSE. Starting empty:

- `moveTo`: if the last segment is MOVE, it is replaced (count unchanged);
  otherwise a MOVE is appended.
- `lineTo` / `curveTo`: append DRAW. (In FontBox's handler these are only
  issued when a current point exists; when none exists the handler issues
  `moveTo` instead — that is FontBox logic.)
- `closePath`: if the path is non-empty and the last segment is not CLOSE,
  append CLOSE; otherwise nothing (probed, WP16: `path/hand/9`, `/10`).
- `getCurrentPoint()` is non-null exactly when the path has at least one
  segment, including a path whose last segment is CLOSE (probed, WP16:
  `path/hand/6`, `/8`, `/9`, `path/size/z/*`).
- `append(other.getPathIterator(null), false)` for a *different* path:
  every segment of `other` is replayed; its first segment is a MOVE (all
  paths here start with one), which, by the `moveTo` rule, *replaces* a
  trailing MOVE of the target. So: count += other.count − (1 if the
  target's last segment is MOVE else 0); last kind = other's last kind.
  An empty `other` changes nothing.
- `append` of a path **to itself** (FontBox `seac` whose base or accent
  glyph is the glyph being rendered): if the path has at most one segment,
  it completes with no change; with two or more segments Java throws an
  `ArrayIndexOutOfBoundsException` (the iterator reads past data that
  grows under it). froe only needs "throws a runtime exception, failing the
  glyph" — the exact message is not observed by any consumer. Probed,
  WP16 (`path/size/*/0..120`, `path/all/*`, the seeded corpus): the class
  is `ArrayIndexOutOfBoundsException` for every path of two or more
  segments at every size tried, curves included; 0/1-segment paths are
  unchanged.

## 3. Public references

- `java.awt.geom.AffineTransform` Javadoc (Java SE 21): matrix layout,
  constructor argument order, `scale`, `transform(Point2D, Point2D)`,
  `getType()` (the documented type flags mirror the classification above).
- `java.awt.geom.Path2D` / `Path2D.Float` Javadoc: `moveTo`, `closePath`,
  `append(PathIterator, boolean)`, `getCurrentPoint`.
- `java.awt.geom.Point2D.Float` Javadoc: `setLocation(double, double)`
  narrows to `float`.
- JLS §15.17.2 / §15.18.2 (floating-point `*` and `+`), §5.1.3 (narrowing
  `double` → `float`), IEEE 754-2019.
- PDFBox 2.0.35 `PDType1Font.getWidthFromFont`, `PDType1CFont.getWidthFromFont`,
  FontBox `Type1CharString.render`/`seac` (Apache-2.0) for the call sites.

## 4. Black-box probe plan

Run in the image with `java Probe.java` (single-file launch):

1. Width mapping: for every matrix in a corpus, print
   `Float.floatToRawIntBits((float) at.transform(new Point2D.Float(w,0), null).getX())`
   after `AffineTransform at = new AffineTransform(a,b,c,d,e,f); at.scale(1000,1000);`.
   Corpus: each of the six entries drawn from {0, -0, 1, -1, 0.001f,
   1e-3f·k for small k, 1e30f, -1e30f, Float.MIN_VALUE, Float.MAX_VALUE,
   ±Infinity, NaN, random floats}; widths from {0, -0, 1, 250, 500, 1000,
   ±Infinity, NaN, Float.MAX_VALUE, random}. Include the S→I edge (find
   floats `a` with `(double)a·1000 == 1.0` exactly, if any; e.g. search
   the neighbourhood of 0.001f) and record `at.getType()` alongside.
   Write one TSV line per case: 7 input bit patterns, output bits.
2. Path model: build `GeneralPath`s from random sequences of
   moveTo/lineTo/curveTo/closePath (the latter two only when
   `getCurrentPoint() != null`, mirroring FontBox), print the iterator's
   segment count and last segment type; then append a second random path
   with `append(p2.getPathIterator(null), false)` and print again; then
   self-append and print the exception class or "ok".

## 5. Existing froe tests and fixtures that must keep passing

- `crates/froe/src/tika/pdf/font/geom/tests.rs` (the WP16 probe corpus,
  `tests/fixtures/clean-room/wp16-awt-geom/`; it replaces the deleted R52
  port's `states_pick_the_terms`).
- `crates/froe/src/tika/pdf/font/charstring.rs` tests of the `seac`
  self-append (`Shape::append_itself`).
- PDF font vectors: `crates/froe/tests/fixtures/tika/pdf-font.pack.zip`,
  `pdf-font-data.pack.zip`, `pdf-text.pack.zip`, run by
  `crates/froe/tests/tika_pdf_tests.rs` and the in-crate font tests (widths
  of Type 1 / CFF glyphs flow into PDFBox's text positions).

## 6. Acceptance criteria

- The width function reproduces the probe TSV of §4.1 bit for bit
  (including NaN payload-agnostic NaN, signed zeros and infinities).
- The path model reproduces §4.2's counts, last kinds and self-append
  outcomes.
- All tests in §5 pass unchanged.
