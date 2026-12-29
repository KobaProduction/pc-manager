package com.kobaproduction.remote;

import java.io.IOException;

/** Select the first usable pairing record. Never treat a missing cache as an empty tag. */
final class PairingTag {
    enum Status { READY, MISSING, INVALID, UNREADABLE, LOST }
    static final PairingTag MISSING = new PairingTag(Status.MISSING, null);
    static final PairingTag INVALID = new PairingTag(Status.INVALID, null);
    static final PairingTag UNREADABLE = new PairingTag(Status.UNREADABLE, null);
    static final PairingTag LOST = new PairingTag(Status.LOST, null);
    private static final String MIME = "application/vnd.kobaproduction.pcmanager";
    private static final String HEX = "0123456789abcdef";

    final Status status;
    final String token;

    private PairingTag(Status status, String token) {
        this.status = status;
        this.token = token;
    }

    PairingTag include(String type, byte[] payload) {
        if (token != null || !MIME.equalsIgnoreCase(type)) return this;
        if (payload == null || payload.length != 32) return INVALID;
        StringBuilder text = new StringBuilder("nfc:");
        for (byte b : payload) text.append(HEX.charAt((b & 255) >>> 4)).append(HEX.charAt(b & 15));
        return new PairingTag(Status.READY, text.toString());
    }

    interface Read {
        PairingTag read() throws IOException;
    }

    static PairingTag resolve(PairingTag cached, Read ndef, Read type5) throws IOException {
        if (cached.token != null) return cached;
        try {
            PairingTag live = ndef.read();
            if (live != UNREADABLE) return live;
        } catch (IOException failure) {
            if (type5 == null) throw failure;
        }
        return type5 == null ? cached : type5.read();
    }
}
