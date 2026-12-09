import java.io.*;
import java.nio.*;
import java.nio.file.*;
import java.util.*;
import javax.sound.midi.*;

/**
 * Writes the MidiParser corpus: Standard MIDI files the image's own
 * MidiSystem.write produces (type 0 and 1, PPQ and SMPTE, text, lyric and
 * other meta events with ISO-8859-1 bytes, tempo, sysex), hand-built raw
 * files covering StandardMidiFileReader's branches (header lengths, file
 * types, track counts, foreign chunks, negative or overlong track lengths,
 * running status, variable-length quantities that overflow, invalid status
 * and meta types, missing end of track), garbage, and truncated or mutated
 * copies, all from fixed seeds.
 *
 * usage: java GenMidi <out dir>
 */
public class GenMidi {
    static final String[] TYPES = {"audio/midi", "application/x-midi"};
    static Random rnd = new Random(20261210L);
    static Path out;
    static int count = 0;
    static List<byte[]> valid = new ArrayList<>();

    public static void main(String[] args) throws Exception {
        out = Paths.get(args[0]);
        Files.createDirectories(out);
        written();
        raw();
        garbage();
        List<byte[]> seeds = new ArrayList<>(valid);
        for (int i = 0; i < 260; i++) {
            emit(Mutate.mutate(seeds.get(rnd.nextInt(seeds.size())), rnd), false);
        }
        System.out.println("wrote " + count);
    }

    static void emit(byte[] data, boolean keep) throws IOException {
        if (data.length == 0) return;
        if (keep) valid.add(data);
        String name = String.format("%04d", count++);
        Files.write(out.resolve(name + ".bin"), data);
        Files.write(out.resolve(name + ".type"), TYPES[count % 2].getBytes("US-ASCII"));
    }

    static byte[] text() {
        int kind = rnd.nextInt(5);
        StringBuilder sb = new StringBuilder();
        int n = rnd.nextInt(kind == 0 ? 3 : 24);
        for (int i = 0; i < n; i++) {
            switch (kind) {
                case 1: sb.append((char) (0x20 + rnd.nextInt(0x5f))); break;
                case 2: sb.append((char) rnd.nextInt(256)); break;
                case 3: sb.append("Lyric ").append(i).append(rnd.nextBoolean() ? "\r\n" : " "); break;
                default: sb.append((char) ('a' + rnd.nextInt(26)));
            }
        }
        try {
            return sb.toString().getBytes("ISO-8859-1");
        } catch (UnsupportedEncodingException e) {
            throw new RuntimeException(e);
        }
    }

    static void written() throws Exception {
        for (int i = 0; i < 140; i++) {
            float division = new float[]{Sequence.PPQ, Sequence.PPQ, Sequence.SMPTE_24, Sequence.SMPTE_25,
                Sequence.SMPTE_30DROP, Sequence.SMPTE_30}[rnd.nextInt(6)];
            Sequence seq = new Sequence(division, 1 + rnd.nextInt(division == Sequence.PPQ ? 960 : 120));
            int tracks = rnd.nextInt(5);
            for (int t = 0; t < tracks; t++) {
                Track track = seq.createTrack();
                long tick = 0;
                int events = rnd.nextInt(14);
                for (int e = 0; e < events; e++) {
                    if (rnd.nextInt(3) != 0) tick += rnd.nextInt(rnd.nextInt(10) == 0 ? 100000 : 400);
                    long at = rnd.nextInt(8) == 0 ? Math.max(0, tick - rnd.nextInt(500)) : tick;
                    int kind = rnd.nextInt(10);
                    MidiMessage message;
                    if (kind < 5) {
                        int type = rnd.nextInt(6) == 0 ? rnd.nextInt(128) : 1 + rnd.nextInt(15);
                        if (type == 0x2F) type = 5;
                        byte[] data = text();
                        message = new MetaMessage(type, data, data.length);
                    } else if (kind == 5) {
                        message = new MetaMessage(0x51, new byte[]{7, (byte) 0xA1, 0x20}, 3);
                    } else if (kind == 6) {
                        byte[] data = new byte[1 + rnd.nextInt(6)];
                        rnd.nextBytes(data);
                        data[0] = (byte) 0xF0;
                        message = new SysexMessage(data, data.length);
                    } else {
                        int[] commands = {0x80, 0x90, 0xA0, 0xB0, 0xC0, 0xD0, 0xE0};
                        message = new ShortMessage(commands[rnd.nextInt(commands.length)], rnd.nextInt(16),
                            rnd.nextInt(128), rnd.nextInt(128));
                    }
                    track.add(new MidiEvent(message, at));
                }
            }
            int[] fileTypes = MidiSystem.getMidiFileTypes(seq);
            if (fileTypes.length == 0) continue;
            int type = fileTypes[rnd.nextInt(fileTypes.length)];
            ByteArrayOutputStream bos = new ByteArrayOutputStream();
            try {
                MidiSystem.write(seq, type, bos);
            } catch (IllegalArgumentException e) {
                continue;
            }
            emit(bos.toByteArray(), true);
        }
    }

    static void varInt(ByteArrayOutputStream o, long v) {
        int shift = 63;
        while (shift > 0 && (v & (0x7FL << shift)) == 0) shift -= 7;
        while (shift > 0) {
            o.write((int) (((v & (0x7FL << shift)) >> shift) | 0x80));
            shift -= 7;
        }
        o.write((int) (v & 0x7F));
    }

    static byte[] track() {
        ByteArrayOutputStream o = new ByteArrayOutputStream();
        int events = rnd.nextInt(12);
        boolean running = false;
        for (int e = 0; e < events; e++) {
            int delta = rnd.nextInt(5);
            if (delta == 0) {
                // an over-long quantity: ten continuation bytes overflow the tick
                for (int k = 0; k < 9 + rnd.nextInt(3); k++) o.write(0x80 | rnd.nextInt(128));
                o.write(rnd.nextInt(128));
            } else {
                varInt(o, rnd.nextInt(delta == 1 ? 300000 : 200));
            }
            int kind = rnd.nextInt(12);
            if (kind < 5) {
                o.write(0xFF);
                int type = rnd.nextInt(15) == 0 ? 0x80 + rnd.nextInt(128) : rnd.nextInt(10) == 0 ? rnd.nextInt(128) : 1 + rnd.nextInt(15);
                o.write(type);
                byte[] data = text();
                int len = rnd.nextInt(20) == 0 ? data.length + 50 : data.length;
                varInt(o, len);
                o.write(data, 0, data.length);
                running = false;
            } else if (kind == 5) {
                o.write(rnd.nextBoolean() ? 0xF0 : 0xF7);
                byte[] data = new byte[rnd.nextInt(5)];
                rnd.nextBytes(data);
                varInt(o, rnd.nextInt(20) == 0 ? 99 : data.length);
                o.write(data, 0, data.length);
            } else if (kind == 6 && running) {
                o.write(rnd.nextInt(128));
                o.write(rnd.nextInt(128));
            } else if (kind == 7 && rnd.nextInt(3) == 0) {
                o.write(new int[]{0xF1, 0xF4, 0xF8, 0xFE, 0x40}[rnd.nextInt(5)]);
            } else if (kind == 8) {
                o.write(0xFF);
                o.write(0x2F);
                o.write(rnd.nextInt(4) == 0 ? 1 : 0);
                if (rnd.nextBoolean()) o.write(0);
            } else {
                int status = (0x80 + rnd.nextInt(7) * 0x10) | rnd.nextInt(16);
                o.write(status);
                o.write(rnd.nextInt(128));
                if ((status & 0xF0) != 0xC0 && (status & 0xF0) != 0xD0) o.write(rnd.nextInt(128));
                running = true;
            }
        }
        if (rnd.nextInt(4) != 0) {
            o.write(0);
            o.write(0xFF);
            o.write(0x2F);
            o.write(0);
        }
        return o.toByteArray();
    }

    static void raw() throws IOException {
        for (int i = 0; i < 150; i++) {
            ByteArrayOutputStream o = new ByteArrayOutputStream();
            DataOutputStream d = new DataOutputStream(o);
            int tracks = rnd.nextInt(4);
            d.writeBytes("MThd");
            int headerLength = rnd.nextInt(8) == 0 ? new int[]{0, 4, 5, 8, 10}[rnd.nextInt(5)] : 6;
            d.writeInt(headerLength);
            d.writeShort(rnd.nextInt(10) == 0 ? new int[]{2, 3, -1}[rnd.nextInt(3)] : rnd.nextInt(2));
            d.writeShort(rnd.nextInt(10) == 0 ? new int[]{-1, 0, 9}[rnd.nextInt(3)] : tracks);
            int timing;
            switch (rnd.nextInt(8)) {
                case 0: timing = ((-new int[]{24, 25, 29, 30, 31, 0}[rnd.nextInt(6)]) << 8) | rnd.nextInt(256); break;
                case 1: timing = 0; break;
                default: timing = 1 + rnd.nextInt(0x7FFF);
            }
            d.writeShort(timing);
            for (int k = 6; k < headerLength; k++) d.write(0x55);
            for (int t = 0; t < tracks; t++) {
                if (rnd.nextInt(8) == 0) {
                    byte[] junk = new byte[rnd.nextInt(6)];
                    d.writeBytes("XFIH");
                    d.writeInt(junk.length);
                    d.write(junk);
                }
                byte[] body = track();
                d.writeBytes("MTrk");
                int len = body.length;
                switch (rnd.nextInt(14)) {
                    case 0: len = -1; break;
                    case 1: len = body.length + 20; break;
                    case 2: len = Math.max(0, body.length - 3); break;
                    default:
                }
                d.writeInt(len);
                d.write(body);
            }
            emit(o.toByteArray(), true);
        }
    }

    static void garbage() throws IOException {
        emit("hello garbage\n".getBytes(), false);
        byte[] head = {'M', 'T', 'h', 'd', 0, 0, 0, 6, 0, 1, 0, 1, 0, 96, 'M', 'T', 'r', 'k', 0, 0, 0, 4, 0, (byte) 0xFF, 0x2F, 0};
        for (int len = 1; len <= head.length; len++) emit(Arrays.copyOf(head, len), false);
        for (int i = 0; i < 8; i++) {
            byte[] b = new byte[1 + rnd.nextInt(100)];
            rnd.nextBytes(b);
            emit(b, false);
        }
    }
}
