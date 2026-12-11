// WP12 probe: java.net.URI, java.net.URL, the %-decoding of URL paths when
// a file: or jrt: URL is opened, java.io.File path normalisation and
// Integer.parseInt(CharSequence, int, int, int), as the pinned image's JDK
// answers them (docs/clean-room/spec-java-net-uri-url.md §8).
//
// Public API only (process.md §2.1.5): the URI and URL constructors and
// getters, URI.resolve/normalize/toString/toASCIIString,
// URL.openConnection().getInputStream(), File.getPath/exists and
// Integer.parseInt.
//
//   java NetProbe.java uri                       hand-picked URI strings
//   java NetProbe.java uri-sweep FROM TO STEP    every unit FROM..TO (STEP) in each context
//   java NetProbe.java uri-fuzz SEED COUNT       seeded random URI strings
//   java NetProbe.java uri-ipv6                  IPv6 literal grid (R35b)
//   java NetProbe.java uri-ipv6-fuzz SEED COUNT  seeded random IPv6 literals
//   java NetProbe.java resolve                   hand-picked base/child grid
//   java NetProbe.java resolve-fuzz SEED COUNT   seeded random base/child pairs
//   java NetProbe.java url                       hand-picked URL specs
//   java NetProbe.java url-fuzz SEED COUNT       seeded random URL specs
//   java NetProbe.java open                      hand-picked openings
//   java NetProbe.java open-fuzz SEED COUNT      seeded random %-escapes opened
//   java NetProbe.java file                      File.getPath / exists
//   java NetProbe.java parse-int                 Integer.parseInt(cs, 0, n, 10)
//
// Results that hold several fields join them with " | "; null is <null>.
// Composite inputs (resolve) are two runs of four-digit UTF-16 hex joined
// by a comma.
//
// Written clean-room; no JDK or prior-port source consulted.

import java.io.BufferedWriter;
import java.io.File;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStreamWriter;
import java.io.UncheckedIOException;
import java.io.Writer;
import java.net.URI;
import java.net.URL;
import java.net.URLConnection;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.SplittableRandom;

public class NetProbe {
    public static void main(String[] arguments) throws Exception {
        String mode = arguments.length == 0 ? "" : arguments[0];
        try (Vectors vectors = new Vectors("NetProbe")) {
            switch (mode) {
                case "uri" -> uriHandPicked(vectors);
                case "uri-sweep" -> {
                    int from = Integer.parseInt(arguments[1], 16);
                    int to = Integer.parseInt(arguments[2], 16);
                    int step = Integer.parseInt(arguments[3]);
                    vectors.metadata("range", arguments[1] + ".." + arguments[2] + " step " + step);
                    uriSweep(vectors, from, to, step);
                }
                case "uri-fuzz" -> {
                    long seed = Long.parseLong(arguments[1]);
                    vectors.metadata("seed", Long.toString(seed));
                    vectors.metadata("generator", "uri/SplittableRandom");
                    SplittableRandom random = new SplittableRandom(seed);
                    int count = Integer.parseInt(arguments[2]);
                    for (int index = 0; index < count; index++) {
                        uri(vectors, "fuzz/" + index, randomUri(random));
                    }
                }
                case "uri-ipv6" -> ipv6Grid(vectors);
                case "uri-ipv6-fuzz" -> {
                    long seed = Long.parseLong(arguments[1]);
                    vectors.metadata("seed", Long.toString(seed));
                    vectors.metadata("generator", "uri-ipv6/SplittableRandom");
                    SplittableRandom random = new SplittableRandom(seed);
                    int count = Integer.parseInt(arguments[2]);
                    for (int index = 0; index < count; index++) {
                        uri(vectors, "ipv6-fuzz/" + index, randomIpv6(random));
                    }
                }
                case "resolve" -> resolveHandPicked(vectors);
                case "resolve-fuzz" -> {
                    long seed = Long.parseLong(arguments[1]);
                    vectors.metadata("seed", Long.toString(seed));
                    vectors.metadata("generator", "resolve/SplittableRandom");
                    SplittableRandom random = new SplittableRandom(seed);
                    int count = Integer.parseInt(arguments[2]);
                    for (int index = 0; index < count; index++) {
                        String base = random.nextInt(4) == 0 ? randomUri(random) : randomBase(random);
                        String child = random.nextInt(4) == 0 ? randomUri(random) : randomRelative(random);
                        resolve(vectors, "fuzz/" + index, base, child);
                    }
                }
                case "uri-supplementary", "url-supplementary" -> {
                    int from = Integer.parseInt(arguments[1], 16);
                    int to = Integer.parseInt(arguments[2], 16);
                    int step = Integer.parseInt(arguments[3]);
                    vectors.metadata("range", arguments[1] + ".." + arguments[2] + " step " + step);
                    supplementarySweep(vectors, mode.startsWith("uri"), from, to, step);
                }
                case "uri-lone" -> loneSurrogates(vectors, true);
                case "url-lone" -> loneSurrogates(vectors, false);
                case "url" -> urlHandPicked(vectors);
                case "url-sweep" -> {
                    int from = Integer.parseInt(arguments[1], 16);
                    int to = Integer.parseInt(arguments[2], 16);
                    int step = Integer.parseInt(arguments[3]);
                    vectors.metadata("range", arguments[1] + ".." + arguments[2] + " step " + step);
                    urlSweep(vectors, from, to, step);
                }
                case "url-fuzz" -> {
                    long seed = Long.parseLong(arguments[1]);
                    vectors.metadata("seed", Long.toString(seed));
                    vectors.metadata("generator", "url/SplittableRandom");
                    SplittableRandom random = new SplittableRandom(seed);
                    int count = Integer.parseInt(arguments[2]);
                    for (int index = 0; index < count; index++) {
                        url(vectors, "fuzz/" + index, randomUrl(random));
                    }
                }
                case "open" -> openHandPicked(vectors);
                case "open-fuzz" -> {
                    long seed = Long.parseLong(arguments[1]);
                    vectors.metadata("seed", Long.toString(seed));
                    vectors.metadata("generator", "open/SplittableRandom");
                    SplittableRandom random = new SplittableRandom(seed);
                    int count = Integer.parseInt(arguments[2]);
                    for (int index = 0; index < count; index++) {
                        String prefix = switch (random.nextInt(3)) {
                            case 0 -> "file:/nonexistent/";
                            case 1 -> "jrt:/java.base/";
                            default -> "jar:file:/nonexistent/a.jar!/";
                        };
                        open(vectors, "fuzz/" + index, prefix + randomEscapes(random));
                    }
                }
                case "file" -> fileHandPicked(vectors);
                case "parse-int" -> parseIntHandPicked(vectors);
                default -> throw new IllegalArgumentException("unknown mode " + mode);
            }
        }
    }

    // ---- Formatting ----

    static String field(Object value) {
        return value == null ? "<null>" : String.valueOf(value);
    }

    static String join(Object... values) {
        StringBuilder out = new StringBuilder();
        for (int index = 0; index < values.length; index++) {
            if (index > 0) {
                out.append(" | ");
            }
            out.append(field(values[index]));
        }
        return out.toString();
    }

    /** The class and message of an exception and of each cause, joined by " | ". */
    static String chain(Throwable thrown) {
        StringBuilder out = new StringBuilder();
        for (Throwable at = thrown; at != null; at = at.getCause()) {
            if (at != thrown) {
                out.append(" | ");
            }
            out.append(at.getClass().getName()).append(": ").append(field(at.getMessage()));
            if (at.getCause() == at) {
                break;
            }
        }
        return out.toString();
    }

    static String hex16(String text) {
        StringBuilder out = new StringBuilder();
        for (int index = 0; index < text.length(); index++) {
            out.append(String.format("%04x", (int) text.charAt(index)));
        }
        return out.toString();
    }

    // ---- URI ----

    interface Getter {
        Object get() throws Throwable;
    }

    /** A getter's value, or `!` and the exception chain it threw. */
    static Object safe(Getter getter) {
        try {
            return getter.get();
        } catch (Throwable thrown) {
            return "!" + chain(thrown);
        }
    }

    static String uriFields(URI uri) {
        return join(
            uri.getScheme(), uri.getRawSchemeSpecificPart(), uri.getRawAuthority(),
            uri.getRawUserInfo(), uri.getHost(), uri.getPort(), uri.getRawPath(),
            uri.getRawQuery(), uri.getRawFragment(), safe(uri::getSchemeSpecificPart),
            safe(uri::getAuthority), safe(uri::getUserInfo), safe(uri::getPath),
            safe(uri::getQuery), safe(uri::getFragment), uri.toString(),
            safe(uri::toASCIIString), uri.isOpaque(), uri.isAbsolute(),
            safe(() -> uri.normalize().toString()));
    }

    static void uri(Vectors vectors, String caseId, String text) {
        vectors.run("uri/" + caseId, Vectors.escape(text), () -> uriFields(new URI(text)));
    }

    static final String[] URI_CONTEXTS = {
        "%s", "a%s", "%sa", "s%s:x", "a:%s", "a:b%s", "a:/%s", "/%s", "//%s", "//h%s/",
        "//%s@h/", "//u@%s/", "//h:%s/", "//h:1%s/", "//[::1%s]/", "//[::1%%%s]/",
        "//[%s]/", "//1.2.3.%s/", "//[::1.2.3.%s]/", "/?%s", "#%s", "?a#b%s", "//h/%s",
        "%s/a", "a/%s", "//a.%s/", "//%s.a/", "//[v%s]/", "a:#%s", "//h%s", "s:%s/x",
        "//h%%%s/", "/%%%s0", "/%%0%s", "//h?%s", "//h#%s", "%s:"
    };

    static void uriSweep(Vectors vectors, int from, int to, int step) {
        for (int unit = from; unit <= to; unit += step) {
            String character = String.valueOf((char) unit);
            for (int context = 0; context < URI_CONTEXTS.length; context++) {
                String text = String.format(URI_CONTEXTS[context], character);
                uri(vectors, "sweep/" + String.format("%04x", unit) + "/" + context, text);
            }
        }
    }

    // ---- URI: IPv6 literals (R35b) ----

    /** The wrappers an address is probed in; `%s` is the text between the brackets. */
    static final String[] IPV6_WRAPPERS = {"//[%s]/", "s://u@[%s]:8/p"};

    static void ipv6(Vectors vectors, String caseId, String address) {
        for (int wrapper = 0; wrapper < IPV6_WRAPPERS.length; wrapper++) {
            uri(vectors, "ipv6/" + caseId + "/" + wrapper,
                IPV6_WRAPPERS[wrapper].replace("%s", address));
        }
    }

    /** `count` groups, the group at `index` (when in range) replaced by `token`. */
    static List<String> ipv6Groups(int count, int index, String token) {
        List<String> groups = new ArrayList<>();
        for (int at = 0; at < count; at++) {
            groups.add(at == index ? token : Integer.toHexString(at + 1) + "a".repeat(at % 4));
        }
        return groups;
    }

    /** The groups joined by `:`, with `::` before group `gap` and before group `second`. */
    static String ipv6Join(List<String> groups, int gap, int second) {
        StringBuilder out = new StringBuilder();
        for (int at = 0; at <= groups.size(); at++) {
            if (at == gap || at == second) {
                out.append("::");
            } else if (at > 0 && at < groups.size()) {
                out.append(':');
            }
            if (at < groups.size()) {
                out.append(groups.get(at));
            }
        }
        return out.toString();
    }

    static final String[] IPV6_TOKENS = {
        "0", "f", "ffff", "FfFf", "0ffff", "00000", "fffff", "10000", "000000001", "g", "1g", "g1",
        "", "1.2.3.4", "0.0.0.0", "255.255.255.255", "256.1.1.1", "1.256.1.1", "1.2.3.256",
        "99999999999.1.1.1", "1.2.3", "1.2.3.4.5", "1..2.3", ".1.2.3", "1.2.3.", "1.2.3.4x",
        "x.1.2.3", "01.2.3.4", "1.2.3.04", "0001.2.3.4", "1.2.3.4.", "1.2.3.4:1", "a.1.2.3",
        "1.2.a.3", "1.2.3.a", "1.2.3.4%", "%", "-", "+1", " ", "\u0661", "\uff11", "\u00e9", "]",
        "[", "/", "@", "1.2.3.4.5.6", "1.2", "1", "12.34.56.78", "1:2", "1.", "."
    };

    static final String[] IPV6_SCOPES = {
        "", "%", "%a", "%eth0", "%a.b_c", "%A9", "%-", "%a-b", "%%", "%a%", "%a%b", "%\u00e9",
        "%:", "%a:b", "%[", "%]", "%@", "%/", "%.", "%_", "%1.2.3.4", "%::1", "% ", "%%41"
    };

    static final String[] IPV6_LITERALS = {
        "", ":", "::", ":::", "::::", "1::2::3", "1:::2", ":::1", "1:::", "::1::", ":1", "1:", ":1:2",
        "1:2:", ":1::", "::1:", "1::2:", ":1::2", "1:2:3:4:5:6:7:8", "1:2:3:4:5:6:7:8:9", "::1.2.3.4",
        "::ffff:1.2.3.4", "1:2:3:4:5:6:1.2.3.4", "1:2:3:4:5:6:7:1.2.3.4", "1.2.3.4", "1.2.3.4::",
        "1.2.3.4::1", "::1.2.3.4:1", "::1.2.3.4.5", "1:2:3:4:5:1.2.3.4", "::1:2:3:4:5:1.2.3.4",
        "::1:2:3:4:5:6:1.2.3.4", "1::1.2.3.4", "1:2:3:4:5:6:7::", "::1:2:3:4:5:6:7", "1:2:3:4::5:6:7",
        "1:2:3:4:5:6:7:8::", "::1:2:3:4:5:6:7:8", "1:2:3:4::5:6:7:8", "12345::", "::12345", "g::",
        "::g", "fffff::", "0000f::", "::1.2.3.4%a", "v1.x", "%x", "%", "::%", "1%a", "1.2.3.4%a",
        "::1.2.3.4:", "::1.2.3.4.", "::.1.2.3.4", "1:2:3:4:5:6:7:8%a", "::0:0:0:0:0:0:0", "0::0"
    };

    static void ipv6Grid(Vectors vectors) {
        for (String literal : IPV6_LITERALS) {
            ipv6(vectors, "literal/" + hex16(literal), literal);
        }
        // Every group count 0..9 and every gap position (or none); the same
        // with a dotted quad for the last group; and a second gap anywhere.
        for (int count = 0; count <= 9; count++) {
            for (int gap = -1; gap <= count; gap++) {
                List<String> groups = ipv6Groups(count, -1, "");
                ipv6(vectors, "shape/" + count + "/" + gap, ipv6Join(groups, gap, -1));
                for (int second = gap + 1; gap >= 0 && second <= count; second++) {
                    ipv6(vectors, "twogaps/" + count + "/" + gap + "/" + second,
                        ipv6Join(groups, gap, second));
                }
                if (count > 0) {
                    groups.set(count - 1, "1.2.3.4");
                    ipv6(vectors, "quad/" + count + "/" + gap, ipv6Join(groups, gap, -1));
                }
            }
        }
        // Every token at every group position, for counts 1..9 and every gap.
        for (int count = 1; count <= 9; count++) {
            for (int gap = -1; gap <= count; gap++) {
                for (int index = 0; index < count; index++) {
                    for (int token = 0; token < IPV6_TOKENS.length; token++) {
                        String text = ipv6Join(ipv6Groups(count, index, IPV6_TOKENS[token]), gap, -1);
                        uri(vectors, "ipv6/token/" + count + "/" + gap + "/" + index + "/" + token,
                            IPV6_WRAPPERS[(count + gap + index + token) & 1].replace("%s", text));
                    }
                }
            }
        }
        // Scopes after valid and invalid addresses.
        String[] bases = {"::1", "1:2:3:4:5:6:7:8", "::1.2.3.4", "1::", "", "1:2", "g::", "::1.2.3"};
        for (int base = 0; base < bases.length; base++) {
            for (int scope = 0; scope < IPV6_SCOPES.length; scope++) {
                ipv6(vectors, "scope/" + base + "/" + scope, bases[base] + IPV6_SCOPES[scope]);
            }
        }
        // Every prefix and suffix of some literals.
        String[] whole = {
            "1:2:3:4:5:6:7:8", "1:2:3:4:5:6:1.2.3.4", "::ffff:255.255.255.255", "abcd::ef01:2345",
            "1::1.2.3.4%eth0", "ffff:ffff::ffff:ffff:ffff"
        };
        for (int text = 0; text < whole.length; text++) {
            String literal = whole[text];
            for (int cut = 0; cut <= literal.length(); cut++) {
                ipv6(vectors, "prefix/" + text + "/" + cut, literal.substring(0, cut));
                ipv6(vectors, "suffix/" + text + "/" + cut, literal.substring(cut));
            }
        }
    }

    static String randomIpv6Piece(SplittableRandom random) {
        return switch (random.nextInt(14)) {
            case 0, 1, 2, 3 -> randomText(random, "0123456789abcdefABCDEF", 4, 0);
            case 4 -> randomText(random, "0123456789abcdef", 7, 0);
            case 5 -> random.nextInt(256) + "." + random.nextInt(256) + "." + random.nextInt(256)
                + "." + random.nextInt(256);
            case 6 -> randomText(random, "0123456789.", 12, 0);
            case 7 -> randomText(random, "0123456789abcdef.:", 8, 0);
            case 8 -> randomText(random, "019af.:%g", 5, 20);
            case 9 -> random.nextInt(300) + "." + random.nextInt(300) + "." + random.nextInt(300)
                + (random.nextBoolean() ? "." + random.nextInt(1000) : "");
            case 10 -> randomChar(random);
            case 11 -> "";
            default -> randomText(random, "0f", 2, 0);
        };
    }

    static String randomIpv6(SplittableRandom random) {
        StringBuilder out = new StringBuilder();
        int count = random.nextInt(11);
        int gap = random.nextInt(3) == 0 ? -1 : random.nextInt(count + 1);
        for (int at = 0; at <= count; at++) {
            if (at == gap) {
                out.append("::");
            } else if (at > 0 && at < count) {
                out.append(random.nextInt(30) == 0 ? "::" : ":");
            }
            if (at < count) {
                out.append(randomIpv6Piece(random));
            }
        }
        if (random.nextInt(5) == 0) {
            out.append('%').append(randomText(random, "aZ09._-%:", 4, 10));
        }
        String address = random.nextInt(6) == 0 ? mutate(random, out.toString()) : out.toString();
        return switch (random.nextInt(6)) {
            case 0 -> "s://u@[" + address + "]:8/p";
            case 1 -> "x://[" + address + "]#f";
            case 2 -> "//[" + address + "]";
            default -> "//[" + address + "]/";
        };
    }

    static void uriHandPicked(Vectors vectors) {
        List<String> texts = new ArrayList<>(List.of(
            "", "a", "a:", ":a", "a:b", "1a:b", "a+b-c.d:x", "a_b:x", "http://", "http:///",
            "http:///path", "//", "///", "//?q", "//#f", "//h", "//h/", "http://example.com",
            "http://example.com/a b", "urn:isbn:0451450523", "mailto:a@b", "mailto:",
            "mailto:#f", "a:#f", "a:/", "a:/#", "#", "?", "#a#b", "?a?b", "/a?b?c#d",
            "file:///x", "file:/x", "file:x", "file://h/x", "file://localhost/x",
            "http://a_b/", "http://host:99999999999/", "http://host:2147483647/",
            "http://host:2147483648/", "http://host:2147483648/ x", "http://h:/a",
            "http://h:", "http://u@h:8/p", "http://u@@h/", "http://@h/", "http://u@/p",
            "http://[::1]/", "http://[::1]:80/", "http://[::1", "http://[::1]x/",
            "http://[]/", "http://[::]/", "http://[1:2:3:4:5:6:7:8]/",
            "http://[1:2:3:4:5:6:7:8:9]/", "http://[1:2:3:4:5:6:7]/", "http://[1::8]/",
            "http://[::1:2:3:4:5:6:7]/", "http://[1:2:3:4:5:6:7::]/", "http://[1::2::3]/",
            "http://[::1.2.3.4]/", "http://[::ffff:1.2.3.4]/", "http://[1:2:3:4:5:6:1.2.3.4]/",
            "http://[1:2:3:4:5:6:7:1.2.3.4]/", "http://[::256.1.1.1]/",
            "http://[::99999999999.1.1.1]/a", "//[::99999999999.1.1.1]/a",
            "http://[::1.2.3]/", "http://[::1.2.3.4.5]/", "http://[::1%eth0]/",
            "http://[::1%]/", "http://[::1%e.t_h0]/", "http://[::1%e-0]/",
            "http://[12345::]/", "http://[g::]/", "http://[:1]/", "http://[1:]/",
            "http://[::1]:x/", "http://[::1]:/", "http://1.2.3.4/", "http://1.2.3.4:5/",
            "http://1.2.3/", "http://1.2.3.4.5/", "http://256.1.1.1/", "http://1.2.3.256/",
            "http://99999999999.1.1.1/", "http://01.2.3.4/", "http://1.2.3.4./",
            "http://a-.b/", "http://a.-b/", "http://-a/", "http://a-b.c/", "http://a.1b/",
            "http://a.b1/", "http://1.2.3a/", "http://a./", "http://a../", "http://.a/",
            "http://a b/", "http://a%20b/", "http://a%2/", "http://\u00e9/",
            "http://u\u00e9@h/", "http://h:8\u00e9/", "a/b/c", "a/./b/../c", "/a/b/../../..",
            "../a", "./a:b", "a:b/../c", "a%zz", "%", "%4", "%41", "a%E2%82b",
            "/%ED%A0%80", "/%C3%28", "/%F0%9F%98%80", "/%C0%80", "/%F8%88%80%80%80",
            "/%E2%82%AC%E2%82", "/%e2%82%ac", "/a%2Fb", "/%25", "/\u00e9", "/\ud83d\ude00",
            "/\ud800", "/\udc00x", "/a\u00a0b", "/a\u2000b", "/a\u0085b", "/a\u009fb",
            "/a\u00adb", "/a\ufffdb", "/a\uffffb", "/a\u0000b", "/a\u007fb", "/a\u0080b",
            "/a\u0081b", "/a[b", "/a]b", "?a[b]", "#a[b]", "a:[b]", "a:b[", "/a{b",
            "/a|b", "/a\\b", "/a^b", "/a`b", "/a\"b", "/a<b", "/a>b", "/a b",
            "http://h/a/./b/../../c/.", "http://h/a/b/..", "http://h/../a", "a/../../b",
            "a/..", "a/../..", ".", "..", "./", "../", "/.", "/..", "//h/.", "//h/..",
            "a//b", "a///b//", "/a//b/./c/", "x:a//b", "file:///work/dir/../x",
            "a:b:c", "./a:b/c", "a/b:c", "s://h/p?q#f", "S://H/P", "HTTP://H.COM:80/A",
            "http://h/%7e", "http://h/\u00e9?\u00e9#\u00e9", "s:\u00e9", "s:/\u00e9",
            "http://\u00e9.com/", "http://h/\u0301e\u0301", "http://h/e\u0301",
            "http://h/\ufb01", "http://h/\u212b", "http://[::1]/\u00e9",
            "jar:file:/a.jar!/b", "jrt:/java.base/x", "a:b#", "a:b?", "a:/b?#",
            "//u:p@h:1/", "//u:p@[::1]:1/", "//u@1.2.3.4:5/", "//h:+5/", "//h:-5/",
            "//h:5x/", "//h:٣/", "//h:5:6/", "//h::/", "//u@h@h/", "//[::1]@h/",
            "//h%41/", "//%41/", "//a.b.c.d.e/", "//a..b/", "//1a/", "//a1/", "//1/",
            "//1.a/", "//a.1/", "//1.2.3.4.a/", "//a.b-/", "//xn--a.b/", "//_/",
            "//~/", "//!$&'()*+,;=/", "//a:b:c/", "//h?q", "//h#f", "//h?q#f"));
        LinkedHashSet<String> unique = new LinkedHashSet<>(texts);
        int index = 0;
        for (String text : unique) {
            uri(vectors, "hand/" + index++, text);
        }
        String[] rfc3986 = {
            "ftp://ftp.is.co.za/rfc/rfc1808.txt", "http://www.ietf.org/rfc/rfc2396.txt",
            "ldap://[2001:db8::7]/c=GB?objectClass?one", "mailto:John.Doe@example.com",
            "news:comp.infosystems.www.servers.unix", "tel:+1-816-555-1212",
            "telnet://192.0.2.16:80/", "urn:oasis:names:specification:docbook:dtd:xml:4.1.2",
            "foo://example.com:8042/over/there?name=ferret#nose",
            "urn:example:animal:ferret:nose", "http://www.w3.org/Addressing/",
            "ftp://foo.example.com/rfc/", "http://www.ics.uci.edu/pub/ietf/uri/historical.html#WARNING",
            "file:///C:/x", "http://[FEDC:BA98:7654:3210:FEDC:BA98:7654:3210]:80/index.html",
            "http://[1080:0:0:0:8:800:200C:417A]/index.html", "http://[3ffe:2a00:100:7031::1]",
            "http://[1080::8:800:200C:417A]/foo", "http://[::192.9.5.5]/ipng",
            "http://[::FFFF:129.144.52.38]:80/index.html", "http://[2010:836B:4179::836B:4179]"
        };
        for (int at = 0; at < rfc3986.length; at++) {
            uri(vectors, "rfc/" + at, rfc3986[at]);
        }
    }

    // ---- resolve ----

    static void resolve(Vectors vectors, String caseId, String base, String child) {
        vectors.run("resolve/" + caseId, hex16(base) + "," + hex16(child), () -> {
            URI resolved = new URI(base).resolve(new URI(child));
            return join(resolved.toString(), resolved.getRawAuthority(), resolved.getRawPath(),
                resolved.getHost(), resolved.getPort(), resolved.getRawUserInfo(),
                safe(resolved::toASCIIString));
        });
    }

    static void resolveHandPicked(Vectors vectors) {
        String[] bases = {
            "file:///work/dir/hyph.xml", "file:/opt/sling/", "file:///opt/sling/",
            "http://u@[::1]:8080/a/b", "http://a/b/c/d;p?q", "http://a/b/c/d;p?q#f", "x:/a",
            "a/b", "a", "", "/", "/a", "//h", "//h/", "//h:/a", "http://h:/a", "http://h:",
            "http://a_b/c/d", "http://h:99999999999/a/b", "x:opaque", "#f", "?q", "a/b/",
            "http://u@h:80/a/b/c?q#f", "http://[::1%eth0]:5/a/b", "s:a/b", "s:/a/b/../c",
            "../a/b", "./a:b/c", "a:b/c/d", "http://h", "http://h?q", "http://h#f",
            "//[::1]", "file:///", "file:/", "http://h/a/b/", "http://h/a//b/c"
        };
        String[] children = {
            "", "a.dtd", "./a.dtd", "../a.dtd", "../../../a.dtd", "x/./y/../a.dtd",
            "/abs/a.dtd", "x/..", "http://host/a.dtd", "file:a.dtd", "a?q#f",
            "x/../\u00e9//./y", "\u00e9.dtd", "g:h", "g", "./g", "g/", "/g", "//g", "?y",
            "g?y", "#s", "g#s", "g?y#s", ";x", "g;x", "g;x?y#s", ".", "./", "..", "../",
            "../g", "../..", "../../", "../../g", "../../../g", "../../../../g", "/./g",
            "/../g", "g.", ".g", "g..", "..g", "./../g", "./g/.", "g/./h", "g/../h",
            "g;x=1/./y", "g;x=1/../y", "g?y/./x", "g?y/../x", "g#s/./x", "g#s/../x",
            "http:g", "a:b", "./a:b", "a/b:c", "a:b/../c", "#", "#f", "?", "?q", "//",
            "//h", "//h:/x", "//u@[::1]:/x", "//h:5/x", "//a_b/x", "//h/../x", "//h",
            "a//b", "a///b//", "..//a", "a/..//b", ".//a", "x:", "%41", "a%2fb/../c",
            "\u00e9/../b", "a b", "a/./", "a/.", "a/..", "a/../", "/.", "/..", "/a/..",
            "//[::1]/x", "//[::1%eth0]:7/x", "#f?g", "?q#f", "../a:b", "x/../a:b",
            "x/../../a:b", "/x/../a:b"
        };
        int index = 0;
        for (String base : bases) {
            for (String child : children) {
                resolve(vectors, "grid/" + index++, base, child);
            }
        }
        String[][] rfc2396 = {
            {"http://a/b/c/d;p?q", "g:h"}, {"http://a/b/c/d;p?q", "g"},
            {"http://a/b/c/d;p?q", "../../../../g"}, {"http://a/b/c/d;p?q", "g?y/../x"}
        };
        for (String[] pair : rfc2396) {
            resolve(vectors, "rfc/" + index++, pair[0], pair[1]);
        }
    }

    // ---- URL ----

    static String urlFields(URL url) {
        return join(url.getProtocol(), url.getAuthority(), url.getUserInfo(), url.getHost(),
            url.getPort(), url.getDefaultPort(), url.getPath(), url.getQuery(), url.getRef(),
            url.getFile(), url.toExternalForm());
    }

    @SuppressWarnings("deprecation")
    static void url(Vectors vectors, String caseId, String spec) {
        vectors.run("url/" + caseId, Vectors.escape(spec), () -> {
            try {
                return urlFields(new URL(spec));
            } catch (Throwable thrown) {
                return "!" + chain(thrown);
            }
        });
    }

    static final String[] URL_CONTEXTS = {
        "http://a%sb/", "http://a%sb@h/", "http://u@a%sb@h/", "http://h:1%s/", "http://[::1%s]/",
        "file:/a%sb", "file:/a%sb?q#r", "a%sb:x", "%s:x", "%sfile:/x", "file:/x%s",
        "jar:file:/a%sb!/x", "mailto:a%sb", "jrt:/a%sb", "url:%sfile:/x", "http://a.%s/"
    };

    static void urlSweep(Vectors vectors, int from, int to, int step) {
        for (int unit = from; unit <= to; unit += step) {
            String character = String.valueOf((char) unit);
            for (int context = 0; context < URL_CONTEXTS.length; context++) {
                String text = String.format(URL_CONTEXTS[context], character);
                url(vectors, "sweep/" + String.format("%04x", unit) + "/" + context, text);
            }
        }
    }

    // Supplementary code points (as surrogate pairs) and lone surrogates in
    // host, user-info, path, query, fragment and IPv6 scope.
    static final String[] URI_SUPPLEMENTARY_CONTEXTS = {
        "//a%sb/", "//a%sb@h/", "/a%sb", "?a%sb", "#a%sb", "//[::1%%a%sb]/", "s://h:1/%s?%s#%s"
    };
    static final String[] URL_SUPPLEMENTARY_CONTEXTS = {
        "http://a%sb/", "http://a%sb@h/", "file:/a%sb", "file:/x?a%sb", "file:/x#a%sb",
        "http://[::1%%a%sb]/", "http://u@a%sb@h/"
    };

    static void supplementarySweep(Vectors vectors, boolean isUri, int from, int to, int step) {
        String[] contexts = isUri ? URI_SUPPLEMENTARY_CONTEXTS : URL_SUPPLEMENTARY_CONTEXTS;
        for (int codePoint = from; codePoint <= to; codePoint += step) {
            String character = new String(Character.toChars(codePoint));
            for (int context = 0; context < contexts.length; context++) {
                String text = String.format(contexts[context], character, character, character);
                String id = "supp/" + Integer.toHexString(codePoint) + "/" + context;
                if (isUri) {
                    uri(vectors, id, text);
                } else {
                    url(vectors, id, text);
                }
            }
        }
    }

    static void loneSurrogates(Vectors vectors, boolean isUri) {
        List<String> pieces = new ArrayList<>();
        for (int unit = 0xD800; unit <= 0xDFFF; unit++) {
            pieces.add(String.valueOf((char) unit));
        }
        int[] highs = {0xD800, 0xD83D, 0xDB7F, 0xDB80, 0xDBFF};
        int[] lows = {0xDC00, 0xDE00, 0xDFFF};
        for (int high : highs) {
            for (int low : lows) {
                pieces.add("" + (char) low + (char) high);
                pieces.add("" + (char) high + (char) high);
                pieces.add("" + (char) low + (char) low);
                pieces.add("" + (char) high + "a" + (char) low);
                pieces.add("" + (char) high + (char) low + (char) low);
                pieces.add("" + (char) high + (char) high + (char) low);
            }
        }
        String[] contexts = isUri ? URI_SUPPLEMENTARY_CONTEXTS : URL_SUPPLEMENTARY_CONTEXTS;
        for (int piece = 0; piece < pieces.size(); piece++) {
            for (int context = 0; context < contexts.length; context++) {
                String text = String.format(contexts[context], pieces.get(piece), pieces.get(piece), pieces.get(piece));
                String id = "lone/" + piece + "/" + context;
                if (isUri) {
                    uri(vectors, id, text);
                } else {
                    url(vectors, id, text);
                }
            }
        }
    }

    static void urlHandPicked(Vectors vectors) {
        List<String> specs = new ArrayList<>(List.of(
            "", " ", "a", ":", "a:", "file:", "file:/", "file:x", "file:/x", "file://x",
            "file:///x", "file:////x", "file://///x", "file://h/x", "file://h", "file://h?q",
            "file://localhost?q", "file:#x", "file:?q#r", "file:/a?x/y", "file:/a#r?x",
            "file://u@h@k/opt/x", "file://:5/x", "file://u@h/x", "file://u:p@h:5/x",
            "file://[::1]/x", "file://[::1]:5/x", "file://[::1]x/x", "file://[::1/x",
            "file://[/x", "file://[]/x", "file://[a]/x", "file://[::1%]/x",
            "file://[::1%e]/x", "file://[::1.2.3.4]/x", "file://[::1.2.3]/x",
            "file://[::1.2.3.4.5]/x", "file://[12345::]/x", "file://[1::2::3]/x",
            "file://[1:2:3:4:5:6:7:8]/x", "file://[1:2:3:4:5:6:7:8:9]/x",
            "file://[::]/x", "file://[::1]:/x", "file://[::1]:x/x", "file://h:/x",
            "file://h:x/x", "file://h:+5/x", "file://h:-5/x", "file://h:-1/x",
            "file://h:-2/x", "file://h:2147483647/x", "file://h:2147483648/x",
            "file://h:\u0663/x", "file://h:5 /x", "file://h: 5/x", "file://h:5:6/x",
            "file://h:/", "http://a:x/", "http://h", "http://h/", "http://h?q",
            "http://h#r", "http://h/p?q#r", "http://h:80/p", "https://h/p", "ftp://h/p",
            "HTTP://H/P", "Http://h", "url:http://h/", "URL:http://h/", "url:", "url:x",
            "url:url:http://h/", " url:http://h/", "url: http://h/", "  http://h/  ",
            "\u0000http://h/\u0000", "\u0020\u0009file:/x\n", "#r", "#", "a#b:c",
            "/a:b", "a/b:c", "1a:b", "a1:b", "a+b-c.d:x", "a_b:x", "\u00e9:x",
            "a\u00e9:x", "a\u0663:x", "\u0663a:x", "\u01c5:x", "jar:x", "jar:!/x",
            "jar:file:/a.jar!/b", "jar:file:/a.jar!/", "jar:file:/a.jar!/b!/c",
            "jar:file:/a!/b.jar!/c", "jar:jar:file:/a.jar!/b!/c", "jar:x:/a!/b",
            "jar:http://h/a.jar!/b", "jar:file:/a.jar!/b#r", "jar:file:/a.jar!/b?q",
            "jar:file:/a.jar!/b%20c", "jar:!/", "jar:/!/x", "jar:file:/a.jar!x",
            "jar:file:/a.jar!", "jar:#r", "jar:", "jar: ", "url:jar:x", "url:jar:#r",
            "url:jar:/x", "url:jar:/a!/b", "url:jar:a!/b", "url:jar:file:/a!/b",
            "url:jar:", "JAR:file:/a.jar!/b", "mailto:", "mailto: ", "mailto:\u00a0",
            "mailto:\u2003", "mailto:a@b", "mailto:#r", "mailto: #r", "mailto:a#r",
            "mailto:a?b", "MAILTO:a", "jrt:/java.base/java/lang/Object.class", "jrt:/",
            "jrt:", "jrt:x", "jrt://h/x", "jrt:/java.base", "jrt:/java.base/",
            "jmod:/x!/y", "jmod:x", "jmod:", "foo:bar", "foo:", "x-y:z",
            "file:/a%20b", "file:/a b", "file:/\u00e9", "file:/\ud800",
            "http://h:99999999999/", "http://[::1]", "http://[::1]:8080",
            "http://u@[::1]:8080/a", "http://h/a/../b", "http://h/./a", "file:./a",
            "file:../a", "file:a/../b", "file://h/../a", "http:a", "http:/a",
            "http:///a", "http:////a", "http://@/a", "http://@h/a", "http://u@/a",
            "file://u@/a", "file://@/a", "http://h:/a", "http://:80/a", "file://h@[::1]/x",
            "file://h@[::1]:5/x", "file://u@h:5@k/x", "file://a@b@c:x/y",
            "file://[::1]@h/x", "file:////h/x", "file://h//x", "file:/a?b?c",
            "file:/a#b#c", "file:/a?b#c?d", "http://h?a/b", "http://h#a/b",
            "file:/a\\b", "file:/a|b", "file:%41", "file:/%zz", "jrt:/java.base/%zz"));
        LinkedHashSet<String> unique = new LinkedHashSet<>(specs);
        int index = 0;
        for (String spec : unique) {
            url(vectors, "hand/" + index++, spec);
        }
        String[] protocols = {"file", "http", "jar", "jrt", "jmod", "mailto", "ftp", "https", "x"};
        String[] rests = {"", "/", "//", "///", "////", "//h", "//h/", "//h:1/a?b#c", "a", "?", "#", "//[::1]/", "//u@h/p"};
        for (String protocol : protocols) {
            for (String rest : rests) {
                url(vectors, "grid/" + index++, protocol + ":" + rest);
            }
        }
    }

    // ---- open ----

    @SuppressWarnings("deprecation")
    static void open(Vectors vectors, String caseId, String spec) {
        vectors.run("open/" + caseId, Vectors.escape(spec), () -> {
            try {
                URLConnection connection = new URL(spec).openConnection();
                try (InputStream in = connection.getInputStream()) {
                    byte[] bytes = in.readNBytes(64);
                    return "bytes " + Vectors.hex(bytes);
                }
            } catch (Throwable thrown) {
                return "!" + chain(thrown);
            }
        });
    }

    static final String[] ESCAPE_CHARACTERS = {
        "0", "1", "4", "7", "8", "9", "A", "B", "C", "E", "F", "a", "c", "f", "+", "-",
        "g", "z", "G", " ", "%", "/", "\u00e9", "\u0663", "\uff11", ""
    };

    static void openHandPicked(Vectors vectors) {
        List<String> specs = new ArrayList<>(List.of(
            "mailto:a@b", "mailto: ", "mailto:", "jmod:/x!/y", "jmod:x", "jar:x", "jar:!/x",
            "file:///nonexistent/%zz", "file:///nonexistent/%C3", "file:///nonexistent/%+41",
            "file:///nonexistent/a%00b", "file:/nonexistent/rel?ease", "file:",
            "file://localhost?q", "file:#x", "file://LOCALHOST/nonexistent",
            "file://~/nonexistent", "file:/nonexistent//a//", "file:/nonexistent/./a/../b",
            "file:nonexistent", "file:/nonexistent/%", "file:/nonexistent/%4",
            "file:/nonexistent/%-1", "file:/nonexistent/%C3%A9", "file:/nonexistent/%e2%82%ac",
            "file:/nonexistent/%ED%A0%80", "file:/nonexistent/%F4%90%80%80",
            "file:/nonexistent/%C0%80", "file:/nonexistent/%FF", "file:/nonexistent/%80",
            "file:/nonexistent/%F0%9F%98%80", "file:/nonexistent/%E2%82", "file:/nonexistent/a%",
            "file:/nonexistent/%%41", "file:/nonexistent/%41%", "file:/nonexistent/\u00e9%41",
            "file:/nonexistent/\ud800", "file:/nonexistent/a\u0000", "jrt:/", "jrt:/java.base",
            "jrt:/java.base/", "jrt:x", "jrt:/java.base/nothing", "jrt:/nothing/x",
            "jrt:/java.base/%zz", "jrt:/java.base/%C3", "jrt:/java.base//java/lang/Object.class",
            "jrt:/java.base/java/lang/../lang/Object.class", "jrt:/java.base/java%2Flang%2FObject.class",
            "jrt:/java.base/META-INF/services/java.nio.file.spi.FileSystemProvider",
            "jrt:/java.base/java/lang/Object.class?q", "jrt://h/java.base/java/lang/Object.class",
            "jar:file:/nonexistent/a.jar!/b", "jar:file:/nonexistent/a.jar!/",
            "jar:file:/opt/java/openjdk/lib/jrt-fs.jar!/", "jar:file:/opt/java/openjdk/release!/x",
            "jar:file:/opt/java/openjdk/lib!/x", "jar:file:/opt/java/openjdk/release/x!/y",
            "jar:file:/nonexistent/%zz!/x", "jar:file:/nonexistent/a.jar!/%zz",
            "jar:file:/nonexistent/a.jar?q!/x", "jar:file:/nonexistent/a%20b.jar!/x",
            "jar:file:/opt/java/openjdk/lib/jrt-fs.jar!/%zz",
            "jar:file:/opt/java/openjdk/lib/jrt-fs.jar!/%C3",
            "url:jar:#r", "file:/opt/java/openjdk/release", "file:/opt/java/openjdk/lib/",
            "file:/opt/java/openjdk/legal", "file:/opt/java/openjdk/release/x",
            "file:/opt/java/openjdk/rel%65ase"));
        int index = 0;
        for (String spec : new LinkedHashSet<>(specs)) {
            open(vectors, "hand/" + index++, spec);
        }
        for (String first : ESCAPE_CHARACTERS) {
            for (String second : ESCAPE_CHARACTERS) {
                String escape = "%" + first + second;
                open(vectors, "pair/" + index++, "file:/nonexistent/" + escape + "x");
                open(vectors, "pair/" + index++, "jrt:/java.base/" + escape + "x");
            }
        }
    }

    static String randomEscapes(SplittableRandom random) {
        StringBuilder out = new StringBuilder();
        int count = random.nextInt(1, 8);
        for (int index = 0; index < count; index++) {
            switch (random.nextInt(8)) {
                case 0 -> out.append((char) random.nextInt('a', 'z' + 1));
                case 1 -> out.append(String.format("%%%02X", random.nextInt(0x80)));
                case 2 -> out.append(String.format("%%%02x", random.nextInt(0x80, 0x100)));
                case 3 -> {
                    int point = random.nextInt(4) == 0 ? random.nextInt(0x10000, 0x110000) : random.nextInt(0x80, 0x10000);
                    byte[] bytes = new String(Character.toChars(point)).getBytes(StandardCharsets.UTF_8);
                    int keep = random.nextInt(3) == 0 ? random.nextInt(1, bytes.length + 1) : bytes.length;
                    for (int at = 0; at < keep; at++) {
                        out.append(String.format("%%%02X", bytes[at] & 0xff));
                    }
                }
                case 4 -> out.append("%").append(ESCAPE_CHARACTERS[random.nextInt(ESCAPE_CHARACTERS.length)])
                    .append(ESCAPE_CHARACTERS[random.nextInt(ESCAPE_CHARACTERS.length)]);
                case 5 -> out.append(String.format("%%%02X", random.nextInt(0xC0, 0x100)))
                    .append(String.format("%%%02X", random.nextInt(0x00, 0x100)));
                case 6 -> out.append("/");
                default -> out.append(randomChar(random));
            }
        }
        return out.toString();
    }

    // ---- File and parseInt ----

    static void fileHandPicked(Vectors vectors) {
        List<String> paths = new ArrayList<>(List.of(
            "", "/", "//", "///", "a", "a/", "a//", "/a", "//a", "/a/", "/a//b//", "a/b/c/",
            "./a", "../a", "a/./b/../c", "/./", "/../", "a\u0000b", "\u0000", "/\u0000",
            "\ud800", "a\udc00b", "\u00e9", "a\\b", " ", "/ /", "a /", "////a////b////"));
        int index = 0;
        for (String path : paths) {
            vectors.run("file/" + index++, Vectors.escape(path), () -> {
                File file = new File(path);
                return join(file.getPath(), file.exists());
            });
        }
    }

    static void parseIntHandPicked(Vectors vectors) {
        String[] alphabet = {"0", "1", "9", "+", "-", "x", "\u0663", "\uff19", " ", "\ud835\udfce"};
        List<String> texts = new ArrayList<>();
        texts.add("");
        for (String a : alphabet) {
            texts.add(a);
            for (String b : alphabet) {
                texts.add(a + b);
                for (String c : alphabet) {
                    texts.add(a + b + c);
                }
            }
        }
        texts.addAll(List.of("2147483647", "2147483648", "-2147483648", "-2147483649",
            "+2147483647", "+2147483648", "99999999999", "-99999999999", "00000000002147483647",
            "214748364x", "21474836470", "-0", "+0", "--1", "++1", "-", "+"));
        int index = 0;
        for (String text : new LinkedHashSet<>(texts)) {
            vectors.run("parse-int/" + index++, Vectors.escape(text),
                () -> Integer.parseInt(text, 0, text.length(), 10));
        }
    }

    // ---- Random generators ----

    static final String[] SCHEMES = {
        "http", "file", "s", "a+b-c.d", "jar", "x1", "HTTP", "1a", "_a", "", "\u00e9", "a b", "mailto"
    };

    static String randomChar(SplittableRandom random) {
        return switch (random.nextInt(12)) {
            case 0, 1, 2 -> String.valueOf((char) random.nextInt(0x21, 0x7f));
            case 3 -> String.valueOf("abcxyz019AZ".charAt(random.nextInt(11)));
            case 4 -> String.valueOf("-_.!~*'();/?:@&=+$,[]%#".charAt(random.nextInt(23)));
            case 5 -> "%" + "0123456789abcdefABCDEFgz+-%".charAt(random.nextInt(27))
                + "0123456789abcdefABCDEFgz+-%".charAt(random.nextInt(27));
            case 6 -> String.format("%%%02X", random.nextInt(0x100));
            case 7 -> String.valueOf((char) random.nextInt(0x80, 0x800));
            case 8 -> String.valueOf("\u00e9\u00a0\u2000\u3000\u0080\u0085\u009f\u00ad\u4e2d\ufffd\uffff\u0000\u0001\u007f \t\u2028\u202f\u0663".charAt(random.nextInt(19)));
            case 9 -> random.nextBoolean() ? "\ud83d\ude00" : String.valueOf((char) random.nextInt(0xd800, 0xe000));
            case 10 -> String.valueOf((char) random.nextInt(0x10000));
            default -> String.valueOf((char) random.nextInt(0x20, 0x7f));
        };
    }

    static String randomText(SplittableRandom random, String alphabet, int maximum, int noise) {
        StringBuilder out = new StringBuilder();
        int length = random.nextInt(maximum + 1);
        for (int index = 0; index < length; index++) {
            if (random.nextInt(100) < noise) {
                out.append(randomChar(random));
            } else {
                out.append(alphabet.charAt(random.nextInt(alphabet.length())));
            }
        }
        return out.toString();
    }

    static String randomHost(SplittableRandom random) {
        switch (random.nextInt(7)) {
            case 0: {
                int labels = random.nextInt(1, 4);
                StringBuilder out = new StringBuilder();
                for (int index = 0; index < labels; index++) {
                    if (index > 0) {
                        out.append('.');
                    }
                    out.append(randomText(random, "ab1-z9", 4, 3));
                }
                if (random.nextInt(6) == 0) {
                    out.append('.');
                }
                return out.toString();
            }
            case 1: {
                int parts = random.nextInt(2, 6);
                StringBuilder out = new StringBuilder();
                for (int index = 0; index < parts; index++) {
                    if (index > 0) {
                        out.append('.');
                    }
                    out.append(switch (random.nextInt(6)) {
                        case 0 -> "256";
                        case 1 -> "99999999999";
                        case 2 -> "0" + random.nextInt(10);
                        case 3 -> "";
                        default -> Integer.toString(random.nextInt(256));
                    });
                }
                return out.toString();
            }
            case 2, 3: {
                StringBuilder out = new StringBuilder("[");
                int groups = random.nextInt(0, 10);
                int doubleAt = random.nextInt(3) == 0 ? -1 : random.nextInt(groups + 1);
                for (int index = 0; index < groups; index++) {
                    if (index == doubleAt) {
                        out.append("::");
                    } else if (index > 0) {
                        out.append(':');
                    }
                    out.append(randomText(random, "0123456789abcdefABCDEF", 5, 2));
                }
                if (doubleAt == groups) {
                    out.append("::");
                }
                if (random.nextInt(4) == 0) {
                    out.append(random.nextBoolean() ? ':' : "").append(randomHost(random).replace("[", "").replace("]", ""));
                }
                if (random.nextInt(4) == 0) {
                    out.append('%').append(randomText(random, "ab0._-", 3, 5));
                }
                if (random.nextInt(10) != 0) {
                    out.append(']');
                }
                return out.toString();
            }
            case 4:
                return randomText(random, "ab1.-_~%2", 6, 10);
            case 5:
                return "";
            default:
                return randomText(random, "abc", 3, 30);
        }
    }

    static String randomAuthority(SplittableRandom random) {
        StringBuilder out = new StringBuilder();
        if (random.nextInt(4) == 0) {
            out.append(randomText(random, "ab:;%20&=+$,", 4, 10)).append('@');
            if (random.nextInt(8) == 0) {
                out.append(randomText(random, "ab", 2, 10)).append('@');
            }
        }
        out.append(randomHost(random));
        if (random.nextInt(3) == 0) {
            out.append(':');
            out.append(switch (random.nextInt(6)) {
                case 0 -> "";
                case 1 -> "2147483648";
                case 2 -> "99999999999";
                case 3 -> randomText(random, "0123456789+-x", 4, 5);
                default -> Integer.toString(random.nextInt(70000));
            });
        }
        return out.toString();
    }

    static String randomPath(SplittableRandom random, boolean absolute) {
        StringBuilder out = new StringBuilder(absolute ? "/" : "");
        int segments = random.nextInt(0, 6);
        for (int index = 0; index < segments; index++) {
            if (index > 0) {
                out.append('/');
            }
            out.append(switch (random.nextInt(8)) {
                case 0 -> ".";
                case 1 -> "..";
                case 2 -> "";
                case 3 -> randomText(random, "a:b", 3, 10);
                default -> randomText(random, "abc;=%41", 4, 8);
            });
        }
        return out.toString();
    }

    static String mutate(SplittableRandom random, String text) {
        StringBuilder out = new StringBuilder(text);
        int mutations = random.nextInt(3) == 0 ? random.nextInt(1, 3) : 0;
        for (int index = 0; index < mutations; index++) {
            int at = out.length() == 0 ? 0 : random.nextInt(out.length() + 1);
            switch (random.nextInt(3)) {
                case 0 -> out.insert(at, randomChar(random));
                case 1 -> {
                    if (at < out.length()) {
                        out.deleteCharAt(at);
                    }
                }
                default -> {
                    if (at < out.length()) {
                        out.setCharAt(at, randomChar(random).charAt(0));
                    }
                }
            }
        }
        return out.toString();
    }

    static String randomUri(SplittableRandom random) {
        StringBuilder out = new StringBuilder();
        boolean scheme = random.nextInt(10) < 6;
        if (scheme) {
            out.append(SCHEMES[random.nextInt(SCHEMES.length)]).append(':');
        }
        if (scheme && random.nextInt(4) == 0) {
            out.append(randomText(random, "ab:@/?%41.", 8, 15));
        } else {
            boolean authority = random.nextInt(10) < 6;
            if (authority) {
                out.append("//").append(randomAuthority(random));
            }
            out.append(randomPath(random, authority || random.nextBoolean()));
        }
        if (random.nextInt(4) == 0) {
            out.append('?').append(randomText(random, "a=b&/?[]%41", 5, 10));
        }
        if (random.nextInt(4) == 0) {
            out.append('#').append(randomText(random, "a/?[]#%41", 5, 10));
        }
        return mutate(random, out.toString());
    }

    static String randomBase(SplittableRandom random) {
        StringBuilder out = new StringBuilder();
        out.append(SCHEMES[random.nextInt(3)]).append(':');
        if (random.nextInt(4) != 0) {
            out.append("//").append(random.nextInt(3) == 0 ? randomAuthority(random) : "h");
        }
        out.append(randomPath(random, true));
        if (random.nextInt(5) == 0) {
            out.append("?q");
        }
        if (random.nextInt(5) == 0) {
            out.append("#f");
        }
        return random.nextInt(8) == 0 ? mutate(random, out.toString()) : out.toString();
    }

    static String randomRelative(SplittableRandom random) {
        StringBuilder out = new StringBuilder();
        switch (random.nextInt(6)) {
            case 0 -> out.append("//").append(randomAuthority(random)).append(randomPath(random, true));
            case 1 -> out.append(randomPath(random, true));
            default -> out.append(randomPath(random, false));
        }
        if (random.nextInt(5) == 0) {
            out.append('?').append(randomText(random, "ab", 2, 5));
        }
        if (random.nextInt(4) == 0) {
            out.append('#').append(randomText(random, "fg", 2, 5));
        }
        return random.nextInt(8) == 0 ? mutate(random, out.toString()) : out.toString();
    }

    static final String[] PROTOCOLS = {
        "file", "http", "https", "ftp", "jar", "jrt", "jmod", "mailto", "FILE", "Jar", "x", "1a",
        "\u00e9", "a\u0663", "url:file", "url:jar", "", " file", "file "
    };

    static String randomUrl(SplittableRandom random) {
        StringBuilder out = new StringBuilder();
        String protocol = PROTOCOLS[random.nextInt(PROTOCOLS.length)];
        out.append(protocol).append(random.nextInt(12) == 0 ? "" : ":");
        if (protocol.toLowerCase().endsWith("jar") && random.nextInt(4) != 0) {
            out.append(random.nextInt(5) == 0 ? randomUri(random) : "file:" + randomPath(random, true));
            if (random.nextInt(5) != 0) {
                out.append("!/").append(randomPath(random, false));
            }
            if (random.nextInt(6) == 0) {
                out.append("!/x");
            }
        } else {
            switch (random.nextInt(5)) {
                case 0, 1 -> out.append("//").append(randomAuthority(random)).append(randomPath(random, true));
                case 2 -> out.append(randomPath(random, true));
                case 3 -> out.append(randomText(random, "a@b. ", 4, 10));
                default -> out.append(randomPath(random, false));
            }
            if (random.nextInt(4) == 0) {
                out.append('?').append(randomText(random, "a/?#", 3, 10));
            }
        }
        if (random.nextInt(4) == 0) {
            out.append('#').append(randomText(random, "a/?#!", 3, 10));
        }
        String text = mutate(random, out.toString());
        if (random.nextInt(10) == 0) {
            text = " \t" + text + (random.nextBoolean() ? "\u0000" : " ");
        }
        return text;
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
