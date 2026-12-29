package com.kobaproduction.remote;

import java.io.IOException;

/** NFC Forum Type 5, read-only ISO 15693 fallback for stacks without Ndef. */
final class Type5Ndef {
    interface Transport {
        byte[] transceive(byte[] command) throws IOException;
    }

    private static final int MAX_BYTES = 2048;
    private static final int READ_SINGLE = 0x20;
    private static final int EXTENDED_READ_SINGLE = 0x30;
    private final Transport radio;
    private final byte[] uid;
    private final long started = System.nanoTime();
    private int limit = MAX_BYTES;
    private int blockSize;
    private int blockIndex = -1;
    private byte[] response;
    private boolean extended;

    private Type5Ndef(Transport radio, byte[] uid) throws IOException {
        if (uid == null || uid.length != 8) throw new IOException("Invalid NFC-V UID");
        this.radio = radio;
        this.uid = uid;
    }

    static byte[] read(Transport radio, byte[] uid) throws IOException {
        Type5Ndef memory = new Type5Ndef(radio, uid);
        memory.load(0);
        return memory.message(memory.dataStart());
    }

    private void load(int block) throws IOException {
        if (Thread.currentThread().isInterrupted() || System.nanoTime() - started > 2_500_000_000L)
            throw new IOException("NFC-V read timeout");
        boolean wide = block > 255;
        if (wide && !extended) throw new IOException("Block outside short address range");
        byte[] request = new byte[wide ? 12 : 11];
        request[0] = 0x22; // Addressed, high data rate. Android adds the CRC.
        request[1] = (byte)(wide ? EXTENDED_READ_SINGLE : READ_SINGLE);
        System.arraycopy(uid, 0, request, 2, uid.length);
        request[10] = (byte)block;
        if (wide) request[11] = (byte)(block >>> 8);
        response = radio.transceive(request);
        if (response == null || response.length < 2 || response.length > 33 || (response[0] & 1) != 0)
            throw new IOException("NFC-V block read failed");
        if (blockSize != 0 && response.length != blockSize + 1)
            throw new IOException("Inconsistent NFC-V block size");
        blockSize = response.length - 1;
        blockIndex = block;
    }

    private int at(int offset) throws IOException {
        if (offset >= limit) throw new IOException("Truncated Type 5 data");
        int block = offset / blockSize;
        if (block != blockIndex) load(block);
        return response[1 + offset % blockSize] & 255;
    }

    private int dataStart() throws IOException {
        int magic = at(0);
        extended = magic == 0xe2;
        if ((!extended && magic != 0xe1) || (at(1) & 0xfc) != 0x40)
            throw new IOException("No readable Type 5 container");
        int units = at(2);
        int start = units == 0 ? 8 : 4;
        if (units == 0) units = at(6) * 256 + at(7);
        if (units == 0) throw new IOException("Empty Type 5 container");
        limit = Math.min(MAX_BYTES, start + units * 8);
        return start;
    }

    private byte[] message(int pos) throws IOException {
        while (pos < limit) {
            int type = at(pos++);
            if (type == 0) continue;
            if (type == 0xfe) return new byte[0];
            int length = at(pos++);
            if (length == 255) {
                length = at(pos) * 256 + at(pos + 1);
                pos += 2;
            }
            if (length > limit - pos) throw new IOException("Invalid Type 5 TLV length");
            if (type == 3) {
                byte[] result = new byte[length];
                for (int i = 0; i < length; i++) result[i] = (byte)at(pos + i);
                return result;
            }
            pos += length;
        }
        throw new IOException("Missing Type 5 terminator");
    }
}
