// WP16 probe: java.awt.geom as froe's PDF font code needs it
// (docs/clean-room/spec-java-awt-geom.md §4).
//
// Public API only (process.md §2.1.5): AffineTransform (constructor, scale,
// transform, getType), Point2D.Float, GeneralPath (moveTo, lineTo, curveTo,
// closePath, getCurrentPoint, append, getPathIterator), PathIterator.
//
//   java GeomProbe.java width                   hand-picked and swept matrices
//   java GeomProbe.java width-fuzz SEED COUNT   seeded random matrices
//   java GeomProbe.java path                    hand-picked and swept paths
//   java GeomProbe.java path-fuzz SEED COUNT    seeded random paths
//
// Width cases (`width/...`): input is seven float bit patterns in hex,
// `w,a,b,c,d,e,f` (the width, then the font matrix in PDF order); result is
// the bits of (float) x' after `new AffineTransform(a,b,c,d,e,f)`,
// `scale(1000, 1000)`, `transform(new Point2D.Float(w, 0), null)`, written
// `nan` for any NaN (its payload and sign come from the host CPU). Cases
// `type/...` record `getType()` after the scale, for reference only.
//
// Path cases (`path/...`): input `OPS1|OPS2`, each a string of operations as
// FontBox's Type 1 handler issues them on a `new GeneralPath()`:
//   m  moveTo
//   l  lineTo when getCurrentPoint() != null, else moveTo
//   c  curveTo when getCurrentPoint() != null, else moveTo
//   z  closePath when getCurrentPoint() != null
//   Z  as z, then moveTo (FontBox's closepath)
// Result: `B;A;S` where B describes path 1 once built, A path 1 after
// `append(path2.getPathIterator(null), false)`, and S the outcome of then
// appending path 1 to itself: `ok:` and the description, or the exception
// class. A description is `COUNT:LAST:CP`: the iterator's segment count, the
// last segment's kind (M move, D line or cubic, C close, - none), and 1 when
// getCurrentPoint() is non-null.
//
// Written clean-room; no JDK or prior-port source consulted.

import java.awt.geom.AffineTransform;
import java.awt.geom.GeneralPath;
import java.awt.geom.PathIterator;
import java.awt.geom.Point2D;
import java.io.BufferedWriter;
import java.io.IOException;
import java.io.OutputStreamWriter;
import java.io.UncheckedIOException;
import java.io.Writer;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;
import java.util.SplittableRandom;

public class GeomProbe {
    public static void main(String[] arguments) throws IOException {
        try (Vectors vectors = new Vectors("GeomProbe")) {
            String mode = arguments.length > 0 ? arguments[0] : "";
            if (mode.equals("width") && arguments.length == 1) {
                widthCases(vectors);
            } else if (mode.equals("path") && arguments.length == 1) {
                pathCases(vectors);
            } else if ((mode.equals("width-fuzz") || mode.equals("path-fuzz")) && arguments.length == 3) {
                long seed = Long.parseLong(arguments[1]);
                int count = Integer.parseInt(arguments[2]);
                vectors.metadata("seed", Long.toString(seed));
                vectors.metadata("generator", mode + "/SplittableRandom");
                SplittableRandom random = new SplittableRandom(seed);
                for (int index = 0; index < count; index++) {
                    String id = mode + "/" + seed + "/" + index;
                    if (mode.equals("width-fuzz")) {
                        float[] m = new float[7];
                        for (int k = 0; k < 7; k++) {
                            m[k] = randomFloat(random);
                        }
                        width(vectors, "width/" + id, m);
                    } else {
                        path(vectors, "path/" + id, randomOps(random), randomOps(random));
                    }
                }
            } else {
                throw new IllegalArgumentException("usage: width | path | width-fuzz SEED COUNT | path-fuzz SEED COUNT");
            }
        }
    }

    // ---- Width mapping ----

    static String floatBits(float value) {
        return Float.isNaN(value) ? "nan" : Integer.toHexString(Float.floatToRawIntBits(value));
    }

    static void width(Vectors vectors, String caseId, float[] m) {
        StringBuilder input = new StringBuilder();
        for (int k = 0; k < 7; k++) {
            if (k > 0) {
                input.append(',');
            }
            input.append(Integer.toHexString(Float.floatToRawIntBits(m[k])));
        }
        vectors.run(caseId, input.toString(), () -> {
            AffineTransform at = new AffineTransform(m[1], m[2], m[3], m[4], m[5], m[6]);
            at.scale(1000, 1000);
            Point2D result = at.transform(new Point2D.Float(m[0], 0), null);
            return floatBits((float) result.getX());
        });
    }

    static void type(Vectors vectors, String caseId, float[] m) {
        StringBuilder input = new StringBuilder();
        for (int k = 1; k < 7; k++) {
            if (k > 1) {
                input.append(',');
            }
            input.append(Integer.toHexString(Float.floatToRawIntBits(m[k])));
        }
        vectors.run(caseId, input.toString(), () -> {
            AffineTransform at = new AffineTransform(m[1], m[2], m[3], m[4], m[5], m[6]);
            int before = at.getType();
            at.scale(1000, 1000);
            return before + "," + at.getType();
        });
    }

    static final float[] SPECIAL = {
        0f, -0f, 1f, -1f, 0.001f, 2e-3f, 5e-4f, 0.002f, 0.5f, 1e30f, -1e30f, Float.MIN_VALUE,
        -Float.MIN_VALUE, Float.MAX_VALUE, -Float.MAX_VALUE, Float.POSITIVE_INFINITY,
        Float.NEGATIVE_INFINITY, Float.NaN, Float.MIN_NORMAL, 1e-3f * 7, 1e-3f * 3, 1000f,
    };

    static final float[] WIDTHS = {
        0f, -0f, 1f, -1f, 250f, 500f, 556f, 1000f, Float.POSITIVE_INFINITY, Float.NEGATIVE_INFINITY,
        Float.NaN, Float.MAX_VALUE, Float.MIN_VALUE, 1e-3f, 333.5f,
    };

    /** Floats `a` with `(double) a * 1000 == 1.0`: the scale-to-identity edge. */
    static List<Float> identityEdges() {
        List<Float> found = new ArrayList<>();
        int center = Float.floatToRawIntBits(0.001f);
        for (int delta = -100000; delta <= 100000; delta++) {
            float a = Float.intBitsToFloat(center + delta);
            if ((double) a * 1000 == 1.0) {
                found.add(a);
            }
        }
        return found;
    }

    static void widthCases(Vectors vectors) {
        float[][] hand = {
            {500f, 0.001f, 0f, 0f, 0.001f, 0f, 0f},
            {2f, 1f, 0f, 0f, 1f, 5f, 0f},
            {2f, 0f, 1f, 1f, 0f, 0f, 0f},
            {2f, 0.002f, 0f, 0.5f, 0.001f, 0f, 0f},
            {2f, Float.NaN, 0f, 0f, 0.001f, 0f, 0f},
            {2f, 0f, 1f, Float.NaN, 0f, 0f, 0f},
            {2f, 1f, 1f, Float.NaN, 1f, 0f, 0f},
            {-0f, 0.001f, 0f, 0f, 0.001f, 0f, 0f},
            {-0f, 0.001f, 0f, 0f, 0.001f, -0f, 0f},
            {-0f, 0.001f, 0f, 0f, 0.001f, 0f, 1f},
            {-0f, 0.001f, 0f, 0f, 0.001f, -0f, 1f},
            {-0f, 1f, 0f, 0f, 1f, 0f, 0f},
            {-0f, 1f, 0f, 0f, 1f, -0f, 0f},
            {-0f, 1f, 0f, 0f, 1f, -0f, 1f},
            {-0f, 0f, -1f, 1f, 0f, 0f, 0f},
            {-0f, 0f, -1f, -1f, 0f, -0f, 0f},
            {5f, 0f, -1f, -1f, 0f, -0f, 0f},
            {5f, 0f, -1f, Float.POSITIVE_INFINITY, 0f, 0f, 0f},
            {5f, 1f, 1f, Float.POSITIVE_INFINITY, 1f, 0f, 0f},
            {Float.POSITIVE_INFINITY, 0f, 0f, 0f, 0f, 0f, 0f},
            {Float.POSITIVE_INFINITY, -0f, 0f, 0f, 0f, 0f, 0f},
            {Float.MAX_VALUE, 1f, 0f, 0f, 1f, 0f, 0f},
            {Float.MAX_VALUE, 0.001f, 0f, 0f, 0.001f, 0f, 0f},
            {Float.MAX_VALUE, 2f, 0f, 0f, 1f, 0f, 0f},
            {1f, 1f, -0f, -0f, 1f, 0f, 0f},
            {1f, 1f, -0f, -0f, 1f, -0f, -0f},
            {1f, -0f, 0f, 0f, -0f, 0f, 0f},
        };
        for (int index = 0; index < hand.length; index++) {
            width(vectors, "width/hand/" + index, hand[index]);
            type(vectors, "type/hand/" + index, hand[index]);
        }
        List<Float> edges = identityEdges();
        for (int index = 0; index < edges.size(); index++) {
            float a = edges.get(index);
            float[][] shapes = {
                {500f, a, 0f, 0f, a, 0f, 0f}, {-0f, a, 0f, 0f, a, 0f, 0f}, {-0f, a, 0f, 0f, a, -0f, 0f},
                {-0f, a, 0f, 0f, a, -0f, 3f}, {7f, a, 0f, 0f, 0.001f, 0f, 0f}, {Float.NaN, a, 0f, 0f, a, 0f, 0f},
                {Float.POSITIVE_INFINITY, a, 0f, 0f, a, 2f, 0f},
            };
            for (int shape = 0; shape < shapes.length; shape++) {
                width(vectors, "width/edge/" + index + "/" + shape, shapes[shape]);
                type(vectors, "type/edge/" + index + "/" + shape, shapes[shape]);
            }
        }
        // Each entry over every special value, the rest of a few base matrices.
        float[][] bases = {
            {0.001f, 0f, 0f, 0.001f, 0f, 0f}, {1f, 0f, 0f, 1f, 0f, 0f}, {0f, 1f, 1f, 0f, 0f, 0f},
            {0.002f, 0.0005f, 0.5f, 0.001f, 3f, 4f}, {-0f, -0f, -0f, -0f, -0f, -0f},
        };
        int sweep = 0;
        for (float[] base : bases) {
            for (int position = 0; position < 6; position++) {
                for (float special : SPECIAL) {
                    for (float w : WIDTHS) {
                        float[] m = new float[7];
                        m[0] = w;
                        System.arraycopy(base, 0, m, 1, 6);
                        m[1 + position] = special;
                        width(vectors, "width/entry/" + sweep++, m);
                    }
                }
            }
        }
        // Signed zeros, ones and NaN in every entry at once.
        float[] small = {0f, -0f, 1f, Float.NaN};
        float[] smallWidths = {-0f, 500f, Float.POSITIVE_INFINITY};
        int product = 0;
        for (float a : small) for (float b : small) for (float c : small) for (float d : small)
            for (float e : new float[] {0f, -0f, Float.NaN}) for (float f : new float[] {0f, -0f, 2f})
                for (float w : smallWidths) {
                    width(vectors, "width/product/" + product++, new float[] {w, a, b, c, d, e, f});
                }
    }

    static float randomFloat(SplittableRandom random) {
        return switch (random.nextInt(6)) {
            case 0 -> SPECIAL[random.nextInt(SPECIAL.length)];
            case 1 -> WIDTHS[random.nextInt(WIDTHS.length)];
            case 2 -> Float.intBitsToFloat(random.nextInt());
            case 3 -> (float) ((random.nextDouble() * 2 - 1) * Math.pow(10, random.nextInt(-6, 7)));
            case 4 -> 0.001f * random.nextInt(-2000, 2001);
            default -> (float) random.nextInt(-2000, 2001);
        };
    }

    // ---- Path segment model ----

    static GeneralPath build(String ops, SplittableRandom coordinates) {
        GeneralPath path = new GeneralPath();
        for (int index = 0; index < ops.length(); index++) {
            float x = (float) coordinates.nextInt(-500, 500);
            float y = (float) coordinates.nextInt(-500, 500);
            boolean current = path.getCurrentPoint() != null;
            switch (ops.charAt(index)) {
                case 'm' -> path.moveTo(x, y);
                case 'l' -> {
                    if (current) {
                        path.lineTo(x, y);
                    } else {
                        path.moveTo(x, y);
                    }
                }
                case 'c' -> {
                    if (current) {
                        path.curveTo(x, y, x + 1, y + 2, x + 3, y + 4);
                    } else {
                        path.moveTo(x, y);
                    }
                }
                case 'z', 'Z' -> {
                    if (current) {
                        path.closePath();
                    }
                    if (ops.charAt(index) == 'Z') {
                        Point2D point = path.getCurrentPoint();
                        path.moveTo(point == null ? 0f : (float) point.getX(), point == null ? 0f : (float) point.getY());
                    }
                }
                default -> throw new IllegalArgumentException("op " + ops.charAt(index));
            }
        }
        return path;
    }

    static String describe(GeneralPath path) {
        int count = 0;
        int last = -1;
        float[] coordinates = new float[6];
        for (PathIterator iterator = path.getPathIterator(null); !iterator.isDone(); iterator.next()) {
            last = iterator.currentSegment(coordinates);
            count++;
        }
        String kind = switch (last) {
            case -1 -> "-";
            case PathIterator.SEG_MOVETO -> "M";
            case PathIterator.SEG_LINETO, PathIterator.SEG_CUBICTO -> "D";
            case PathIterator.SEG_CLOSE -> "C";
            default -> "?" + last;
        };
        return count + ":" + kind + ":" + (path.getCurrentPoint() != null ? 1 : 0);
    }

    static void path(Vectors vectors, String caseId, String first, String second) {
        vectors.run(caseId, first + "|" + second, () -> {
            SplittableRandom coordinates = new SplittableRandom(first.hashCode() * 31L + second.hashCode());
            GeneralPath one = build(first, coordinates);
            GeneralPath two = build(second, coordinates);
            String built = describe(one);
            one.append(two.getPathIterator(null), false);
            String appended = describe(one);
            String self;
            try {
                one.append(one.getPathIterator(null), false);
                self = "ok:" + describe(one);
            } catch (RuntimeException thrown) {
                self = thrown.getClass().getName();
            }
            return built + ";" + appended + ";" + self;
        });
    }

    static void pathCases(Vectors vectors) {
        String[][] hand = {
            {"", ""}, {"m", ""}, {"", "m"}, {"m", "m"}, {"mm", "mmm"}, {"ml", ""}, {"mlz", ""},
            {"mlZ", ""}, {"mz", ""}, {"mzz", ""}, {"z", ""}, {"Z", ""}, {"l", ""}, {"c", ""},
            {"mlzm", "ml"}, {"ml", "ml"}, {"m", "ml"}, {"mlZ", "ml"}, {"mlz", "mlz"}, {"mcccZ", "mlllZ"},
        };
        for (int index = 0; index < hand.length; index++) {
            path(vectors, "path/hand/" + index, hand[index][0], hand[index][1]);
        }
        // Self-append over path sizes: pure kinds and mixes, 0..120 operations.
        String[] units = {"l", "c", "z", "Z", "lz", "cZ", "m", "lm", "lcZ"};
        for (String unit : units) {
            for (int repeat = 0; repeat <= 120; repeat++) {
                path(vectors, "path/size/" + unit + "/" + repeat, "m" + unit.repeat(repeat), "");
            }
        }
        // Every operation string up to length 5, appended to and appending the "ml" path.
        List<String> layer = new ArrayList<>();
        layer.add("");
        int exhaustive = 0;
        for (int length = 1; length <= 5; length++) {
            List<String> next = new ArrayList<>();
            for (String prefix : layer) {
                for (char op : "mlczZ".toCharArray()) {
                    String ops = prefix + op;
                    next.add(ops);
                    path(vectors, "path/all/" + exhaustive++, ops, "ml");
                    path(vectors, "path/all/" + exhaustive++, "ml", ops);
                }
            }
            layer = next;
        }
    }

    static String randomOps(SplittableRandom random) {
        int length = random.nextInt(0, random.nextBoolean() ? 6 : 60);
        StringBuilder ops = new StringBuilder();
        for (int index = 0; index < length; index++) {
            ops.append("mllcczZ".charAt(random.nextInt(7)));
        }
        return ops.toString();
    }

    // ---- Copy everything below into a new probe unchanged. ----

    /**
     * Writes the harness TSV: `# key: value` metadata lines, one header line,
     * one row per case, and an `# end: COUNT` trailer the loader checks.
     */
    static final class Vectors implements AutoCloseable {
        static final String NULL = "\\N";

        interface Action {
            Object run() throws Throwable;
        }

        private final Writer out =
            new BufferedWriter(new OutputStreamWriter(System.out, StandardCharsets.US_ASCII), 1 << 16);
        private long cases;
        private boolean headerWritten;

        Vectors(String probe) {
            metadata("probe", probe);
            metadata("java.version", System.getProperty("java.version"));
            metadata("java.vendor", System.getProperty("java.vendor"));
            metadata("java.runtime.version", System.getProperty("java.runtime.version"));
        }

        void metadata(String key, String value) {
            if (headerWritten) {
                throw new IllegalStateException("metadata after the first case");
            }
            write("# " + key + ": " + escape(value) + "\n");
        }

        /** Runs one case; `input` is already in its column form (escaped or hex). */
        void run(String caseId, String input, Action action) {
            Object result;
            try {
                result = action.run();
            } catch (Throwable thrown) {
                String message = thrown.getMessage();
                row(caseId, input, NULL, thrown.getClass().getName(),
                    message == null ? NULL : escape(message));
                return;
            }
            row(caseId, input, result == null ? NULL : escape(String.valueOf(result)), NULL, NULL);
        }

        private void row(String caseId, String input, String result, String exception, String message) {
            if (!headerWritten) {
                write("case_id\tinput\tresult\texception_class\texception_message\n");
                headerWritten = true;
            }
            write(escape(caseId) + "\t" + input + "\t" + result + "\t" + exception + "\t" + message + "\n");
            cases++;
        }

        @Override
        public void close() throws IOException {
            write("# end: " + cases + "\n");
            out.flush();
        }

        private void write(String text) {
            try {
                out.write(text);
            } catch (IOException failure) {
                throw new UncheckedIOException(failure);
            }
        }

        /** Printable ASCII stays; `\\`, `\t`, `\n`, `\r`; every other UTF-16 unit is `\\uXXXX`. */
        static String escape(String text) {
            StringBuilder escaped = new StringBuilder(text.length());
            for (int index = 0; index < text.length(); index++) {
                char unit = text.charAt(index);
                switch (unit) {
                    case '\\' -> escaped.append("\\\\");
                    case '\t' -> escaped.append("\\t");
                    case '\n' -> escaped.append("\\n");
                    case '\r' -> escaped.append("\\r");
                    default -> {
                        if (unit >= 0x20 && unit < 0x7f) {
                            escaped.append(unit);
                        } else {
                            escaped.append(String.format("\\u%04X", (int) unit));
                        }
                    }
                }
            }
            return escaped.toString();
        }

        /** Lower-case hex, for byte-array inputs and results. */
        static String hex(byte[] bytes) {
            StringBuilder hex = new StringBuilder(bytes.length * 2);
            for (byte value : bytes) {
                hex.append(Character.forDigit((value >> 4) & 0xf, 16)).append(Character.forDigit(value & 0xf, 16));
            }
            return hex.toString();
        }
    }
}
