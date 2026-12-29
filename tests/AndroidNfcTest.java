package com.kobaproduction.remote;

import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.util.Arrays;

public final class AndroidNfcTest {
    private static final String MIME = "application/vnd.kobaproduction.pcmanager";
    private static final byte[] UID = {1, 2, 3, 4, 5, 6, 7, (byte)0xe0};

    public static void main(String[] args) throws IOException {
        discovery();
        sessions();
        lookup();
        recovery();
        laptop();
        extended();
        malformed();
        System.out.println("NFC record, live read, Type 5 and failure tests passed.");
    }

    private static void discovery() throws IOException {
        String id = "ab".repeat(32);
        String auth = "nearby";
        String hint = id.substring(0, 16);
        require(PhoneService.accepts("2", 9173, "code", id));
        require(PhoneService.accepts("2", 9173, auth, id));
        require(PhoneService.accepts("2", 9174, "trusted", id));
        require(!PhoneService.accepts("2", 9173, "trusted", id));
        require(!PhoneService.accepts("2", 9174, "password", id));
        require(!PhoneService.accepts("2", 9173, auth, ""));
        require(!PhoneService.accepts("1", 9173, "code", id));
        require(PhoneService.matchesTag(hint, "nfc:" + id));
        require(!PhoneService.matchesTag(hint, "nfc:" + "ca".repeat(32)));
        require(!PhoneService.matchesTag("code", null));
        java.net.InetAddress v6 = java.net.InetAddress.getByName("::1");
        java.net.InetAddress lan = java.net.InetAddress.getByName("192.168.1.30");
        java.net.InetAddress external = java.net.InetAddress.getByName("203.0.113.1");
        require(PhoneService.localAddress(Arrays.asList(v6, external)) == null);
        require("192.168.1.30".equals(PhoneService.localAddress(Arrays.asList(v6, external, lan))));
    }

    private static void sessions() {
        String id = "11".repeat(32);
        String tag = "ab".repeat(32);
        String hint = tag.substring(0, 16);
        PhoneService.Computer pair = new PhoneService.Computer("PC", "192.168.1.2", "nearby", id, hint);
        PhoneService.Computer saved = new PhoneService.Computer("PC", "192.168.1.3", "trusted", id, "");
        PhoneService.Computer other = new PhoneService.Computer("PC", "192.168.1.4", "code", "22".repeat(32), "");
        for (var services : Arrays.asList(Arrays.asList(pair,saved,other), Arrays.asList(other,saved,pair))) {
            var known = PhoneService.visible(services, java.util.Set.of(id));
            require(known.size() == 2 && known.get(id).resume == saved && known.get(id).pairing == pair);
            require(PhoneService.visible(services, java.util.Set.of()).get(id).pairing == pair);
            require(id.equals(PhoneService.selected(services, "nfc:" + tag)));
            require(PhoneService.selected(services, "nfc:" + id) == null);
        }
        var revoked = PhoneService.visible(Arrays.asList(pair), java.util.Set.of(id)).get(id);
        require(revoked.pairingOnly() && revoked.resume == null);
        var offlinePairing = PhoneService.visible(Arrays.asList(saved), java.util.Set.of(id)).get(id);
        require(offlinePairing.pairing == null && offlinePairing.resume == saved);
        require(PhoneService.visible(Arrays.asList(saved), java.util.Set.of()).isEmpty());
        PhoneService.Computer duplicate = new PhoneService.Computer("PC", other.ip, "code", other.id, hint);
        require(PhoneService.selected(Arrays.asList(pair, duplicate), "nfc:" + tag) == null);
    }

    private static void lookup() {
        PairingTag other = PairingTag.MISSING.include("text/plain", new byte[32]);
        require(other.status == PairingTag.Status.MISSING);
        PairingTag wrong = other.include(MIME, new byte[31]);
        require(wrong.status == PairingTag.Status.INVALID);
        byte[] bytes = new byte[32];
        bytes[1] = (byte)0xff;
        PairingTag valid = wrong.include(MIME.toUpperCase(java.util.Locale.ROOT), bytes);
        require(("nfc:00ff" + "00".repeat(30)).equals(valid.token));
        require(valid.include(MIME, new byte[32]) == valid);
    }

    private static void recovery() throws IOException {
        PairingTag ready = PairingTag.MISSING.include(MIME, new byte[32]);
        PairingTag.Read unexpected = () -> { throw new AssertionError("Unexpected tag I/O"); };
        PairingTag.Read failed = () -> { throw new IOException("NDEF unavailable"); };
        require(PairingTag.resolve(ready, unexpected, unexpected) == ready);
        require(PairingTag.resolve(PairingTag.UNREADABLE, () -> ready, unexpected) == ready);
        require(PairingTag.resolve(PairingTag.MISSING, () -> ready, unexpected) == ready);
        require(PairingTag.resolve(PairingTag.UNREADABLE, failed, () -> ready) == ready);
        require(PairingTag.resolve(PairingTag.UNREADABLE, () -> PairingTag.UNREADABLE, null)
            == PairingTag.UNREADABLE);
        require(PairingTag.resolve(PairingTag.UNREADABLE, () -> PairingTag.MISSING, unexpected)
            == PairingTag.MISSING);
    }

    private static void laptop() throws IOException {
        byte[] image = new byte[84];
        byte[] head = {(byte)0xe1, 0x40, (byte)0x80, 9, 3, 75, (byte)0xd2, 40, 32};
        System.arraycopy(head, 0, image, 0, head.length);
        System.arraycopy(MIME.getBytes(StandardCharsets.US_ASCII), 0, image, 9, 40);
        for (int i = 0; i < 32; i++) image[49 + i] = (byte)i;
        image[81] = (byte)0xfe;
        require(Arrays.equals(read(image, 4), Arrays.copyOfRange(image, 6, 81)));
    }

    private static void extended() throws IOException {
        byte[] image = new byte[1088];
        byte[] header = {(byte)0xe2, 0x40, 0, 0, 0, 0, 1, 0, 0, (byte)0xfd,
            (byte)0xff, 3, 0x20};
        System.arraycopy(header, 0, image, 0, header.length);
        image[813] = 3;
        image[814] = (byte)0xff;
        image[815] = 1;
        image[816] = 0;
        image[1072] = 42;
        require(Arrays.equals(read(image, 4), Arrays.copyOfRange(image, 817, 1073)));
        require(Arrays.equals(read(image, 8), Arrays.copyOfRange(image, 817, 1073)));
    }

    private static byte[] read(byte[] image, int width) throws IOException {
        return Type5Ndef.read(request -> {
            require(request[0] == 0x22);
            require(Arrays.equals(UID, Arrays.copyOfRange(request, 2, 10)));
            int index = request[10] & 255;
            if (request.length == 12) {
                require(request[1] == 0x30);
                index += (request[11] & 255) * 256;
            } else require(request[1] == 0x20 && request.length == 11);
            byte[] data = new byte[width + 1];
            System.arraycopy(image, index * width, data, 1, width);
            return data;
        }, UID);
    }

    private static void malformed() {
        expectFailure(request -> new byte[] {1, 16});
        expectFailure(request -> new byte[] {0, 1, 2, 3, 4});
        expectFailure(request -> request[10] == 0
            ? new byte[] {0, (byte)0xe1, 0x40, 1, 9}
            : new byte[] {0, 3, (byte)0xff, (byte)0xff, (byte)0xff});
        expectFailure(request -> request[10] == 0
            ? new byte[] {0, (byte)0xe1, 0x40, 1, 9}
            : new byte[] {0, 3});
    }

    private static void expectFailure(Type5Ndef.Transport radio) {
        try {
            Type5Ndef.read(radio, UID);
            throw new AssertionError("Invalid memory accepted");
        } catch (IOException expected) { }
    }

    private static void require(boolean valid) {
        if (!valid) throw new AssertionError();
    }
}
