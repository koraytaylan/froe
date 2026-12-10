// WP14 probe: what `Class.forName(name, false, loader)` does with a name
// before (and whether) it asks the loader, and which JDK resources a loader
// whose parent is the platform class loader finds
// (docs/clean-room/spec-jdk-classloading.md §2.1, §2.2, §4).
//
// Public API only (process.md §2.1.5). The recording loader below answers
// `java.lang.Object` and nothing else, and records what it was asked:
//
//   result `loader:<name>`  the loader was asked for <name> and refused it;
//   result `class:<name>`   a class was returned (its `getName()`);
//   exception columns       what `forName` threw.
//
//   java ClassNameProbe.java names                    hand-picked names
//   java ClassNameProbe.java fuzz SEED COUNT          seeded random names
//   java ClassNameProbe.java resources                every jrt:/ entry, and variants
//
// Written clean-room; no JDK or prior-port source consulted.

import java.io.BufferedWriter;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStreamWriter;
import java.io.UncheckedIOException;
import java.io.Writer;
import java.net.URI;
import java.net.URL;
import java.net.URLClassLoader;
import java.nio.charset.StandardCharsets;
import java.nio.file.DirectoryStream;
import java.nio.file.FileSystem;
import java.nio.file.FileSystems;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;
import java.util.SplittableRandom;
import java.util.TreeSet;
import java.util.stream.Stream;

public class ClassNameProbe {
    /** Answers `java.lang.Object`; refuses every other name, naming it. */
    static final class RecordingLoader extends ClassLoader {
        RecordingLoader() {
            super(null);
        }

        @Override
        public Class<?> loadClass(String name) throws ClassNotFoundException {
            return loadClass(name, false);
        }

        @Override
        protected Class<?> loadClass(String name, boolean resolve) throws ClassNotFoundException {
            if (name.equals("java.lang.Object")) {
                return Object.class;
            }
            throw new ClassNotFoundException("loader:" + name);
        }
    }

    static final RecordingLoader LOADER = new RecordingLoader();

    public static void main(String[] arguments) throws IOException {
        try (Vectors vectors = new Vectors("ClassNameProbe")) {
            if (arguments.length == 1 && arguments[0].equals("names")) {
                names(vectors);
            } else if (arguments.length == 3 && arguments[0].equals("fuzz")) {
                long seed = Long.parseLong(arguments[1]);
                int count = Integer.parseInt(arguments[2]);
                vectors.metadata("seed", Long.toString(seed));
                vectors.metadata("generator", "class-names/SplittableRandom");
                fuzz(vectors, new SplittableRandom(seed), count);
            } else if (arguments.length == 1 && arguments[0].equals("resources")) {
                resources(vectors);
            } else {
                throw new IllegalArgumentException("usage: names | fuzz SEED COUNT | resources");
            }
        }
    }

    static void forName(Vectors vectors, String caseId, String name) {
        vectors.run(caseId, Vectors.escape(name), () -> {
            try {
                return "class:" + Class.forName(name, false, LOADER).getName();
            } catch (ClassNotFoundException refused) {
                String message = refused.getMessage();
                if (message != null && message.startsWith("loader:")) {
                    return message;
                }
                throw refused;
            }
        });
    }

    static String repeat(String unit, int count) {
        return unit.repeat(Math.max(0, count));
    }

    static void names(Vectors vectors) {
        // Every unit of interest in four positions.
        List<Integer> units = new ArrayList<>();
        for (int unit = 0; unit < 0x100; unit++) {
            units.add(unit);
        }
        for (int unit : new int[] {0x17F, 0x2FF, 0x7FF, 0x800, 0x4E2D, 0xD7FF, 0xD800, 0xDBFF, 0xDC00,
                0xDFFF, 0xE000, 0xFEFF, 0xFFFD, 0xFFFE, 0xFFFF}) {
            units.add(unit);
        }
        for (int unit : units) {
            String u = String.valueOf((char) unit);
            String hex = String.format("%04x", unit);
            forName(vectors, "unit/a-u-b/" + hex, "a" + u + "b");
            forName(vectors, "unit/u/" + hex, u);
            forName(vectors, "unit/a-u/" + hex, "a" + u);
            forName(vectors, "unit/u-a/" + hex, u + "a");
        }
        // Dots, slashes and separators.
        String[] shapes = {
            "", ".", "..", "...", "a", "a.", "a..", ".a", "..a", "a.b", "a..b", "a.b.", "a.b..", ".a.b",
            "a/b", "/a", "a/", "a./b", "a;", ";a", "a;b", "a[", "a[b", "a]", "a$b", "a.b$c", "java.lang.Object",
            "java.lang.Object.", "java.lang..Object", "java/lang/Object", ".java.lang.Object", " a", "a ",
            "a.b.c.d.e.f.g", "a.1", "1", "a-b", "aé", "中.中",
            "\ud800", "\udc00", "𐀀", "a😀b", "a.\ud800", "\udc00.a",
        };
        for (int index = 0; index < shapes.length; index++) {
            forName(vectors, "shape/" + index, shapes[index]);
        }
        // Array descriptors: every letter after one and two brackets.
        for (char letter = 'A'; letter <= 'Z'; letter++) {
            forName(vectors, "array/letter/1/" + letter, "[" + letter);
            forName(vectors, "array/letter/2/" + letter, "[[" + letter);
            forName(vectors, "array/letter/1/" + letter + "-x", "[" + letter + "x");
            forName(vectors, "array/letter/1/" + Character.toLowerCase(letter), "[" + Character.toLowerCase(letter));
        }
        for (int dimensions : new int[] {1, 2, 254, 255, 256, 300}) {
            forName(vectors, "array/dimensions/" + dimensions + "/I", repeat("[", dimensions) + "I");
            forName(vectors, "array/dimensions/" + dimensions + "/object",
                repeat("[", dimensions) + "Ljava.lang.Object;");
            forName(vectors, "array/dimensions/" + dimensions + "/missing",
                repeat("[", dimensions) + "La.b;");
            forName(vectors, "array/dimensions/" + dimensions + "/bad", repeat("[", dimensions) + "L;");
        }
        String[] arrays = {
            "[", "[[", "[L", "[L;", "[La;", "[La", "[La.b;", "[La/b;", "[La..b;", "[L.a;", "[La.;", "[La;x",
            "[La;;", "[Ix", "[I;", "[I[", "[L[I;", "[La[b;", "[La;b;", "[La;[", "[Ljava.lang.Object;",
            "[Ljava.lang.Object", "[Ljava/lang/Object;", "[Ljava.lang.String;", "[[Ljava.lang.Object;",
            "[V", "[[V", "[L ;", "[La b;", "[Lé;", "[L中;", "[La.b.;", "[L.;", "[L..;", "[La$b;",
            "[La]b;", "[LV;", "[LI;", "[La;\u0000", "[I\u0000", "[\u0000I", "[L\u0000;", "[La\u0000;",
            "[L\u0000a;", "[La\u0000b;", "[La.\u0000;", "[L\ud800;", "[L\udc00;", "[L𐀀;",
        };
        for (int index = 0; index < arrays.length; index++) {
            forName(vectors, "array/shape/" + index, arrays[index]);
        }
        // The NUL quirk.
        String[] nuls = {
            "\u0000", "x\u0000", "\u0000a", "a\u0000b", "a.\u0000", "a\u0000.b", "a.\u0000.b", "\u0000.a",
            "a\u0000\u0000b", "a\u0000.", "a.b\u0000", "\u0000\u0000", "a/\u0000", "a\u0000/b", "a\u0000;",
            "a\u0000[", ".\u0000a", "..\u0000a", "a\u0000..b", "a.\u0000.", "\u0000.", "a.\u0000\u0000",
        };
        for (int index = 0; index < nuls.length; index++) {
            forName(vectors, "nul/" + index, nuls[index]);
        }
        // Lengths around 65,535 modified-UTF-8 bytes, and the cut of the
        // message at every position inside a sequence.
        String[][] widths = {
            {"1", "a"}, {"2", "é"}, {"2nul", "\u0000"}, {"3", "中"}, {"3s", "\ud800"},
        };
        for (String[] width : widths) {
            int bytes = width[0].charAt(0) - '0';
            String unit = width[1];
            for (int pad = 0; pad < 3; pad++) {
                for (int total : new int[] {65_533, 65_534, 65_535, 65_536, 65_537, 65_538, 70_000}) {
                    int count = (total - pad) / bytes;
                    int rest = total - pad - count * bytes;
                    String name = repeat("a", pad) + repeat(unit, count) + repeat("a", rest);
                    if (width[0].equals("2nul") || width[0].equals("3s")) {
                        name = "b" + name.substring(1);
                    }
                    forName(vectors, "length/" + width[0] + "/pad-" + pad + "/" + total, name);
                }
            }
        }
        forName(vectors, "length/pinned/21846-4e2d", repeat("中", 21_846));
        forName(vectors, "length/dots/65536", repeat("a.", 32_768));
        forName(vectors, "length/slash/65536", repeat("a", 65_535) + "/");
        forName(vectors, "length/invalid/65536", repeat("a", 65_535) + ";");
        forName(vectors, "length/array/65536", "[L" + repeat("a", 65_532) + ";");
        forName(vectors, "length/array-primitive/65536", repeat("[", 65_535) + "I");
        forName(vectors, "length/surrogate-pair/65538", repeat("😀", 10_923));
        forName(vectors, "length/mixed/65536", repeat("aé中", 10_922) + "aaaa");
    }

    static final String[] ALPHABET = {
        "a", "b", "Z", "$", "_", ".", ".", ".", "/", ";", "[", "[", "L", "I", "V", "J", "\u0000", "é",
        "中", "\ud800", "\udc00", " ", "1",
    };

    static void fuzz(Vectors vectors, SplittableRandom random, int count) {
        for (int index = 0; index < count; index++) {
            StringBuilder name = new StringBuilder();
            int shape = random.nextInt(8);
            if (shape == 0) {
                name.append(repeat("[", 1 + random.nextInt(3))).append('L');
            } else if (shape == 1) {
                name.append(repeat("[", 250 + random.nextInt(10)));
            }
            int length = random.nextInt(12);
            for (int unit = 0; unit < length; unit++) {
                name.append(ALPHABET[random.nextInt(ALPHABET.length)]);
            }
            if (shape == 0 && random.nextBoolean()) {
                name.append(';');
            }
            if (random.nextInt(200) == 0) {
                String unit = ALPHABET[random.nextInt(ALPHABET.length)];
                name.append(repeat(unit, 21_000 + random.nextInt(45_000)));
            }
            forName(vectors, "fuzz/" + index, name.toString());
        }
    }

    /**
     * Through a loader whose parent is the platform loader: every file of
     * every module of the run-time image (`jrt:/modules/<module>/<path>`),
     * each package directory with and without a trailing `/`, a leading `/`
     * on a sample, and a few odd names.
     */
    static void resources(Vectors vectors) throws IOException {
        ClassLoader loader = new URLClassLoader(new URL[0], ClassLoader.getPlatformClassLoader());
        FileSystem jrt = FileSystems.getFileSystem(URI.create("jrt:/"));
        List<String[]> files = new ArrayList<>();
        TreeSet<String> directories = new TreeSet<>();
        try (DirectoryStream<Path> modules = Files.newDirectoryStream(jrt.getPath("/modules"))) {
            List<Path> sorted = new ArrayList<>();
            modules.forEach(sorted::add);
            sorted.sort(null);
            for (Path module : sorted) {
                String moduleName = module.getFileName().toString();
                try (Stream<Path> walk = Files.walk(module)) {
                    walk.filter(Files::isRegularFile).sorted().forEach(file -> {
                        String path = module.relativize(file).toString();
                        files.add(new String[] {moduleName, path});
                        int slash = path.lastIndexOf('/');
                        if (slash > 0) {
                            directories.add(moduleName + "\t" + path.substring(0, slash));
                        }
                    });
                }
            }
        }
        for (String[] file : files) {
            resource(vectors, loader, "file/" + file[0] + "/" + file[1], file[1]);
        }
        for (String directory : directories) {
            String[] parts = directory.split("\t");
            resource(vectors, loader, "directory/" + parts[0] + "/" + parts[1], parts[1]);
            resource(vectors, loader, "directory-slash/" + parts[0] + "/" + parts[1], parts[1] + "/");
        }
        for (int index = 0; index < files.size(); index += 97) {
            String[] file = files.get(index);
            resource(vectors, loader, "leading-slash/" + file[0] + "/" + file[1], "/" + file[1]);
        }
        String[] odd = {
            "", "/", "//", ".", "..", "java", "java/", "java/lang/Object", "java/lang/Object.class/",
            "java//lang/Object.class", "java/lang/../lang/Object.class", "./java/lang/Object.class",
            "java.lang.Object.class", "java/lang/Missing.class", "META-INF", "META-INF/",
            "META-INF/MANIFEST.MF", "module-info.class", "java/lang/module-info.class",
            "sun/misc/Unsafe.class", "sun/misc/Missing.class", "sun/misc/x.txt", "sun/reflect/x.txt",
            "\u00e9.txt", "a\u0000b",
        };
        for (int index = 0; index < odd.length; index++) {
            resource(vectors, loader, "odd/" + index, odd[index]);
        }
    }

    static void resource(Vectors vectors, ClassLoader loader, String caseId, String name) {
        vectors.run(caseId, Vectors.escape(name), () -> {
            try (InputStream stream = loader.getResourceAsStream(name)) {
                if (stream == null) {
                    return "absent";
                }
                return "found:" + Vectors.hex(stream.readNBytes(4));
            }
        });
    }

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
