// WP2 number-text probe: Double/Float.toString, Double.parseDouble,
// Float.parseFloat, Integer/Long.parse*, and the BigDecimal subset froe uses
// (docs/clean-room/spec-java-number-text.md §8).
//
// Public API only (process.md §2.1.5): every result comes from the public
// methods named above, formatted with String.format and BigDecimal.
//
//   java NumberTextProbe.java hand                      hand-picked edge cases
//   java NumberTextProbe.java double-sweep              §8.1 systematic double sweep
//   java NumberTextProbe.java float-sweep               §8.1 systematic float sweep
//   java NumberTextProbe.java double-fuzz SEED COUNT    random double bit patterns
//   java NumberTextProbe.java float-fuzz SEED COUNT     random float bit patterns
//   java NumberTextProbe.java float-digest FIRST END    FNV-1a digests of Float.toString
//                                                       over blocks [FIRST, END) of 2^24
//                                                       bit patterns each
//   java NumberTextProbe.java parse-fuzz SEED COUNT     random parseDouble/parseFloat inputs
//   java NumberTextProbe.java int-fuzz SEED COUNT       random parseInt/parseLong inputs
//   java NumberTextProbe.java bigdecimal-fuzz SEED COUNT random new BigDecimal(String) inputs
//   java NumberTextProbe.java valueof-fuzz SEED COUNT   random BigDecimal.valueOf(double)
//
// Column forms:
//   * toString cases (dtoa/, ftoa/, valueof/): input is the raw bit pattern in
//     lower-case hex (16 digits for double, 8 for float);
//   * parse cases (parse-double/, parse-float/): input is the escaped text, or
//     \N for null; result is the raw bit pattern of the parsed value in hex;
//   * integer cases (parse-int/, parse-long/): input is `RADIX,TEXT` with TEXT
//     escaped, or just `RADIX` for null; result is the decimal value;
//   * BigDecimal cases (bigdecimal/): input is the escaped text; result is
//     `toString()|longValue()|intValue()`; bigdecimal-compare/ inputs are
//     `A|B` and the result is compareTo's sign; bigdecimal-layout/ inputs are
//     `UNSCALED,SCALE` (new BigDecimal(BigInteger, int)) with toString() as result;
//   * digit-table/: input is `RADIX,METHOD`; the result lists, for every UTF-16
//     unit u, the value METHOD(String.valueOf(u), RADIX) returns, as runs
//     `START-END=FIRSTVALUE` (hex units, consecutive values) joined with `,`;
//   * float-digest/: input is the block's first bit pattern; result is the
//     64-bit FNV-1a hash (offset 0xcbf29ce484222325, prime 0x100000001b3) of
//     the ASCII bytes of Float.toString(v) + "\n" for every pattern in the
//     block, in increasing unsigned order.
//
// Written clean-room; no JDK or prior-port source consulted.

import java.io.BufferedWriter;
import java.io.IOException;
import java.io.OutputStreamWriter;
import java.io.UncheckedIOException;
import java.io.Writer;
import java.math.BigDecimal;
import java.math.BigInteger;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;
import java.util.SplittableRandom;

public class NumberTextProbe {
    public static void main(String[] arguments) throws IOException {
        String mode = arguments.length == 0 ? "" : arguments[0];
        try (Vectors vectors = new Vectors("NumberTextProbe")) {
            switch (mode) {
                case "hand" -> {
                    expect(arguments, 1);
                    handPicked(vectors);
                }
                case "double-sweep" -> {
                    expect(arguments, 1);
                    doubleSweep(vectors);
                }
                case "float-sweep" -> {
                    expect(arguments, 1);
                    floatSweep(vectors);
                }
                case "float-digest" -> {
                    expect(arguments, 3);
                    floatDigest(vectors, Integer.parseInt(arguments[1]), Integer.parseInt(arguments[2]));
                }
                default -> {
                    expect(arguments, 3);
                    long seed = Long.parseLong(arguments[1]);
                    int count = Integer.parseInt(arguments[2]);
                    vectors.metadata("seed", Long.toString(seed));
                    vectors.metadata("generator", mode + "/SplittableRandom");
                    SplittableRandom random = new SplittableRandom(seed);
                    switch (mode) {
                        case "double-fuzz" -> doubleFuzz(vectors, random, count);
                        case "float-fuzz" -> floatFuzz(vectors, random, count);
                        case "parse-fuzz" -> parseFuzz(vectors, random, count);
                        case "int-fuzz" -> intFuzz(vectors, random, count);
                        case "bigdecimal-fuzz" -> bigDecimalFuzz(vectors, random, count);
                        case "valueof-fuzz" -> valueOfFuzz(vectors, random, count);
                        default -> throw new IllegalArgumentException("unknown mode " + mode);
                    }
                }
            }
        }
    }

    static void expect(String[] arguments, int length) {
        if (arguments.length != length) {
            throw new IllegalArgumentException("wrong argument count for " + arguments[0]);
        }
    }

    // ---- Case helpers ----

    static String doubleBits(double value) {
        return String.format("%016x", Double.doubleToRawLongBits(value));
    }

    static String floatBits(float value) {
        return String.format("%08x", Float.floatToRawIntBits(value));
    }

    /** Case ids already written, so that overlapping lists stay unique. */
    static final java.util.Set<String> WRITTEN = new java.util.HashSet<>();

    static void dtoa(Vectors vectors, String prefix, double value) {
        String bits = doubleBits(value);
        if (!WRITTEN.add(prefix + bits)) {
            return;
        }
        vectors.run(prefix + bits, bits, () -> Double.toString(value));
    }

    static void ftoa(Vectors vectors, String prefix, float value) {
        String bits = floatBits(value);
        if (!WRITTEN.add(prefix + bits)) {
            return;
        }
        vectors.run(prefix + bits, bits, () -> Float.toString(value));
    }

    static void valueOf(Vectors vectors, String prefix, double value) {
        String bits = doubleBits(value);
        if (!WRITTEN.add(prefix + bits)) {
            return;
        }
        vectors.run(prefix + bits, bits, () -> BigDecimal.valueOf(value).toString());
    }

    static String escapeOrNull(String text) {
        return text == null ? Vectors.NULL : Vectors.escape(text);
    }

    static void parseBoth(Vectors vectors, String id, String text) {
        String input = escapeOrNull(text);
        vectors.run("parse-double/" + id, input, () -> doubleBits(Double.parseDouble(text)));
        vectors.run("parse-float/" + id, input, () -> floatBits(Float.parseFloat(text)));
    }

    static void parseIntegers(Vectors vectors, String id, int radix, String text) {
        String input = text == null ? Integer.toString(radix) : radix + "," + Vectors.escape(text);
        vectors.run("parse-int/" + id, input, () -> Integer.parseInt(text, radix));
        vectors.run("parse-long/" + id, input, () -> Long.parseLong(text, radix));
    }

    static void bigDecimal(Vectors vectors, String id, String text) {
        vectors.run("bigdecimal/" + id, escapeOrNull(text), () -> {
            BigDecimal value = new BigDecimal(text);
            return value.toString() + "|" + value.longValue() + "|" + value.intValue();
        });
    }

    // ---- Hand-picked cases ----

    static final double[] DOUBLES = {
        0.0, -0.0, Double.NaN, Double.POSITIVE_INFINITY, Double.NEGATIVE_INFINITY,
        Double.MAX_VALUE, -Double.MAX_VALUE, Double.MIN_VALUE, -Double.MIN_VALUE, Double.MIN_NORMAL,
        Math.nextDown(Double.MIN_NORMAL), 1.0, -1.0, 0.1, 0.2, 0.3, 1.0 / 3, 2.0 / 3, 100.0, 123.0e-4,
        12300.0, 12.3, 1e23, 2e23, 9.999999999999999e-4, 9999999.999999999, 1e7, Math.nextDown(1e7),
        Math.nextUp(1e7), 1e-3, Math.nextDown(1e-3), Math.nextUp(1e-3), 1e-4, 1e-7, 1e21, 1e22,
        5e-324, 1e-323, 2.2250738585072014E-308, 4.9e-324, 9007199254740992.0, 9007199254740993.0,
        123456789.0, 1234567.0, 0.001234, 0.0001234, Math.PI, Math.E, 299792458.0, 6.02214076e23,
        1.7976931348623157e308, 8.41E21, 5.0E-324, 2.0E-323, 1.0E-322, 4.4E-323,
    };

    static final float[] FLOATS = {
        0.0f, -0.0f, Float.NaN, Float.POSITIVE_INFINITY, Float.NEGATIVE_INFINITY, Float.MAX_VALUE,
        -Float.MAX_VALUE, Float.MIN_VALUE, Float.MIN_NORMAL, Math.nextDown(Float.MIN_NORMAL), 1.0f,
        0.1f, 0.2f, 0.3f, 1.0e-5f, 1.0f / 3, 100.0f, 1e7f, Math.nextDown(1e7f), Math.nextUp(1e7f),
        1e-3f, Math.nextDown(1e-3f), 1e-4f, 16777216.0f, 16777217.0f, 3.4028235e38f, 1.17549435E-38f,
        2.5f, 1.0000001f, 33554432.0f, 8.0E-45f, 1.0E10f, 9999999.0f, 123456.79f,
    };

    static final long[] SUBNORMAL_DOUBLE_SIGNIFICANDS = {1, 2, 3, 10, 12, 14, 16, 18, 20, 21, 22};
    static final int[] SUBNORMAL_FLOAT_SIGNIFICANDS = {1, 2, 3, 4, 5, 6, 7, 8, 21, 29, 71, 72};

    static void handPicked(Vectors vectors) {
        for (double value : DOUBLES) {
            dtoa(vectors, "dtoa/", value);
            valueOf(vectors, "valueof/", value);
        }
        for (long significand : SUBNORMAL_DOUBLE_SIGNIFICANDS) {
            dtoa(vectors, "dtoa/", Double.longBitsToDouble(significand));
            dtoa(vectors, "dtoa/", -Double.longBitsToDouble(significand));
        }
        for (float value : FLOATS) {
            ftoa(vectors, "ftoa/", value);
        }
        for (int significand : SUBNORMAL_FLOAT_SIGNIFICANDS) {
            ftoa(vectors, "ftoa/", Float.intBitsToFloat(significand));
            ftoa(vectors, "ftoa/", -Float.intBitsToFloat(significand));
        }

        String[] parses = {
            null, "", " ", "\t", "  x ", "x", "1", "+1", "-1", "1.", ".5", ".", "-.", "+.", "-", "+",
            "1e", "1e+", "1e-", "1e-5", "1E5", "1e+5", "1.5e-3", "1f", "1F", "1d", "1D", "1.0f", "1e5d",
            "1ff", "1fd", "1df", "f", "d", ".f", "NaN", "-NaN", "+NaN", "nan", "NAN", "NaNf", "NaN ",
            " NaN", "Infinity", "-Infinity", "+Infinity", "infinity", "INFINITY", "Infinityd",
            "Infinityf", "Inf", "-Inf", "\u0661", "1\u0660", "1_0", "1 0", "1e 5", "1 e5", "0x1p0",
            "0x1", "0x1.0", "0x.8p1f", "0X1P-3", "0x1.fffffffffffffp1023", "0x1.fffffffffffff8p1023",
            "0x1.ffffffp127", "0x1.fffffep127", "0x1p-1075", "0x1.0000000000001p-1075", "0x1p-1074",
            "0x1p-149", "0x1p-150", "0x1.000002p-150", "0x.p1", "0xp1", "0x1p", "0x1p+", "0x1p-",
            "0x1.8p1d", "0x1.8p1F", "0x1P1F", "0xg", "0x1.p1", "0x.1p1", "0x1p1.5", "0x 1p1",
            "0x1p 1", "-0x1p1", "+0x1p1", "0x0p0", "-0x0p0", "0x0.0000000000001p-1022", "0xABCp0",
            "0xabcdefABCDEFp0", "0x1p99999999999", "0x1p-99999999999", "00x1p1", "x1p1",
            "1e99999999999", "-1e99999999999", "1e-99999999999", "-1e-99999999999",
            "1e2147483648", "1e-2147483649", "0e99999999999", "-0", "-0.0", "+0.0", "0.0e10",
            "4.9e-324", "2.4703282292062327e-324", "2.4703282292062328e-324",
            "2.47032822920623272088e-324", "1.000000059604644775390625000001",
            "1.000000059604644775390625", "1.0000000596046447753906249999999",
            "1.7976931348623157e308", "1.7976931348623158e308", "1.7976931348623159e308",
            "3.4028235e38", "3.4028236e38", "3.40282357e38", "3.4028235677973366e38",
            "3.4028235677973367e38", "1.4e-45", "7.0e-46", "7.1e-46", "7.006492321624085e-46",
            "7.006492321624086e-46", "\t1\n", "\u00001\u0000", " 1 ", "\u00a01", "1\u00a0",
            "\u001f1\u001f", " -1.5 ", "\u2003" + "1", "+-1", "--1", "++1", "1e+-1",
            "1e--1", "1.e5", ".e5", "e5", "1.5.5", "1..5", "0001", "1e0001", "1e-0001", "0.000",
            "000.000e-000", "123456789012345678901234567890", "0.1", "0.2", "0.30000000000000004",
            "9007199254740993", "9007199254740993.0000000000000001", "2.2250738585072011e-308",
            "2.2250738585072012e-308", "4.9406564584124654e-324", "1e23", "8.41e21",
            "1.00000017881393432617187499", "1.00000017881393432617187500",
            "1.00000017881393432617187501", "1d ", " 1f", "1\u0000f", "1E", "E1", "1e1e1",
            "Infinity1", "1Infinity", "N", "NaN1", "0x", "0X", "0xp", "0x.", "0x.p", "0x1.p",
            "0x1e1", "0x1e1p0", "1L", "1l", "1.0L", "\uff11", "+\u0661", "1e\u0661",
            // Several decimal points.
            "..", "1..", "..1", ".1.", "1.1.", "-..", "+..", "...", ". .", "..e1", "1.e.", "0x..p1",
            "0x1..p1", "..f", "1.5.", "1e1.", "NaN..", "..NaN", "x..", "1x..", "..x", ".x.", "-.1.",
            ".\u0661.", "1.2.3e4", "..\u00a0", "\u0661..", "...1", "0..", " .. ",
        };
        for (int index = 0; index < parses.length; index++) {
            parseBoth(vectors, "hand/" + index, parses[index]);
        }

        Object[][] integers = {
            {10, null}, {16, null}, {10, ""}, {16, ""}, {10, "+"}, {10, "-"}, {16, "-"}, {10, "0"},
            {10, "+0"}, {10, "-0"}, {10, "00123"}, {10, "-00123"}, {10, "2147483647"},
            {10, "2147483648"}, {10, "-2147483648"}, {10, "-2147483649"}, {10, "+2147483647"},
            {10, " 1"}, {10, "1 "}, {10, "1.0"}, {10, "1e3"}, {10, "\u0661\u0662\u0663"},
            {10, "\u0663"}, {10, "\uff11\uff12"}, {10, "\u00b2"}, {10, "\u2460"}, {10, "\u0e51"},
            {10, "9223372036854775807"}, {10, "9223372036854775808"}, {10, "-9223372036854775808"},
            {10, "-9223372036854775809"}, {10, "99999999999999999999"}, {10, "+-1"}, {10, "-+1"},
            {10, "--1"}, {10, "a"}, {10, "\u1d7ce"}, {10, "1\ud800"}, {10, "\udc00"},
            {10, "0x10"}, {10, "4294967296"}, {10, "-4294967296"}, {10, "4294967295"},
            {10, "18446744073709551616"}, {10, "000000000000000000000000000000000001"},
            {10, "-000000000000000000000000000002147483648"}, {10, "2147483650"},
            {10, "21474836470"}, {10, "\u0662\u0661\u0664\u0667\u0664\u0668\u0663\u0666\u0664\u0668"},
            {16, "ff"}, {16, "FF"}, {16, "-ff"}, {16, "+7fffffff"}, {16, "7fffffff"},
            {16, "80000000"}, {16, "-80000000"}, {16, "-80000001"}, {16, "g"}, {16, "\uff41"},
            {16, "\uff21"}, {16, "\uff10"}, {16, "\u0663"}, {16, "7fffffffffffffff"},
            {16, "8000000000000000"}, {16, "-8000000000000000"}, {16, "ffffffff"}, {16, "0x1"},
            {16, " f"}, {8, "777"}, {8, "8"}, {8, "-17777777777"}, {8, "-20000000000"},
            {8, "17777777777"}, {8, "20000000000"}, {8, "777777777777777777777"},
            {8, "1000000000000000000000"}, {2, "101"}, {2, "2"}, {2, "-10000000000000000000000000000000"},
            {2, "1111111111111111111111111111111"}, {36, "zz"}, {36, "ZZ"}, {36, "-zik0zj"},
            {36, "zik0zj"}, {36, "1y2p0ij32e8e7"}, {36, "1y2p0ij32e8e8"}, {36, "-1y2p0ij32e8e8"},
            {36, "\uff5a"}, {1, "1"}, {37, "1"}, {0, "0"}, {-10, "1"}, {1, null}, {37, ""},
        };
        for (int index = 0; index < integers.length; index++) {
            parseIntegers(vectors, "hand/" + index, (Integer) integers[index][0], (String) integers[index][1]);
        }

        for (int radix : new int[] {10, 16, 36}) {
            String input = radix + ",parseInt";
            vectors.run("digit-table/" + radix + "/int", input, () -> digitTable(radix, false));
        }
        vectors.run("digit-table/10/long", "10,parseLong", () -> digitTable(10, true));

        String[] decimals = {
            null, "", "0", "-0", "+0", "-0.00", "0.00", "1.50", "0.000001", "0.0000001", "1E+3",
            "1E3", "1e3", "1e+3", "123E-10", "\u0661\u0662.\u0665", "\uff11E\uff13", "+1", "-1",
            ".5", "1.", ".", "-.", "1e", "1e+", "1e-", "e1", "1e2147483647", "1e-2147483647",
            "1e-2147483648", "1e2147483648", "0e2147483648", "0.1e-2147483647", "0.1e2147483647",
            ".1e-2147483648", "1.0e-2147483648", "10e-2147483648", "1e+2147483647", "1 ", " 1",
            "NaN", "Infinity", "-Infinity", "1f", "1d", "1L", "+-1", "--1", "1e+05", "1e0005",
            "12345678901234567890123", "-12345678901234567890123", "2E+63", "3E+63", "-2E+63",
            "1E+64", "-1E+64", "1E+63", "9.99E+18", "9223372036854775807", "9223372036854775808",
            "-9223372036854775808", "-9223372036854775809", "18446744073709551616",
            "18446744073709551617", "4294967296", "2147483648", "-2147483649", "2147483647.9",
            "-2147483648.9", "1e-64", "12.75", "-12.75", "0.9", "-0.9", "1E-6", "1E-7", "100.0",
            "100", "1.0E7", "1.0E-7", "1.0E23", "0.00000", "0E+3", "0E-3", "0E-7", "-0E+5",
            "0.000000000", "1.2.3", "1e1.5", "1e1e1", "0x10", "1_000", "\u00a01", "\u0660",
            "\u0e51.\u0e52E\u0e53", "1\ud800", "\u1d7ce", "123456789.123456789E-5",
            "-123456789.123456789E+5", "1.23E+20", "1.23E-20", "1E+999999999", "1E-999999999",
            "5E-2147483647", "000000000000123.4500000000000", "-.0", "+.0", "1.e1", ".1e1",
            // Texts longer than 18 units, and the exponent forms.
            "1234567890123456789x", "x1234567890123456789", "1.2.34567890123456789",
            "1234567890123456789..", "...................", "+..................",
            "1234567890123456789e", "1234567890123456789e+", "1234567890123456789e-",
            "1234567890123456789e1x", "1234567890123456789e00000000000000000001",
            "1e00000000000000000001", "1e0000000001", "1e00000000001", "1e12345678901",
            "1e1234567890", "1e9999999999", "1e+0000000002147483647",
            "1e\u0660\u0660\u0660\u0660\u0660\u0660\u0660\u0660\u0660\u0660\u06601",
            "123456789012345678e", "123456789012345678x", "+12345678901234567x",
            "+123456789012345678x", "-1234567890123456789",
            "\u0661\u0662\u0663\u0664\u0665\u0666\u0667\u0668\u0669\u0660\u0661\u0662\u0663\u0664\u0665\u0666\u0667\u0668\u0669",
            "e12345678901234567890", "................e1", "1234567890123456789 ",
            "12345678901234567.8.", "0000000000000000000", "-0000000000000000000.000",
            "0.000000000000000000e5", "1e+00000000000", "e", "+", "-", "+e", "-e1", "e+", ".e",
            ".e+", "1.e", "1e+-1", "1e-+1", "1e--1", "1e1-", "1e 1", "1e\u00611", "1e0x", "1.0e0.",
            "1ee1", "1eE1", "1e1e", "1234567890123456789ee1", "1234567890123456789e1e1",
            "1234567890123456789.0.0", "...1234567890123456789", "12345678901234567890123456789e0x",
            "1e123456789012", "1e+12345678901", "1e-12345678901", "1e00000000000000000000",
            "x", "xx", "x1", "1x", "1.x", ".x", "x.", "-x", "e1x", "ex", "e.", "e-", "e+1",
            "1234567890123456789e+-1", "1234567890123456789e1.5", "0e1234567890",
            "123456789012345678.", "1234567890123456789.", "-123456789012345678.", "\u0661e\u0662",
            "1x234567890123456789", "12345678901234567x9", "1.2.3", "1.2.3456789012345678",
            "1.2.34567890123456789x", "x.2.34567890123456789", "1e1.2345678901234567",
            "1.23456789012345678e", "1.23456789012345678e+", "+1.23456789012345678e",
        };
        for (int index = 0; index < decimals.length; index++) {
            bigDecimal(vectors, "hand/" + index, decimals[index]);
        }
        // longValue/intValue around multiples of 2^31, 2^32, 2^63 and 2^64.
        BigInteger[] moduli = {
            BigInteger.ONE.shiftLeft(31), BigInteger.ONE.shiftLeft(32),
            BigInteger.ONE.shiftLeft(63), BigInteger.ONE.shiftLeft(64),
        };
        int wraps = 0;
        for (BigInteger modulus : moduli) {
            for (int multiple = -3; multiple <= 3; multiple++) {
                for (int delta = -1; delta <= 1; delta++) {
                    BigInteger base = modulus.multiply(BigInteger.valueOf(multiple)).add(BigInteger.valueOf(delta));
                    bigDecimal(vectors, "wrap/" + wraps++, base.toString());
                    bigDecimal(vectors, "wrap/" + wraps++, base + ".5");
                    bigDecimal(vectors, "wrap/" + wraps++, base + ".999");
                    bigDecimal(vectors, "wrap/" + wraps++, new BigDecimal(base).round(new java.math.MathContext(3)).toString());
                }
            }
        }

        String[][] comparisons = {
            {"1.0", "1"}, {"1.10", "1.1"}, {"-0", "0.00"}, {"2", "10"}, {"-1", "-2"},
            {"1E+3", "999.9999"}, {"0.001", "1E-3"}, {"1e-100", "0"}, {"-1e-100", "0"},
            {"123456789012345678901234567890", "123456789012345678901234567891"},
            {"1E+2147483647", "1E-2147483647"}, {"-5", "5"}, {"0.1", "0.10000000000000000001"},
            {"9.99", "1E+1"}, {"-9.99", "-1E+1"}, {"100", "1E+2"},
        };
        for (int index = 0; index < comparisons.length; index++) {
            String[] pair = comparisons[index];
            vectors.run("bigdecimal-compare/" + index, Vectors.escape(pair[0]) + "|" + Vectors.escape(pair[1]),
                () -> Integer.signum(new BigDecimal(pair[0]).compareTo(new BigDecimal(pair[1]))));
        }

        String digits = "1234567890123456789012345";
        for (int length = 1; length <= 25; length++) {
            for (int scale = -20; scale <= 20; scale++) {
                for (String sign : new String[] {"", "-"}) {
                    String unscaled = sign + digits.substring(0, length);
                    int s = scale;
                    vectors.run("bigdecimal-layout/" + unscaled + "/" + scale, unscaled + "," + scale,
                        () -> new BigDecimal(new BigInteger(unscaled), s).toString());
                }
            }
        }
        for (int scale = -20; scale <= 20; scale++) {
            for (String unscaled : new String[] {"0", "10", "-100"}) {
                int s = scale;
                vectors.run("bigdecimal-layout/" + unscaled + "/" + scale, unscaled + "," + scale,
                    () -> new BigDecimal(new BigInteger(unscaled), s).toString());
            }
        }
    }

    static String digitTable(int radix, boolean asLong) {
        StringBuilder table = new StringBuilder();
        int start = -1;
        long first = -1;
        long previous = -1;
        for (int unit = 0; unit <= 0x10000; unit++) {
            long value = -1;
            if (unit < 0x10000) {
                String text = String.valueOf((char) unit);
                try {
                    value = asLong ? Long.parseLong(text, radix) : Integer.parseInt(text, radix);
                } catch (NumberFormatException refused) {
                    value = -1;
                }
            }
            boolean continues = start >= 0 && value == previous + 1 && value >= 0;
            if (!continues && start >= 0) {
                if (table.length() > 0) {
                    table.append(',');
                }
                table.append(String.format("%04x-%04x=%d", start, unit - 1, first));
                start = -1;
            }
            if (value >= 0 && start < 0) {
                start = unit;
                first = value;
            }
            previous = value;
        }
        return table.toString();
    }

    // ---- Systematic sweeps ----

    static void doubleSweep(Vectors vectors) {
        for (long exponentField = 0; exponentField <= 1; exponentField++) {
            for (long significand = 0; significand <= 4096; significand++) {
                double value = Double.longBitsToDouble((exponentField << 52) | significand);
                dtoa(vectors, "dtoa/", value);
                dtoa(vectors, "dtoa/", -value);
            }
        }
        java.util.Set<Long> seen = new java.util.HashSet<>();
        for (int power = -325; power <= 309; power++) {
            double center = Double.parseDouble("1e" + power);
            neighbours(vectors, seen, center, 3);
        }
        neighbours(vectors, seen, 1e-3, 5);
        neighbours(vectors, seen, 1e7, 5);
    }

    static void neighbours(Vectors vectors, java.util.Set<Long> seen, double center, int reach) {
        double low = center;
        for (int step = 0; step < reach; step++) {
            low = Math.nextDown(low);
        }
        double value = low;
        for (int step = 0; step <= 2 * reach; step++) {
            if (value > 0 && !Double.isInfinite(value) && seen.add(Double.doubleToRawLongBits(value))) {
                dtoa(vectors, "dtoa/", value);
            }
            value = Math.nextUp(value);
        }
    }

    static void floatSweep(Vectors vectors) {
        for (int exponentField = 0; exponentField <= 1; exponentField++) {
            for (int significand = 0; significand <= 4096; significand++) {
                float value = Float.intBitsToFloat((exponentField << 23) | significand);
                ftoa(vectors, "ftoa/", value);
                ftoa(vectors, "ftoa/", -value);
            }
        }
        java.util.Set<Integer> seen = new java.util.HashSet<>();
        for (int power = -46; power <= 39; power++) {
            float center = Float.parseFloat("1e" + power);
            floatNeighbours(vectors, seen, center, 3);
        }
        floatNeighbours(vectors, seen, 1e-3f, 5);
        floatNeighbours(vectors, seen, 1e7f, 5);
    }

    static void floatNeighbours(Vectors vectors, java.util.Set<Integer> seen, float center, int reach) {
        float low = center;
        for (int step = 0; step < reach; step++) {
            low = Math.nextDown(low);
        }
        float value = low;
        for (int step = 0; step <= 2 * reach; step++) {
            if (value > 0 && !Float.isInfinite(value) && seen.add(Float.floatToRawIntBits(value))) {
                ftoa(vectors, "ftoa/", value);
            }
            value = Math.nextUp(value);
        }
    }

    static void floatDigest(Vectors vectors, int first, int end) {
        if (first < 0 || end > 256 || first >= end) {
            throw new IllegalArgumentException("blocks are 0..256");
        }
        for (int block = first; block < end; block++) {
            int start = block << 24;
            vectors.run("float-digest/" + block, String.format("%08x", start), () -> {
                long hash = 0xcbf29ce484222325L;
                for (int offset = 0; offset < (1 << 24); offset++) {
                    String text = Float.toString(Float.intBitsToFloat(start + offset));
                    for (int index = 0; index < text.length(); index++) {
                        hash = (hash ^ text.charAt(index)) * 0x100000001b3L;
                    }
                    hash = (hash ^ '\n') * 0x100000001b3L;
                }
                return String.format("%016x", hash);
            });
        }
    }

    // ---- Seeded fuzz ----

    static void doubleFuzz(Vectors vectors, SplittableRandom random, int count) {
        for (int index = 0; index < count; index++) {
            double value = Double.longBitsToDouble(random.nextLong());
            String bits = doubleBits(value);
            vectors.run("dtoa/fuzz/" + index, bits, () -> Double.toString(value));
        }
    }

    static void floatFuzz(Vectors vectors, SplittableRandom random, int count) {
        for (int index = 0; index < count; index++) {
            float value = Float.intBitsToFloat(random.nextInt());
            String bits = floatBits(value);
            vectors.run("ftoa/fuzz/" + index, bits, () -> Float.toString(value));
        }
    }

    static void valueOfFuzz(Vectors vectors, SplittableRandom random, int count) {
        for (int index = 0; index < count; index++) {
            double value = Double.longBitsToDouble(random.nextLong());
            String bits = doubleBits(value);
            vectors.run("valueof/fuzz/" + index, bits, () -> BigDecimal.valueOf(value).toString());
        }
    }

    static final String DIGITS = "0123456789";
    static final String HEX_DIGITS = "0123456789abcdefABCDEF";

    static String digits(SplittableRandom random, int length, String alphabet) {
        StringBuilder text = new StringBuilder();
        for (int index = 0; index < length; index++) {
            text.append(alphabet.charAt(random.nextInt(alphabet.length())));
        }
        return text.toString();
    }

    static String sign(SplittableRandom random) {
        return switch (random.nextInt(6)) {
            case 0 -> "-";
            case 1 -> "+";
            default -> "";
        };
    }

    static String suffix(SplittableRandom random) {
        return random.nextInt(8) == 0 ? String.valueOf("fFdD".charAt(random.nextInt(4))) : "";
    }

    static String randomDecimal(SplittableRandom random) {
        int length = random.nextInt(1, 41);
        String digits = digits(random, length, DIGITS);
        StringBuilder text = new StringBuilder(sign(random));
        int point = random.nextInt(-1, length + 1);
        if (point < 0) {
            text.append(digits);
        } else {
            text.append(digits, 0, point).append('.').append(digits.substring(point));
        }
        if (random.nextInt(3) != 0) {
            text.append(random.nextBoolean() ? 'e' : 'E');
            text.append(sign(random));
            int exponent = switch (random.nextInt(4)) {
                case 0 -> random.nextInt(0, 50);
                case 1 -> random.nextInt(0, 400);
                case 2 -> random.nextInt(280, 360);
                default -> random.nextInt(0, 100000);
            };
            text.append(exponent);
        }
        return text.append(suffix(random)).toString();
    }

    static BigDecimal unitInFortiethDigit(BigDecimal value) {
        int exponent = value.precision() - value.scale() - 1;
        return BigDecimal.ONE.scaleByPowerOfTen(exponent - 39);
    }

    static String halfway(SplittableRandom random) {
        BigDecimal low;
        BigDecimal high;
        if (random.nextBoolean()) {
            double value = Math.abs(Double.longBitsToDouble(random.nextLong()));
            if (Double.isNaN(value) || Double.isInfinite(value)) {
                value = Double.MAX_VALUE;
            }
            low = new BigDecimal(value);
            double up = Math.nextUp(value);
            high = Double.isInfinite(up) ? low.add(new BigDecimal(Math.ulp(value))) : new BigDecimal(up);
        } else {
            float value = Math.abs(Float.intBitsToFloat(random.nextInt()));
            if (Float.isNaN(value) || Float.isInfinite(value)) {
                value = Float.MAX_VALUE;
            }
            low = new BigDecimal(value);
            float up = Math.nextUp(value);
            high = Float.isInfinite(up) ? low.add(new BigDecimal(Math.ulp(value))) : new BigDecimal(up);
        }
        BigDecimal middle = low.add(high).divide(BigDecimal.valueOf(2));
        if (middle.signum() == 0) {
            return "0";
        }
        BigDecimal unit = unitInFortiethDigit(middle);
        BigDecimal chosen = switch (random.nextInt(3)) {
            case 0 -> middle;
            case 1 -> middle.add(unit);
            default -> middle.subtract(unit);
        };
        String text = random.nextBoolean() ? chosen.toString() : chosen.toPlainString();
        return sign(random) + text;
    }

    static final String[] SOUP = {
        "0", "1", "5", "9", ".", "e", "E", "+", "-", "x", "X", "p", "P", "f", "F", "d", "D", "a",
        " ", "\t", "NaN", "Infinity", "0x", "\u0661", "\u00a0", "_", "L",
    };

    static String soup(SplittableRandom random) {
        int length = random.nextInt(0, 9);
        StringBuilder text = new StringBuilder();
        for (int index = 0; index < length; index++) {
            text.append(SOUP[random.nextInt(SOUP.length)]);
        }
        return text.toString();
    }

    static String randomHex(SplittableRandom random) {
        StringBuilder text = new StringBuilder(sign(random));
        text.append(random.nextBoolean() ? "0x" : "0X");
        String whole = digits(random, random.nextInt(0, 20), HEX_DIGITS);
        text.append(whole);
        if (random.nextBoolean()) {
            text.append('.').append(digits(random, random.nextInt(0, 20), HEX_DIGITS));
        }
        if (random.nextInt(10) != 0) {
            text.append(random.nextBoolean() ? 'p' : 'P').append(sign(random));
            int exponent = switch (random.nextInt(3)) {
                case 0 -> random.nextInt(0, 160);
                case 1 -> random.nextInt(0, 1200);
                default -> random.nextInt(0, 100000);
            };
            text.append(exponent);
        }
        return text.append(suffix(random)).toString();
    }

    static void parseFuzz(Vectors vectors, SplittableRandom random, int count) {
        for (int index = 0; index < count; index++) {
            int kind = random.nextInt(10);
            String text;
            if (kind < 4) {
                text = randomDecimal(random);
            } else if (kind < 6) {
                text = halfway(random);
            } else if (kind < 8) {
                text = soup(random);
            } else {
                text = randomHex(random);
            }
            if (random.nextInt(20) == 0) {
                text = " " + text + "\n";
            }
            parseBoth(vectors, "fuzz/" + index, text);
        }
    }

    static final char[] NONASCII_ZEROS = {'\u0660', '\u06f0', '\u0966', '\u0e50', '\uff10', '\u1040', '\ua9d0'};

    static void intFuzz(Vectors vectors, SplittableRandom random, int count) {
        int[] radixes = {10, 10, 10, 10, 16, 16, 8, 2, 36};
        long[] anchors = {
            Integer.MAX_VALUE, Integer.MIN_VALUE, Long.MAX_VALUE, Long.MIN_VALUE, 0, 0xffffffffL, 1L << 32,
        };
        for (int index = 0; index < count; index++) {
            int radix = radixes[random.nextInt(radixes.length)];
            String text;
            switch (random.nextInt(4)) {
                case 0 -> {
                    long anchor = anchors[random.nextInt(anchors.length)];
                    long value = anchor + random.nextInt(-3, 4);
                    BigInteger exact = BigInteger.valueOf(anchor).add(BigInteger.valueOf(random.nextInt(-3, 4)));
                    text = random.nextBoolean() ? Long.toString(value, radix) : exact.toString(radix);
                    if (random.nextInt(4) == 0) {
                        text = text.toUpperCase();
                    }
                }
                case 1 -> {
                    String alphabet = radix <= 10 ? DIGITS.substring(0, radix) : HEX_DIGITS + "zZgG";
                    text = sign(random) + digits(random, random.nextInt(0, 23), alphabet);
                }
                case 2 -> {
                    StringBuilder unicode = new StringBuilder(sign(random));
                    int length = random.nextInt(1, 12);
                    for (int position = 0; position < length; position++) {
                        if (random.nextInt(3) == 0) {
                            unicode.append(DIGITS.charAt(random.nextInt(10)));
                        } else {
                            unicode.append((char) (NONASCII_ZEROS[random.nextInt(NONASCII_ZEROS.length)] + random.nextInt(10)));
                        }
                    }
                    text = unicode.toString();
                }
                default -> text = soup(random);
            }
            parseIntegers(vectors, "fuzz/" + index, radix, text);
        }
    }

    static void bigDecimalFuzz(Vectors vectors, SplittableRandom random, int count) {
        for (int index = 0; index < count; index++) {
            String text;
            switch (random.nextInt(5)) {
                case 0, 1 -> {
                    int length = random.nextInt(0, 31);
                    String digits = digits(random, length, DIGITS);
                    StringBuilder number = new StringBuilder(sign(random));
                    int point = random.nextInt(-1, length + 1);
                    if (point < 0) {
                        number.append(digits);
                    } else {
                        number.append(digits, 0, point).append('.').append(digits.substring(point));
                    }
                    if (random.nextBoolean()) {
                        number.append(random.nextBoolean() ? 'e' : 'E').append(sign(random));
                        long exponent = switch (random.nextInt(3)) {
                            case 0 -> random.nextInt(0, 30);
                            case 1 -> random.nextInt(0, 100);
                            default -> 2147483600L + random.nextInt(0, 100);
                        };
                        number.append(exponent);
                    }
                    text = number.toString();
                }
                case 2 -> {
                    BigInteger modulus = BigInteger.ONE.shiftLeft(random.nextBoolean() ? 64 : 32);
                    BigInteger value = modulus.multiply(BigInteger.valueOf(random.nextInt(-5, 6)))
                        .add(BigInteger.valueOf(random.nextLong()));
                    text = value + (random.nextBoolean() ? "." + digits(random, random.nextInt(1, 5), DIGITS) : "");
                }
                case 3 -> {
                    StringBuilder unicode = new StringBuilder(sign(random));
                    int length = random.nextInt(1, 8);
                    for (int position = 0; position < length; position++) {
                        unicode.append((char) (NONASCII_ZEROS[random.nextInt(NONASCII_ZEROS.length)] + random.nextInt(10)));
                    }
                    if (random.nextBoolean()) {
                        unicode.append('.').append(DIGITS.charAt(random.nextInt(10)));
                    }
                    text = unicode.toString();
                }
                default -> text = soup(random);
            }
            bigDecimal(vectors, "fuzz/" + index, text);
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
