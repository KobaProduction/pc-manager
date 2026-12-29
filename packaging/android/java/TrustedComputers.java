package com.kobaproduction.remote;

import android.content.SharedPreferences;
import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyProperties;
import android.util.Base64;
import java.nio.charset.StandardCharsets;
import java.security.KeyStore;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import javax.crypto.spec.GCMParameterSpec;
import org.json.JSONObject;

/** The pairing secret never enters the UI, discovery packets or plaintext preferences. */
final class TrustedComputers {
    private static final String PREFIX = "computer.";
    private static final String ALIAS = "phone-pairing-v1";
    private static final ExecutorService worker = Executors.newSingleThreadExecutor();
    private final MainActivity host;
    private final SharedPreferences preferences;

    static final class Computer {
        final String id, name, address;
        Computer(String id, JSONObject data) throws Exception {
            this.id = id;
            name = data.getString("name");
            address = data.getString("address");
        }
    }

    TrustedComputers(MainActivity host) {
        this.host = host;
        preferences = host.getSharedPreferences("trusted", 0);
        worker.execute(() -> {
            SharedPreferences.Editor cleanup = preferences.edit();
            for (String key : preferences.getAll().keySet()) {
                if (key.startsWith("pending.")) cleanup.remove(key);
            }
            cleanup.apply();
        });
    }

    List<Computer> devices() {
        List<Computer> list = new ArrayList<>();
        for (String key : preferences.getAll().keySet()) {
            if (!key.startsWith(PREFIX)) continue;
            try {
                String id = key.substring(PREFIX.length());
                list.add(new Computer(id, read(id)));
            } catch (Exception invalid) { /* Skip unusable local metadata. */ }
        }
        list.sort((a,b) -> a.name.compareToIgnoreCase(b.name));
        return list;
    }

    private JSONObject read(String pc) throws Exception {
        return new JSONObject(preferences.getString(PREFIX + pc, ""));
    }

    private static SecretKey key(boolean create) throws Exception {
        KeyStore store = KeyStore.getInstance("AndroidKeyStore");
        store.load(null);
        if (store.containsAlias(ALIAS)) return (SecretKey)store.getKey(ALIAS, null);
        if (!create) throw new IllegalStateException();
        KeyGenerator generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore");
        generator.init(new KeyGenParameterSpec.Builder(ALIAS,
            KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE).setKeySize(256).build());
        return generator.generateKey();
    }

    void stage(int attempt, String pc, String name, String id, String token, String address) {
        worker.execute(() -> {
            try {
                if (!pc.matches("[0-9a-f]{64}")) throw new IllegalArgumentException();
                Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
                cipher.init(Cipher.ENCRYPT_MODE, key(true));
                cipher.updateAAD(pc.getBytes(StandardCharsets.UTF_8));
                byte[] encrypted = cipher.doFinal((id + token).getBytes(StandardCharsets.US_ASCII));
                JSONObject data = new JSONObject().put("name", name).put("address", address)
                    .put("iv", Base64.encodeToString(cipher.getIV(), Base64.NO_WRAP))
                    .put("ciphertext", Base64.encodeToString(encrypted, Base64.NO_WRAP));
                if (!preferences.edit().putString("pending." + attempt, data.toString()).commit())
                    throw new IllegalStateException();
                host.runOnUiThread(() -> host.staged(attempt));
            } catch (Exception failure) { host.runOnUiThread(() -> host.saveFailed(attempt, 0)); }
        });
    }

    void finish(int attempt, String pc, boolean accepted) {
        worker.execute(() -> {
            String key = "pending." + attempt;
            String value = preferences.getString(key, null);
            if (value == null) return;
            String previous = preferences.getString(PREFIX + pc, null);
            SharedPreferences.Editor edit = preferences.edit().remove(key);
            if (accepted) edit.putString(PREFIX + pc, value);
            if (!edit.commit() && accepted) {
                // A failed commit may already have modified the in-memory map.
                preferences.edit().putString(PREFIX + pc, previous).apply();
                host.runOnUiThread(() -> host.saveFailed(attempt, 0));
            } else if (accepted) host.runOnUiThread(host::savedChanged);
        });
    }

    void resume(int attempt, Computer pc, String address) {
        worker.execute(() -> {
            try {
                JSONObject data = read(pc.id);
                Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
                byte[] iv = Base64.decode(data.getString("iv"), Base64.NO_WRAP);
                cipher.init(Cipher.DECRYPT_MODE, key(false), new GCMParameterSpec(128, iv));
                cipher.updateAAD(pc.id.getBytes(StandardCharsets.UTF_8));
                byte[] raw = cipher.doFinal(Base64.decode(data.getString("ciphertext"), Base64.NO_WRAP));
                String value = new String(raw, StandardCharsets.US_ASCII);
                host.runOnUiThread(() -> host.startSaved(attempt, pc, address, value));
            } catch (Exception failure) { host.runOnUiThread(() -> host.savedError(attempt, pc)); }
        });
    }

    void connected(Computer pc, String address) {
        worker.execute(() -> {
            try {
                JSONObject data = read(pc.id).put("address", address);
                preferences.edit().putString(PREFIX + pc.id, data.toString()).apply();
            } catch (Exception ignored) { /* Keep the last known address. */ }
        });
    }

    void forget(Computer pc) {
        worker.execute(() -> {
            preferences.edit().remove(PREFIX + pc.id).apply();
            host.runOnUiThread(host::savedChanged);
        });
    }
}
