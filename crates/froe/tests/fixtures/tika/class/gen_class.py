"""Writes the ClassParser corpus. Usage:
  python3 gen_class.py sources <src-dir>        # Java sources to compile
  python3 gen_class.py corpus <classes-dir> <jar>... <out-dir>
The sources are compiled in the image (javac 21) at several --release
levels into <classes-dir>/<release>/ (see README.md); `corpus` takes
those classes, classes sampled from the given jars, and seeded
mutations of both. Deterministic (random.Random(20261209))."""
import os
import random
import sys
import zipfile

rng = random.Random(20261209)

SOURCES = {
    "Plain.java": """package p.q;
import java.io.*;
public class Plain extends java.util.AbstractList<String> implements Serializable, Cloneable {
  public static final int I = -7; static final long L = 1L << 40; public static final float F = 1.1f;
  static final double D = 1e-300; static final String S = "caf\\u00e9 \\u0000 \\ud83d\\ude00";
  static final char C = 'x'; static final boolean B = true; static final byte Y = -1; static final short H = 300;
  static final float NAN = Float.NaN; static final double NINF = Double.NEGATIVE_INFINITY; static final float TINY = Float.MIN_VALUE;
  private transient volatile int t; protected int[][] grid; Object o; String[] names;
  public Plain() {} Plain(int a, long[] b, String c, java.util.List<?> d) throws IOException, IllegalStateException {}
  public String get(int i) { return null; } public int size() { return 0; }
  public static synchronized native void n(boolean z, char c, byte b, short s, float f, double d);
  @Deprecated protected final strictfp void old() {}
  static { System.out.println(); }
  class Inner { int x; } static class Nested { private Nested() {} }
  Runnable r = () -> {}; String concat(String a, int b) { return a + b; }
}""",
    "Iface.java": """package p;
public interface Iface<T> extends Comparable<T>, java.util.function.Supplier<T> {
  int K = 3; String NAME = "n";
  void a(); default int b() { return 1; } static void c() {}
}""",
    "Kind.java": """package p;
public enum Kind { A, B { void f() {} }, C; void f() {} public static final Kind DEF = A; }""",
    "Ann.java": """package p;
import java.lang.annotation.*;
@Retention(RetentionPolicy.RUNTIME) @Target({ElementType.TYPE, ElementType.METHOD, ElementType.TYPE_USE})
public @interface Ann { String value() default "v"; int[] nums() default {1, 2}; Class<?> k() default Object.class;
  ElementType e() default ElementType.TYPE; Deprecated d() default @Deprecated; }""",
    "Used.java": """package p;
@Ann(value = "x", nums = {}, k = int[].class) public abstract class Used<@Ann T extends Number> extends Thread {
  java.util.@Ann List<@Ann String> list; @Ann public abstract <X> X m(@Ann X x) throws @Ann Exception;
  protected Object clone() throws CloneNotSupportedException { return super.clone(); }
}""",
    "Rec.java": """package p;
public record Rec(int a, String b) { public static final int Z = 0; }""",
    "EmptyRec.java": """package p;
public record EmptyRec() {}""",
    "Sealed.java": """package p;
public sealed interface Sealed permits Sealed.One, Sealed.Two { final class One implements Sealed {} non-sealed class Two implements Sealed {} }""",
    "Default.java": """public class Default extends java.lang.Exception { java.lang.String s; Default d; null_ n; }
class null_ { }""",
    "Generic.java": """package a.b.c.d;
import java.util.*;
public final class Generic<K extends Comparable<? super K>, V> extends HashMap<K, List<V>> implements java.util.function.Function<K, V> {
  public V apply(K k) { return null; } <E extends Exception> void thr() throws E {}
  java.lang.String s; java.lang.reflect.Method m; a.b.c.d.Generic<?, ?> self; a.b.c.d.Other other; int[][][] cube;
}
class Other {} """,
    "Main.java": """package app;
public class Main { public static void main(String... args) throws Throwable { Object o = switch (args.length) { case 0 -> "a"; default -> 1; }; } }""",
    "Big.java": "package big;\npublic class Big {\n" + "".join(
        "  public static final int F%d = %d; void m%d(int a%d) {}\n" % (i, i * 7919, i, i) for i in range(300)) + "}\n",
    "module-info.java": "module my.mod { requires java.base; exports p; }",
}


def sources(out):
    for name, text in SOURCES.items():
        path = os.path.join(out, "mod" if name == "module-info.java" else "", name)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "w", encoding="utf-8") as f:
            f.write(text)


def corpus(classes_dir, jars, out):
    os.makedirs(out, exist_ok=True)
    count = [0]

    def emit(data, kind):
        name = "%04d-%s" % (count[0], kind)
        with open(os.path.join(out, name + ".bin"), "wb") as f:
            f.write(data)
        with open(os.path.join(out, name + ".type"), "w") as f:
            f.write("application/java-vm")
        count[0] += 1

    real = []
    for root, _, files in sorted(os.walk(classes_dir)):
        for name in sorted(files):
            if name.endswith(".class"):
                with open(os.path.join(root, name), "rb") as f:
                    real.append(f.read())
    for jar in jars:
        with zipfile.ZipFile(jar) as z:
            names = sorted(n for n in z.namelist() if n.endswith(".class"))
            for n in rng.sample(names, min(60, len(names))):
                real.append(z.read(n))
    for data in real:
        emit(data, "real")
    for i in range(250):
        data = bytearray(rng.choice(real))
        for _ in range(rng.choice([1, 1, 2, 3, 8])):
            pos = rng.randrange(len(data))
            data[pos] = rng.choice([0, 1, 0xFF, 0x7F, 0x80, rng.randrange(256), data[pos] ^ (1 << rng.randrange(8))])
        emit(bytes(data), "mut")
    for i in range(60):
        data = rng.choice(real)
        emit(data[: rng.randrange(1, len(data))], "cut")
    for v in [b"\xca\xfe\xba\xbe", b"\xca\xfe\xba\xbe\x00\x00\x00\x47", b"\xca\xfe\xba\xbe\x00\x00\x00\x34\x00\x00",
              b"\xca\xfe\xba\xbe\x00\x00\x00\x34\x00\x01\x00\x00", b"\xca\xfe\xba\xbe\x00\x00\x80\x00\x00\x02\x01\x00\x00"]:
        emit(v, "tiny")
    print(count[0])


if __name__ == "__main__":
    if sys.argv[1] == "sources":
        sources(sys.argv[2])
    else:
        corpus(sys.argv[2], sys.argv[3:-1], sys.argv[-1])
