// WP1 (docs/clean-room/spec-java-string-character.md §2, §8 S1): what
// java.lang.Character answers for every code point, as run tables.
//
// Public API only (process.md §2.1.5): Character's static predicates and
// mappings, Character.UnicodeScript.of, Character.UnicodeBlock.of.
//
//   java CharacterProbe.java table     every property, every code point
//   java CharacterProbe.java checks    hand-picked cases: radixes, overloads
//
// `table` rows, all total over U+0000..U+10FFFF:
//   PROPERTY/FIRST   FIRST..LAST   VALUE     a maximal run with one value,
//       for getType, getDirectionality, script, block and each boolean
//       predicate (VALUE true/false; a null block is \N);
//   MAPPING/POINT    POINT         MAPPED    toLowerCase, toUpperCase,
//       toTitleCase and digit36 (digit(point, 36)), only where the mapping
//       is not the identity (for digit36: not -1).
// Code points are upper-case hex, at least four digits.
//
// Written clean-room; no JDK or prior-port source consulted.

import java.io.BufferedWriter;
import java.io.IOException;
import java.io.OutputStreamWriter;
import java.io.UncheckedIOException;
import java.io.Writer;
import java.nio.charset.StandardCharsets;
import java.util.LinkedHashMap;
import java.util.Map;
import java.util.function.IntFunction;
import java.util.function.IntPredicate;
import java.util.function.IntUnaryOperator;

public class CharacterProbe {
    static final int LAST = Character.MAX_CODE_POINT;

    public static void main(String[] arguments) throws IOException {
        if (arguments.length == 1 && arguments[0].equals("table")) {
            try (Vectors vectors = new Vectors("CharacterProbe")) {
                vectors.metadata("unicode", "15.0 (Java SE 21 Character)");
                table(vectors);
            }
        } else if (arguments.length == 1 && arguments[0].equals("checks")) {
            try (Vectors vectors = new Vectors("CharacterProbe")) {
                checks(vectors);
            }
        } else {
            throw new IllegalArgumentException("usage: table | checks");
        }
    }

    static String hex(int point) {
        return String.format("%04X", point);
    }

    static void runs(Vectors vectors, String property, IntFunction<String> value) {
        int first = 0;
        String current = value.apply(0);
        for (int point = 1; point <= LAST + 1; point++) {
            String next = point <= LAST ? value.apply(point) : null;
            if (point > LAST || !next.equals(current)) {
                String run = current;
                vectors.run(property + "/" + hex(first), hex(first) + ".." + hex(point - 1),
                    () -> run.equals("\\N") ? null : run);
                first = point;
                current = next;
            }
        }
    }

    static void mapping(Vectors vectors, String name, IntUnaryOperator mapping, int identity) {
        for (int point = 0; point <= LAST; point++) {
            int mapped = mapping.applyAsInt(point);
            boolean unchanged = identity == Integer.MIN_VALUE ? mapped == point : mapped == identity;
            if (!unchanged) {
                vectors.run(name + "/" + hex(point), hex(point),
                    () -> mapped < 0 ? Integer.toString(mapped) : hex(mapped));
            }
        }
    }

    static void table(Vectors vectors) {
        runs(vectors, "getType", point -> Integer.toString(Character.getType(point)));
        runs(vectors, "getDirectionality", point -> Integer.toString(Character.getDirectionality(point)));
        runs(vectors, "script", point -> Character.UnicodeScript.of(point).name());
        runs(vectors, "block", point -> {
            Character.UnicodeBlock block = Character.UnicodeBlock.of(point);
            return block == null ? "\\N" : block.toString();
        });
        Map<String, IntPredicate> predicates = new LinkedHashMap<>();
        predicates.put("isLowerCase", Character::isLowerCase);
        predicates.put("isUpperCase", Character::isUpperCase);
        predicates.put("isTitleCase", Character::isTitleCase);
        predicates.put("isAlphabetic", Character::isAlphabetic);
        predicates.put("isIdeographic", Character::isIdeographic);
        predicates.put("isMirrored", Character::isMirrored);
        predicates.put("isWhitespace", Character::isWhitespace);
        predicates.put("isSpaceChar", Character::isSpaceChar);
        predicates.put("isJavaIdentifierStart", Character::isJavaIdentifierStart);
        predicates.put("isJavaIdentifierPart", Character::isJavaIdentifierPart);
        predicates.put("isUnicodeIdentifierStart", Character::isUnicodeIdentifierStart);
        predicates.put("isUnicodeIdentifierPart", Character::isUnicodeIdentifierPart);
        predicates.put("isIdentifierIgnorable", Character::isIdentifierIgnorable);
        predicates.put("isEmoji", Character::isEmoji);
        predicates.put("isEmojiPresentation", Character::isEmojiPresentation);
        predicates.put("isEmojiModifier", Character::isEmojiModifier);
        predicates.put("isEmojiModifierBase", Character::isEmojiModifierBase);
        predicates.put("isEmojiComponent", Character::isEmojiComponent);
        predicates.put("isExtendedPictographic", Character::isExtendedPictographic);
        predicates.put("isDefined", Character::isDefined);
        predicates.put("isLetter", Character::isLetter);
        predicates.put("isDigit", Character::isDigit);
        predicates.put("isLetterOrDigit", Character::isLetterOrDigit);
        predicates.put("isISOControl", Character::isISOControl);
        for (Map.Entry<String, IntPredicate> entry : predicates.entrySet()) {
            IntPredicate predicate = entry.getValue();
            runs(vectors, entry.getKey(), point -> Boolean.toString(predicate.test(point)));
        }
        mapping(vectors, "toLowerCase", Character::toLowerCase, Integer.MIN_VALUE);
        mapping(vectors, "toUpperCase", Character::toUpperCase, Integer.MIN_VALUE);
        mapping(vectors, "toTitleCase", Character::toTitleCase, Integer.MIN_VALUE);
        mapping(vectors, "digit36", point -> Character.digit(point, 36), -1);
    }

    /**
     * Facts the table relies on but does not show: digit at every radix
     * follows digit36, the char overloads agree with the int ones on every
     * BMP unit, and out-of-range code points.
     */
    static void checks(Vectors vectors) {
        int radixMismatches = 0;
        for (int point = 0; point <= LAST; point++) {
            int value = Character.digit(point, 36);
            for (int radix = Character.MIN_RADIX; radix <= Character.MAX_RADIX; radix++) {
                int expected = value >= 0 && value < radix ? value : -1;
                if (Character.digit(point, radix) != expected) {
                    radixMismatches++;
                }
            }
        }
        int mismatches = radixMismatches;
        vectors.run("digit-radix-follows-digit36", "0000..10FFFF", () -> mismatches);
        int[] points = {0x30, 0x39, 0x41, 0x5A, 0x61, 0x7A, 0x660, 0xFF10, 0xFF21, 0xFF41, 0x1D7CE};
        int[] radixes = {Character.MIN_RADIX - 1, 2, 10, 16, 36, Character.MAX_RADIX + 1, -1, 0};
        for (int point : points) {
            for (int radix : radixes) {
                vectors.run("digit/" + hex(point) + "/" + radix, hex(point) + "," + radix,
                    () -> Character.digit(point, radix));
            }
        }
        int overloadMismatches = 0;
        for (int unit = 0; unit <= 0xFFFF; unit++) {
            char c = (char) unit;
            boolean same = Character.getType(c) == Character.getType(unit)
                && Character.isLetter(c) == Character.isLetter(unit)
                && Character.isDigit(c) == Character.isDigit(unit)
                && Character.isLetterOrDigit(c) == Character.isLetterOrDigit(unit)
                && Character.isWhitespace(c) == Character.isWhitespace(unit)
                && Character.isSpaceChar(c) == Character.isSpaceChar(unit)
                && Character.isLowerCase(c) == Character.isLowerCase(unit)
                && Character.isUpperCase(c) == Character.isUpperCase(unit)
                && Character.isTitleCase(c) == Character.isTitleCase(unit)
                && Character.isMirrored(c) == Character.isMirrored(unit)
                && Character.getDirectionality(c) == Character.getDirectionality(unit)
                && Character.toLowerCase(c) == Character.toLowerCase(unit)
                && Character.toUpperCase(c) == Character.toUpperCase(unit)
                && Character.toTitleCase(c) == Character.toTitleCase(unit)
                && Character.digit(c, 16) == Character.digit(unit, 16);
            if (!same) {
                overloadMismatches++;
            }
        }
        int overloads = overloadMismatches;
        vectors.run("char-overloads-agree", "0000..FFFF", () -> overloads);
        int[] outside = {-1, Character.MAX_CODE_POINT + 1, Integer.MAX_VALUE, Integer.MIN_VALUE};
        for (int point : outside) {
            String id = Integer.toString(point);
            vectors.run("outside/getType/" + id, id, () -> Character.getType(point));
            vectors.run("outside/getDirectionality/" + id, id, () -> Character.getDirectionality(point));
            vectors.run("outside/isLetter/" + id, id, () -> Character.isLetter(point));
            vectors.run("outside/isWhitespace/" + id, id, () -> Character.isWhitespace(point));
            vectors.run("outside/isLowerCase/" + id, id, () -> Character.isLowerCase(point));
            vectors.run("outside/isMirrored/" + id, id, () -> Character.isMirrored(point));
            vectors.run("outside/toLowerCase/" + id, id, () -> Character.toLowerCase(point));
            vectors.run("outside/toUpperCase/" + id, id, () -> Character.toUpperCase(point));
            vectors.run("outside/digit/" + id, id, () -> Character.digit(point, 36));
            vectors.run("outside/script/" + id, id, () -> Character.UnicodeScript.of(point));
            vectors.run("outside/block/" + id, id, () -> Character.UnicodeBlock.of(point));
        }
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
