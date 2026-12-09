// The Thai judge: what the image's JDK word-break iterator and Lucene's
// ThaiWordFilter make of generated inputs. See README.md.
//
// Usage: java ThaiJudge <jobs.tsv>
//
// Each job line: <output>\t<kind>\t<params>\t<input>
//   breaks:   each input line is one text (LanguageJudge's escapes); the
//             output line is `<text as UTF-16 hex>\t<b1,b2,...>`: every
//             next() of a clone of BreakIterator.getWordInstance(th) after
//             setText(CharArrayIterator.newWordInstance()) — exactly the
//             iterator ThaiWordFilter drives — until DONE (`-` for none).
//   explicit: params `version=<Version>`; each input line is one stream of
//             TAB-separated tokens `text~start~end~increment~type~keyword`,
//             and its last field `end=<offset>`; the stream goes through a
//             ThaiWordFilter of that version and the output is
//             LanguageJudge's `in`/`token`/`end` format.

import java.io.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.text.BreakIterator;
import java.util.*;

import org.apache.lucene.analysis.TokenStream;
import org.apache.lucene.analysis.Tokenizer;
import org.apache.lucene.analysis.th.ThaiWordFilter;
import org.apache.lucene.analysis.tokenattributes.*;
import org.apache.lucene.analysis.util.CharArrayIterator;
import org.apache.lucene.util.Version;

public class ThaiJudge {

    public static void main(String[] args) throws Exception {
        for (String job : Files.readAllLines(Paths.get(args[0]), StandardCharsets.UTF_8)) {
            if (job.isEmpty() || job.startsWith("#")) continue;
            String[] f = job.split("\t", -1);
            List<String> input = Files.readAllLines(Paths.get(f[3]), StandardCharsets.UTF_8);
            try (PrintWriter out = new PrintWriter(new OutputStreamWriter(
                    new FileOutputStream(f[0]), StandardCharsets.UTF_8))) {
                if (f[1].equals("breaks")) breaks(out, input);
                else if (f[1].equals("explicit")) explicit(out, f[2], input);
                else throw new IllegalArgumentException("kind " + f[1]);
            }
        }
    }

    static void breaks(PrintWriter out, List<String> input) {
        BreakIterator proto = BreakIterator.getWordInstance(new Locale("th"));
        out.print("# BreakIterator: " + proto.getClass().getName() + ", java.version "
                + System.getProperty("java.version") + ", HAS_BUGGY_BREAKITERATORS "
                + CharArrayIterator.HAS_BUGGY_BREAKITERATORS + ", DBBI_AVAILABLE "
                + ThaiWordFilter.DBBI_AVAILABLE + "\n");
        BreakIterator breaker = (BreakIterator) proto.clone();
        CharArrayIterator chars = CharArrayIterator.newWordInstance();
        for (String line : input) {
            char[] text = LanguageJudge.unescape(line).toCharArray();
            chars.setText(text, 0, text.length);
            breaker.setText(chars);
            StringBuilder b = new StringBuilder();
            int limit = 4 * text.length + 8;
            for (int end = breaker.next(); end != BreakIterator.DONE; end = breaker.next()) {
                if (b.length() > 0) b.append(',');
                b.append(end);
                if (--limit == 0) { b.append(",LOOP"); break; }
            }
            out.print(LanguageJudge.hex(text, text.length) + "\t" + (b.length() == 0 ? "-" : b) + "\n");
        }
    }

    static void explicit(PrintWriter out, String params, List<String> input) throws IOException {
        Version version = Version.parseLeniently(LanguageJudge.params(params).get("version"));
        Explicit source = new Explicit();
        TokenStream stream = new ThaiWordFilter(version, source);
        out.print("job\texplicit\tthaiword\t" + params + "\n");
        for (String line : input) {
            out.print("in\t" + line + "\n");
            source.next = line;
            source.setReader(new StringReader(""));
            LanguageJudge.consume(out, stream);
        }
    }

    /** A tokenizer replaying tokens with explicit offsets and increments. */
    static final class Explicit extends Tokenizer {
        final CharTermAttribute term = addAttribute(CharTermAttribute.class);
        final OffsetAttribute off = addAttribute(OffsetAttribute.class);
        final TypeAttribute type = addAttribute(TypeAttribute.class);
        final KeywordAttribute kw = addAttribute(KeywordAttribute.class);
        final PositionIncrementAttribute inc = addAttribute(PositionIncrementAttribute.class);
        String next = "";
        List<String[]> tokens = new ArrayList<>();
        int at;
        int finalOffset;

        Explicit() { super(new StringReader("")); }

        @Override public void reset() throws IOException {
            super.reset();
            tokens.clear();
            String[] fields = next.split("\t", -1);
            for (int i = 0; i < fields.length - 1; i++) tokens.add(fields[i].split("~", -1));
            finalOffset = Integer.parseInt(fields[fields.length - 1].substring(4));
            at = 0;
        }

        @Override public boolean incrementToken() {
            if (at >= tokens.size()) return false;
            clearAttributes();
            String[] t = tokens.get(at++);
            term.setEmpty().append(LanguageJudge.unescape(t[0]));
            off.setOffset(Integer.parseInt(t[1]), Integer.parseInt(t[2]));
            inc.setPositionIncrement(Integer.parseInt(t[3]));
            type.setType(t[4]);
            kw.setKeyword(t[5].equals("1"));
            return true;
        }

        @Override public void end() throws IOException {
            super.end();
            off.setOffset(finalOffset, finalOffset);
        }
    }
}
