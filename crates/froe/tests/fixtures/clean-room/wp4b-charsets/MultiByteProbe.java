// WP4b (docs/clean-room/spec-java-charsets.md, part B): the image's
// multi-byte charsets observed through public API only (process.md
// §2.1.5): Charset.forName, CharsetDecoder.decode(ByteBuffer, CharBuffer,
// boolean), CharsetDecoder.flush, CharsetDecoder.reset,
// CharsetDecoder.decode(ByteBuffer), new String(byte[], Charset) and
// InputStreamReader.
//
//   java MultiByteProbe.java trie DEPTH CHARSET[@STATE=PREFIXHEX,...] ...
//   java MultiByteProbe.java gb18030
//   java MultiByteProbe.java cases
//   java MultiByteProbe.java iscii
//   java MultiByteProbe.java fuzz SEED COUNT
//   java MultiByteProbe.java machine CHARSET          (see Machine below)
//   java MultiByteProbe.java decode CHARSET HEX ...   (exploration)
//   java MultiByteProbe.java iscii-sequences LEN HEX  (exploration)
//
// "trie" walks every byte sequence a charset's decoder can take as one step,
// from the state a prefix leaves it in (none: the initial state). For a path
// P (bytes from the start of a step, every proper prefix of which the decoder
// waits on) it decodes P with a reporting decoder, reset and then fed the
// state's prefix, and records one cell:
//
//   >        the decoder waits for more input (consumed nothing, wrote
//            nothing): P is a prefix, and its row follows
//   m<n>     malformed input of length n at P's start
//   u<n>     unmappable input of length n at P's start
//   s        P consumed with no output (a shift or escape)
//   <hex>    P consumed into these UTF-16 units (four hex digits each)
//   L        (gb18030 only) a four-byte form, decoded in the "linear" rows
//   x<...>   anything else, spelled out
//
// with suffixes from two more decodes:
//
//   !        with no output room, the decode reports overflow (for an error:
//            instead of the error; for ">" and "s": instead of waiting or
//            consuming); a mapped cell given one unit less room than it
//            writes is expected to overflow and is marked "?<...>" otherwise
//   e<...>   for ">": the decode with end-of-input set does something other
//            than reporting all of P as malformed
//
// A row (case "trie/<charset>/<state>/<P hex>") is the 256 cells of P + one
// byte, written as space-separated tokens with runs: "tok*n" is n equal
// tokens; "tok+n" is n mapped cells (same suffix) whose code points count up
// from tok's. Three kinds of sharing keep the output small:
//
//   >@<state>/<path>   a ">" cell whose subtree (its row and the rows under
//                      it) equals the one already written at that place of
//                      the same charset; the subtree is not repeated
//   =<state>/          a state root ("<state>/", empty path) whose whole
//                      subtree equals that earlier state's
//   ~<charset>/<state>/<path>   a row whose text equals the row written at
//                      that place of an earlier charset
//
// A state whose prefix the decoder refuses is the case "state/<charset>/
// <state>", thrown as IllegalStateException.
//
// "gb18030" is the trie of GB18030 with its four-byte forms (b1 81-FE,
// b2 30-39, b3 81-FE, b4 30-39) as "L" cells, then every four-byte form by
// linear index ((b1-0x81)*10 + b2-0x30)*126 + b3-0x81)*10 + b4-0x30, as runs:
// case "linear/GB18030/<first index>", result "<count> <cell>".
//
// "cases", "iscii" and "fuzz" decode whole inputs; the result is
//   "R:<REPLACE> P:<REPORT> S<k>:<REPLACE, split at k>"
// where REPLACE is new String(bytes, charset); REPORT is
// newDecoder().decode(ByteBuffer.wrap(bytes)) or "malformed:N" /
// "unmappable:N"; and the split decode feeds bytes [0, k) to a replacing
// decoder without end of input, then what it left plus the rest with end of
// input, then flushes (an input window boundary at k). "iscii" adds
// " I:<InputStreamReader(REPLACE) read to its end>". Texts are escaped.
// Fuzz case ids are "fuzz/<index>/<k>/<charset>".
//
// Written clean-room; no JDK or prior-port source consulted.

import java.io.BufferedWriter;
import java.io.ByteArrayInputStream;
import java.io.IOException;
import java.io.InputStreamReader;
import java.io.OutputStreamWriter;
import java.io.Reader;
import java.io.UncheckedIOException;
import java.io.Writer;
import java.nio.ByteBuffer;
import java.nio.CharBuffer;
import java.nio.charset.CharacterCodingException;
import java.nio.charset.Charset;
import java.nio.charset.CharsetDecoder;
import java.nio.charset.CoderResult;
import java.nio.charset.CodingErrorAction;
import java.nio.charset.MalformedInputException;
import java.nio.charset.StandardCharsets;
import java.nio.charset.UnmappableCharacterException;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.SplittableRandom;

public class MultiByteProbe {
    /** The charsets of part B. */
    static final String[] CHARSETS = {
        "Big5", "Big5-HKSCS", "EUC-JP", "EUC-KR", "GB18030", "GB2312", "GBK", "ISO-2022-CN",
        "ISO-2022-JP", "ISO-2022-JP-2", "ISO-2022-KR", "JIS_X0212-1990", "Shift_JIS", "windows-31j",
        "x-Big5-HKSCS-2001", "x-Big5-Solaris", "x-euc-jp-linux", "x-EUC-TW", "x-eucJP-Open",
        "x-IBM1364", "x-IBM1381", "x-IBM1383", "x-IBM29626C", "x-IBM300", "x-IBM33722", "x-IBM834",
        "x-IBM930", "x-IBM933", "x-IBM935", "x-IBM937", "x-IBM939", "x-IBM942", "x-IBM942C",
        "x-IBM943", "x-IBM943C", "x-IBM948", "x-IBM949", "x-IBM949C", "x-IBM950", "x-IBM964",
        "x-IBM970", "x-ISCII91", "x-ISO-2022-CN-CNS", "x-ISO-2022-CN-GB", "x-JIS0208",
        "x-JISAutoDetect", "x-Johab", "x-MS932_0213", "x-MS950-HKSCS", "x-MS950-HKSCS-XP",
        "x-mswin-936", "x-PCK", "x-SJIS_0213", "x-windows-50220", "x-windows-50221", "x-windows-949",
        "x-windows-950", "x-windows-iso2022jp"
    };

    public static void main(String[] arguments) throws Exception {
        String mode = arguments.length > 0 ? arguments[0] : "";
        try (Vectors vectors = new Vectors("MultiByteProbe")) {
            switch (mode) {
                case "trie" -> {
                    int depth = Integer.parseInt(arguments[1]);
                    for (int index = 2; index < arguments.length; index++) {
                        String[] spec = arguments[index].split("@", -1);
                        List<String[]> states = new ArrayList<>();
                        if (spec.length == 1) {
                            states.add(new String[] {"initial", ""});
                        } else {
                            for (String state : spec[1].split(",")) {
                                states.add(state.split("=", -1));
                            }
                        }
                        new Trie(vectors, Charset.forName(spec[0]), depth).walk(states);
                    }
                }
                case "gb18030" -> {
                    Trie trie = new Trie(vectors, Charset.forName("GB18030"), 4);
                    trie.linear = true;
                    trie.walk(List.<String[]>of(new String[] {"initial", ""}));
                    trie.linear();
                }
                case "cases" -> cases(vectors);
                case "decode" -> {
                    // An argument "@NAME" switches to the charset NAME for
                    // the inputs after it, in the same JVM.
                    Charset charset = Charset.forName(arguments[1]);
                    for (int index = 2; index < arguments.length; index++) {
                        if (arguments[index].startsWith("@")) {
                            charset = Charset.forName(arguments[index].substring(1));
                            continue;
                        }
                        byte[] input = parseHex(arguments[index]);
                        Charset current = charset;
                        vectors.run("decode/" + current.name() + "/" + index + "/" + arguments[index],
                            arguments[index], () -> outcome(current, input, input.length / 2));
                    }
                }
                case "iscii" -> iscii(vectors);
                case "machine" -> new Machine(vectors, Charset.forName(arguments[1])).explore();
                case "iscii-sequences" -> {
                    int length = Integer.parseInt(arguments[1]);
                    byte[] alphabet = parseHex(arguments[2]);
                    Charset charset = Charset.forName("x-ISCII91");
                    int total = (int) Math.pow(alphabet.length, length);
                    for (int number = 0; number < total; number++) {
                        byte[] input = new byte[length];
                        for (int at = 0, rest = number; at < length; at++, rest /= alphabet.length) {
                            input[length - 1 - at] = alphabet[rest % alphabet.length];
                        }
                        vectors.run("iscii/" + hex(input), hex(input),
                            () -> outcome(charset, input, length / 2) + " I:"
                                + Vectors.escape(streamed(charset, input)));
                    }
                }
                case "fuzz" -> {
                    long seed = Long.parseLong(arguments[1]);
                    int count = Integer.parseInt(arguments[2]);
                    vectors.metadata("seed", Long.toString(seed));
                    vectors.metadata("generator", "multi-byte/SplittableRandom");
                    fuzz(vectors, new SplittableRandom(seed), count);
                }
                default -> throw new IllegalArgumentException(
                    "usage: trie DEPTH CHARSET[@STATE=PREFIX,...] ... | gb18030 | cases | iscii | fuzz SEED COUNT");
            }
        }
    }

    // ---- trie ----

    static final class Trie {
        final Vectors vectors;
        final Charset charset;
        final CharsetDecoder decoder;
        final int depth;
        final Map<String, String> seen = new HashMap<>();
        /** Row texts written so far in this run, by any charset: the first place of each. */
        static final Map<String, String> TEXTS = new HashMap<>();
        final CharBuffer room = CharBuffer.allocate(64);
        /** Set for GB18030: four-byte forms are "L" cells, decoded by {@link #linear}. */
        boolean linear;

        Trie(Vectors vectors, Charset charset, int depth) {
            this.vectors = vectors;
            this.charset = charset;
            this.decoder = charset.newDecoder();
            this.depth = depth;
        }

        void walk(List<String[]> states) {
            for (String[] state : states) {
                byte[] prefix = parseHex(state[1]);
                try {
                    enter(prefix);
                } catch (IllegalStateException refused) {
                    vectors.run("state/" + charset.name() + "/" + state[0], state[1], () -> {
                        throw refused;
                    });
                    continue;
                }
                List<String[]> rows = new ArrayList<>();
                String root = state[0] + "/";
                String first = seen.computeIfAbsent(subtree(state[0], prefix, new byte[0], rows), key -> root);
                if (!first.equals(root)) {
                    rows.clear();
                    rows.add(new String[] {"trie/" + charset.name() + "/" + root, "", "=" + first});
                }
                for (String[] row : rows) {
                    String text = row[2];
                    String place = row[0].substring("trie/".length());
                    String earlier = text.startsWith("=") ? null : TEXTS.putIfAbsent(text, place);
                    String result = earlier != null && !earlier.startsWith(charset.name() + "/")
                        ? "~" + earlier : text;
                    vectors.run(row[0], row[1], () -> result);
                }
            }
        }

        static boolean fourByteShape(byte[] path) {
            return path.length == 4 && lead(path[0]) && digit(path[1]) && lead(path[2]) && digit(path[3]);
        }

        static boolean lead(byte b) {
            return (b & 0xff) >= 0x81 && (b & 0xff) <= 0xfe;
        }

        static boolean digit(byte b) {
            return b >= 0x30 && b <= 0x39;
        }

        /**
         * Appends the rows of the subtree at `path` (id, input, result) and
         * returns its signature: its cells, and the first place each child's
         * subtree was seen. A child whose subtree was seen before is a ">"
         * cell with "@<state>/<path hex>" of that place, its rows omitted.
         */
        String subtree(String state, byte[] prefix, byte[] path, List<String[]> rows) {
            String[] cells = new String[256];
            List<byte[]> children = new ArrayList<>();
            for (int b = 0; b < 256; b++) {
                byte[] next = Arrays.copyOf(path, path.length + 1);
                next[path.length] = (byte) b;
                cells[b] = linear && fourByteShape(next) ? "L" : cell(prefix, next);
                if (cells[b].startsWith(">")) {
                    if (next.length >= depth) {
                        cells[b] = "x[deeper]" + cells[b];
                    } else {
                        children.add(next);
                    }
                }
            }
            StringBuilder signature = new StringBuilder(runs(cells));
            int at = rows.size();
            for (byte[] child : children) {
                int childAt = rows.size();
                String place = state + "/" + hex(child);
                String first = seen.computeIfAbsent(subtree(state, prefix, child, rows), key -> place);
                signature.append('{').append(first).append('}');
                if (!first.equals(place)) {
                    rows.subList(childAt, rows.size()).clear();
                    cells[child[path.length] & 0xff] += "@" + first;
                }
            }
            String id = "trie/" + charset.name() + "/" + state + "/" + hex(path);
            rows.add(at, new String[] {id, hex(path), runs(cells)});
            return signature.toString();
        }

        /** GB18030's four-byte forms by linear index, as runs (see the header). */
        void linear() {
            int total = 126 * 10 * 126 * 10;
            int runStart = 0;
            String runCell = null;
            int runPoint = -1;
            int runLength = 0;
            for (int index = 0; index <= total; index++) {
                String cell = null;
                int point = -1;
                if (index < total) {
                    int value = index;
                    byte[] path = new byte[4];
                    path[3] = (byte) (0x30 + value % 10);
                    value /= 10;
                    path[2] = (byte) (0x81 + value % 126);
                    value /= 126;
                    path[1] = (byte) (0x30 + value % 10);
                    value /= 10;
                    path[0] = (byte) (0x81 + value);
                    cell = cell(new byte[0], path);
                    point = codePoint(cell);
                }
                boolean extending = runCell != null && (point >= 0 && runPoint >= 0
                    ? point == runPoint + runLength && suffix(cell).equals(suffix(runCell))
                    : cell != null && cell.equals(runCell));
                if (extending) {
                    runLength++;
                    continue;
                }
                if (runCell != null) {
                    String result = runLength + " " + runCell;
                    vectors.run("linear/" + charset.name() + "/" + runStart, Integer.toString(runStart),
                        () -> result);
                }
                runStart = index;
                runCell = cell;
                runPoint = point;
                runLength = 1;
            }
        }

        /** Prepares the decoder: reset, then the prefix consumed. */
        void enter(byte[] prefix) {
            decoder.reset();
            if (prefix.length > 0) {
                room.clear();
                ByteBuffer in = ByteBuffer.wrap(prefix);
                CoderResult result = decoder.decode(in, room, false);
                if (result.isError() || in.hasRemaining()) {
                    throw new IllegalStateException("prefix " + hex(prefix) + " gives " + result);
                }
            }
        }

        String cell(byte[] prefix, byte[] path) {
            enter(prefix);
            room.clear();
            ByteBuffer in = ByteBuffer.wrap(path);
            CoderResult result = decoder.decode(in, room, false);
            int consumed = in.position();
            int written = room.position();
            String token;
            if (result.isUnderflow() && consumed == 0 && written == 0) {
                token = ">";
            } else if (result.isError() && consumed == 0 && written == 0) {
                token = (result.isMalformed() ? "m" : "u") + result.length();
            } else if (result.isUnderflow() && consumed == path.length) {
                StringBuilder units = new StringBuilder();
                for (int at = 0; at < written; at++) {
                    units.append(String.format("%04x", (int) room.get(at)));
                }
                token = written == 0 ? "s" : units.toString();
            } else {
                return "x[" + describe(result, consumed, written) + "]";
            }
            boolean silent = token.startsWith(">") || token.startsWith("m") || token.startsWith("u")
                || token.equals("s");
            enter(prefix);
            CharBuffer tight = CharBuffer.allocate(silent ? 0 : written - 1);
            in = ByteBuffer.wrap(path);
            CoderResult squeezed = decoder.decode(in, tight, false);
            String suffix = "";
            if (silent) {
                if (squeezed.isOverflow()) {
                    suffix = "!";
                } else if (!same(squeezed, result) || in.position() != consumed) {
                    suffix = "?[" + describe(squeezed, in.position(), tight.position()) + "]";
                }
            } else if (!squeezed.isOverflow()) {
                suffix = "?[" + describe(squeezed, in.position(), tight.position()) + "]";
            }
            if (token.equals(">")) {
                enter(prefix);
                room.clear();
                in = ByteBuffer.wrap(path);
                CoderResult ended = decoder.decode(in, room, true);
                if (!(ended.isMalformed() && ended.length() == path.length && in.position() == 0
                        && room.position() == 0)) {
                    suffix += "e[" + describe(ended, in.position(), room.position()) + "]";
                }
            }
            return token + suffix;
        }
    }

    /** The code point of a mapped cell of one unit or a surrogate pair, else -1. */
    static int codePoint(String cell) {
        if (cell == null || !cell.matches("[0-9a-f]{4}([0-9a-f]{4})?([!?].*)?")) {
            return -1;
        }
        String units = cell.replaceAll("[^0-9a-f].*$", "");
        if (units.length() == 4) {
            return Integer.parseInt(units, 16);
        }
        char high = (char) Integer.parseInt(units.substring(0, 4), 16);
        char low = (char) Integer.parseInt(units.substring(4), 16);
        return Character.isSurrogatePair(high, low) ? Character.toCodePoint(high, low) : -1;
    }

    /** A cell's suffix (what follows its units). */
    static String suffix(String cell) {
        return cell.replaceAll("^[0-9a-f]*", "");
    }

    /** The units of a code point, as a mapped cell writes them. */
    static String cellOf(int point) {
        StringBuilder units = new StringBuilder();
        for (char unit : Character.toChars(point)) {
            units.append(String.format("%04x", (int) unit));
        }
        return units.toString();
    }

    static boolean same(CoderResult a, CoderResult b) {
        if (a.isUnderflow() || a.isOverflow()) {
            return a.isUnderflow() == b.isUnderflow() && a.isOverflow() == b.isOverflow();
        }
        return a.isMalformed() == b.isMalformed() && a.isUnmappable() == b.isUnmappable()
            && a.length() == b.length();
    }

    static String describe(CoderResult result, int consumed, int written) {
        String kind = result.isUnderflow() ? "under" : result.isOverflow() ? "over"
            : (result.isMalformed() ? "m" : "u") + result.length();
        return kind + ",c" + consumed + ",w" + written;
    }

    /** Run-length form of a row's cells (see the header). */
    static String runs(String[] cells) {
        StringBuilder out = new StringBuilder();
        int at = 0;
        while (at < cells.length) {
            String cell = cells[at];
            int end = at + 1;
            int point = codePoint(cell);
            if (point >= 0) {
                String suffix = suffix(cell);
                while (end < cells.length && point + (end - at) <= 0x10ffff
                        && cells[end].equals(cellOf(point + (end - at)) + suffix)) {
                    end++;
                }
                if (end - at > 1) {
                    out.append(out.length() == 0 ? "" : " ").append(cell).append('+').append(end - at);
                    at = end;
                    continue;
                }
                end = at + 1;
            }
            while (end < cells.length && cells[end].equals(cell)) {
                end++;
            }
            out.append(out.length() == 0 ? "" : " ").append(cell);
            if (end - at > 1) {
                out.append('*').append(end - at);
            }
            at = end;
        }
        return out.toString();
    }

    // ---- machine ----

    /**
     * A charset whose decoder takes every byte as one step (x-ISCII91) as a
     * state machine. A state is reached by a prefix, decoded by a fresh
     * replacing decoder without end of input. From it, each byte is fed
     * alone to a reporting decoder (and its "behaviour" recorded: the units
     * written, the bytes consumed, the result), with ample room, with room
     * for one unit, and with none; the state's flush writes some units.
     * States are told apart by that behaviour; the probe explores, breadth
     * first, the states every byte leads to from each state found.
     *
     * Rows "machine/<charset>/<n>": input the state's first prefix (hex);
     * result "flush:<units> <cell> <cell> ..." for bytes 00..ff with runs
     * "cell*n", a cell being "<ample>;<room 1>;<room 0>><next state>" and a
     * behaviour "<units hex>,<consumed>,<U | O | mN | uN>".
     */
    static final class Machine {
        final Vectors vectors;
        final Charset charset;

        Machine(Vectors vectors, Charset charset) {
            this.vectors = vectors;
            this.charset = charset;
        }

        CharsetDecoder enter(byte[] prefix) {
            CharsetDecoder decoder = charset.newDecoder()
                .onMalformedInput(CodingErrorAction.REPLACE)
                .onUnmappableCharacter(CodingErrorAction.REPLACE);
            CharBuffer out = CharBuffer.allocate(prefix.length * 4 + 8);
            CoderResult result = decoder.decode(ByteBuffer.wrap(prefix), out, false);
            if (!result.isUnderflow()) {
                throw new IllegalStateException("prefix " + hex(prefix) + " gives " + result);
            }
            return decoder.onMalformedInput(CodingErrorAction.REPORT)
                .onUnmappableCharacter(CodingErrorAction.REPORT);
        }

        String behaviour(byte[] prefix, int b, int room) {
            CharsetDecoder decoder = enter(prefix);
            CharBuffer out = CharBuffer.allocate(room);
            ByteBuffer in = ByteBuffer.wrap(new byte[] {(byte) b});
            CoderResult result = decoder.decode(in, out, false);
            StringBuilder units = new StringBuilder();
            for (int at = 0; at < out.position(); at++) {
                units.append(String.format("%04x", (int) out.get(at)));
            }
            String kind = result.isUnderflow() ? "U" : result.isOverflow() ? "O"
                : (result.isMalformed() ? "m" : "u") + result.length();
            return units + "," + in.position() + "," + kind;
        }

        String flush(byte[] prefix) {
            CharsetDecoder decoder = enter(prefix);
            CharBuffer out = CharBuffer.allocate(16);
            decoder.decode(ByteBuffer.allocate(0), out, true);
            decoder.flush(out);
            StringBuilder units = new StringBuilder();
            for (int at = 0; at < out.position(); at++) {
                units.append(String.format("%04x", (int) out.get(at)));
            }
            return units.toString();
        }

        /** The state's behaviour: flush, then each byte's three behaviours. */
        String[] signature(byte[] prefix) {
            String[] cells = new String[257];
            cells[256] = flush(prefix);
            for (int b = 0; b < 256; b++) {
                cells[b] = behaviour(prefix, b, 64) + ";" + behaviour(prefix, b, 1) + ";" + behaviour(prefix, b, 0);
            }
            return cells;
        }

        void explore() {
            Map<String, Integer> ids = new HashMap<>();
            List<byte[]> prefixes = new ArrayList<>();
            List<String[]> signatures = new ArrayList<>();
            String[] first = signature(new byte[0]);
            ids.put(String.join(" ", first), 0);
            prefixes.add(new byte[0]);
            signatures.add(first);
            for (int state = 0; state < prefixes.size(); state++) {
                if (state > 2048) {
                    throw new IllegalStateException("more than 2048 states");
                }
                byte[] prefix = prefixes.get(state);
                String[] cells = signatures.get(state).clone();
                for (int b = 0; b < 256; b++) {
                    byte[] next = Arrays.copyOf(prefix, prefix.length + 1);
                    next[prefix.length] = (byte) b;
                    String[] signature = signature(next);
                    String key = String.join(" ", signature);
                    Integer id = ids.get(key);
                    if (id == null) {
                        id = prefixes.size();
                        ids.put(key, id);
                        prefixes.add(next);
                        signatures.add(signature);
                    }
                    cells[b] = cells[b] + ">" + id;
                }
                String flush = cells[256];
                String result = "flush:" + flush + " " + runs(Arrays.copyOf(cells, 256));
                vectors.run("machine/" + charset.name() + "/" + state, hex(prefix), () -> result);
            }
        }
    }

    // ---- whole inputs ----

    /** The outcome of one input (see the header); `split` is the window boundary. */
    static String outcome(Charset charset, byte[] input, int split) throws CharacterCodingException {
        String replaced = new String(input, charset);
        Object reported = report(charset.newDecoder(), input);
        return "R:" + Vectors.escape(replaced) + " P:"
            + (reported instanceof String text ? Vectors.escape(text) : reported)
            + " S" + split + ":" + Vectors.escape(splitDecode(charset, input, split));
    }

    /** The decoder's REPORT outcome: the text, or "malformed:N" / "unmappable:N". */
    static Object report(CharsetDecoder decoder, byte[] input) {
        try {
            return decoder.decode(ByteBuffer.wrap(input)).toString();
        } catch (MalformedInputException failure) {
            return "malformed:" + failure.getInputLength();
        } catch (UnmappableCharacterException failure) {
            return "unmappable:" + failure.getInputLength();
        } catch (CharacterCodingException failure) {
            return "other:" + failure.getClass().getName();
        }
    }

    /** A replacing decode over two windows, [0, split) and the rest. */
    static String splitDecode(Charset charset, byte[] input, int split) throws CharacterCodingException {
        CharsetDecoder decoder = charset.newDecoder()
            .onMalformedInput(CodingErrorAction.REPLACE)
            .onUnmappableCharacter(CodingErrorAction.REPLACE);
        CharBuffer out = CharBuffer.allocate(input.length * 4 + 16);
        ByteBuffer first = ByteBuffer.wrap(input, 0, split);
        CoderResult result = decoder.decode(first, out, false);
        if (!result.isUnderflow()) {
            result.throwException();
        }
        ByteBuffer rest = ByteBuffer.allocate(input.length - first.position());
        rest.put(input, first.position(), input.length - first.position()).flip();
        result = decoder.decode(rest, out, true);
        if (!result.isUnderflow()) {
            result.throwException();
        }
        result = decoder.flush(out);
        if (!result.isUnderflow()) {
            result.throwException();
        }
        return out.flip().toString();
    }

    /** What an InputStreamReader(REPLACE) reads from the bytes to their end. */
    static String streamed(Charset charset, byte[] input) throws IOException {
        Reader reader = new InputStreamReader(new ByteArrayInputStream(input), charset);
        StringBuilder text = new StringBuilder();
        char[] buffer = new char[8192];
        int count;
        while ((count = reader.read(buffer, 0, buffer.length)) >= 0) {
            text.append(buffer, 0, count);
        }
        return text.toString();
    }

    // ---- cases ----

    /** Hand-picked inputs, by charset; "*" lists inputs every charset decodes. */
    static final String[][] CASES = {
        {"*", "", "41", "80", "ff", "8e", "8f", "a1", "a1a1", "a1a1a1", "8ea1", "8fa1a1", "8ea2a1a1",
            "1b", "1b28", "1b2842", "1b2442", "1b244230211b284241", "0e", "0f", "0e210f41", "0e41",
            "0e4541", "0e45410fc1", "0e0e", "0f0f", "82a0", "82a082", "8220", "8540", "a0",
            "81308130", "8130", "813081", "84319a39", "e3329a35", "e3329a36", "90308130", "81308120",
            "a1e9", "41a1", "e8e8", "e8e9", "a1a1e9", "1b4e4141", "1b4f4141", "1b2429430e2121",
            "1b2429410e21210f", "1b2429470e44210f", "1b242a481b4e2121", "1b242b491b4f2121"},
        {"Shift_JIS", "82a0", "82", "8220", "8540", "a0", "82a082", "fcfc", "f040", "8080", "eaa4"},
        {"x-IBM930", "0e45410fc1", "0e0e", "0f", "0e41", "0e4040", "0e4141", "0e41ff", "0eff41", "0e40"},
        {"EUC-JP", "8e20", "8ea1", "8ee0", "8fa1", "8fa1a1", "8fb0a1", "a1", "a1a1", "a120", "8f2020"},
        {"x-EUC-TW", "8ea2a1a1", "8ea1", "8eb0a1a1", "8ea2a120", "8ea220a1", "a120", "a1a1", "8ea1a1a1"},
        {"GB18030", "84319a39", "e3329a36", "813081", "81308120", "8130", "80", "ff", "817f",
            "8139ee39", "a8bf", "fe51", "fe52", "fe53", "fe6c", "fe76", "fe7e", "fe90", "fea0",
            "82358f33", "84318730", "a6d9", "a6ed", "a6f3", "fe59", "fe61", "fe66", "fe67", "fe6d",
            "fe7e", "fe90", "a989"},
        {"ISO-2022-JP", "1b2442302121", "1b242844302", "1b2428443021", "1b28493121", "1b284a5c7e",
            "0e210f41", "0e60", "1b2440", "1b2441", "1b2841", "1b41", "1b24284530", "e0"},
        {"ISO-2022-JP-2", "1b2428443021", "1b24284530", "1b2e41", "1b4e41"},
        {"ISO-2022-CN", "41e9", "1b2429470e44211b242a480e4421", "1b2429410e3021", "1b2441",
            "1b242a48", "1b2429e1", "1be1", "1b24e1", "1b4e2121", "1b4f2121", "0e3021", "0e21"},
        {"ISO-2022-KR", "1b4e4141", "1b2429430e3021", "0e3021", "0e2121", "0e7f7f", "1b41", "1b2429",
            "41e9", "1b242943"},
        {"x-ISCII91", "41a1", "a1e9", "e8e8", "e8e9", "a1", "a6e9", "a7e9", "aae9", "dbe9", "dce9",
            "dfe9", "eae9", "e9", "a1a1", "a141", "a1ff", "ff", "ef41", "f041", "a1e8", "e8"},
        {"x-JISAutoDetect", "a4a2", "82a0", "1b2442302121", "414243", "a4a2a4a4", "8ea1", "82a0a4a2",
            "41a4a2", "a4a28ea1"},
        {"x-SJIS_0213", "82f5", "82f9", "8663", "8840", "fcf4", "8220", "829f"},
    };

    static void cases(Vectors vectors) {
        for (String charsetName : CHARSETS) {
            Charset charset = Charset.forName(charsetName);
            List<String> inputs = new ArrayList<>();
            for (String[] row : CASES) {
                if (row[0].equals("*") || row[0].equals(charsetName)) {
                    for (int index = 1; index < row.length; index++) {
                        if (!inputs.contains(row[index]) && row[index].length() % 2 == 0) {
                            inputs.add(row[index]);
                        }
                    }
                }
            }
            for (String hexInput : inputs) {
                byte[] input = parseHex(hexInput);
                for (int split = 0; split <= input.length; split++) {
                    int at = split;
                    vectors.run("case/" + charsetName + "/" + hexInput + "/" + split, hexInput,
                        () -> outcome(charset, input, at));
                }
            }
        }
    }

    // ---- iscii ----

    /** x-ISCII91: every byte, and every byte followed by every byte. */
    static void iscii(Vectors vectors) {
        Charset charset = Charset.forName("x-ISCII91");
        for (int first = -1; first < 256; first++) {
            for (int second = 0; second < 256; second++) {
                byte[] input = first < 0 ? new byte[] {(byte) second} : new byte[] {(byte) first, (byte) second};
                vectors.run("iscii/" + hex(input), hex(input),
                    () -> outcome(charset, input, 1) + " I:" + Vectors.escape(streamed(charset, input)));
            }
        }
    }

    // ---- fuzz ----

    /** Escape sequences the generator writes after 0x1B. */
    static final String[] ESCAPES = {
        "2842", "284a", "2849", "2440", "2442", "242844", "2441", "242941", "242947", "242a48",
        "242b49", "242943", "4e", "4f", "28", "24", "2428"
    };

    static void fuzz(Vectors vectors, SplittableRandom random, int count) {
        for (int index = 0; index < count; index++) {
            String charsetName = CHARSETS[random.nextInt(CHARSETS.length)];
            Charset charset = Charset.forName(charsetName);
            int length = random.nextInt(0, 17);
            ByteArrayOutputStreamLite out = new ByteArrayOutputStreamLite();
            while (out.size() < length) {
                switch (random.nextInt(12)) {
                    case 0, 1 -> out.add(random.nextInt(256));
                    case 2 -> out.add(0x20 + random.nextInt(0x60));
                    case 3 -> {
                        out.add(0x1b);
                        out.addHex(ESCAPES[random.nextInt(ESCAPES.length)]);
                    }
                    case 4 -> out.add(random.nextBoolean() ? 0x0e : 0x0f);
                    case 5 -> {
                        out.add(random.nextBoolean() ? 0x8e : 0x8f);
                        out.add(0xa1 + random.nextInt(94));
                        out.add(0xa1 + random.nextInt(94));
                        out.add(0xa1 + random.nextInt(94));
                    }
                    case 6 -> {
                        out.add(0x81 + random.nextInt(126));
                        out.add(0x30 + random.nextInt(10));
                        out.add(0x81 + random.nextInt(126));
                        out.add(0x30 + random.nextInt(10));
                    }
                    case 7, 8 -> {
                        out.add(0x81 + random.nextInt(126));
                        out.add(0x40 + random.nextInt(0xbf));
                    }
                    case 9 -> {
                        out.add(0x21 + random.nextInt(94));
                        out.add(0x21 + random.nextInt(94));
                    }
                    case 10 -> {
                        out.add(0xa1 + random.nextInt(94));
                        out.add(0xa1 + random.nextInt(94));
                    }
                    default -> out.add(0x40 + random.nextInt(0xc0));
                }
            }
            byte[] input = Arrays.copyOf(out.bytes(), length);
            int split = random.nextInt(0, length + 1);
            vectors.run("fuzz/" + index + "/" + split + "/" + charsetName, hex(input), () -> outcome(charset, input, split));
        }
    }

    /** A growable byte array. */
    static final class ByteArrayOutputStreamLite {
        private byte[] bytes = new byte[32];
        private int size;

        void add(int value) {
            if (size == bytes.length) {
                bytes = Arrays.copyOf(bytes, size * 2);
            }
            bytes[size++] = (byte) value;
        }

        void addHex(String hex) {
            for (byte value : parseHex(hex)) {
                add(value & 0xff);
            }
        }

        int size() {
            return size;
        }

        byte[] bytes() {
            return Arrays.copyOf(bytes, size);
        }
    }

    // ---- helpers ----

    static String hex(byte[] bytes) {
        return Vectors.hex(bytes);
    }

    static byte[] parseHex(String text) {
        byte[] out = new byte[text.length() / 2];
        for (int index = 0; index < out.length; index++) {
            out[index] = (byte) Integer.parseInt(text.substring(2 * index, 2 * index + 2), 16);
        }
        return out;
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
