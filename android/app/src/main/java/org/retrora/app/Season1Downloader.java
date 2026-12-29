package org.retrora.app;

import android.content.Context;
import android.os.Handler;
import android.os.Looper;

import java.io.BufferedInputStream;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.zip.Inflater;

/**
 * Downloads Season 1 onto the phone the way ios/Retrora/Season1Remake.swift does: only the .pak files out of the build
 * zip (ranged GETs of the central directory, then each entry), plus {@code heights-1.8.1.bin}. Magic bytes decide a
 * real zip / height map, never HTTP status alone.
 */
public final class Season1Downloader {
    public static final String SEASON1_NAME = "Fortnite+Release-1.8.1-CL-3729133 (Rust)";
    private static final String HEIGHTS_URL = "https://retrora.org/gamefiles/1.8.1/heights-1.8.1.bin";
    private static final String BUILD_URL = "https://fortforge.co.uk/download/b5b3b7a9-4875-445b-8e16-f2f3729dc5dd/build";

    public interface Listener {
        void onProgress(String status, double fraction);

        void onDone();

        void onFailed(String why);
    }

    private final File paksDir;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final ExecutorService work = Executors.newSingleThreadExecutor();
    private volatile boolean cancelled;

    public Season1Downloader(Context context) {
        paksDir = new File(context.getFilesDir(), "Paks");
    }

    public File paksDirectory() {
        return paksDir;
    }

    public boolean installed() {
        return new File(paksDir, ".complete").isFile() && new File(paksDir, "heights-1.8.1.bin").isFile();
    }

    public void cancel() {
        cancelled = true;
    }

    public void start(Listener listener) {
        cancelled = false;
        work.execute(() -> {
            try {
                run(listener);
                main.post(listener::onDone);
            } catch (Exception e) {
                String why = e.getMessage() == null ? e.toString() : e.getMessage();
                main.post(() -> listener.onFailed(why));
            }
        });
    }

    private void run(Listener listener) throws Exception {
        if (!paksDir.exists() && !paksDir.mkdirs()) throw new IOException("could not make the Paks folder");
        publish(listener, "Reading the file list", 0);
        List<ZipEntry> entries = new ArrayList<>();
        for (ZipEntry e : centralDirectory()) {
            if (e.name.contains("/Content/Paks/") && e.name.endsWith(".pak")) entries.add(e);
        }
        if (entries.isEmpty()) throw new IOException("The zip's file list could not be read.");
        long total = 0;
        for (ZipEntry e : entries) total += e.compressedSize;
        long received = 0;
        for (int i = 0; i < entries.size(); i++) {
            checkCancelled();
            ZipEntry entry = entries.get(i);
            File file = new File(paksDir, new File(entry.name).getName());
            if (file.isFile() && file.length() == entry.size) {
                received += entry.compressedSize;
                publish(listener, "Downloading game files " + (i + 1) + " of " + entries.size(), (double) received / total);
                continue;
            }
            publish(listener, "Downloading game files " + (i + 1) + " of " + entries.size(), (double) received / total);
            received += fetch(entry, file, listener, received, total);
        }
        File heights = new File(paksDir, "heights-1.8.1.bin");
        if (!heights.isFile()) {
            publish(listener, "Downloading the island", 0.99);
            byte[] data = get(HEIGHTS_URL);
            if (data.length < 4 || data[0] != 'R' || data[1] != 'H' || data[2] != 'M' || data[3] != '1') {
                throw new IOException("The island file is not a height map.");
            }
            writeAtomic(heights, data);
        }
        writeAtomic(new File(paksDir, ".complete"), new byte[0]);
        publish(listener, "Ready", 1);
    }

    private long fetch(ZipEntry entry, File file, Listener listener, long receivedBefore, long total) throws Exception {
        if (entry.method != 8 && entry.method != 0) throw new IOException("A file in the zip uses compression " + entry.method);
        byte[] header = range(entry.localHeaderOffset, entry.localHeaderOffset + 29);
        if (u32(header, 0) != 0x04034b50) throw new IOException("The zip's file list could not be read.");
        long dataStart = entry.localHeaderOffset + 30 + u16(header, 26) + u16(header, 28);
        File partial = new File(file.getPath() + ".part");
        try (FileOutputStream out = new FileOutputStream(partial)) {
            Inflater inflater = entry.method == 8 ? new Inflater(true) : null;
            try {
                long piece = 32L << 20;
                long pos = 0;
                long received = receivedBefore;
                while (pos < entry.compressedSize) {
                    checkCancelled();
                    long end = Math.min(pos + piece, entry.compressedSize) - 1;
                    byte[] data = null;
                    for (int attempt = 0; attempt < 8; attempt++) {
                        try {
                            data = range(dataStart + pos, dataStart + end);
                            break;
                        } catch (IOException e) {
                            if (attempt == 7) throw e;
                            Thread.sleep(2000);
                        }
                    }
                    boolean last = end + 1 == entry.compressedSize;
                    if (inflater != null) {
                        inflateInto(inflater, data, last, out);
                    } else {
                        out.write(data);
                    }
                    received += data.length;
                    publish(listener, "Downloading " + file.getName(), (double) received / total);
                    pos = end + 1;
                }
            } finally {
                if (inflater != null) inflater.end();
            }
        }
        if (partial.length() != entry.size) {
            //noinspection ResultOfMethodCallIgnored
            partial.delete();
            throw new IOException("A game file could not be unpacked.");
        }
        if (file.exists() && !file.delete()) throw new IOException("could not replace " + file.getName());
        if (!partial.renameTo(file)) throw new IOException("could not finish " + file.getName());
        return entry.compressedSize;
    }

    private static void inflateInto(Inflater inflater, byte[] input, boolean last, java.io.OutputStream out) throws IOException {
        try {
            inflater.setInput(input);
            byte[] buf = new byte[64 << 10];
            while (!inflater.needsInput() || (last && !inflater.finished())) {
                int n = inflater.inflate(buf);
                if (n > 0) out.write(buf, 0, n);
                if (inflater.finished()) break;
                if (inflater.needsInput()) break;
                if (n == 0) break;
            }
            if (last && !inflater.finished()) {
                inflater.setInput(new byte[0]);
                while (!inflater.finished()) {
                    int n = inflater.inflate(buf);
                    if (n <= 0) break;
                    out.write(buf, 0, n);
                }
            }
        } catch (java.util.zip.DataFormatException e) {
            throw new IOException("A game file could not be unpacked.", e);
        }
    }

    private List<ZipEntry> centralDirectory() throws Exception {
        long len = totalLength();
        long tailSize = Math.min(len, 65_536 + 22 + 20 + 56);
        byte[] tail = range(len - tailSize, len - 1);
        int eocd = lastSignature(tail, 0x06054b50);
        if (eocd < 0) throw new IOException("The zip's file list could not be read.");
        long cdSize = u32(tail, eocd + 12) & 0xffffffffL;
        long cdOffset = u32(tail, eocd + 16) & 0xffffffffL;
        if (cdOffset == 0xffffffffL || cdSize == 0xffffffffL) {
            int loc = lastSignature(tail, 0x07064b50);
            if (loc < 0) throw new IOException("The zip's file list could not be read.");
            long z64 = u64(tail, loc + 8);
            byte[] z = range(z64, z64 + 55);
            if (u32(z, 0) != 0x06064b50) throw new IOException("The zip's file list could not be read.");
            cdSize = u64(z, 40);
            cdOffset = u64(z, 48);
        }
        byte[] cd = range(cdOffset, cdOffset + cdSize - 1);
        List<ZipEntry> out = new ArrayList<>();
        int p = 0;
        while (p + 46 <= cd.length && u32(cd, p) == 0x02014b50) {
            int method = u16(cd, p + 10);
            long comp = u32(cd, p + 20) & 0xffffffffL;
            long size = u32(cd, p + 24) & 0xffffffffL;
            int nameLen = u16(cd, p + 28);
            int extraLen = u16(cd, p + 30);
            int commentLen = u16(cd, p + 32);
            long offset = u32(cd, p + 42) & 0xffffffffL;
            String name = new String(cd, p + 46, nameLen, StandardCharsets.UTF_8);
            int e = p + 46 + nameLen;
            int eEnd = e + extraLen;
            while (e + 4 <= eEnd) {
                int id = u16(cd, e);
                int sz = u16(cd, e + 2);
                if (id == 1) {
                    int q = e + 4;
                    if (size == 0xffffffffL) {
                        size = u64(cd, q);
                        q += 8;
                    }
                    if (comp == 0xffffffffL) {
                        comp = u64(cd, q);
                        q += 8;
                    }
                    if (offset == 0xffffffffL) offset = u64(cd, q);
                }
                e += 4 + sz;
            }
            out.add(new ZipEntry(name, method, comp, size, offset));
            p = eEnd + commentLen;
        }
        return out;
    }

    private long totalLength() throws Exception {
        HttpURLConnection conn = (HttpURLConnection) new URL(BUILD_URL).openConnection();
        conn.setRequestProperty("User-Agent", "Mozilla/5.0");
        conn.setRequestProperty("Range", "bytes=0-3");
        conn.setConnectTimeout(30_000);
        conn.setReadTimeout(60_000);
        try {
            int code = conn.getResponseCode();
            if (code != 206) throw new IOException("The server answered " + code + ".");
            String cr = conn.getHeaderField("Content-Range");
            if (cr == null || !cr.contains("/")) throw new IOException("The zip's file list could not be read.");
            byte[] data = new byte[4];
            int got = 0;
            try (InputStream in = conn.getInputStream()) {
                while (got < 4) {
                    int n = in.read(data, got, 4 - got);
                    if (n <= 0) break;
                    got += n;
                }
            }
            if (got < 2 || data[0] != 'P' || data[1] != 'K') throw new IOException("The download is not a zip. Try again later.");
            return Long.parseLong(cr.substring(cr.lastIndexOf('/') + 1).trim());
        } finally {
            conn.disconnect();
        }
    }

    private byte[] range(long start, long end) throws IOException {
        HttpURLConnection conn = (HttpURLConnection) new URL(BUILD_URL).openConnection();
        conn.setRequestProperty("User-Agent", "Mozilla/5.0");
        conn.setRequestProperty("Range", "bytes=" + start + "-" + end);
        conn.setConnectTimeout(30_000);
        conn.setReadTimeout(120_000);
        int code = conn.getResponseCode();
        if (code != 206) {
            conn.disconnect();
            throw new IOException("The server answered " + code + ".");
        }
        try (InputStream in = new BufferedInputStream(conn.getInputStream())) {
            return readAll(in, (int) (end - start + 1));
        } finally {
            conn.disconnect();
        }
    }

    private static byte[] get(String url) throws IOException {
        HttpURLConnection conn = (HttpURLConnection) new URL(url).openConnection();
        conn.setConnectTimeout(30_000);
        conn.setReadTimeout(120_000);
        int code = conn.getResponseCode();
        if (code != 200) {
            conn.disconnect();
            throw new IOException("The server answered " + code + ".");
        }
        try (InputStream in = new BufferedInputStream(conn.getInputStream())) {
            return readAll(in, Math.max(4096, conn.getContentLength()));
        } finally {
            conn.disconnect();
        }
    }

    private static byte[] readAll(InputStream in, int hint) throws IOException {
        ByteArrayOutputStream out = new ByteArrayOutputStream(Math.max(hint, 1024));
        byte[] buf = new byte[64 * 1024];
        int n;
        while ((n = in.read(buf)) >= 0) out.write(buf, 0, n);
        return out.toByteArray();
    }

    private static void writeAtomic(File file, byte[] data) throws IOException {
        File tmp = new File(file.getPath() + ".tmp");
        try (FileOutputStream out = new FileOutputStream(tmp)) {
            out.write(data);
        }
        if (file.exists() && !file.delete()) throw new IOException("could not replace " + file.getName());
        if (!tmp.renameTo(file)) throw new IOException("could not finish " + file.getName());
    }

    private void publish(Listener listener, String status, double fraction) {
        main.post(() -> listener.onProgress(status, Math.max(0, Math.min(1, fraction))));
    }

    private void checkCancelled() throws IOException {
        if (cancelled) throw new IOException("Download cancelled.");
    }

    private static int u16(byte[] b, int i) {
        return ByteBuffer.wrap(b, i, 2).order(ByteOrder.LITTLE_ENDIAN).getShort() & 0xffff;
    }

    private static int u32(byte[] b, int i) {
        return ByteBuffer.wrap(b, i, 4).order(ByteOrder.LITTLE_ENDIAN).getInt();
    }

    private static long u64(byte[] b, int i) {
        return ByteBuffer.wrap(b, i, 8).order(ByteOrder.LITTLE_ENDIAN).getLong();
    }

    private static int lastSignature(byte[] b, int sig) {
        for (int i = b.length - 4; i >= 0; i--) {
            if (u32(b, i) == sig) return i;
        }
        return -1;
    }

    private static final class ZipEntry {
        final String name;
        final int method;
        final long compressedSize;
        final long size;
        final long localHeaderOffset;

        ZipEntry(String name, int method, long compressedSize, long size, long localHeaderOffset) {
            this.name = name;
            this.method = method;
            this.compressedSize = compressedSize;
            this.size = size;
            this.localHeaderOffset = localHeaderOffset;
        }
    }
}
