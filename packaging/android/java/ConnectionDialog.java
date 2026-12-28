package com.kobaproduction.remote;

import android.app.Dialog;
import android.content.Context;
import android.graphics.Color;
import android.graphics.drawable.ColorDrawable;
import android.text.*;
import android.view.*;
import android.view.inputmethod.*;
import android.widget.*;
import java.util.Locale;

final class ConnectionDialog {
    private final MainActivity host;
    private final Context ui;
    private final Discovery.Computer pc;
    private final Dialog dialog;
    private final View body;
    private final EditText address, secret;
    private final Button submit;
    private final boolean fromTag, fromQr;
    private boolean password, busy;
    private String qrCode;

    ConnectionDialog(MainActivity activity, Discovery.Computer device, String qr) {
        host = activity;
        ui = activity.localized;
        pc = device;
        fromTag = pc != null && pc.nfc();
        fromQr = qr != null;
        dialog = new Dialog(host, android.R.style.Theme_Material_Dialog_NoActionBar);
        body = LayoutInflater.from(ui).inflate(R.layout.connection, null);
        dialog.setContentView(body);
        Window window = dialog.getWindow();
        window.addFlags(WindowManager.LayoutParams.FLAG_SECURE);
        window.setBackgroundDrawable(new ColorDrawable(Color.TRANSPARENT));
        window.setDimAmount(.64f);
        window.setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE);
        dialog.setOnCancelListener(d -> host.closeForm());
        body.findViewById(R.id.close).setOnClickListener(v -> host.closeForm());
        address = body.findViewById(R.id.address);
        secret = body.findViewById(R.id.secret);
        submit = body.findViewById(R.id.submit);
        submit.setOnClickListener(v -> submit());
        secret.setOnEditorActionListener((v, action, event) -> {
            if (action != EditorInfo.IME_ACTION_DONE) return false;
            submit();
            return true;
        });
        bind(qr);
    }

    private void bind(String qr) {
        boolean manual = pc == null && !fromQr;
        int title = manual ? R.string.connect_manual : R.string.connection;
        if (fromQr) title = R.string.connect_qr;
        if (fromTag) title = R.string.connect_nfc;
        text(R.id.dialog_title).setText(title);
        dialog.setTitle(ui.getString(title));
        visible(R.id.computer, !manual);
        visible(R.id.manual, manual);
        visible(R.id.credentials, !fromTag && !fromQr);
        if (manual) {
            address.setText(host.preferences.getString("ip", ""));
            RadioGroup group = body.findViewById(R.id.method);
            group.setOnCheckedChangeListener((g, id) -> method(id == R.id.password));
            group.check(host.preferences.getBoolean("password", false) ? R.id.password : R.id.code);
        } else if (fromQr) {
            String[] parts = qr.split("/", 2);
            text(R.id.name).setText(R.string.ip);
            text(R.id.host).setText(parts[0]);
            address.setText(parts[0]);
            qrCode = parts[1];
        } else {
            text(R.id.name).setText(pc.name);
            text(R.id.host).setText(pc.ip);
            address.setText(pc.ip);
            if (!fromTag) method(pc.password);
        }
        description();
    }

    private void description() {
        visible(R.id.description, fromTag || fromQr);
        text(R.id.description).setText(fromTag ? R.string.nfc_confirm : R.string.qr_confirm);
    }

    private void method(boolean usePassword) {
        password = usePassword;
        message(0);
        secret.setText("");
        for (int id : new int[]{R.id.code, R.id.password}) {
            boolean active = (id == R.id.password) == password;
            text(id).setBackgroundResource(active ? R.drawable.selected : android.R.color.transparent);
            text(id).setTextColor(ui.getColor(active ? R.color.accent : R.color.muted));
        }
        text(R.id.key_label).setText(password ? R.string.password : R.string.pin);
        secret.setHint(password ? R.string.password_hint : R.string.pin_hint);
        secret.setInputType(password ? InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD
            : InputType.TYPE_CLASS_NUMBER | InputType.TYPE_NUMBER_VARIATION_PASSWORD);
        secret.setFilters(new InputFilter[]{new InputFilter.LengthFilter(password ? 256 : 10)});
    }

    private void submit() {
        if (busy) { host.closeForm(); return; }
        String ip = address.getText().toString().trim();
        if (!android.util.Patterns.IP_ADDRESS.matcher(ip).matches() || ip.contains(":")) {
            address.requestFocus();
            message(R.string.invalid_ip);
            return;
        }
        String key = fromTag ? host.tag : fromQr ? qrCode : secret.getText().toString();
        if (key == null) { message(R.string.nfc_rejected); return; }
        if (!fromTag && !fromQr && (password ? !validPassword(key) : !key.matches("[0-9]{10}"))) {
            secret.requestFocus();
            message(password ? R.string.invalid_password : R.string.invalid_code);
            return;
        }
        host.connect(ip, key, password || fromTag);
    }

    private static boolean validPassword(String key) {
        int length = key.codePointCount(0, key.length());
        return length >= 12 && length <= 128 && key.trim().equals(key);
    }

    void open(boolean ready) {
        submit.setEnabled(ready);
        dialog.show();
        resize();
    }

    void resize() {
        android.util.DisplayMetrics metrics = host.getResources().getDisplayMetrics();
        int width = Math.min(metrics.widthPixels - Math.round(32 * metrics.density),
            Math.round(420 * metrics.density));
        dialog.getWindow().setLayout(width, WindowManager.LayoutParams.WRAP_CONTENT);
    }

    void close() {
        qrCode = null;
        secret.setText("");
        dialog.dismiss();
    }

    void remember() {
        host.preferences.edit().putString("ip", address.getText().toString().trim())
            .putBoolean("password", password).apply();
    }

    void message(int id) {
        visible(R.id.error, id != 0);
        if (id != 0) text(R.id.error).setText(id == R.string.rejected && fromTag ? R.string.nfc_rejected : id);
    }

    void busy(boolean waiting) {
        busy = waiting;
        message(0);
        visible(R.id.comparison, false);
        if (waiting) {
            secret.setText("");
            host.getSystemService(InputMethodManager.class).hideSoftInputFromWindow(body.getWindowToken(), 0);
            visible(R.id.description, true);
            text(R.id.description).setText(R.string.connecting);
        } else description();
        for (int id : new int[]{R.id.address, R.id.secret, R.id.password, R.id.code}) {
            body.findViewById(id).setEnabled(!waiting);
        }
        submit.setEnabled(true);
        submit.setText(waiting ? R.string.cancel : R.string.connect);
    }

    void compare(int number) {
        visible(R.id.comparison, true);
        text(R.id.description).setText(R.string.check_number);
        text(R.id.comparison).setText(String.format(Locale.ROOT, "%06d", number));
    }

    private TextView text(int id) { return body.findViewById(id); }
    private void visible(int id, boolean show) {
        body.findViewById(id).setVisibility(show ? View.VISIBLE : View.GONE);
    }
}
