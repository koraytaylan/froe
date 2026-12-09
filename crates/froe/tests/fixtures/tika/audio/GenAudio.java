import java.io.*;
import java.nio.*;
import java.nio.file.*;
import java.util.*;
import javax.sound.midi.*;
import javax.sound.sampled.*;

/**
 * Writes the AudioParser corpus: files the image's own javax.sound writers
 * produce (WAVE, AIFF, AU), hand-built headers covering every branch of the
 * JDK's WaveFileReader, WaveFloatFileReader, WaveExtensibleFileReader,
 * AiffFileReader, AuFileReader and SoftMidiAudioFileReader, Standard MIDI
 * files, garbage, and truncated or mutated copies, all from fixed seeds.
 *
 * usage: java GenAudio <out dir>
 */
public class GenAudio {
    static final String[] TYPES = {"audio/basic", "audio/vnd.wave", "audio/x-aiff"};
    static Random rnd = new Random(20261209L);
    static Path out;
    static int count = 0;
    static List<byte[]> valid = new ArrayList<>();

    public static void main(String[] args) throws Exception {
        out = Paths.get(args[0]);
        Files.createDirectories(out);
        written();
        handWave();
        handAiff();
        handAu();
        midi();
        garbage();
        List<byte[]> seeds = new ArrayList<>(valid);
        for (int i = 0; i < 260; i++) {
            byte[] seed = seeds.get(rnd.nextInt(seeds.size()));
            emit(Mutate.mutate(seed, rnd), false);
        }
        System.out.println("wrote " + count);
    }

    static void emit(byte[] data, boolean keep) throws IOException {
        if (data.length == 0) return;
        if (keep) valid.add(data);
        String name = String.format("%04d", count++);
        Files.write(out.resolve(name + ".bin"), data);
        Files.write(out.resolve(name + ".type"), TYPES[count % 3].getBytes("US-ASCII"));
    }

    static void written() throws Exception {
        AudioFormat.Encoding[] encodings = {
            AudioFormat.Encoding.PCM_SIGNED, AudioFormat.Encoding.PCM_UNSIGNED,
            AudioFormat.Encoding.ULAW, AudioFormat.Encoding.ALAW, AudioFormat.Encoding.PCM_FLOAT};
        int[] bitsList = {8, 16, 24, 32, 64};
        float[] rates = {8000f, 11025f, 22050f, 44100f, 48000f, 96000f};
        AudioFileFormat.Type[] types = {AudioFileFormat.Type.WAVE, AudioFileFormat.Type.AIFF,
            AudioFileFormat.Type.AU, AudioFileFormat.Type.AIFC};
        for (AudioFileFormat.Type type : types) {
            for (AudioFormat.Encoding enc : encodings) {
                for (int bits : bitsList) {
                    for (int channels = 1; channels <= 3; channels++) {
                        if (rnd.nextInt(3) != 0) continue;
                        float rate = rates[rnd.nextInt(rates.length)];
                        int frameSize = (bits + 7) / 8 * channels;
                        AudioFormat format = new AudioFormat(enc, rate, bits, channels, frameSize, rate,
                            rnd.nextBoolean());
                        int frames = rnd.nextInt(200);
                        byte[] samples = new byte[frames * frameSize];
                        rnd.nextBytes(samples);
                        AudioInputStream ais = new AudioInputStream(new ByteArrayInputStream(samples), format, frames);
                        ByteArrayOutputStream bos = new ByteArrayOutputStream();
                        try {
                            AudioSystem.write(ais, type, bos);
                        } catch (IllegalArgumentException | IOException e) {
                            continue;
                        }
                        emit(bos.toByteArray(), true);
                    }
                }
            }
        }
    }

    static ByteBuffer le(int n) { return ByteBuffer.allocate(n).order(ByteOrder.LITTLE_ENDIAN); }
    static ByteBuffer be(int n) { return ByteBuffer.allocate(n).order(ByteOrder.BIG_ENDIAN); }

    static byte[] chunk(String id, byte[] body, boolean pad, int sizeOverride) {
        ByteBuffer b = le(8 + body.length + (pad && body.length % 2 == 1 ? 1 : 0));
        b.put(id.getBytes()).putInt(sizeOverride == -1 ? body.length : sizeOverride).put(body);
        return b.array();
    }

    static byte[] cat(byte[]... parts) {
        ByteArrayOutputStream bos = new ByteArrayOutputStream();
        for (byte[] p : parts) bos.write(p, 0, p.length);
        return bos.toByteArray();
    }

    static byte[] riff(int sizeField, byte[]... chunks) {
        byte[] body = cat(chunks);
        ByteBuffer b = le(12 + body.length);
        b.put("RIFF".getBytes()).putInt(sizeField == -1 ? body.length + 4 : sizeField).put("WAVE".getBytes()).put(body);
        return b.array();
    }

    static byte[] fmt(int tag, int channels, int rate, int blockAlign, int bits, byte[] extra) {
        ByteBuffer b = le(16 + extra.length);
        b.putShort((short) tag).putShort((short) channels).putInt(rate).putInt(rate * Math.max(blockAlign, 1))
            .putShort((short) blockAlign).putShort((short) bits).put(extra);
        return b.array();
    }

    static byte[] extensible(int validBits, int mask, int guidFirst, int cb) {
        ByteBuffer b = le(24);
        b.putShort((short) cb).putShort((short) validBits).putInt(mask).putInt(guidFirst)
            .putShort((short) 0).putShort((short) 0x10)
            .put(new byte[]{(byte) 0x80, 0, 0, (byte) 0xaa, 0, 0x38, (byte) 0x9b, 0x71});
        return b.array();
    }

    static byte[] random(int n) { byte[] b = new byte[n]; rnd.nextBytes(b); return b; }

    static void handWave() throws IOException {
        int[] tags = {1, 3, 6, 7, 2, 0xFFFE, 0x55, 0};
        for (int i = 0; i < 110; i++) {
            int tag = i % 3 == 0 ? 0xFFFE : tags[rnd.nextInt(tags.length)];
            int channels = rnd.nextInt(10) == 0 ? rnd.nextInt(70000) - 2 : 1 + rnd.nextInt(8);
            int bits = new int[]{8, 16, 24, 32, 64, 12, 0, 20}[rnd.nextInt(8)];
            int blockAlign = rnd.nextInt(8) == 0 ? 0 : (bits + 7) / 8 * Math.max(channels, 1);
            int rate = rnd.nextInt(8) == 0 ? rnd.nextInt() : new int[]{8000, 44100, 48000, 0}[rnd.nextInt(4)];
            byte[] extra = new byte[0];
            if (tag == 0xFFFE || rnd.nextInt(5) == 0) {
                int validBits = rnd.nextInt(4) == 0 ? bits + 1 : bits;
                int mask = new int[]{0, 3, 0x3F, -1, 0x40000}[rnd.nextInt(5)];
                int guid = new int[]{1, 3, 2}[rnd.nextInt(3)];
                int cb = rnd.nextInt(6) == 0 ? 20 : 22;
                extra = extensible(validBits, mask, guid, cb);
            } else if (rnd.nextBoolean()) {
                extra = new byte[]{0, 0};
            }
            byte[] fmtChunk = chunk("fmt ", fmt(tag, channels, rate, blockAlign, bits, extra), true, -1);
            byte[] data = chunk("data", random(rnd.nextInt(64)), true, rnd.nextInt(6) == 0 ? 0x7FFFFFF9 : -1);
            List<byte[]> chunks = new ArrayList<>();
            if (rnd.nextInt(3) == 0) chunks.add(chunk("LIST", rnd.nextInt(5) == 0 ? random(rnd.nextInt(4)) : cat("INFO".getBytes(), random(rnd.nextInt(9))), rnd.nextBoolean(), -1));
            if (rnd.nextInt(4) == 0) chunks.add(chunk("fact", new byte[]{1, 0, 0, 0}, true, -1));
            if (rnd.nextInt(6) == 0) {
                chunks.add(data);
                chunks.add(fmtChunk);
            } else {
                chunks.add(fmtChunk);
                if (rnd.nextInt(5) == 0) chunks.add(chunk("junk", random(rnd.nextInt(5)), rnd.nextBoolean(), -1));
                if (rnd.nextInt(8) != 0) chunks.add(data);
            }
            int size = rnd.nextInt(6) == 0 ? (rnd.nextBoolean() ? 0 : rnd.nextInt()) : -1;
            byte[] file = riff(size, chunks.toArray(new byte[0][]));
            if (rnd.nextInt(8) == 0) file = cat(new byte[rnd.nextInt(3) + 1], file);
            emit(file, true);
        }
    }

    static byte[] ieeeExtended(double value) {
        ByteBuffer b = be(10);
        if (value == 0) return b.array();
        int exp = Math.getExponent(value);
        long mant = (long) (value / Math.pow(2, exp - 63));
        b.putShort((short) (exp + 16383)).putLong(mant);
        return b.array();
    }

    static byte[] beChunk(String id, byte[] body, int sizeOverride) {
        ByteBuffer b = be(8 + body.length + body.length % 2);
        b.put(id.getBytes()).putInt(sizeOverride == -1 ? body.length : sizeOverride).put(body);
        return b.array();
    }

    static void handAiff() throws IOException {
        for (int i = 0; i < 50; i++) {
            boolean aifc = rnd.nextBoolean();
            int channels = rnd.nextInt(10) == 0 ? 0 : 1 + rnd.nextInt(6);
            int bits = rnd.nextInt(8) == 0 ? new int[]{0, 33, 40}[rnd.nextInt(3)] : 1 + rnd.nextInt(32);
            double rate = new double[]{8000, 44100, 22050.5, 0, 1e300, 96000}[rnd.nextInt(6)];
            ByteBuffer comm = be(aifc ? 24 : 18);
            comm.putShort((short) channels).putInt(rnd.nextInt(5000)).putShort((short) bits);
            byte[] ext = ieeeExtended(rate);
            if (rnd.nextInt(10) == 0) ext[0] = 0x7F;
            if (rnd.nextInt(10) == 0) ext[0] |= (byte) 0x80;
            comm.put(ext);
            if (aifc) {
                String enc = new String[]{"NONE", "ulaw", "ima4", "sowt"}[rnd.nextInt(4)];
                comm.put(enc.getBytes()).putShort((short) 0);
            }
            byte[] commBody = comm.array();
            int commSize = rnd.nextInt(8) == 0 ? commBody.length - 4 : -1;
            if (rnd.nextInt(6) == 0) commBody = Arrays.copyOf(commBody, commBody.length + 3);
            List<byte[]> chunks = new ArrayList<>();
            if (aifc || rnd.nextInt(5) == 0) chunks.add(beChunk("FVER", new byte[]{(byte) 0xA2, (byte) 0x80, 0x51, 0x40}, -1));
            if (rnd.nextInt(4) == 0) chunks.add(beChunk("NAME", random(rnd.nextInt(7)), -1));
            if (rnd.nextInt(8) != 0) chunks.add(beChunk("COMM", commBody, commSize));
            if (rnd.nextInt(5) == 0) chunks.add(beChunk("ANNO", random(rnd.nextInt(7)), rnd.nextInt(5) == 0 ? -5 : -1));
            if (rnd.nextInt(8) != 0) {
                ByteBuffer ssnd = be(8 + rnd.nextInt(30));
                ssnd.putInt(0).putInt(0);
                chunks.add(beChunk("SSND", ssnd.array(), -1));
            }
            byte[] body = cat(chunks.toArray(new byte[0][]));
            ByteBuffer file = be(12 + body.length);
            int size = rnd.nextInt(6) == 0 ? (rnd.nextBoolean() ? 0 : -3) : body.length + 4;
            file.put("FORM".getBytes()).putInt(size).put((aifc ? "AIFC" : rnd.nextInt(10) == 0 ? "XXXX" : "AIFF").getBytes()).put(body);
            emit(file.array(), true);
        }
    }

    static void handAu() throws IOException {
        int[] types = {1, 2, 3, 4, 5, 6, 7, 27, 23, 0, 99};
        for (int i = 0; i < 45; i++) {
            int header = rnd.nextInt(6) == 0 ? new int[]{0, 23, 100000}[rnd.nextInt(3)] : 24 + rnd.nextInt(3) * 4;
            int dataSize = rnd.nextInt(5) == 0 ? -1 : rnd.nextInt(400);
            int type = types[rnd.nextInt(types.length)];
            int rate = rnd.nextInt(8) == 0 ? new int[]{0, -8000}[rnd.nextInt(2)] : new int[]{8000, 44100}[rnd.nextInt(2)];
            int channels = rnd.nextInt(8) == 0 ? new int[]{0, -1, Integer.MAX_VALUE, 0x40000000}[rnd.nextInt(4)] : 1 + rnd.nextInt(4);
            int annotation = Math.max(0, Math.min(header - 24, 16));
            ByteBuffer b = be(24 + annotation + rnd.nextInt(40));
            b.put(".snd".getBytes()).putInt(header).putInt(dataSize).putInt(type).putInt(rate).putInt(channels);
            emit(b.array(), true);
        }
    }

    static void midi() throws Exception {
        for (int i = 0; i < 25; i++) {
            float division = new float[]{Sequence.PPQ, Sequence.SMPTE_24, Sequence.SMPTE_25,
                Sequence.SMPTE_30DROP, Sequence.SMPTE_30}[rnd.nextInt(5)];
            Sequence seq = new Sequence(division, 1 + rnd.nextInt(480));
            int tracks = 1 + rnd.nextInt(3);
            for (int t = 0; t < tracks; t++) {
                Track track = seq.createTrack();
                long tick = 0;
                for (int e = 0; e < rnd.nextInt(10); e++) {
                    tick += rnd.nextInt(500);
                    if (rnd.nextBoolean()) {
                        byte[] text = ("event " + e).getBytes("ISO-8859-1");
                        track.add(new MidiEvent(new MetaMessage(1 + rnd.nextInt(7), text, text.length), tick));
                    } else if (rnd.nextInt(4) == 0) {
                        track.add(new MidiEvent(new MetaMessage(0x51, new byte[]{7, (byte) 0xA1, 0x20}, 3), tick));
                    } else {
                        track.add(new MidiEvent(new ShortMessage(ShortMessage.NOTE_ON, rnd.nextInt(16), rnd.nextInt(128), rnd.nextInt(128)), tick));
                    }
                }
            }
            ByteArrayOutputStream bos = new ByteArrayOutputStream();
            MidiSystem.write(seq, tracks == 1 && rnd.nextBoolean() ? 0 : 1, bos);
            byte[] file = bos.toByteArray();
            if (rnd.nextInt(5) == 0) {
                // header length other than 6
                ByteBuffer.wrap(file).putInt(4, new int[]{4, 8, 0}[rnd.nextInt(3)]);
            }
            emit(file, true);
        }
    }

    static void garbage() throws IOException {
        emit("hello garbage\n".getBytes(), false);
        for (String magic : new String[]{"RIFF", "FORM", ".snd", "MThd", "RIFX"}) {
            for (int len = 1; len <= 12; len += 3) {
                emit(cat(magic.getBytes(), random(len)), false);
            }
        }
        for (int i = 0; i < 10; i++) emit(random(1 + rnd.nextInt(300)), false);
    }
}
