// WP15 probe: the image's JPEG reader (javax.imageio) as PDFBox 2.0.35's
// DCTFilter drives it, over hand-built and seeded-fuzzed JPEG streams
// (docs/clean-room/spec-java-imageio-jpeg.md).
//
// Public API only (process.md §2.1.5): ImageIO, ImageReader, ImageWriter,
// ImageInputStream, IIOMetadata trees, Raster/BufferedImage and
// ICC_Profile/ColorSpace. The DCTFilter steps are re-stated from PDFBox's
// Apache-2.0 source.
//
//   java ImageioJpegProbe.java                    hand-built cases
//   java ImageioJpegProbe.java steps              reader call sequences
//   java ImageioJpegProbe.java fuzz SEED COUNT    seeded mutations
//   java ImageioJpegProbe.java explore STEPS HEX|@FILE...   ad-hoc runs
//
// A case's input is the hex of a base stream (case `base/NAME`) or
// `@NAME` followed by edits applied in order: `;tN` keep N bytes, `;xP,V`
// XOR byte P with hex V, `;iP,HEX` insert bytes at P, `;dP,N` delete N
// bytes at P, `;pHEX` prepend, `;aHEX` append. A decode's result is
// `OK:<length>:<md5>` of the bytes DCTFilter writes; a thrown exception is
// its class and message. A `steps/...` case runs reader calls one after
// another and reports each outcome with the stream position after it.
//
// Written clean-room; no JDK or prior-port source consulted.

import java.awt.Point;
import java.awt.Transparency;
import java.awt.color.CMMException;
import java.awt.color.ColorSpace;
import java.awt.color.ICC_Profile;
import java.awt.image.BufferedImage;
import java.awt.image.ComponentColorModel;
import java.awt.image.DataBuffer;
import java.awt.image.DataBufferByte;
import java.awt.image.Raster;
import java.awt.image.WritableRaster;
import java.io.BufferedWriter;
import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.OutputStreamWriter;
import java.io.UncheckedIOException;
import java.io.Writer;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.util.ArrayList;
import java.util.Iterator;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.SplittableRandom;
import javax.imageio.IIOException;
import javax.imageio.IIOImage;
import javax.imageio.ImageIO;
import javax.imageio.ImageReader;
import javax.imageio.ImageWriteParam;
import javax.imageio.ImageWriter;
import javax.imageio.metadata.IIOMetadata;
import javax.imageio.metadata.IIOMetadataNode;
import javax.imageio.stream.ImageInputStream;
import javax.imageio.stream.MemoryCacheImageOutputStream;
import org.w3c.dom.Element;
import org.w3c.dom.Node;
import org.w3c.dom.NodeList;

public class ImageioJpegProbe {
    static final Map<String, byte[]> BASES = new LinkedHashMap<>();

    public static void main(String[] arguments) throws Exception {
        ImageIO.setUseCache(false);
        bases();
        if (arguments.length >= 3 && arguments[0].equals("hang")) {
            hang(Integer.parseInt(arguments[1]),
                java.util.Arrays.copyOfRange(arguments, 2, arguments.length));
            return;
        }
        if (arguments.length >= 2 && arguments[0].equals("explore")) {
            for (int index = 2; index < arguments.length; index++) {
                String argument = arguments[index];
                byte[] data = argument.startsWith("@")
                    ? fromHex(new String(java.nio.file.Files.readAllBytes(
                        java.nio.file.Path.of(argument.substring(1))), StandardCharsets.US_ASCII).trim())
                    : fromHex(argument);
                String decoded;
                try {
                    decoded = dct(data);
                } catch (Exception thrown) {
                    decoded = thrown.toString();
                }
                System.out.println(runSteps(data, arguments[1]) + " || dct=" + decoded);
            }
            return;
        }
        try (Vectors vectors = new Vectors("ImageioJpegProbe")) {
            if (arguments.length == 0) {
                writeBases(vectors);
                handBuilt(vectors);
            } else if (arguments.length == 1 && arguments[0].equals("steps")) {
                writeBases(vectors);
                steps(vectors);
            } else if (arguments.length == 1 && arguments[0].equals("grid")) {
                writeBases(vectors);
                grid(vectors);
            } else if (arguments.length == 3 && arguments[0].equals("fuzz")) {
                long seed = Long.parseLong(arguments[1]);
                int count = Integer.parseInt(arguments[2]);
                vectors.metadata("seed", Long.toString(seed));
                vectors.metadata("generator", "jpeg-edits/SplittableRandom");
                writeBases(vectors);
                fuzz(vectors, new SplittableRandom(seed), count);
            } else {
                throw new IllegalArgumentException("usage: [steps | grid | fuzz SEED COUNT]");
            }
        }
    }

    // ---- DCTFilter, as PDFBox 2.0.35 writes it ----

    static String dct(byte[] data) throws Exception {
        ImageReader reader = rasterReader();
        ImageInputStream iis = ImageIO.createImageInputStream(new ByteArrayInputStream(data));
        WATCHED.put(Thread.currentThread(), iis);
        try {
            if (iis.read() != 0x0A) {
                iis.seek(0);
            }
            reader.setInput(iis);
            Raster raster = readImageRaster(reader);
            if (raster.getNumBands() == 4) {
                Integer transform;
                try {
                    transform = adobeTransform(reader.getImageMetadata(0));
                } catch (IIOException e) {
                    transform = adobeTransformByBruteForce(iis);
                } catch (NegativeArraySizeException e) {
                    transform = adobeTransformByBruteForce(iis);
                }
                int colorTransform = transform != null ? transform : 0;
                switch (colorTransform) {
                    case 0:
                        break;
                    case 1:
                    case 2:
                        raster = ycckToCmyk(raster);
                        break;
                    default:
                        throw new IllegalArgumentException("Unknown colorTransform");
                }
            } else if (raster.getNumBands() == 3) {
                raster = bgrToRgb(raster);
            }
            byte[] out = ((DataBufferByte) raster.getDataBuffer()).getData();
            return "OK:" + out.length + ":" + md5(out);
        } catch (CMMException ex) {
            throw new IOException(ex);
        } finally {
            iis.close();
            reader.dispose();
        }
    }

    static ImageReader rasterReader() {
        Iterator<ImageReader> readers = ImageIO.getImageReadersByFormatName("JPEG");
        while (readers.hasNext()) {
            ImageReader reader = readers.next();
            if (reader.canReadRaster()) {
                return reader;
            }
        }
        throw new IllegalStateException("no JPEG raster reader");
    }

    static Raster readImageRaster(ImageReader reader) throws IOException {
        String numChannels = numChannels(reader);
        if ("3".equals(numChannels) || numChannels.isEmpty()) {
            try {
                BufferedImage image = reader.read(0, reader.getDefaultReadParam());
                if (image.getColorModel().getNumColorComponents() == 4) {
                    throw new IIOException("CMYK image");
                }
                return image.getRaster();
            } catch (IIOException e) {
                return reader.readRaster(0, reader.getDefaultReadParam());
            }
        }
        return reader.readRaster(0, reader.getDefaultReadParam());
    }

    static String numChannels(ImageReader reader) {
        try {
            IIOMetadata metadata = reader.getImageMetadata(0);
            if (metadata == null) {
                return "";
            }
            IIOMetadataNode tree = (IIOMetadataNode) metadata.getAsTree("javax_imageio_1.0");
            Element item = (Element) tree.getElementsByTagName("NumChannels").item(0);
            return item == null ? "" : item.getAttribute("value");
        } catch (IOException e) {
            return "";
        } catch (NegativeArraySizeException e) {
            return "";
        }
    }

    static Integer adobeTransform(IIOMetadata metadata) {
        Element tree = (Element) metadata.getAsTree("javax_imageio_jpeg_image_1.0");
        Element sequence = (Element) tree.getElementsByTagName("markerSequence").item(0);
        NodeList adobe = sequence.getElementsByTagName("app14Adobe");
        if (adobe != null && adobe.getLength() > 0) {
            Element last = (Element) adobe.item(adobe.getLength() - 1);
            return Integer.valueOf(last.getAttribute("transform"));
        }
        return 0;
    }

    static int adobeTransformByBruteForce(ImageInputStream iis) throws IOException {
        String tag = "Adobe";
        int matched = 0;
        iis.seek(0);
        int value;
        while ((value = iis.read()) != -1) {
            if (tag.charAt(matched) == value) {
                ++matched;
                if (matched != tag.length()) {
                    continue;
                }
                matched = 0;
                long after = iis.getStreamPosition();
                iis.seek(after - 9);
                if (iis.readUnsignedShort() != 0xFFEE) {
                    iis.seek(after);
                    continue;
                }
                int length = iis.readUnsignedShort();
                if (length >= 12) {
                    byte[] segment = new byte[Math.max(length, 12)];
                    if (iis.read(segment) >= 12) {
                        return segment[11];
                    }
                }
            } else {
                matched = 0;
            }
        }
        return 0;
    }

    static WritableRaster ycckToCmyk(Raster raster) {
        WritableRaster out = raster.createCompatibleWritableRaster();
        int[] value = new int[4];
        for (int y = 0; y < raster.getHeight(); y++) {
            for (int x = 0; x < raster.getWidth(); x++) {
                raster.getPixel(x, y, value);
                float luma = value[0];
                float cb = value[1];
                float cr = value[2];
                float k = value[3];
                int r = clamp(luma + 1.402f * cr - 179.456f);
                int g = clamp(luma - 0.34414f * cb - 0.71414f * cr + 135.45984f);
                int b = clamp(luma + 1.772f * cb - 226.816f);
                value[0] = 255 - r;
                value[1] = 255 - g;
                value[2] = 255 - b;
                value[3] = (int) k;
                out.setPixel(x, y, value);
            }
        }
        return out;
    }

    static int clamp(float value) {
        return (int) ((value < 0) ? 0 : ((value > 255) ? 255 : value));
    }

    static WritableRaster bgrToRgb(Raster raster) {
        WritableRaster out = raster.createCompatibleWritableRaster();
        int width = raster.getWidth();
        int[] row = new int[width * 3];
        for (int y = 0; y < raster.getHeight(); y++) {
            raster.getPixels(0, y, width, 1, row);
            for (int offset = 0; offset < row.length; offset += 3) {
                int swap = row[offset];
                row[offset] = row[offset + 2];
                row[offset + 2] = swap;
            }
            out.setPixels(0, y, width, 1, row);
        }
        return out;
    }

    static String md5(byte[] data) throws Exception {
        return Vectors.hex(MessageDigest.getInstance("MD5").digest(data));
    }

    // ---- Reader call sequences ----

    /** Runs the steps on one reader: m metadata, c NumChannels, a Adobe
     *  transform (native tree), r read, R readRaster, s seek(0), l skip one
     *  LF the DCTFilter way. */
    static String runSteps(byte[] data, String steps) throws Exception {
        ImageReader reader = rasterReader();
        ImageInputStream iis = ImageIO.createImageInputStream(new ByteArrayInputStream(data));
        StringBuilder out = new StringBuilder();
        try {
            reader.setInput(iis);
            for (char step : steps.toCharArray()) {
                String result;
                try {
                    switch (step) {
                        case 'm' -> {
                            reader.getImageMetadata(0);
                            result = "meta";
                        }
                        case 'c' -> {
                            IIOMetadataNode tree = (IIOMetadataNode)
                                reader.getImageMetadata(0).getAsTree("javax_imageio_1.0");
                            Element item = (Element) tree.getElementsByTagName("NumChannels").item(0);
                            result = "channels=" + (item == null ? "none" : item.getAttribute("value"));
                        }
                        case 'a' -> result = "adobe=" + adobeTransform(reader.getImageMetadata(0));
                        case 'r' -> {
                            BufferedImage image = reader.read(0, reader.getDefaultReadParam());
                            byte[] bytes = ((DataBufferByte) image.getRaster().getDataBuffer()).getData();
                            result = "img:" + image.getColorModel().getNumColorComponents() + ":"
                                + image.getRaster().getNumBands() + ":" + md5(bytes);
                        }
                        case 'R' -> {
                            Raster raster = reader.readRaster(0, reader.getDefaultReadParam());
                            byte[] bytes = ((DataBufferByte) raster.getDataBuffer()).getData();
                            result = "ras:" + raster.getNumBands() + ":" + md5(bytes);
                        }
                        case 's' -> {
                            iis.seek(0);
                            result = "seek";
                        }
                        case 'l' -> {
                            if (iis.read() != 0x0A) {
                                iis.seek(0);
                            }
                            result = "lf";
                        }
                        default -> throw new IllegalArgumentException("step " + step);
                    }
                } catch (Exception thrown) {
                    String message = thrown.getMessage();
                    result = thrown.getClass().getName() + (message == null ? "" : ": " + message);
                }
                out.append(step).append('=').append(result).append('@').append(iis.getStreamPosition()).append(' ');
            }
        } finally {
            iis.close();
            reader.dispose();
        }
        return out.toString().trim();
    }

    // ---- Bases ----

    static int sample(int x, int y, int band, int seed) {
        return (x * (37 + band * 11) + y * (53 + seed) + band * 97 + ((x ^ y) * 29)) & 0xff;
    }

    static BufferedImage image(int type, int width, int height, int seed) {
        BufferedImage image = new BufferedImage(width, height, type);
        WritableRaster raster = image.getRaster();
        for (int y = 0; y < height; y++) {
            for (int x = 0; x < width; x++) {
                for (int band = 0; band < raster.getNumBands(); band++) {
                    raster.setSample(x, y, band, sample(x, y, band, seed));
                }
            }
        }
        return image;
    }

    static WritableRaster raster(int bands, int width, int height, int seed) {
        WritableRaster raster = Raster.createInterleavedRaster(
            DataBuffer.TYPE_BYTE, width, height, bands, new Point(0, 0));
        for (int y = 0; y < height; y++) {
            for (int x = 0; x < width; x++) {
                for (int band = 0; band < bands; band++) {
                    raster.setSample(x, y, band, sample(x, y, band, seed));
                }
            }
        }
        return raster;
    }

    static byte[] encode(BufferedImage image, Raster raster, float quality, boolean progressive, int restart)
            throws IOException {
        ImageWriter writer = ImageIO.getImageWritersByFormatName("JPEG").next();
        ByteArrayOutputStream bytes = new ByteArrayOutputStream();
        try (MemoryCacheImageOutputStream out = new MemoryCacheImageOutputStream(bytes)) {
            writer.setOutput(out);
            ImageWriteParam param = writer.getDefaultWriteParam();
            if (progressive) {
                param.setProgressiveMode(ImageWriteParam.MODE_DEFAULT);
            } else {
                param.setCompressionMode(ImageWriteParam.MODE_EXPLICIT);
                param.setCompressionQuality(quality);
            }
            IIOMetadata metadata = null;
            if (restart > 0 && image != null) {
                metadata = writer.getDefaultImageMetadata(
                    javax.imageio.ImageTypeSpecifier.createFromRenderedImage(image), param);
                String format = "javax_imageio_jpeg_image_1.0";
                Node tree = metadata.getAsTree(format);
                Node sequence = ((Element) tree).getElementsByTagName("markerSequence").item(0);
                IIOMetadataNode dri = new IIOMetadataNode("dri");
                dri.setAttribute("interval", Integer.toString(restart));
                sequence.insertBefore(dri, sequence.getFirstChild());
                metadata.setFromTree(format, tree);
            }
            IIOImage item = image != null ? new IIOImage(image, null, metadata) : new IIOImage(raster, null, null);
            writer.write(null, item, param);
        } finally {
            writer.dispose();
        }
        return bytes.toByteArray();
    }

    static void bases() throws IOException {
        BASES.put("gray8", encode(image(BufferedImage.TYPE_BYTE_GRAY, 8, 8, 1), null, 0.75f, false, 0));
        BASES.put("gray13x9", encode(image(BufferedImage.TYPE_BYTE_GRAY, 13, 9, 2), null, 0.5f, false, 0));
        BASES.put("rgb16", encode(image(BufferedImage.TYPE_3BYTE_BGR, 16, 16, 3), null, 0.75f, false, 0));
        BASES.put("rgb21x11", encode(image(BufferedImage.TYPE_3BYTE_BGR, 21, 11, 4), null, 0.9f, false, 0));
        BASES.put("rgbprog", encode(image(BufferedImage.TYPE_3BYTE_BGR, 16, 16, 5), null, 0.75f, true, 0));
        BASES.put("grayprog", encode(image(BufferedImage.TYPE_BYTE_GRAY, 16, 8, 6), null, 0.75f, true, 0));
        BASES.put("rgbrst", encode(image(BufferedImage.TYPE_3BYTE_BGR, 32, 16, 7), null, 0.75f, false, 1));
        BASES.put("cmyk", encode(null, raster(4, 16, 8, 8), 0.75f, false, 0));
        BASES.put("raster3", encode(null, raster(3, 16, 8, 9), 0.75f, false, 0));
        BASES.put("raster2", encode(null, raster(2, 8, 8, 10), 0.75f, false, 0));
        BufferedImage linear = new BufferedImage(
            new ComponentColorModel(ColorSpace.getInstance(ColorSpace.CS_LINEAR_RGB), false, false,
                Transparency.OPAQUE, DataBuffer.TYPE_BYTE),
            raster(3, 8, 8, 11), false, null);
        BASES.put("linear", encode(linear, null, 0.75f, false, 0));
        BASES.put("srgb", withProfile(BASES.get("rgb16"), srgb(), 1));
        BASES.put("srgb3", withProfile(BASES.get("rgb16"), srgb(), 3));
        BASES.put("graysrgb", withProfile(BASES.get("gray8"), srgb(), 1));
        BASES.put("cmyksrgb", withProfile(BASES.get("cmyk"), srgb(), 2));
        BASES.put("grayicc", withProfile(BASES.get("rgb16"),
            ICC_Profile.getInstance(ColorSpace.CS_GRAY).getData(), 1));
        BASES.put("tables", tablesOnly(BASES.get("rgb16")));
        BASES.put("abbrev", abbreviated(BASES.get("rgb16")));
    }

    static byte[] srgb() {
        return ICC_Profile.getInstance(ColorSpace.CS_sRGB).getData();
    }

    /** Offsets of the marker segments before the first SOS (the SOS included). */
    static List<int[]> segments(byte[] data) {
        List<int[]> found = new ArrayList<>();
        int position = 2;
        while (position + 4 <= data.length && (data[position] & 0xff) == 0xff) {
            int code = data[position + 1] & 0xff;
            int length = ((data[position + 2] & 0xff) << 8) | (data[position + 3] & 0xff);
            found.add(new int[] {position, code, length});
            if (code == 0xda) {
                break;
            }
            position += 2 + length;
        }
        return found;
    }

    /** The position after the first segment (JFIF or Adobe), or 2. */
    static int afterFirst(byte[] data) {
        List<int[]> found = segments(data);
        if (!found.isEmpty() && (found.get(0)[1] == 0xe0 || found.get(0)[1] == 0xee)) {
            return found.get(0)[0] + 2 + found.get(0)[2];
        }
        return 2;
    }

    static byte[] segment(int code, byte[] payload) {
        byte[] out = new byte[payload.length + 4];
        out[0] = (byte) 0xff;
        out[1] = (byte) code;
        out[2] = (byte) ((payload.length + 2) >> 8);
        out[3] = (byte) (payload.length + 2);
        System.arraycopy(payload, 0, out, 4, payload.length);
        return out;
    }

    static byte[] iccChunk(int number, int count, byte[] data, int from, int to) {
        byte[] payload = new byte[14 + to - from];
        byte[] tag = "ICC_PROFILE\0".getBytes(StandardCharsets.ISO_8859_1);
        System.arraycopy(tag, 0, payload, 0, 12);
        payload[12] = (byte) number;
        payload[13] = (byte) count;
        System.arraycopy(data, from, payload, 14, to - from);
        return segment(0xe2, payload);
    }

    static byte[] withProfile(byte[] base, byte[] profile, int chunks) {
        ByteArrayOutputStream inserted = new ByteArrayOutputStream();
        int step = (profile.length + chunks - 1) / chunks;
        for (int chunk = 0; chunk < chunks; chunk++) {
            int from = chunk * step;
            int to = Math.min(profile.length, from + step);
            inserted.writeBytes(iccChunk(chunk + 1, chunks, profile, from, to));
        }
        return insert(base, afterFirst(base), inserted.toByteArray());
    }

    static byte[] tablesOnly(byte[] base) {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        out.write(0xff);
        out.write(0xd8);
        for (int[] found : segments(base)) {
            if (found[1] == 0xdb || found[1] == 0xc4) {
                out.write(base, found[0], 2 + found[2]);
            }
        }
        out.write(0xff);
        out.write(0xd9);
        return out.toByteArray();
    }

    static byte[] abbreviated(byte[] base) {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        out.write(0xff);
        out.write(0xd8);
        for (int[] found : segments(base)) {
            if (found[1] != 0xdb && found[1] != 0xc4 && found[1] != 0xda) {
                out.write(base, found[0], 2 + found[2]);
            }
            if (found[1] == 0xda) {
                out.write(base, found[0], base.length - found[0]);
            }
        }
        return out.toByteArray();
    }

    static byte[] insert(byte[] data, int at, byte[] bytes) {
        byte[] out = new byte[data.length + bytes.length];
        System.arraycopy(data, 0, out, 0, at);
        System.arraycopy(bytes, 0, out, at, bytes.length);
        System.arraycopy(data, at, out, at + bytes.length, data.length - at);
        return out;
    }

    static void writeBases(Vectors vectors) {
        for (Map.Entry<String, byte[]> base : BASES.entrySet()) {
            vectors.run("base/" + base.getKey(), Vectors.hex(base.getValue()), () -> dct(base.getValue()));
        }
    }

    // ---- Edits ----

    static byte[] fromHex(String text) {
        byte[] out = new byte[text.length() / 2];
        for (int index = 0; index < out.length; index++) {
            out[index] = (byte) Integer.parseInt(text.substring(2 * index, 2 * index + 2), 16);
        }
        return out;
    }

    static byte[] apply(String input) {
        String[] parts = input.split(";");
        byte[] data = BASES.get(parts[0].substring(1)).clone();
        for (int index = 1; index < parts.length; index++) {
            String part = parts[index];
            String argument = part.substring(1);
            switch (part.charAt(0)) {
                case 't' -> data = java.util.Arrays.copyOf(data, Math.min(data.length, Integer.parseInt(argument)));
                case 'x' -> {
                    String[] pair = argument.split(",");
                    int at = Integer.parseInt(pair[0]);
                    data[at] ^= (byte) Integer.parseInt(pair[1], 16);
                }
                case 'i' -> {
                    String[] pair = argument.split(",");
                    data = insert(data, Integer.parseInt(pair[0]), fromHex(pair[1]));
                }
                case 'd' -> {
                    String[] pair = argument.split(",");
                    int at = Integer.parseInt(pair[0]);
                    int count = Integer.parseInt(pair[1]);
                    byte[] out = new byte[data.length - count];
                    System.arraycopy(data, 0, out, 0, at);
                    System.arraycopy(data, at + count, out, at, data.length - at - count);
                    data = out;
                }
                case 'p' -> data = insert(data, 0, fromHex(argument));
                case 'a' -> data = insert(data, data.length, fromHex(argument));
                default -> throw new IllegalArgumentException(part);
            }
        }
        return data;
    }

    static void decodeCase(Vectors vectors, String id, String input) {
        byte[] data = apply(input);
        vectors.run(id, input, () -> dct(data));
    }

    static String setLength(byte[] data, int at, int length) {
        int old = ((data[at + 2] & 0xff) << 8) | (data[at + 3] & 0xff);
        int diff = old ^ length;
        StringBuilder edits = new StringBuilder();
        if ((diff >> 8) != 0) {
            edits.append(";x").append(at + 2).append(',').append(Integer.toHexString(diff >> 8));
        }
        if ((diff & 0xff) != 0) {
            edits.append(";x").append(at + 3).append(',').append(Integer.toHexString(diff & 0xff));
        }
        return edits.toString();
    }

    // ---- Crafted segments ----

    static String ascii(String text) {
        return Vectors.hex(text.getBytes(StandardCharsets.ISO_8859_1));
    }

    static String seg(int code, String payloadHex) {
        return Vectors.hex(segment(code, fromHex(payloadHex)));
    }

    static List<String> craftedSegments(byte[] thumbnail) {
        List<String> out = new ArrayList<>();
        String jfif = ascii("JFIF") + "00" + "0102" + "00" + "00010001" + "0000";
        out.add(seg(0xe0, jfif));
        out.add(seg(0xe0, ascii("JFIF") + "00" + "01"));
        out.add(seg(0xe0, ascii("JFIF") + "00" + "0102" + "01" + "00480048" + "0101" + "102030"));
        out.add(seg(0xe0, ascii("JFIF")));
        out.add(seg(0xe0, ascii("JFXX") + "00" + "10" + Vectors.hex(thumbnail)));
        out.add(seg(0xe0, ascii("JFXX") + "00" + "11" + "0101" + "00".repeat(768) + "00"));
        out.add(seg(0xe0, ascii("JFXX") + "00" + "13" + "0101" + "102030"));
        out.add(seg(0xe0, ascii("JFXX") + "00" + "13" + "0201" + "102030"));
        out.add(seg(0xe0, ascii("JFXX") + "00" + "12"));
        out.add(seg(0xe0, ascii("JFXX") + "00"));
        out.add(seg(0xe0, ascii("JFXX") + "00" + "10" + "ffd8ffd9"));
        out.add(seg(0xe0, ascii("JFXX") + "00" + "10" + "ffd8" + seg(0xe0, jfif) + "ffd9"));
        out.add(seg(0xe0, ascii("JFXX") + "00" + "10" + "ffd8" + seg(0xee, ascii("Adobe") + "006400000000" + "02") + "ffd9"));
        out.add(seg(0xe0, ascii("ABCD")));
        for (int transform = 0; transform < 4; transform++) {
            out.add(seg(0xee, ascii("Adobe") + "0064" + "0000" + "0000" + String.format("%02x", transform)));
        }
        out.add(seg(0xee, ascii("Adobe") + "0064" + "0000" + "0000" + "ff"));
        out.add(seg(0xee, ascii("Adobe") + "0064" + "0000"));
        out.add(seg(0xee, ascii("Adobe") + "0064" + "0000" + "0000" + "02" + "0000"));
        out.add(seg(0xee, ascii("Other")));
        out.add(seg(0xe1, ascii("Exif") + "0000" + "4d4d002a00000008"));
        out.add(seg(0xe2, ascii("ICC_PROFILE") + "00" + "0101"));
        out.add(seg(0xe2, ascii("ICC_PROFILE") + "00" + "0100" + "00112233"));
        out.add(seg(0xe2, ascii("ICC_PROFILE") + "00" + "0201" + "00112233"));
        out.add(seg(0xe2, ascii("ICC_PROFILE") + "00" + "0001" + "00112233"));
        out.add(seg(0xe2, ascii("ICC_PROFILE") + "00" + "0102" + "00112233"));
        out.add(seg(0xe2, ascii("ICC_PROFILE") + "00" + "8181" + "00112233"));
        out.add(seg(0xe2, ascii("ICC_PROFILE")));
        out.add(seg(0xe2, ascii("ICC_PROF")));
        out.add(seg(0xfe, ascii("comment")));
        out.add(seg(0xfe, ""));
        out.add(seg(0xfe, "00ff80"));
        out.add(seg(0xe5, "0102"));
        out.add(seg(0xef, ""));
        out.add(seg(0xdd, "0004"));
        out.add(seg(0xdd, "0000"));
        out.add(seg(0xdd, "00"));
        out.add(seg(0xdb, "10" + "0001".repeat(64)));
        out.add(seg(0xdb, "04" + "01".repeat(64)));
        out.add(seg(0xdb, "00" + "01".repeat(10)));
        out.add(seg(0xdb, "01" + "00".repeat(64)));
        out.add(seg(0xc4, "00" + "00".repeat(16)));
        out.add(seg(0xc4, "00" + "01" + "00".repeat(15) + "00"));
        out.add(seg(0xc4, "10" + "ff".repeat(16) + "00".repeat(40)));
        out.add(seg(0xc4, "05" + "01" + "00".repeat(15) + "00"));
        out.add(seg(0xc4, "00" + "0102"));
        out.add(seg(0xcc, "0000"));
        out.add(seg(0xc8, ""));
        out.add(seg(0xf0, "0102"));
        out.add(seg(0xc0, "080008000803011100021101031101"));
        out.add(seg(0xc3, "08000800080101110000"));
        out.add(seg(0xc9, "08000800080101110000"));
        out.add(seg(0xc1, "08000800080101110000"));
        out.add(seg(0xc2, "08000800080101110000"));
        out.add(seg(0xda, "0101000003f00"));
        out.add(seg(0xda, "8101000003f00"));
        out.add("ffd8");
        out.add("ffd0");
        out.add("ff01");
        out.add("ffff");
        out.add("ffd9");
        out.add("00ff00");
        return out;
    }

    static List<String> craftedProfiles() {
        List<String> out = new ArrayList<>();
        byte[] srgb = srgb();
        int[][] edits = {
            {12, 'x'}, {16, 'x'}, {20, 'x'}, {36, 'x'}, {66, 'x'}, {67, 'x'}, {128, 'x'}, {131, 'x'},
            {0, 'x'}, {3, 'x'}, {8, 'x'}, {9, 'x'}, {140, 'x'}, {143, 'x'}, {144, 'x'}, {147, 'x'},
        };
        int[] values = {0x01, 0x80, 0xff};
        for (int[] edit : edits) {
            for (int value : values) {
                byte[] profile = srgb.clone();
                profile[edit[0]] ^= (byte) value;
                out.add(Vectors.hex(iccChunk(1, 1, profile, 0, profile.length)));
            }
        }
        String[][] spaces = {{"GRAY"}, {"CMYK"}, {"2CLR"}, {"5CLR"}, {"Lab "}, {"XYZ "}, {"ZZZZ"}};
        for (String[] space : spaces) {
            byte[] profile = srgb.clone();
            System.arraycopy(space[0].getBytes(StandardCharsets.ISO_8859_1), 0, profile, 16, 4);
            out.add(Vectors.hex(iccChunk(1, 1, profile, 0, profile.length)));
        }
        String[] classes = {"prtr", "scnr", "link", "spac", "abst", "nmcl", "zzzz"};
        for (String profileClass : classes) {
            byte[] profile = srgb.clone();
            System.arraycopy(profileClass.getBytes(StandardCharsets.ISO_8859_1), 0, profile, 12, 4);
            out.add(Vectors.hex(iccChunk(1, 1, profile, 0, profile.length)));
        }
        byte[] gray = ICC_Profile.getInstance(ColorSpace.CS_GRAY).getData();
        out.add(Vectors.hex(iccChunk(1, 1, gray, 0, gray.length)));
        byte[] pycc = ICC_Profile.getInstance(ColorSpace.CS_PYCC).getData();
        if (pycc.length < 65000) {
            out.add(Vectors.hex(iccChunk(1, 1, pycc, 0, pycc.length)));
        }
        byte[] xyz = ICC_Profile.getInstance(ColorSpace.CS_CIEXYZ).getData();
        out.add(Vectors.hex(iccChunk(1, 1, xyz, 0, xyz.length)));
        out.add(Vectors.hex(iccChunk(1, 2, srgb, 0, 1000)));
        out.add(Vectors.hex(iccChunk(2, 2, srgb, 1000, srgb.length)));
        out.add(Vectors.hex(iccChunk(1, 1, srgb, 0, 200)));
        out.add(Vectors.hex(iccChunk(1, 1, srgb, 0, 131)));
        return out;
    }

    // ---- Hand-built families ----

    static final String[] SMALL = {"gray8", "rgb16", "rgbprog", "cmyk", "raster3", "rgbrst", "tables"};

    static void handBuilt(Vectors vectors) {
        for (String name : SMALL) {
            byte[] base = BASES.get(name);
            for (int length = 0; length < base.length; length++) {
                decodeCase(vectors, "truncate/" + name + "/" + length, "@" + name + ";t" + length);
            }
        }
        for (String name : new String[] {"srgb", "linear", "grayprog", "raster2", "gray13x9", "rgb21x11"}) {
            byte[] base = BASES.get(name);
            for (int length = 0; length < base.length; length += 5) {
                decodeCase(vectors, "truncate/" + name + "/" + length, "@" + name + ";t" + length);
            }
        }
        int[] xors = {0xff, 0x80, 0x01, 0x10};
        for (String name : new String[] {"gray8", "rgb16", "rgbprog", "cmyk", "rgbrst"}) {
            byte[] base = BASES.get(name);
            List<int[]> found = segments(base);
            int[] sos = found.get(found.size() - 1);
            int header = sos[0] + 2 + sos[2];
            for (int at = 0; at < base.length; at++) {
                for (int value : xors) {
                    if (at >= header && value != 0x80) {
                        continue;
                    }
                    decodeCase(vectors, "xor/" + name + "/" + at + "/" + value,
                        "@" + name + ";x" + at + "," + Integer.toHexString(value));
                }
            }
        }
        int[] lengths = {0, 1, 2, 3, 4, 5, 13, 16, 17, 64, 65, 66, 67, 0x7fff, 0x8000, 0xffff};
        for (String name : new String[] {"gray8", "rgb16", "rgbprog", "cmyk", "rgbrst", "srgb3", "tables"}) {
            byte[] base = BASES.get(name);
            for (int[] found : segments(base)) {
                for (int length : lengths) {
                    decodeCase(vectors, "length/" + name + "/" + found[0] + "/" + length,
                        "@" + name + setLength(base, found[0], length));
                }
                for (int delta : new int[] {-2, -1, 1, 2, 30}) {
                    int length = Math.max(0, found[2] + delta) & 0xffff;
                    decodeCase(vectors, "length/" + name + "/" + found[0] + "/d" + delta,
                        "@" + name + setLength(base, found[0], length));
                }
            }
        }
        byte[] thumbnail = BASES.get("gray8");
        List<String> crafted = craftedSegments(thumbnail);
        for (String name : new String[] {"gray8", "rgb16", "cmyk", "raster3", "rgbprog", "tables"}) {
            byte[] base = BASES.get(name);
            int[] places = {2, afterFirst(base), segments(base).get(segments(base).size() - 1)[0]};
            for (int index = 0; index < crafted.size(); index++) {
                for (int place = 0; place < places.length; place++) {
                    decodeCase(vectors, "segment/" + name + "/" + index + "/" + place,
                        "@" + name + ";i" + places[place] + "," + crafted.get(index));
                }
                decodeCase(vectors, "segment2/" + name + "/" + index,
                    "@" + name + ";i" + places[1] + "," + crafted.get(index) + crafted.get(index));
            }
            for (int first = 0; first < crafted.size(); first += 3) {
                for (int second = 1; second < crafted.size(); second += 4) {
                    decodeCase(vectors, "pair/" + name + "/" + first + "/" + second,
                        "@" + name + ";i" + places[1] + "," + crafted.get(first) + crafted.get(second));
                }
            }
        }
        List<String> profiles = craftedProfiles();
        for (String name : new String[] {"gray8", "rgb16", "cmyk", "raster3", "rgbprog", "raster2"}) {
            byte[] base = BASES.get(name);
            for (int index = 0; index < profiles.size(); index++) {
                decodeCase(vectors, "profile/" + name + "/" + index,
                    "@" + name + ";i" + afterFirst(base) + "," + profiles.get(index));
                decodeCase(vectors, "profile-first/" + name + "/" + index,
                    "@" + name + ";i2," + profiles.get(index));
            }
        }
        String[] prefixes = {"0a", "0a0a", "0d0a", "00", "ff", "ffd8", "0affd8ffd9", "20"};
        String[] suffixes = {"00", "ffd9", "ffd8", "ffd8ff", "0000ffd8ffd9", "ff"};
        for (String name : BASES.keySet()) {
            for (String prefix : prefixes) {
                decodeCase(vectors, "prefix/" + name + "/" + prefix, "@" + name + ";p" + prefix);
            }
            for (String suffix : suffixes) {
                decodeCase(vectors, "suffix/" + name + "/" + suffix, "@" + name + ";a" + suffix);
            }
        }
        for (String first : BASES.keySet()) {
            for (String second : new String[] {"rgb16", "gray8", "cmyk", "abbrev", "tables", "srgb"}) {
                decodeCase(vectors, "concat/" + first + "/" + second,
                    "@" + first + ";a" + Vectors.hex(BASES.get(second)));
                decodeCase(vectors, "concat-lf/" + first + "/" + second,
                    "@" + first + ";p0a;a" + Vectors.hex(BASES.get(second)));
            }
        }
        String[] tiny = {
            "", "0a", "ff", "ffd8", "ffd8ff", "ffd8ff00", "ffd8ffff", "ffd8ffd9", "ffd9", "ffd8ffd8",
            "ffd8ffd0", "ffd8ffd0ffd9", "ffd8ffd000", "ffd8fffe", "ffd8fffe0002", "ffd8fffe00020000",
            "ffd8fffe0002ff", "ffd8ff000002ffd9", "ffd8ff01", "0affd8ffd9", "ffd8ffdb", "ffd8ffc4",
            "ffd8ffc0000b080001000101011100ffd9", "ffd8ffda0008010100003f00ffd9",
            "ffd8ffee000e41646f626500640000000002ffd9", "ffd8ffe000104a46494600010100000100010000ffd9",
        };
        for (String hex : tiny) {
            vectors.run("tiny/" + hex, hex, () -> dct(fromHex(hex)));
        }
    }

    // ---- Steps ----

    static final String[] STEP_SEQUENCES = {
        "m", "mm", "r", "R", "rr", "RR", "mr", "mR", "rR", "Rr", "rm", "Rm", "msm", "msr", "msR",
        "mrR", "ca", "ac", "cr", "carR", "lcrR", "lmsR", "rsr", "RsR", "mca", "rca", "Rca",
    };

    static void steps(Vectors vectors) {
        List<String> inputs = new ArrayList<>();
        for (String name : BASES.keySet()) {
            inputs.add("@" + name);
        }
        for (String name : new String[] {"gray8", "rgb16", "cmyk", "rgbprog", "srgb"}) {
            byte[] base = BASES.get(name);
            for (int length : new int[] {2, 3, 4, 20, 100, 200, base.length / 2, base.length - 2}) {
                inputs.add("@" + name + ";t" + length);
            }
            List<int[]> found = segments(base);
            for (int[] segment : found) {
                inputs.add("@" + name + setLength(base, segment[0], 1));
                inputs.add("@" + name + setLength(base, segment[0], segment[2] + 1));
                inputs.add("@" + name + setLength(base, segment[0], 0xffff));
                inputs.add("@" + name + ";x" + (segment[0] + 1) + ",ff");
                inputs.add("@" + name + ";x" + (segment[0] + 4) + ",ff");
            }
            inputs.add("@" + name + ";p0a");
            inputs.add("@" + name + ";pffd8ffd9");
            inputs.add("@tables;a" + Vectors.hex(base));
        }
        for (int index = 0; index < inputs.size(); index++) {
            String input = inputs.get(index);
            byte[] data = apply(input);
            for (String sequence : STEP_SEQUENCES) {
                vectors.run("steps/" + sequence + "/" + index, input, () -> runSteps(data, sequence));
            }
        }
    }

    // ---- Window grid ----

    static String h(int... values) {
        byte[] bytes = new byte[values.length];
        for (int index = 0; index < values.length; index++) {
            bytes[index] = (byte) values[index];
        }
        return Vectors.hex(bytes);
    }

    /** A segment: marker, two length bytes (`declared`), then `payload`. */
    static String segment(int code, int declared, byte[] payload) {
        return h(0xff, code, (declared >> 8) & 0xff, declared & 0xff) + Vectors.hex(payload);
    }

    static byte[] ascii(String text, int size) {
        return java.util.Arrays.copyOf(text.getBytes(StandardCharsets.ISO_8859_1), size);
    }

    /** One grid input: the decode `DCTFilter` makes, and the reader's
     *  stream metadata then raster read on their own. */
    static void gridCase(Vectors vectors, String name, String input) {
        byte[] data = apply(input);
        vectors.run("grid/" + name, input, () -> limited(data));
        vectors.run("steps/mr/grid/" + name, input, () -> runSteps(data, "mr"));
    }

    /** Dense cases around the metadata parser's 4096-byte window. */
    static void grid(Vectors vectors) {
        // dht/S/M: a JFIF declared six bytes long that runs into a DHT of
        // one table with S values (declared three), then a COM of length M:
        // the table is read past its declared end.
        for (int values : new int[] {0, 1, 13, 100, 255}) {
            byte[] counts = new byte[17];
            counts[1] = (byte) values;
            for (int length = 3600; length <= 4060; length += 7) {
                String dht = segment(0xc4, 3, new byte[0]) + Vectors.hex(counts) + Vectors.hex(new byte[values]);
                String com = segment(0xfe, length, new byte[length - 2]);
                gridCase(vectors, "dht/" + values + "/" + length, "@gray8;x5,6;i20," + dht + com);
            }
        }
        // dqt/D/M: a DQT declared D payload bytes long holding whole tables.
        for (int declared : new int[] {1, 2, 3, 64, 65, 66, 100, 129, 130, 131}) {
            int tables = Math.max(1, (declared + 64) / 65);
            for (int length = 3600; length <= 4060; length += 13) {
                String dqt = segment(0xdb, declared + 2, new byte[65 * tables]);
                String com = segment(0xfe, length, new byte[length - 2]);
                gridCase(vectors, "dqt/" + declared + "/" + length, "@gray8;i20," + dqt + com);
            }
        }
        // long/KIND/L: one long segment ending at every offset near the window's end.
        for (int length = 4060; length <= 4120; length++) {
            gridCase(vectors, "long/com/" + length, "@gray8;i20," + segment(0xfe, length, new byte[length - 2]));
            gridCase(vectors, "long/adobe/" + length, "@cmyk;i2," + segment(0xee, length, ascii("Adobe", length - 2)));
            gridCase(vectors, "long/app1/" + length, "@srgb;i20," + segment(0xe1, length, ascii("Exif", length - 2)));
        }
        // thumb/L: a JFXX JPEG thumbnail whose Adobe segment declares L.
        for (int length : new int[] {2, 12, 14, 4090, 4096, 4097, 4100, 8192, 58382, 65535}) {
            String inner = h(0xff, 0xd8)
                + segment(0xee, length, ascii("Adobe\u0000d\u0000\u0000\u0000\u0000\u0002", 12)) + h(0xff, 0xd9);
            byte[] jfxx = fromHex(Vectors.hex(ascii("JFXX", 5)) + "10" + inner);
            gridCase(vectors, "thumb/" + length, "@gray8;i20," + segment(0xe0, jfxx.length + 2, jfxx));
        }
        // icc/N/P: srgb's profile in N chunks after a COM of length P.
        byte[] srgb = BASES.get("srgb");
        int[] first = segments(srgb).get(1);
        byte[] profile = java.util.Arrays.copyOfRange(srgb, first[0] + 4 + 14, first[0] + 2 + first[2]);
        for (int parts : new int[] {1, 2, 3}) {
            int[] sizes = switch (parts) {
                case 1 -> new int[] {profile.length};
                case 2 -> new int[] {1000, profile.length - 1000};
                default -> new int[] {1000, 1000, profile.length - 2000};
            };
            // One chunk: its header straddles the window's end; more: the
            // first chunk ends near it.
            int centre = parts == 1 ? 4085 - first[0] : 4076 - first[0] - sizes[0];
            for (int padding = centre - 30; padding <= centre + 30; padding += 2) {
                StringBuilder chunks = new StringBuilder(segment(0xfe, padding, new byte[padding - 2]));
                int at = 0;
                for (int index = 0; index < parts; index++) {
                    byte[] payload = ascii("ICC_PROFILE", 14 + sizes[index]);
                    payload[12] = (byte) (index + 1);
                    payload[13] = (byte) parts;
                    System.arraycopy(profile, at, payload, 14, sizes[index]);
                    at += sizes[index];
                    chunks.append(segment(0xe2, payload.length + 2, payload));
                }
                gridCase(vectors, "icc/" + parts + "/" + padding,
                    "@srgb;d" + first[0] + "," + (first[2] + 2) + ";i" + first[0] + "," + chunks);
            }
        }
        // late/BASE/KIND: a segment out of place, right before the SOS.
        String[] late = {
            segment(0xe0, 16, ascii("JFIF\u0000\u0001\u0002", 14)),
            segment(0xe0, 8, ascii("JFXX\u0000\u0013", 6)),
            segment(0xee, 14, ascii("Adobe\u0000d\u0000\u0000\u0000\u0000\u0001", 12)),
            segment(0xe2, 18, ascii("ICC_PROFILE\u0000\u0001\u0001", 16)),
            segment(0xdd, 4, new byte[2]),
            segment(0xfe, 2, new byte[0]),
            h(0xff, 0xd8),
            h(0xff, 0x00),
            h(0xff, 0xd0),
        };
        for (String name : new String[] {"gray8", "srgb", "cmyk", "tables"}) {
            List<int[]> found = segments(BASES.get(name));
            int sos = found.get(found.size() - 1)[0];
            for (int kind = 0; kind < late.length; kind++) {
                gridCase(vectors, "late/" + name + "/" + kind, "@" + name + ";i" + sos + "," + late[kind]);
            }
        }
        // fill/BASE/W/N: N fill FFs before the first (W=0) or second (W=1) marker.
        for (String name : new String[] {"gray8", "srgb", "tables", "cmyk"}) {
            List<int[]> found = segments(BASES.get(name));
            for (int fills = 1; fills <= 4; fills++) {
                String ff = "ff".repeat(fills);
                gridCase(vectors, "fill/" + name + "/0/" + fills, "@" + name + ";i2," + ff);
                gridCase(vectors, "fill/" + name + "/1/" + fills, "@" + name + ";i" + found.get(1)[0] + "," + ff);
            }
        }
        // refuse/N: a tables-only stream with a JFIF after N fill FFs.
        String jfif = Vectors.hex(BASES.get("gray8")).substring(4, 40);
        for (int fills = 0; fills <= 4; fills++) {
            gridCase(vectors, "refuse/" + fills,
                "@tables;i2," + "ff".repeat(fills) + jfif + ";a" + Vectors.hex(BASES.get("gray8")));
        }
        // fillwin/P/N: N fill FFs after a COM of length P, so that the
        // marker after them straddles the window's end (compaction after FF).
        for (int padding = 4040; padding <= 4080; padding++) {
            for (int fills : new int[] {1, 2, 5}) {
                gridCase(vectors, "fillwin/" + padding + "/" + fills,
                    "@gray8;i20," + segment(0xfe, padding, new byte[padding - 2]) + "ff".repeat(fills));
            }
        }
        // dri/D/M: a DRI declaring D payload bytes (it reads two), then a
        // COM of length M ending around the window's end.
        for (int declared = 0; declared <= 4; declared++) {
            for (int length = 3990; length <= 4100; length += 5) {
                String dri = segment(0xdd, declared + 2, new byte[Math.max(2, declared)]);
                String com = segment(0xfe, length, new byte[length - 2]);
                gridCase(vectors, "dri/" + declared + "/" + length, "@gray8;i20," + dri + com);
                gridCase(vectors, "dri/srgb/" + declared + "/" + length, "@graysrgb;x5,2;i20," + dri + com);
            }
        }
        // tail/KIND/N/C: after the scan (where libjpeg does not look), a
        // DHT declaring no values but counting N, or a DQT of two tables
        // the second cut to N bytes, then a COM of length C (0: none).
        int eoi = BASES.get("gray8").length - 2;
        for (int com : new int[] {0, 5000}) {
            String tail = com == 0 ? "" : segment(0xfe, com, new byte[com - 2]);
            for (int values : new int[] {0, 1, 2, 3, 10, 300, 1000, 3800, 4060, 4070, 4075, 4076, 4077, 4080}) {
                byte[] counts = new byte[17];
                for (int index = 1, left = values; index <= 16; index++) {
                    counts[index] = (byte) Math.min(255, left);
                    left -= Math.min(255, left);
                }
                gridCase(vectors, "tail/dht/" + values + "/" + com,
                    "@gray8;i" + eoi + "," + segment(0xc4, 19, counts) + tail);
            }
            for (int cut : new int[] {0, 1, 2, 30, 63, 64, 65}) {
                byte[] tables = new byte[65 + cut];
                gridCase(vectors, "tail/dqt/" + cut + "/" + com,
                    "@gray8;i" + eoi + "," + segment(0xdb, 132, tables) + tail);
            }
        }
        // jfif/L/K: the JFIF declared L long, followed by a segment of kind K.
        for (int declared = 2; declared <= 40; declared += 2) {
            for (String next : new String[] {"ffc4", "ffdb", "fffe", "ffe2", "ffd9"}) {
                gridCase(vectors, "jfif/" + declared + "/" + next,
                    "@srgb3;i20," + next + "000500010203;d4,2;i4," + String.format("%04x", declared));
            }
        }
    }

    // ---- Fuzz ----

    static final String[] FUZZ_BASES = {
        "gray8", "gray13x9", "rgb16", "rgb21x11", "rgbprog", "grayprog", "rgbrst", "cmyk", "raster3",
        "raster2", "linear", "srgb", "srgb3", "graysrgb", "cmyksrgb", "grayicc", "tables", "abbrev",
    };

    /** A decode the image did not finish within {@link #LIMIT_SECONDS}:
     *  its thread is abandoned (it never returns) and the case records
     *  this class. */
    static final class NoResult extends Exception {
        NoResult() {
            super("no result within " + LIMIT_SECONDS + " s");
        }
    }

    static final int LIMIT_SECONDS = 30;
    static java.util.concurrent.ExecutorService worker =
        java.util.concurrent.Executors.newSingleThreadExecutor(daemon());
    static int abandoned;

    static java.util.concurrent.ThreadFactory daemon() {
        return task -> {
            Thread thread = new Thread(task);
            thread.setDaemon(true);
            return thread;
        };
    }

    /** {@code dct(data)} with a time limit; more than twelve abandoned
     *  decodes stop the run, as they each keep a processor busy. */
    static String limited(byte[] data) throws Exception {
        java.util.concurrent.Future<String> result = worker.submit(() -> dct(data));
        try {
            return result.get(LIMIT_SECONDS, java.util.concurrent.TimeUnit.SECONDS);
        } catch (java.util.concurrent.TimeoutException late) {
            worker.shutdownNow();
            worker = java.util.concurrent.Executors.newSingleThreadExecutor(daemon());
            if (++abandoned > 12) {
                throw new IllegalStateException("too many abandoned decodes");
            }
            throw new NoResult();
        } catch (java.util.concurrent.ExecutionException failed) {
            Throwable cause = failed.getCause();
            if (cause instanceof Exception exception) {
                throw exception;
            }
            throw (Error) cause;
        }
    }

    /** The stream each decoding thread reads, for {@link #hang}. */
    static final Map<Thread, ImageInputStream> WATCHED = new java.util.concurrent.ConcurrentHashMap<>();

    /** Runs {@code dct} on each input (hex, or {@code @file}) in its own
     *  thread, all at once, for up to {@code seconds}; every 60 s it prints,
     *  per unfinished input, the thread's CPU time, the stream position and
     *  the probe's own frames on the thread's stack (only this class's: no
     *  other frame is printed), then whether each finished and how. */
    static void hang(int seconds, String[] inputs) throws Exception {
        java.lang.management.ThreadMXBean bean = java.lang.management.ManagementFactory.getThreadMXBean();
        List<Thread> threads = new ArrayList<>();
        String[] results = new String[inputs.length];
        for (int index = 0; index < inputs.length; index++) {
            String argument = inputs[index];
            byte[] data = argument.startsWith("@")
                ? fromHex(new String(java.nio.file.Files.readAllBytes(
                    java.nio.file.Path.of(argument.substring(1))), StandardCharsets.US_ASCII).trim())
                : fromHex(argument);
            int slot = index;
            Thread thread = new Thread(() -> {
                try {
                    results[slot] = "returned " + dct(data);
                } catch (Throwable thrown) {
                    results[slot] = "threw " + thrown;
                }
            });
            thread.setDaemon(true);
            threads.add(thread);
            thread.start();
        }
        long start = System.nanoTime();
        while (true) {
            Thread.sleep(60_000);
            long elapsed = (System.nanoTime() - start) / 1_000_000_000L;
            boolean running = false;
            for (int index = 0; index < threads.size(); index++) {
                Thread thread = threads.get(index);
                if (!thread.isAlive()) {
                    continue;
                }
                running = true;
                ImageInputStream iis = WATCHED.get(thread);
                long position = -1;
                try {
                    position = iis == null ? -1 : iis.getStreamPosition();
                } catch (IOException ignored) {
                    // Reported as -1.
                }
                StringBuilder frames = new StringBuilder();
                for (StackTraceElement frame : thread.getStackTrace()) {
                    if (frame.getClassName().equals("ImageioJpegProbe")) {
                        frames.append(' ').append(frame.getMethodName()).append(':').append(frame.getLineNumber());
                    }
                }
                System.out.println("t=" + elapsed + "s input=" + index + " cpu="
                    + bean.getThreadCpuTime(thread.threadId()) / 1_000_000_000L + "s position=" + position
                    + " probe-frames=" + frames);
            }
            System.out.flush();
            if (!running || elapsed >= seconds) {
                break;
            }
        }
        for (int index = 0; index < inputs.length; index++) {
            System.out.println("input=" + index + " "
                + (threads.get(index).isAlive() ? "no result after " + seconds + " s" : results[index]));
        }
        System.out.flush();
        Runtime.getRuntime().halt(0);
    }

    static void fuzz(Vectors vectors, SplittableRandom random, int count) {
        List<String> crafted = craftedSegments(BASES.get("gray8"));
        List<String> profiles = craftedProfiles();
        for (int index = 0; index < count; index++) {
            String name = FUZZ_BASES[random.nextInt(FUZZ_BASES.length)];
            StringBuilder input = new StringBuilder("@").append(name);
            byte[] data = BASES.get(name).clone();
            int edits = 1 + random.nextInt(3);
            for (int edit = 0; edit < edits && data.length > 0; edit++) {
                String step;
                List<int[]> found = segments(data);
                int header = data.length;
                if (!found.isEmpty()) {
                    int[] last = found.get(found.size() - 1);
                    header = Math.min(data.length, last[0] + 4 + Math.max(0, last[2]));
                }
                switch (random.nextInt(9)) {
                    case 0, 1 -> {
                        int at = random.nextInt(Math.max(1, Math.min(data.length, header)));
                        step = "x" + at + "," + Integer.toHexString(1 + random.nextInt(255));
                    }
                    case 2 -> step = "x" + random.nextInt(data.length) + ","
                        + Integer.toHexString(1 << random.nextInt(8));
                    case 3 -> step = "t" + random.nextInt(data.length + 1);
                    case 4 -> {
                        if (found.isEmpty()) {
                            step = "t" + random.nextInt(data.length + 1);
                        } else {
                            int[] segment = found.get(random.nextInt(found.size()));
                            int length = switch (random.nextInt(3)) {
                                case 0 -> random.nextInt(8);
                                case 1 -> Math.max(0, segment[2] + random.nextInt(-8, 9)) & 0xffff;
                                default -> random.nextInt(0x10000);
                            };
                            String lengthEdits = setLength(data, segment[0], length);
                            step = lengthEdits.isEmpty() ? "t" + data.length : lengthEdits.substring(1);
                        }
                    }
                    case 5 -> {
                        int at = found.isEmpty() ? 2 : found.get(random.nextInt(found.size()))[0];
                        at = Math.min(at, data.length);
                        step = "i" + at + "," + crafted.get(random.nextInt(crafted.size()));
                    }
                    case 6 -> {
                        int at = found.isEmpty() ? 2 : found.get(random.nextInt(found.size()))[0];
                        at = Math.min(at, data.length);
                        step = "i" + at + "," + profiles.get(random.nextInt(profiles.size()));
                    }
                    case 7 -> {
                        if (found.isEmpty()) {
                            step = "t" + random.nextInt(data.length + 1);
                        } else {
                            int[] segment = found.get(random.nextInt(found.size()));
                            int length = Math.min(data.length - segment[0], 2 + segment[2]);
                            step = "d" + segment[0] + "," + length;
                        }
                    }
                    default -> {
                        int at = random.nextInt(data.length);
                        int length = Math.min(data.length - at, 1 + random.nextInt(16));
                        step = "d" + at + "," + length;
                    }
                }
                input.append(';').append(step);
                data = apply(input.toString());
            }
            if (large(data)) {
                index--;
                continue;
            }
            String text = input.toString();
            byte[] finalData = data;
            vectors.run("fuzz/" + index, text, () -> limited(finalData));
        }
    }

    /** Whether any SOFn-like bytes declare more than 2^22 pixels: such
     *  cases spend their time decoding nothing, so the generator draws
     *  again. */
    static boolean large(byte[] data) {
        for (int at = 0; at + 9 <= data.length; at++) {
            int code = data[at + 1] & 0xff;
            if ((data[at] & 0xff) == 0xff && code >= 0xc0 && code <= 0xcf
                    && code != 0xc4 && code != 0xc8 && code != 0xcc) {
                long height = ((data[at + 5] & 0xff) << 8) | (data[at + 6] & 0xff);
                long width = ((data[at + 7] & 0xff) << 8) | (data[at + 8] & 0xff);
                if (height * width > (1L << 16)) {
                    return true;
                }
            }
        }
        return false;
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
