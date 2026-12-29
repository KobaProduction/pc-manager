package com.kobaproduction.remote;

import android.nfc.FormatException;
import android.nfc.NdefMessage;
import android.nfc.NdefRecord;
import android.nfc.Tag;
import android.nfc.TagLostException;
import android.nfc.tech.Ndef;
import android.nfc.tech.NfcV;
import android.os.Parcelable;
import java.io.IOException;

final class NfcReader {
    private NfcReader() {}

    static PairingTag read(Tag tag, Parcelable[] messages) {
        try {
            PairingTag cached = fromIntent(messages);
            if (cached.token != null || tag == null) return cached;
            Ndef ndef = Ndef.get(tag);
            if (ndef != null) {
                NdefMessage message = ndef.getCachedNdefMessage();
                if (message != null) cached = inspect(message);
            }
            NfcV vicinity = NfcV.get(tag);
            return PairingTag.resolve(cached, () -> readNdef(ndef),
                vicinity == null ? null : () -> readVicinity(vicinity, tag.getId()));
        } catch (TagLostException lost) {
            return PairingTag.LOST;
        } catch (IOException | RuntimeException error) {
            return PairingTag.UNREADABLE;
        }
    }

    private static PairingTag fromIntent(Parcelable[] messages) {
        PairingTag result = PairingTag.UNREADABLE;
        if (messages == null) return result;
        for (Parcelable item : messages) {
            if (!(item instanceof NdefMessage)) continue;
            PairingTag next = inspect((NdefMessage)item);
            if (next.token != null) return next;
            if (result != PairingTag.INVALID) result = next;
        }
        return result;
    }

    private static PairingTag inspect(NdefMessage message) {
        PairingTag result = PairingTag.MISSING;
        for (NdefRecord record : message.getRecords()) {
            result = result.include(record.toMimeType(), record.getPayload());
            if (result.token != null) break;
        }
        return result;
    }

    private static PairingTag readNdef(Ndef tech) throws IOException {
        if (tech == null) return PairingTag.UNREADABLE;
        try (Ndef connection = tech) {
            connection.connect();
            NdefMessage message = connection.getNdefMessage();
            return message == null ? PairingTag.UNREADABLE : inspect(message);
        } catch (FormatException malformed) {
            throw new IOException(malformed);
        }
    }

    private static PairingTag readVicinity(NfcV tech, byte[] uid) throws IOException {
        try (NfcV connection = tech) {
            connection.connect();
            byte[] data = Type5Ndef.read(connection::transceive, uid);
            return data.length == 0 ? PairingTag.MISSING : inspect(new NdefMessage(data));
        } catch (FormatException malformed) {
            throw new IOException(malformed);
        }
    }
}
