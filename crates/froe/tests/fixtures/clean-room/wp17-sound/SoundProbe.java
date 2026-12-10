// WP17 probe (docs/clean-room/spec-java-sound.md §4): what the image's
// MidiSystem.getSequence and AudioSystem.getAudioFileFormat make of
// hand-built Standard MIDI, RIFF/WAVE, AU and AIFF/AIFF-C files, header
// field sweeps, every truncation of representative files, and seeded fuzz.
//
// Public API only (process.md §2.1.5): MidiSystem, Sequence, Track,
// MidiEvent, MidiMessage and its public subclasses, AudioSystem,
// AudioFileFormat, AudioFormat, AudioInputStream.
//
// The stream each call reads is the probe's own InputStream over the bytes,
// modelled on what Tika hands the JDK (both support mark/reset):
//   tika   - skip(n) skips what is there and returns the count, silently
//            short at the end;
//   fully  - skip(n) skips n bytes or throws EOFException (Tika's
//            AudioParser wraps its stream so).
// Both throw IllegalArgumentException for a negative skip. The stream
// counts the position (reads and skips; reset returns to the mark) and
// raises a flag when a read or skip asks for more than remains.
//
//   java SoundProbe.java midi                    hand-picked, sweeps, truncations
//   java SoundProbe.java midi-fuzz SEED COUNT    seeded structured MIDI fuzz
//   java SoundProbe.java audio                   hand-picked, sweeps, truncations
//   java SoundProbe.java audio-fuzz SEED COUNT   seeded structured audio fuzz
//
// MIDI rows: input = hex; result = "p=POSITION,PAST;" then "x=CLASS" or
// "d=DIVISION;t=TRACK|TRACK..." where a track is its events joined by
// spaces, each "TICK:" then "M<type>.<data>" (meta), "S<status>.<data>"
// (sysex) or "C<message>" (short), hex.
// Audio rows: input = hex; result = "unsupported", "x=CLASS:MESSAGE", or
// "ct=..;ch=..;r=<float bits hex|nan>;b=..;e=..;p=k=v,k=v" where ct is the
// content type Tika's AudioParser maps the file type to ("-" for none).
//
// Written clean-room; no JDK or prior-port source consulted.

import java.io.BufferedWriter;
import java.io.ByteArrayOutputStream;
import java.io.EOFException;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStreamWriter;
import java.io.UncheckedIOException;
import java.io.Writer;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.Objects;
import java.util.SplittableRandom;
import javax.sound.midi.MetaMessage;
import javax.sound.midi.MidiEvent;
import javax.sound.midi.MidiMessage;
import javax.sound.midi.MidiSystem;
import javax.sound.midi.Sequence;
import javax.sound.midi.SysexMessage;
import javax.sound.midi.Track;
import javax.sound.sampled.AudioFileFormat;
import javax.sound.sampled.AudioFormat;
import javax.sound.sampled.AudioInputStream;
import javax.sound.sampled.AudioSystem;
import javax.sound.sampled.UnsupportedAudioFileException;

public class SoundProbe {
    public static void main(String[] arguments) throws Exception {
        String mode = arguments.length > 0 ? arguments[0] : "";
        try (Vectors vectors = new Vectors("SoundProbe")) {
            switch (mode) {
                case "midi" -> {
                    vectors.metadata("mode", "midi");
                    midiCases(vectors);
                }
                case "audio" -> {
                    vectors.metadata("mode", "audio");
                    audioCases(vectors);
                }
                case "midi-heap" -> {
                    // Track lengths past the end of the input around the heap's
                    // size (the runner gives the JVM -Xmx1g): which lengths read
                    // quietly and which throw.
                    vectors.metadata("mode", "midi-heap");
                    vectors.metadata("max.memory", Long.toString(Runtime.getRuntime().maxMemory()));
                    byte[] body = new Bytes().vlq(0).b(0xFF, 0x2F, 0x00).get();
                    int[] lengths = {0x04000000, 0x08000000, 0x10000000, 0x20000000, 0x30000000, 0x38000000,
                        0x3C000000, 0x40000000, 0x50000000, 0x7FFFFFF0, 0x7FFFFFF7, 0x7FFFFFF8, 0x7FFFFFFF};
                    for (int length : lengths) {
                        midiCase(vectors, "heap/" + length, concat(header(6, 0, 1, 0x60, 0), chunk("MTrk", length, body)));
                    }
                }
                case "midi-fuzz", "audio-fuzz" -> {
                    long seed = Long.parseLong(arguments[1]);
                    int count = Integer.parseInt(arguments[2]);
                    vectors.metadata("seed", Long.toString(seed));
                    vectors.metadata("generator", mode + "/SplittableRandom");
                    SplittableRandom random = new SplittableRandom(seed);
                    if (mode.equals("midi-fuzz")) {
                        midiFuzz(vectors, random, count);
                    } else {
                        audioFuzz(vectors, random, count);
                    }
                }
                default -> throw new IllegalArgumentException(
                    "usage: midi | audio | midi-fuzz SEED COUNT | audio-fuzz SEED COUNT");
            }
        }
    }

    // ---- The stream ----

    static final class ProbeStream extends InputStream {
        final byte[] data;
        final boolean fully;
        int position;
        int mark = -1;
        boolean past;

        ProbeStream(byte[] data, boolean fully) {
            this.data = data;
            this.fully = fully;
        }

        @Override
        public int read() {
            if (position >= data.length) {
                past = true;
                return -1;
            }
            return data[position++] & 0xff;
        }

        @Override
        public int read(byte[] buffer, int offset, int length) {
            Objects.checkFromIndexSize(offset, length, buffer.length);
            if (length == 0) {
                return 0;
            }
            int remaining = data.length - position;
            if (length > remaining) {
                past = true;
            }
            if (remaining == 0) {
                return -1;
            }
            int count = Math.min(length, remaining);
            System.arraycopy(data, position, buffer, offset, count);
            position += count;
            return count;
        }

        @Override
        public long skip(long count) throws IOException {
            if (count < 0) {
                throw new IllegalArgumentException("Skip count must be non-negative, actual: " + count);
            }
            long remaining = data.length - position;
            if (count > remaining) {
                past = true;
                position = data.length;
                if (fully) {
                    throw new EOFException("Bytes to skip: " + count + " actual: " + remaining);
                }
                return remaining;
            }
            position += (int) count;
            return count;
        }

        @Override
        public int available() {
            return data.length - position;
        }

        @Override
        public boolean markSupported() {
            return true;
        }

        @Override
        public synchronized void mark(int limit) {
            mark = position;
        }

        @Override
        public synchronized void reset() throws IOException {
            if (mark < 0) {
                throw new IOException("Resetting to invalid mark");
            }
            position = mark;
        }
    }

    // ---- MIDI ----

    static String midi(byte[] data, boolean fully) {
        ProbeStream stream = new ProbeStream(data, fully);
        String outcome;
        try {
            outcome = describe(MidiSystem.getSequence(stream));
        } catch (Throwable thrown) {
            outcome = "x=" + thrown.getClass().getName();
        }
        return "p=" + stream.position + "," + (stream.past ? 1 : 0) + ";" + outcome;
    }

    static String describe(Sequence sequence) {
        float type = sequence.getDivisionType();
        String division;
        if (type == Sequence.PPQ) {
            division = "PPQ";
        } else if (type == Sequence.SMPTE_24) {
            division = "SMPTE_24";
        } else if (type == Sequence.SMPTE_25) {
            division = "SMPTE_25";
        } else if (type == Sequence.SMPTE_30DROP) {
            division = "SMPTE_30DROP";
        } else if (type == Sequence.SMPTE_30) {
            division = "SMPTE_30";
        } else {
            division = "?" + type;
        }
        StringBuilder text = new StringBuilder("d=").append(division).append(";t=");
        Track[] tracks = sequence.getTracks();
        for (int index = 0; index < tracks.length; index++) {
            if (index > 0) {
                text.append('|');
            }
            Track track = tracks[index];
            for (int event = 0; event < track.size(); event++) {
                if (event > 0) {
                    text.append(' ');
                }
                MidiEvent midiEvent = track.get(event);
                MidiMessage message = midiEvent.getMessage();
                text.append(midiEvent.getTick()).append(':');
                if (message instanceof MetaMessage meta) {
                    text.append('M').append(hex2(meta.getType())).append('.').append(Vectors.hex(meta.getData()));
                } else if (message instanceof SysexMessage sysex) {
                    text.append('S').append(hex2(sysex.getStatus())).append('.').append(Vectors.hex(sysex.getData()));
                } else {
                    text.append('C').append(Vectors.hex(message.getMessage()));
                }
            }
        }
        return text.toString();
    }

    static String hex2(int value) {
        return String.format("%02x", value & 0xff);
    }

    static void midiCase(Vectors vectors, String id, byte[] data) {
        String input = Vectors.hex(data);
        vectors.run("midi/" + id + "/tika", input, () -> midi(data, false));
        vectors.run("midi/" + id + "/fully", input, () -> midi(data, true));
    }

    /** A byte builder. */
    static final class Bytes {
        final ByteArrayOutputStream out = new ByteArrayOutputStream();

        Bytes b(int... values) {
            for (int value : values) {
                out.write(value);
            }
            return this;
        }

        Bytes s(String ascii) {
            return all(ascii.getBytes(StandardCharsets.ISO_8859_1));
        }

        Bytes all(byte[] bytes) {
            out.writeBytes(bytes);
            return this;
        }

        Bytes i32(int value) {
            return b(value >>> 24, value >>> 16, value >>> 8, value);
        }

        Bytes i16(int value) {
            return b(value >>> 8, value);
        }

        Bytes le32(long value) {
            return b((int) value, (int) (value >>> 8), (int) (value >>> 16), (int) (value >>> 24));
        }

        Bytes le16(int value) {
            return b(value, value >>> 8);
        }

        /** A variable-length quantity, minimal, of an unsigned 64-bit value. */
        Bytes vlq(long value) {
            int groups = 1;
            while (groups < 10 && (value >>> (7 * groups)) != 0) {
                groups++;
            }
            for (int group = groups - 1; group >= 0; group--) {
                int bits = (int) ((value >>> (7 * group)) & 0x7f);
                b(group > 0 ? bits | 0x80 : bits);
            }
            return this;
        }

        Bytes zeros(int count) {
            for (int index = 0; index < count; index++) {
                out.write(0);
            }
            return this;
        }

        int size() {
            return out.size();
        }

        byte[] get() {
            return out.toByteArray();
        }
    }

    static byte[] header(int length, int format, int tracks, int division, int filler) {
        return new Bytes().s("MThd").i32(length).i16(format).i16(tracks).i16(division).zeros(filler).get();
    }

    static byte[] chunk(String id, int length, byte[] body) {
        return new Bytes().s(id).i32(length).all(body).get();
    }

    static byte[] mtrk(byte[] body) {
        return chunk("MTrk", body.length, body);
    }

    static byte[] concat(byte[]... parts) {
        Bytes bytes = new Bytes();
        for (byte[] part : parts) {
            bytes.all(part);
        }
        return bytes.get();
    }

    static byte[] richTrack() {
        Bytes b = new Bytes();
        b.vlq(0).b(0xFF, 0x03).vlq(5).s("Piano");
        b.vlq(0).b(0x90, 0x3C, 0x40);
        b.vlq(0x60).b(0x3C, 0x00);
        b.vlq(0).b(0xC0, 0x05);
        b.vlq(128).b(0xF0).vlq(3).b(0x7E, 0x7F, 0xF7);
        b.vlq(0).b(0xF7).vlq(2).b(0x01, 0x02);
        b.vlq(10).b(0xFF, 0x01).vlq(4).s("text");
        b.vlq(0).b(0x40, 0x41);
        b.vlq(0).b(0xD0, 0x10);
        b.vlq(0).b(0xE0, 0x00, 0x40);
        b.vlq(3).b(0xFF, 0x05).vlq(3).b(0x6C, 0x61, 0xE9);
        b.vlq(5).b(0xFF, 0x2F, 0x00);
        return b.get();
    }

    static byte[] secondTrack() {
        Bytes b = new Bytes();
        b.vlq(0).b(0xFF, 0x06).vlq(6).s("Marker");
        b.vlq(7).b(0xB1, 0x07, 0x64);
        b.vlq(0).b(0xA1, 0x3C, 0x10);
        b.vlq(2).b(0xFF, 0x7F).vlq(0);
        b.vlq(1).b(0xFF, 0x2F).vlq(0);
        return b.get();
    }

    static byte[] richFile(int division) {
        return concat(header(6, 1, 2, division, 0), mtrk(richTrack()), mtrk(secondTrack()));
    }

    static void midiCases(Vectors vectors) {
        byte[] simple = mtrk(new Bytes().vlq(0).b(0xFF, 0x01).vlq(2).s("hi").vlq(4).b(0x90, 0x3C, 0x40)
            .vlq(0).b(0xFF, 0x2F, 0x00).get());

        // Header fields.
        int[] lengths = {-8, -1, 0, 1, 2, 3, 4, 5, 6, 7, 8, 10, 0x7FFFFFFF, 0x80000000};
        int[] formats = {-1, 0, 1, 2, 0x7FFF};
        int[] divisions = {0x0060, 0x0001, 0x7FFF, 0x0000, 0x8000, 0xE800, 0xE828, 0xE700, 0xE3FF, 0xE200,
            0xE600, 0xE100, 0xFF00, 0x80FF, 0xE900, 0xE400};
        for (int length : lengths) {
            for (int format : formats) {
                for (int division : divisions) {
                    for (int filler = 0; filler <= 1; filler++) {
                        int extra = filler == 1 && length > 6 && length < 64 ? length - 6 : 0;
                        midiCase(vectors, "header/" + length + "/" + format + "/" + division + "/" + filler,
                            concat(header(length, format, 1, division, extra), simple));
                    }
                }
            }
        }

        // Track counts against two present tracks.
        int[] counts = {-32768, -1, 0, 1, 2, 3, 0x7FFF};
        for (int count : counts) {
            midiCase(vectors, "count/" + count,
                concat(header(6, 1, count, 0x60, 0), mtrk(richTrack()), mtrk(secondTrack())));
        }

        // Chunk walking.
        int[] foreign = {0, 1, 3, 4, -1, -5, 0x7FFFFFFF, 0x80000000};
        for (int length : foreign) {
            byte[] body = length > 0 && length < 16 ? new byte[length] : new byte[0];
            midiCase(vectors, "foreign/" + length,
                concat(header(6, 0, 1, 0x60, 0), chunk("XFIH", length, body), simple));
            midiCase(vectors, "foreign-short/" + length,
                concat(header(6, 0, 1, 0x60, 0), chunk("XFIH", length, new byte[2])));
        }
        midiCase(vectors, "foreign/two", concat(header(6, 0, 1, 0x60, 0), chunk("AAAA", 2, new byte[] {1, 2}),
            chunk("MTrK", 1, new byte[] {9}), simple));
        midiCase(vectors, "foreign/exact-end", concat(header(6, 0, 1, 0x60, 0), chunk("AAAA", 2, new byte[] {1, 2})));
        midiCase(vectors, "foreign/one-past", concat(header(6, 0, 1, 0x60, 0), chunk("AAAA", 3, new byte[] {1, 2})));
        byte[] trackBody = new Bytes().vlq(0).b(0xFF, 0x01).vlq(2).s("ab").vlq(0).b(0xFF, 0x2F, 0x00).get();
        int[] trackLengths = {-1, -100, 0, 1, 2, trackBody.length - 1, trackBody.length, trackBody.length + 1,
            trackBody.length + 1000, 0x00FFFFFF, 0x04000000 - 1, 0x04000000, 0x04000000 + trackBody.length,
            0x04000000 + trackBody.length + 1, 0x7FFFFFFF};
        for (int length : trackLengths) {
            midiCase(vectors, "track-length/" + length,
                concat(header(6, 0, 1, 0x60, 0), chunk("MTrk", length, trackBody)));
            midiCase(vectors, "track-length-then/" + length,
                concat(header(6, 1, 2, 0x60, 0), chunk("MTrk", length, trackBody), simple));
        }
        for (int cut = 0; cut <= 8; cut++) {
            byte[] head = concat(header(6, 0, 2, 0x60, 0), simple);
            byte[] tail = chunk("MTrk", 4, new byte[] {0, (byte) 0xC0, 1, 0});
            byte[] data = new byte[head.length + Math.min(cut, tail.length)];
            System.arraycopy(head, 0, data, 0, head.length);
            System.arraycopy(tail, 0, data, head.length, data.length - head.length);
            midiCase(vectors, "chunk-header-cut/" + cut, data);
        }

        // Every status byte at the start of a track and after a channel event.
        for (int status = 0; status < 256; status++) {
            for (int length = 1; length <= 8; length++) {
                byte[] full = {0, (byte) status, 1, 2, 3, 4, 5, 6};
                byte[] body = java.util.Arrays.copyOf(full, length);
                midiCase(vectors, "status/" + status + "/" + length, concat(header(6, 0, 1, 0x60, 0), mtrk(body)));
                byte[] after = concat(new byte[] {0, (byte) 0x91, 0x3C, 0x40}, body);
                midiCase(vectors, "status-after/" + status + "/" + length,
                    concat(header(6, 0, 1, 0x60, 0), mtrk(after)));
            }
        }

        // Every meta type, with short data, then an event after it.
        for (int type = 0; type < 256; type++) {
            for (int length = 0; length <= 2; length++) {
                Bytes body = new Bytes().vlq(1).b(0xFF, type).vlq(length);
                for (int index = 0; index < length; index++) {
                    body.b(0x41 + index);
                }
                body.vlq(2).b(0xFF, 0x01).vlq(1).s("z");
                midiCase(vectors, "meta/" + type + "/" + length,
                    concat(header(6, 0, 1, 0x60, 0), mtrk(body.get())));
            }
        }

        // Variable-length quantities: deltas and lengths of many bytes.
        for (int count = 0; count <= 12; count++) {
            for (int pattern = 0; pattern < 4; pattern++) {
                Bytes delta = new Bytes();
                for (int index = 0; index < count; index++) {
                    delta.b(pattern == 0 ? 0x80 : pattern == 1 ? 0xFF : pattern == 2 ? 0x81 : 0xC0);
                }
                delta.b(pattern == 3 ? 0x7F : 0x01);
                byte[] d = delta.get();
                midiCase(vectors, "vlq-delta/" + count + "/" + pattern, concat(header(6, 0, 1, 0x60, 0),
                    mtrk(concat(d, new byte[] {(byte) 0x90, 1, 2}, new byte[] {0, (byte) 0xFF, 0x01, 1, 0x61}))));
                midiCase(vectors, "vlq-meta-length/" + count + "/" + pattern, concat(header(6, 0, 1, 0x60, 0),
                    mtrk(concat(new byte[] {0, (byte) 0xFF, 0x01}, d, new byte[] {0x61, 0x62}))));
                midiCase(vectors, "vlq-sysex-length/" + count + "/" + pattern, concat(header(6, 0, 1, 0x60, 0),
                    mtrk(concat(new byte[] {0, (byte) 0xF0}, d, new byte[] {0x61, 0x62}))));
            }
        }
        long[] metaLengths = {0, 1, 2, 3, 0x7FFFFFFFL, 0x80000000L, 0xFFFFFFFFL, 0x100000000L, 0x100000001L,
            0x100000002L, 0x1FFFFFFFFL, -1L, Long.MIN_VALUE, Long.MIN_VALUE + 2};
        for (long length : metaLengths) {
            for (int kind = 0; kind < 3; kind++) {
                Bytes body = new Bytes().vlq(0);
                if (kind == 0) {
                    body.b(0xFF, 0x01);
                } else if (kind == 1) {
                    body.b(0xF0);
                } else {
                    body.b(0xF7);
                }
                body.vlq(length).s("abc");
                midiCase(vectors, "length/" + kind + "/" + Long.toUnsignedString(length),
                    concat(header(6, 0, 1, 0x60, 0), mtrk(body.get())));
            }
        }

        // Tick order: equal, decreasing via wrapping, negative.
        long[][] deltaSets = {
            {0, 0, 0}, {5, 0, 3}, {Long.MIN_VALUE, 0, 1}, {Long.MAX_VALUE, 1, 1}, {Long.MAX_VALUE, 0, 0},
            {-1L, 1, 0}, {-1L, 0, 0}, {10, -5L, 0}, {0x7FFFFFFFFFFFFFF0L, 0x20, 0}, {1, 2, 3}};
        for (int set = 0; set < deltaSets.length; set++) {
            for (int end = 0; end < 4; end++) {
                Bytes body = new Bytes();
                long[] deltas = deltaSets[set];
                for (int index = 0; index < deltas.length; index++) {
                    body.vlq(deltas[index]).b(0xFF, 0x01).vlq(1).b(0x61 + index);
                    body.vlq(0).b(0x90 + index, 0x10, 0x20);
                }
                if (end == 1) {
                    body.vlq(0).b(0xFF, 0x2F, 0x00);
                } else if (end == 2) {
                    body.vlq(7).b(0xFF, 0x2F, 0x00);
                } else if (end == 3) {
                    body.vlq(Long.MIN_VALUE).b(0xFF, 0x2F, 0x00);
                }
                midiCase(vectors, "ticks/" + set + "/" + end, concat(header(6, 0, 1, 0x60, 0), mtrk(body.get())));
            }
        }

        // End of track: empty, with data, in the middle, then more events.
        byte[][] ends = {
            new Bytes().vlq(1).b(0xFF, 0x2F, 0x00).vlq(1).b(0xFF, 0x01, 0x01, 0x61).get(),
            new Bytes().vlq(1).b(0xFF, 0x2F, 0x01, 0x07).vlq(1).b(0xFF, 0x01, 0x01, 0x61).get(),
            new Bytes().vlq(5).b(0xFF, 0x2F, 0x02, 0x07, 0x08).get(),
            new Bytes().vlq(9).b(0x90, 1, 2).vlq(0).b(0xFF, 0x2F, 0x00).vlq(0).b(0xFF, 0x2F, 0x00).get(),
            new Bytes().vlq(9).b(0x90, 1, 2).get(),
            new Bytes().get(),
            new Bytes().vlq(1).b(0xFF, 0x2F, 0x00).b(0xF4).get(),
            new Bytes().vlq(3).b(0xFF, 0x2F, 0x00).vlq(1).b(0xF4).get()};
        for (int index = 0; index < ends.length; index++) {
            midiCase(vectors, "end/" + index, concat(header(6, 1, 2, 0x60, 0), mtrk(ends[index]), simple));
        }

        // Running status across meta and sysex events.
        byte[][] running = {
            new Bytes().vlq(0).b(0x92, 1, 2).vlq(0).b(0xFF, 0x01, 0x00).vlq(0).b(3, 4).get(),
            new Bytes().vlq(0).b(0x92, 1, 2).vlq(0).b(0xF0, 0x01, 0xF7).vlq(0).b(3, 4).get(),
            new Bytes().vlq(0).b(0xC3, 1).vlq(0).b(2).vlq(0).b(0xE3, 2, 3).vlq(0).b(4, 5).get(),
            new Bytes().vlq(0).b(0xF7, 0x00).vlq(0).b(3, 4).get(),
            new Bytes().vlq(0).b(0x92, 0x80, 0xFF).get(),
            new Bytes().vlq(0).b(0xC2, 0x90).vlq(0).b(0x10).get()};
        for (int index = 0; index < running.length; index++) {
            midiCase(vectors, "running/" + index, concat(header(6, 0, 1, 0x60, 0), mtrk(running[index])));
        }

        // Every truncation of rich files.
        int[] richDivisions = {0x01E0, 0xE728, 0xE250};
        for (int division : richDivisions) {
            byte[] rich = richFile(division);
            for (int cut = 0; cut <= rich.length; cut++) {
                midiCase(vectors, "cut/" + division + "/" + cut, java.util.Arrays.copyOf(rich, cut));
            }
        }

        // Written by MidiSystem.write.
        try {
            for (int type = 0; type <= 1; type++) {
                Sequence sequence = new Sequence(Sequence.PPQ, 480);
                Track track = sequence.createTrack();
                track.add(new MidiEvent(new MetaMessage(3, "Lead".getBytes(StandardCharsets.ISO_8859_1), 4), 0));
                track.add(new MidiEvent(new javax.sound.midi.ShortMessage(0x90, 0, 60, 90), 10));
                track.add(new MidiEvent(new javax.sound.midi.ShortMessage(0x80, 0, 60, 0), 490));
                track.add(new MidiEvent(new MetaMessage(5, "la".getBytes(StandardCharsets.ISO_8859_1), 2), 490));
                if (type == 1) {
                    Track other = sequence.createTrack();
                    other.add(new MidiEvent(new MetaMessage(1, "x".getBytes(StandardCharsets.ISO_8859_1), 1), 3));
                }
                ByteArrayOutputStream out = new ByteArrayOutputStream();
                MidiSystem.write(sequence, type, out);
                byte[] written = out.toByteArray();
                midiCase(vectors, "written/" + type, written);
                for (int cut = 0; cut < written.length; cut++) {
                    midiCase(vectors, "written-cut/" + type + "/" + cut, java.util.Arrays.copyOf(written, cut));
                }
            }
        } catch (Exception failure) {
            throw new RuntimeException(failure);
        }

        midiCase(vectors, "empty", new byte[0]);
        midiCase(vectors, "not-mthd", new Bytes().s("MThx").i32(6).i16(0).i16(1).i16(0x60).all(simple).get());
    }

    /** Reads chunk headers as a track reader would, to skip inputs whose over-long tracks cost the JVM heap. */
    static boolean costly(byte[] data) {
        if (data.length < 8) {
            return false;
        }
        long length = readInt(data, 4);
        long position = 8 + Math.max(0, length - 6);
        while (position + 8 <= data.length) {
            long chunk = readInt(data, (int) position);
            boolean track = data[(int) position] == 'M' && data[(int) position + 1] == 'T'
                && data[(int) position + 2] == 'r' && data[(int) position + 3] == 'k';
            position += 8;
            if (track && chunk > 0x04000000L - 64 && chunk > data.length - position) {
                return true;
            }
            position += Math.max(0, readInt(data, (int) position - 4));
        }
        return false;
    }

    static int readInt(byte[] data, int offset) {
        return ((data[offset] & 0xff) << 24) | ((data[offset + 1] & 0xff) << 16)
            | ((data[offset + 2] & 0xff) << 8) | (data[offset + 3] & 0xff);
    }

    static void midiFuzz(Vectors vectors, SplittableRandom random, int count) {
        int written = 0;
        while (written < count) {
            byte[] data = mutate(randomMidi(random), random);
            if (costly(data)) {
                continue;
            }
            String input = Vectors.hex(data);
            String id = "midi-fuzz/" + written;
            if (random.nextBoolean()) {
                vectors.run(id + "/tika", input, () -> midi(data, false));
            } else {
                vectors.run(id + "/fully", input, () -> midi(data, true));
            }
            written++;
        }
    }

    static byte[] randomMidi(SplittableRandom random) {
        Bytes file = new Bytes().s(random.nextInt(40) == 0 ? "MTHd" : "MThd");
        int length = random.nextInt(10) == 0 ? random.nextInt(-3, 12) : 6;
        int tracks = random.nextInt(1, 4);
        int format = random.nextInt(8) == 0 ? random.nextInt(-1, 4) : random.nextInt(2);
        int division;
        switch (random.nextInt(6)) {
            case 0 -> division = (random.nextInt(-31, -22) << 8) | random.nextInt(256);
            case 1 -> division = random.nextInt(0x10000);
            default -> division = random.nextInt(1, 0x8000);
        }
        int declared = random.nextInt(6) == 0 ? random.nextInt(-2, 6) : tracks;
        file.i32(length).i16(format).i16(declared).i16(division);
        if (length > 6) {
            file.zeros(length - 6);
        }
        for (int track = 0; track < tracks; track++) {
            if (random.nextInt(8) == 0) {
                int size = random.nextInt(6);
                file.s("JUNK").i32(size).zeros(size);
            }
            byte[] body = randomTrack(random);
            int declaredLength = body.length;
            if (random.nextInt(10) == 0) {
                declaredLength += random.nextInt(-4, 5);
            }
            file.s("MTrk").i32(declaredLength).all(body);
        }
        return file.get();
    }

    static byte[] randomTrack(SplittableRandom random) {
        Bytes body = new Bytes();
        int events = random.nextInt(0, 12);
        for (int event = 0; event < events; event++) {
            long delta = switch (random.nextInt(10)) {
                case 0 -> random.nextLong();
                case 1 -> random.nextInt(0x4000);
                default -> random.nextInt(0x80);
            };
            body.vlq(delta);
            int kind = random.nextInt(12);
            if (kind < 5) {
                int status = 0x80 + random.nextInt(0x70);
                if (random.nextInt(4) != 0) {
                    body.b(status);
                }
                int data = (status & 0xF0) == 0xC0 || (status & 0xF0) == 0xD0 ? 1 : 2;
                for (int index = 0; index < data; index++) {
                    body.b(random.nextInt(8) == 0 ? random.nextInt(256) : random.nextInt(128));
                }
            } else if (kind < 9) {
                int type = random.nextInt(6) == 0 ? random.nextInt(256) : random.nextInt(1, 16);
                body.b(0xFF, type);
                int length = random.nextInt(6);
                body.vlq(length);
                for (int index = 0; index < length; index++) {
                    body.b(random.nextInt(0x20, 0x100));
                }
            } else if (kind < 11) {
                body.b(random.nextBoolean() ? 0xF0 : 0xF7);
                int length = random.nextInt(5);
                body.vlq(length);
                for (int index = 0; index < length; index++) {
                    body.b(random.nextInt(256));
                }
            } else {
                body.b(random.nextInt(0xF1, 0xFF));
            }
        }
        if (random.nextInt(4) != 0) {
            body.vlq(random.nextInt(4)).b(0xFF, 0x2F);
            int length = random.nextInt(10) == 0 ? random.nextInt(1, 3) : 0;
            body.vlq(length).zeros(length);
        }
        return body.get();
    }

    /** Seeded damage: none, overwritten or flipped bytes, insertions, cuts, truncation. */
    static byte[] mutate(byte[] data, SplittableRandom random) {
        byte[] result = data;
        int steps = random.nextInt(4);
        for (int step = 0; step < steps; step++) {
            if (result.length == 0) {
                break;
            }
            int position = random.nextInt(result.length);
            switch (random.nextInt(5)) {
                case 0 -> result[position] = (byte) random.nextInt(256);
                case 1 -> result[position] ^= (byte) (1 << random.nextInt(8));
                case 2 -> {
                    byte[] longer = new byte[result.length + 1];
                    System.arraycopy(result, 0, longer, 0, position);
                    longer[position] = (byte) random.nextInt(256);
                    System.arraycopy(result, position, longer, position + 1, result.length - position);
                    result = longer;
                }
                case 3 -> {
                    int end = Math.min(result.length, position + random.nextInt(1, 5));
                    byte[] shorter = new byte[result.length - (end - position)];
                    System.arraycopy(result, 0, shorter, 0, position);
                    System.arraycopy(result, end, shorter, position, result.length - end);
                    result = shorter;
                }
                default -> result = java.util.Arrays.copyOf(result, position);
            }
        }
        return result;
    }

    // ---- Audio ----

    static String audio(byte[] data) {
        ProbeStream stream = new ProbeStream(data, true);
        try {
            return describe(AudioSystem.getAudioFileFormat(stream));
        } catch (UnsupportedAudioFileException declined) {
            return "unsupported";
        } catch (Throwable thrown) {
            return "x=" + thrown.getClass().getName() + ":" + thrown.getMessage();
        }
    }

    static String describe(AudioFileFormat file) {
        AudioFileFormat.Type type = file.getType();
        String contentType;
        if (AudioFileFormat.Type.WAVE.equals(type)) {
            contentType = "audio/vnd.wave";
        } else if (AudioFileFormat.Type.AU.equals(type)) {
            contentType = "audio/basic";
        } else if (AudioFileFormat.Type.AIFF.equals(type) || AudioFileFormat.Type.AIFC.equals(type)) {
            contentType = "audio/x-aiff";
        } else {
            contentType = "-";
        }
        AudioFormat format = file.getFormat();
        float rate = format.getSampleRate();
        StringBuilder text = new StringBuilder();
        text.append("ct=").append(contentType)
            .append(";ch=").append(format.getChannels())
            .append(";r=").append(Float.isNaN(rate) ? "nan" : Integer.toHexString(Float.floatToRawIntBits(rate)))
            .append(";b=").append(format.getSampleSizeInBits())
            .append(";e=").append(format.getEncoding())
            .append(";p=");
        boolean first = true;
        for (Map.Entry<String, Object> property : format.properties().entrySet()) {
            if (!first) {
                text.append(',');
            }
            first = false;
            text.append(property.getKey()).append('=').append(property.getValue());
        }
        return text.toString();
    }

    static void audioCase(Vectors vectors, String id, byte[] data) {
        vectors.run("audio/" + id, Vectors.hex(data), () -> audio(data));
    }

    static byte[] riff(long size, String form, byte[]... chunks) {
        Bytes body = new Bytes().s(form);
        for (byte[] chunk : chunks) {
            body.all(chunk);
        }
        byte[] inner = body.get();
        return new Bytes().s("RIFF").le32(size < 0 ? inner.length : size).all(inner).get();
    }

    static byte[] wave(byte[]... chunks) {
        return riff(-1, "WAVE", chunks);
    }

    static byte[] leChunk(String id, long size, byte[] body) {
        return new Bytes().s(id).le32(size).all(body).get();
    }

    static byte[] leChunk(String id, byte[] body) {
        return leChunk(id, body.length, body);
    }

    static byte[] fmt(int tag, int channels, long rate, int align, int bits) {
        return new Bytes().le16(tag).le16(channels).le32(rate).le32(rate * align).le16(align).le16(bits).get();
    }

    static byte[] extensible(int channels, long rate, int align, int bits, int extension, int valid, long mask,
            int guid, boolean standardTail) {
        Bytes body = new Bytes().all(fmt(0xFFFE, channels, rate, align, bits)).le16(extension).le16(valid)
            .le32(mask).le32(guid).le16(0).le16(0x10);
        body.b(0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, standardTail ? 0x71 : 0x72);
        return body.get();
    }

    static final byte[] SAMPLES = {1, 2, 3, 4, 5, 6, 7, 8};

    static void audioCases(Vectors vectors) throws Exception {
        // Plain WAVE: format tag, channels, bits.
        int[] tags = {0, 1, 2, 3, 6, 7, 8, 0x55, 0xFFFE, 0xFFFF};
        int[] bitsList = {0, 1, 8, 12, 16, 24, 32, 64, 0x7FFF, 0xFFFF};
        int[] channelList = {0, 1, 2, 3, 0xFFFF};
        for (int tag : tags) {
            for (int bits : bitsList) {
                for (int channels : channelList) {
                    audioCase(vectors, "wave-fields/" + tag + "/" + bits + "/" + channels,
                        wave(leChunk("fmt ", fmt(tag, channels, 8000, 2, bits)), leChunk("data", SAMPLES)));
                }
            }
        }
        long[] rates = {0, 1, 8000, 44100, 16777217, 0x7FFFFFFFL, 0x80000000L, 0xFFFFFFFFL};
        int[] aligns = {0, 1, 4, 0xFFFF};
        for (int tag : new int[] {1, 3, 6, 7}) {
            for (long rate : rates) {
                for (int align : aligns) {
                    audioCase(vectors, "wave-rate/" + tag + "/" + rate + "/" + align,
                        wave(leChunk("fmt ", fmt(tag, 2, rate, align, tag == 3 ? 32 : 16)), leChunk("data", SAMPLES)));
                }
            }
        }

        // fmt chunk sizes, with the declared size cut or padded.
        for (int tag : new int[] {1, 3, 0xFFFE}) {
            byte[] body = tag == 0xFFFE ? extensible(2, 44100, 4, 16, 22, 16, 3, 1, true)
                : fmt(tag, 2, 44100, 4, tag == 3 ? 32 : 16);
            for (int size = 0; size <= body.length + 3; size++) {
                byte[] cut = java.util.Arrays.copyOf(body, Math.min(size, body.length + 3));
                audioCase(vectors, "fmt-size/" + tag + "/" + size,
                    wave(leChunk("fmt ", size, cut), leChunk("data", SAMPLES)));
                audioCase(vectors, "fmt-size-declared/" + tag + "/" + size,
                    wave(leChunk("fmt ", size, body), leChunk("data", SAMPLES)));
            }
        }

        // Plain WAVE fmt and foreign-chunk lengths near the int range's top.
        int[] bigLengths = {17, 18, 19, 20, 1000, 0x10000, 0x3FFFFFFF, 0x40000000, 0x7FFFFF00, 0x7FFFFFEF,
            0x7FFFFFF0, 0x7FFFFFF7, 0x7FFFFFF8, 0x7FFFFFF9, 0x7FFFFFFC, 0x7FFFFFFD, 0x7FFFFFFE, 0x7FFFFFFF};
        for (int length : bigLengths) {
            for (int extra = 0; extra <= 2; extra++) {
                byte[] body = java.util.Arrays.copyOf(fmt(1, 1, 8000, 1, 8), 16 + extra);
                audioCase(vectors, "fmt-length/" + length + "/" + extra,
                    wave(leChunk("fmt ", length & 0xFFFFFFFFL, body), leChunk("data", SAMPLES)));
                audioCase(vectors, "junk-length/" + length + "/" + extra,
                    wave(leChunk("junk", length & 0xFFFFFFFFL, new byte[extra]), leChunk("fmt ", fmt(1, 1, 8000, 1, 8)),
                        leChunk("data", SAMPLES)));
            }
        }

        // Extensible fields.
        int[] extensions = {0, 21, 22, 23};
        int[] bitDepths = {8, 16, 24, 32};
        long[] masks = {0, 1, 3, 0x3F, 0x3FFFF, 0x40000, 0x80000000L, 0xFFFFFFFFL, 0x20004};
        int[] guids = {1, 3, 2, 0, 0x10001};
        for (int extension : extensions) {
            for (int bits : bitDepths) {
                for (int validDelta = -1; validDelta <= 1; validDelta++) {
                    for (long mask : masks) {
                        for (int guid : guids) {
                            audioCase(vectors, "ext/" + extension + "/" + bits + "/" + validDelta + "/" + mask + "/" + guid,
                                wave(leChunk("fmt ", extensible(2, 48000, bits / 4, bits, extension, bits + validDelta,
                                    mask, guid, true)), leChunk("data", SAMPLES)));
                        }
                    }
                }
            }
        }
        for (int align : new int[] {0, 1, 4}) {
            for (int guid : new int[] {1, 3, 7}) {
                for (int tail = 0; tail <= 1; tail++) {
                    audioCase(vectors, "ext-align/" + align + "/" + guid + "/" + tail,
                        wave(leChunk("fmt ", extensible(1, 22050, align, 16, 22, 12, 4, guid, tail == 0)),
                            leChunk("data", SAMPLES)));
                }
            }
        }
        for (long rate : rates) {
            audioCase(vectors, "ext-rate/" + rate,
                wave(leChunk("fmt ", extensible(2, rate, 4, 16, 22, 16, 3, 1, true)), leChunk("data", SAMPLES)));
            audioCase(vectors, "ext-float-rate/" + rate,
                wave(leChunk("fmt ", extensible(2, rate, 8, 32, 22, 32, 3, 3, true)), leChunk("data", SAMPLES)));
        }
        for (int channels : new int[] {0, 1, 2, 6, 0xFFFF}) {
            audioCase(vectors, "ext-channels/" + channels,
                wave(leChunk("fmt ", extensible(channels, 8000, 2, 16, 22, 16, 0, 1, true)), leChunk("data", SAMPLES)));
        }

        // Chunk walking.
        byte[] pcm = leChunk("fmt ", fmt(1, 1, 8000, 1, 8));
        byte[] flt = leChunk("fmt ", fmt(3, 1, 8000, 4, 32));
        byte[] ext = leChunk("fmt ", extensible(1, 8000, 2, 16, 22, 16, 4, 1, true));
        byte[] data = leChunk("data", SAMPLES);
        byte[][] formats = {pcm, flt, ext};
        for (int index = 0; index < formats.length; index++) {
            byte[] format = formats[index];
            String f = Integer.toString(index);
            audioCase(vectors, "walk/plain/" + f, wave(format, data));
            audioCase(vectors, "walk/data-first/" + f, wave(data, format));
            audioCase(vectors, "walk/no-data/" + f, wave(format));
            audioCase(vectors, "walk/no-fmt/" + f, wave(data));
            audioCase(vectors, "walk/odd-padded/" + f, wave(leChunk("junk", new byte[] {9}), new byte[] {0}, format, data));
            audioCase(vectors, "walk/odd-unpadded/" + f, wave(leChunk("junk", new byte[] {9}), format, data));
            audioCase(vectors, "walk/even/" + f, wave(leChunk("junk", new byte[] {9, 9}), format, data));
            audioCase(vectors, "walk/zeros/" + f, wave(new byte[] {0, 0, 0}, format, new byte[] {0}, data));
            audioCase(vectors, "walk/fmt-twice-pcm-last/" + f, wave(format, pcm, data));
            audioCase(vectors, "walk/fmt-twice-flt-last/" + f, wave(format, flt, data));
            audioCase(vectors, "walk/fmt-twice-ext-last/" + f, wave(format, ext, data));
            audioCase(vectors, "walk/fmt-after-data/" + f, wave(format, data, pcm));
            audioCase(vectors, "walk/leading-zero/" + f, concat(new byte[] {0, 0}, wave(format, data)));
            audioCase(vectors, "walk/data-cut/" + f, java.util.Arrays.copyOf(wave(format, data), 12 + format.length + 6));
            audioCase(vectors, "walk/data-header-only/" + f, java.util.Arrays.copyOf(wave(format, data), 12 + format.length + 4));
            for (int size = 0; size <= 8; size++) {
                byte[] list = new Bytes().s("LIST").le32(size).s("INFO").s("ISFT").get();
                audioCase(vectors, "walk/list/" + size + "/" + f, wave(list, format, data));
                audioCase(vectors, "walk/list-last/" + f + "/" + size, wave(format, list, data));
            }
            byte[] inner = wave(format, data);
            long[] rootSizes = {0, 3, 4, 5, 8, 12, inner.length - 8 - 9, inner.length - 8 - 8, inner.length - 8 - 1,
                inner.length - 8, inner.length - 7, 0xFFFFFFFFL, 0x7FFFFFFFL};
            for (long rootSize : rootSizes) {
                audioCase(vectors, "walk/root-size/" + f + "/" + rootSize, riff(rootSize, "WAVE", format, data));
            }
            for (long junkSize : new long[] {0, 1, 2, 1000, 0x7FFFFFFFL, 0x80000000L, 0xFFFFFFFFL}) {
                audioCase(vectors, "walk/junk-size/" + f + "/" + junkSize,
                    wave(leChunk("junk", junkSize, new byte[] {1, 2}), format, data));
                audioCase(vectors, "walk/junk-size-after/" + f + "/" + junkSize,
                    wave(format, leChunk("junk", junkSize, new byte[] {1, 2}), data));
                audioCase(vectors, "walk/fmt-size-big/" + f + "/" + junkSize,
                    wave(leChunk("fmt ", junkSize, java.util.Arrays.copyOfRange(format, 8, format.length)), data));
            }
            audioCase(vectors, "walk/riff-in-riff/" + f, wave(new Bytes().s("RIFF").le32(4).s("WAVE").get(), format, data));
            audioCase(vectors, "walk/form-wavf/" + f, riff(-1, "WAVF", format, data));
            audioCase(vectors, "walk/rifx/" + f, concat("RIFX".getBytes(StandardCharsets.ISO_8859_1),
                java.util.Arrays.copyOfRange(wave(format, data), 4, wave(format, data).length)));
        }

        // AU.
        int[] headerSizes = {-1, 0, 23, 24, 25, 28, 32, 0x7FFFFFFF};
        int[] encodings = {0, 1, 2, 3, 4, 5, 6, 7, 8, 23, 26, 27, 28, -1};
        for (int headerSize : headerSizes) {
            for (int encoding : encodings) {
                byte[] header = new Bytes().s(".snd").i32(headerSize).i32(8).i32(encoding).i32(8000).i32(1)
                    .zeros(Math.max(0, Math.min(headerSize, 40) - 24)).all(SAMPLES).get();
                audioCase(vectors, "au/" + headerSize + "/" + encoding, header);
            }
        }
        int[] auRates = {-1, 0, 1, 8000, 0x7FFFFFFF, 0x80000000};
        int[] auChannels = {-1, 0, 1, 2, 0x10000000, 0x20000000, 0x7FFFFFFF};
        for (int encoding : new int[] {1, 3, 5, 7}) {
            for (int rate : auRates) {
                for (int channels : auChannels) {
                    audioCase(vectors, "au-fields/" + encoding + "/" + rate + "/" + channels,
                        new Bytes().s(".snd").i32(24).i32(-1).i32(encoding).i32(rate).i32(channels).all(SAMPLES).get());
                }
            }
        }
        audioCase(vectors, "au/dns.", new Bytes().s("dns.").i32(24).i32(8).i32(1).i32(8000).i32(1).get());
        audioCase(vectors, "au/short-header", new Bytes().s(".snd").i32(32).i32(8).i32(1).i32(8000).i32(1).b(1).get());

        // AIFF and AIFF-C.
        for (String form : new String[] {"AIFF", "AIFC", "XXXX"}) {
            boolean aifc = form.equals("AIFC");
            for (int length = 16; length <= 26; length++) {
                for (int compression = 0; compression < 6; compression++) {
                    String[] names = {"NONE", "ulaw", "ULAW", "alaw", "sowt", "fl32"};
                    Bytes comm = new Bytes().i16(2).i32(4).i16(16).all(extended(0x400E, 0xAC440000L, 0));
                    comm.s(names[compression]).b(0, 0, 0, 0);
                    byte[] body = comm.get();
                    byte[] commChunk = chunk("COMM", length, java.util.Arrays.copyOf(body, Math.min(body.length, Math.max(length, 0))));
                    byte[] file = aiff(form, commChunk, ssnd());
                    audioCase(vectors, "aiff-comm/" + form + "/" + length + "/" + names[compression], file);
                    if (!aifc) {
                        break;
                    }
                }
            }
            for (int channels : new int[] {0, 1, 2, 0x8000, 0xFFFF}) {
                for (int bits : new int[] {0, 1, 8, 16, 24, 32, 33, 0x8000, 0xFFFF}) {
                    audioCase(vectors, "aiff-fields/" + form + "/" + channels + "/" + bits,
                        aiff(form, comm(aifc, channels, bits, extended(0x400B, 0xFA000000L, 0), "NONE"), ssnd()));
                }
                audioCase(vectors, "aiff-ulaw/" + form + "/" + channels,
                    aiff(form, comm(aifc, channels, 16, extended(0x400B, 0xFA000000L, 0), "ulaw"), ssnd()));
            }
            audioCase(vectors, "aiff-order/ssnd-first/" + form,
                aiff(form, ssnd(), comm(aifc, 1, 8, extended(0x400B, 0xFA000000L, 0), "NONE")));
            audioCase(vectors, "aiff-order/two-comm/" + form, aiff(form,
                comm(aifc, 1, 8, extended(0x400B, 0xFA000000L, 0), "NONE"),
                comm(aifc, 2, 24, extended(0x400E, 0xAC440000L, 0), "NONE"), ssnd()));
            audioCase(vectors, "aiff-order/fver/" + form, aiff(form, chunk("FVER", 4, new byte[] {1, 2, 3, 4}),
                comm(aifc, 1, 8, extended(0x400B, 0xFA000000L, 0), "NONE"), ssnd()));
            audioCase(vectors, "aiff-order/no-ssnd/" + form, aiff(form, comm(aifc, 1, 8, extended(0x400B, 0xFA000000L, 0), "NONE")));
            audioCase(vectors, "aiff-order/ssnd-short/" + form, aiff(form,
                comm(aifc, 1, 8, extended(0x400B, 0xFA000000L, 0), "NONE"), new Bytes().s("SSND").i32(8).i32(0).get()));
            for (int junk : new int[] {-1, 0, 1, 3, 1000, 0x7FFFFFFF}) {
                audioCase(vectors, "aiff-order/junk/" + form + "/" + junk, aiff(form, chunk("JUNK", junk, new byte[] {1, 2, 3}),
                    comm(aifc, 1, 8, extended(0x400B, 0xFA000000L, 0), "NONE"), ssnd()));
                audioCase(vectors, "aiff-order/comm-long/" + form + "/" + junk, aiff(form,
                    chunk("COMM", junk, java.util.Arrays.copyOfRange(comm(aifc, 1, 8, extended(0x400B, 0xFA000000L, 0), "NONE"), 8,
                        aifc ? 8 + 22 : 8 + 18)), ssnd()));
            }
        }
        // 80-bit extended sample rates.
        int[] exponents = {0, 1, 0x3FFE, 0x3FFF, 0x400B, 0x400E, 0x401D, 0x401E, 0x401F, 0x403E, 0x407E, 0x407F,
            0x4080, 0x43FE, 0x43FF, 0x4400, 0x3C01, 0x3C00, 0x3BCD, 0x3BCC, 0x3BCB, 0x3F81, 0x3F80, 0x3F6A, 0x3F69,
            0x7FFE, 0x7FFF, 0x8000, 0x8001, 0xBFFF, 0xC00E, 0xFFFE, 0xFFFF};
        long[][] mantissas = {{0, 0}, {0x80000000L, 0}, {0xC0000000L, 0}, {0xFFFFFFFFL, 0xFFFFFFFFL}, {0, 1},
            {0x80000000L, 1}, {0x80000080L, 0}, {0x800000FFL, 0xFFFFFFFFL}, {0x80000100L, 0}, {0x80000080L, 1},
            {1, 0}, {0x7FFFFFFFL, 0x80000000L}, {0xFFFFFF80L, 0}, {0xFFFFFF7FL, 0xFFFFFFFFL}};
        for (int exponent : exponents) {
            for (long[] mantissa : mantissas) {
                audioCase(vectors, "aiff-rate/" + exponent + "/" + mantissa[0] + "/" + mantissa[1],
                    aiff("AIFF", comm(false, 1, 16, extended(exponent, mantissa[0], mantissa[1]), "NONE"), ssnd()));
            }
        }

        // MIDI through the audio chain.
        audioCase(vectors, "midi/rich", richFile(0x01E0));
        audioCase(vectors, "midi/short-header", concat(header(5, 0, 1, 0x60, 0), mtrk(richTrack())));
        audioCase(vectors, "midi/bad-format", concat(header(6, 2, 1, 0x60, 0), mtrk(richTrack())));
        audioCase(vectors, "midi/cut", java.util.Arrays.copyOf(richFile(0x60), 30));
        audioCase(vectors, "midi/foreign-past", concat(header(6, 0, 1, 0x60, 0), chunk("XFIH", 100, new byte[2])));

        // Written by AudioSystem.write, and every truncation of one of each type.
        AudioFormat.Encoding[] encodingList = {AudioFormat.Encoding.PCM_SIGNED, AudioFormat.Encoding.PCM_UNSIGNED,
            AudioFormat.Encoding.ULAW, AudioFormat.Encoding.ALAW, AudioFormat.Encoding.PCM_FLOAT};
        AudioFileFormat.Type[] types = {AudioFileFormat.Type.WAVE, AudioFileFormat.Type.AU, AudioFileFormat.Type.AIFF,
            AudioFileFormat.Type.AIFC};
        List<byte[]> truncate = new ArrayList<>();
        for (AudioFileFormat.Type type : types) {
            for (AudioFormat.Encoding encoding : encodingList) {
                for (int bits : new int[] {8, 16, 24, 32, 64}) {
                    for (int channels = 1; channels <= 3; channels++) {
                        byte[] written = write(type, encoding, bits, channels, 22050f);
                        if (written == null) {
                            continue;
                        }
                        String id = type + "/" + encoding + "/" + bits + "/" + channels;
                        audioCase(vectors, "written/" + id, written);
                        if (channels == 2) {
                            truncate.add(written);
                            for (int cut = 0; cut < Math.min(written.length, 80); cut++) {
                                audioCase(vectors, "written-cut/" + id + "/" + cut, java.util.Arrays.copyOf(written, cut));
                            }
                        }
                    }
                }
            }
        }
        // Every truncation of hand-built files of each family.
        byte[][] families = {
            wave(leChunk("LIST", new Bytes().s("INFO").s("ISFT").le32(3).s("ab").b(0, 0).get()),
                leChunk("fmt ", extensible(2, 48000, 4, 16, 22, 16, 3, 1, true)), leChunk("data", SAMPLES)),
            wave(leChunk("fmt ", fmt(3, 2, 48000, 8, 32)), leChunk("fact", new byte[] {1, 0, 0, 0}), leChunk("data", SAMPLES)),
            wave(leChunk("fmt ", new Bytes().all(fmt(7, 1, 8000, 1, 8)).le16(0).get()), leChunk("fact", new byte[] {1, 0, 0, 0}),
                leChunk("data", SAMPLES)),
            new Bytes().s(".snd").i32(32).i32(8).i32(27).i32(8000).i32(2).s("note").i32(0).all(SAMPLES).get(),
            aiff("AIFC", chunk("FVER", 4, new byte[] {(byte) 0xA2, (byte) 0x80, 0x51, 0x40}),
                comm(true, 2, 16, extended(0x400E, 0xAC440000L, 0), "ulaw"), ssnd()),
            aiff("AIFF", comm(false, 1, 12, extended(0x400D, 0xBB800000L, 0), ""), ssnd())};
        for (int family = 0; family < families.length; family++) {
            byte[] file = families[family];
            for (int cut = 0; cut <= file.length; cut++) {
                audioCase(vectors, "cut/" + family + "/" + cut, java.util.Arrays.copyOf(file, cut));
            }
        }

        audioCase(vectors, "empty", new byte[0]);
        audioCase(vectors, "garbage", "hello, world, this is not audio".getBytes(StandardCharsets.ISO_8859_1));
    }

    static byte[] write(AudioFileFormat.Type type, AudioFormat.Encoding encoding, int bits, int channels, float rate) {
        try {
            int frame = ((bits + 7) / 8) * channels;
            AudioFormat format = new AudioFormat(encoding, rate, bits, channels, frame, rate, true);
            byte[] samples = new byte[frame * 4];
            for (int index = 0; index < samples.length; index++) {
                samples[index] = (byte) (index * 37);
            }
            AudioInputStream stream = new AudioInputStream(new java.io.ByteArrayInputStream(samples), format, 4);
            ByteArrayOutputStream out = new ByteArrayOutputStream();
            AudioSystem.write(stream, type, out);
            return out.toByteArray();
        } catch (Exception | Error unsupported) {
            return null;
        }
    }

    static byte[] extended(int exponent, long high, long low) {
        return new Bytes().i16(exponent).i32((int) high).i32((int) low).get();
    }

    static byte[] comm(boolean aifc, int channels, int bits, byte[] rate, String compression) {
        Bytes body = new Bytes().i16(channels).i32(4).i16(bits).all(rate);
        if (aifc) {
            body.s((compression + "    ").substring(0, 4)).b(0);
        }
        byte[] bytes = body.get();
        return chunk("COMM", bytes.length, bytes);
    }

    static byte[] ssnd() {
        return chunk("SSND", 16, new Bytes().i32(0).i32(0).all(SAMPLES).get());
    }

    static byte[] aiff(String form, byte[]... chunks) {
        Bytes body = new Bytes().s(form);
        for (byte[] chunk : chunks) {
            body.all(chunk);
        }
        byte[] inner = body.get();
        return new Bytes().s("FORM").i32(inner.length).all(inner).get();
    }

    static void audioFuzz(Vectors vectors, SplittableRandom random, int count) {
        for (int index = 0; index < count; index++) {
            byte[] data = mutate(randomAudio(random), random);
            audioCase(vectors, "fuzz/" + index, data);
        }
    }

    static byte[] randomAudio(SplittableRandom random) {
        switch (random.nextInt(7)) {
            case 0, 1 -> {
                List<byte[]> chunks = new ArrayList<>();
                int tag = new int[] {1, 3, 6, 7, 0xFFFE, 0xFFFE, random.nextInt(0x10000)}[random.nextInt(7)];
                int bits = new int[] {8, 16, 24, 32, 0, random.nextInt(0x10000)}[random.nextInt(6)];
                int channels = random.nextInt(8) == 0 ? random.nextInt(0x10000) : random.nextInt(1, 7);
                long rate = random.nextInt(4) == 0 ? random.nextLong(0x100000000L) : new long[] {8000, 22050, 44100, 48000}[random.nextInt(4)];
                int align = random.nextInt(8) == 0 ? random.nextInt(3) : channels * Math.max(1, bits / 8);
                byte[] format;
                if (tag == 0xFFFE) {
                    int valid = random.nextInt(4) == 0 ? random.nextInt(0x10000) : bits - random.nextInt(2);
                    long mask = random.nextInt(3) == 0 ? random.nextLong(0x100000000L) : (1L << channels) - 1;
                    int guid = random.nextInt(4) == 0 ? random.nextInt(8) : random.nextBoolean() ? 1 : 3;
                    int extension = random.nextInt(8) == 0 ? random.nextInt(30) : 22;
                    format = extensible(channels, rate, align, bits, extension, valid, mask, guid, random.nextInt(10) != 0);
                } else {
                    format = fmt(tag, channels, rate, align, bits);
                    if (random.nextInt(4) == 0) {
                        format = concat(format, new byte[random.nextInt(1, 5)]);
                    }
                }
                if (random.nextInt(4) == 0) {
                    chunks.add(leChunk(random.nextBoolean() ? "LIST" : "junk", new byte[random.nextInt(7)]));
                }
                chunks.add(leChunk("fmt ", format));
                if (random.nextInt(4) == 0) {
                    chunks.add(leChunk("fact", new byte[random.nextInt(5)]));
                }
                if (random.nextInt(6) == 0) {
                    chunks.add(new byte[random.nextInt(1, 3)]);
                }
                chunks.add(leChunk("data", SAMPLES));
                long size = random.nextInt(8) == 0 ? random.nextLong(0x100000000L) : -1;
                return riff(size, "WAVE", chunks.toArray(new byte[0][]));
            }
            case 2 -> {
                int headerSize = random.nextInt(5) == 0 ? random.nextInt(-2, 40) : 24 + 4 * random.nextInt(3);
                int encoding = random.nextInt(5) == 0 ? random.nextInt(-1, 30) : new int[] {1, 2, 3, 4, 5, 6, 7, 27}[random.nextInt(8)];
                int rate = random.nextInt(5) == 0 ? random.nextInt() : 8000;
                int channels = random.nextInt(5) == 0 ? random.nextInt() : random.nextInt(1, 4);
                return new Bytes().s(".snd").i32(headerSize).i32(random.nextInt(-1, 64)).i32(encoding).i32(rate).i32(channels)
                    .zeros(Math.max(0, Math.min(headerSize, 40) - 24)).all(SAMPLES).get();
            }
            case 3, 4 -> {
                boolean aifc = random.nextBoolean();
                int channels = random.nextInt(8) == 0 ? random.nextInt(0x10000) : random.nextInt(1, 4);
                int bits = random.nextInt(8) == 0 ? random.nextInt(0x10000) : random.nextInt(1, 33);
                byte[] rate = random.nextInt(4) == 0
                    ? extended(random.nextInt(0x10000), random.nextLong(0x100000000L), random.nextLong(0x100000000L))
                    : extended(0x3FFF + random.nextInt(10, 20), 0x80000000L | random.nextLong(0x80000000L), 0);
                String compression = new String[] {"NONE", "ulaw", "sowt", "NONE"}[random.nextInt(4)];
                List<byte[]> chunks = new ArrayList<>();
                if (random.nextInt(4) == 0) {
                    chunks.add(chunk("FVER", 4, new byte[4]));
                }
                chunks.add(comm(aifc, channels, bits, rate, compression));
                if (random.nextInt(5) == 0) {
                    chunks.add(chunk("NAME", 3, "abc".getBytes(StandardCharsets.ISO_8859_1)));
                }
                chunks.add(ssnd());
                return aiff(aifc ? "AIFC" : "AIFF", chunks.toArray(new byte[0][]));
            }
            case 5 -> {
                return randomMidi(random);
            }
            default -> {
                byte[] bytes = new byte[random.nextInt(0, 48)];
                for (int index = 0; index < bytes.length; index++) {
                    bytes[index] = (byte) random.nextInt(256);
                }
                String[] magics = {"RIFF", ".snd", "FORM", "MThd", ""};
                byte[] magic = magics[random.nextInt(magics.length)].getBytes(StandardCharsets.ISO_8859_1);
                System.arraycopy(magic, 0, bytes, 0, Math.min(magic.length, bytes.length));
                return bytes;
            }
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
