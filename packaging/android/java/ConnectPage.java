package com.kobaproduction.remote;

import android.app.AlertDialog;
import android.content.Context;
import android.content.pm.PackageManager;
import android.os.Build;
import android.view.*;
import android.widget.*;
import java.util.Locale;

final class ConnectPage {
    private final MainActivity host;
    private final Context ui;
    private final Discovery discovery;
    private final AndroidUpdates updates;
    private final LayoutInflater inflater;
    private final ScrollView root;
    private final LinearLayout primary, secondary;
    private LinearLayout computers, saved;
    private boolean timedOut;
    private final Runnable timeout = () -> { timedOut = true; devices(); };

    ConnectPage(MainActivity activity, Discovery discovery, AndroidUpdates updates, boolean settings) {
        host = activity;
        ui = host.localized;
        this.discovery = discovery;
        this.updates = updates;
        inflater = LayoutInflater.from(ui);
        root = (ScrollView) inflater.inflate(R.layout.home, null);
        primary = root.findViewById(R.id.primary);
        secondary = root.findViewById(R.id.secondary);
        adapt();
        tool(R.id.settings, () -> host.settings(!settings));
        if (settings) preferences();
        else nearby();
    }

    private void adapt() {
        int width = ui.getResources().getConfiguration().screenWidthDp;
        int pad = dp(Math.max(20, (width - 968) / 2));
        root.findViewById(R.id.content).setPaddingRelative(pad, dp(8), pad, dp(24));
        root.setOnApplyWindowInsetsListener((v, insets) -> {
            if (Build.VERSION.SDK_INT >= 30) {
                android.graphics.Insets bars = insets.getInsets(
                    WindowInsets.Type.systemBars() | WindowInsets.Type.displayCutout());
                v.setPadding(bars.left, bars.top, bars.right, bars.bottom);
            }
            return insets;
        });
        LinearLayout sections = root.findViewById(R.id.sections);
        boolean wide = width >= 680;
        sections.setOrientation(wide ? LinearLayout.HORIZONTAL : LinearLayout.VERTICAL);
        for (LinearLayout column : new LinearLayout[]{primary, secondary}) {
            LinearLayout.LayoutParams p = new LinearLayout.LayoutParams(wide ? 0 : -1, -2, wide ? 1 : 0);
            if (column == secondary) {
                if (wide) p.setMarginStart(dp(24)); else p.topMargin = dp(20);
            }
            column.setLayoutParams(p);
        }
    }

    private int dp(int value) {
        return Math.round(value * ui.getResources().getDisplayMetrics().density);
    }

    View layout() { return root; }
    void dispose() { root.removeCallbacks(timeout); }

    private void tool(int id, Runnable action) {
        root.findViewById(id).setOnClickListener(v -> action.run());
    }

    private void row(LinearLayout list, int icon, String name, String detail, Runnable action) {
        View row = inflater.inflate(R.layout.row, list, false);
        ((ImageView)row.findViewById(R.id.icon)).setImageResource(icon);
        ((TextView)row.findViewById(R.id.title)).setText(name);
        ((TextView)row.findViewById(R.id.subtitle)).setText(detail);
        row.setOnClickListener(v -> action.run());
        list.addView(row);
    }

    private void nearby() {
        inflater.inflate(R.layout.nearby, primary);
        saved = root.findViewById(R.id.saved_devices);
        inflater.inflate(R.layout.more, secondary);
        computers = root.findViewById(R.id.devices);
        tool(R.id.refresh, this::restart);
        tool(R.id.retry, this::restart);
        if (host.getPackageManager().hasSystemFeature(PackageManager.FEATURE_CAMERA_ANY)) {
            row(secondary, R.drawable.ic_qr, ui.getString(R.string.scan),
                ui.getString(R.string.scan_hint), host::scan);
        }
        row(secondary, R.drawable.ic_manual, ui.getString(R.string.manual),
            ui.getString(R.string.manual_hint), () -> host.open(null, null));
        beginSearch();
    }

    private void restart() {
        host.preferences.edit().putBoolean("discover", true).apply();
        discovery.stop();
        host.refresh();
        beginSearch();
    }

    void beginSearch() {
        timedOut = false;
        root.removeCallbacks(timeout);
        root.postDelayed(timeout, 12000);
        devices();
    }

    void devices() {
        if (computers == null) return;
        savedDevices();
        computers.removeAllViews();
        for (Discovery.Computer pc : discovery.devices()) {
            if ("trusted".equals(pc.auth) || pc.nfc() && !host.matches(pc)) continue;
            String mode = pc.nfc() ? "NFC" : ui.getString(pc.password ? R.string.password : R.string.pin);
            row(computers, R.drawable.ic_pc, pc.name, pc.ip + "  ·  " + mode, () -> host.open(pc, null));
        }
        boolean empty = computers.getChildCount() == 0;
        root.findViewById(R.id.empty).setVisibility(empty ? View.VISIBLE : View.GONE);
        if (empty) emptyState();
        else root.findViewById(R.id.refresh).setVisibility(View.VISIBLE);
    }

    private void savedDevices() {
        saved.removeAllViews();
        for (TrustedComputers.Computer pc : host.trusted.devices()) {
            String address = pc.address;
            boolean found = false;
            for (Discovery.Computer near : discovery.devices()) {
                if (near.id.equals(pc.id) && "trusted".equals(near.auth)) {
                    address = near.ip;
                    found = true;
                    break;
                }
            }
            String target = address;
            String detail = ui.getString(found ? R.string.available : R.string.last_address) + " · " + target;
            row(saved, R.drawable.ic_pc, pc.name, detail, () -> savedDialog(pc, target));
        }
        root.findViewById(R.id.saved_group).setVisibility(saved.getChildCount() == 0 ? View.GONE : View.VISIBLE);
    }

    void savedDialog(TrustedComputers.Computer pc, String ip) {
        new AlertDialog.Builder(ui).setTitle(pc.name).setMessage(ip)
            .setNegativeButton(R.string.close, null)
            .setPositiveButton(R.string.connect, (d,w) -> host.restore(pc, ip))
            .setNeutralButton(R.string.forget, (d,w) -> new AlertDialog.Builder(ui)
                .setTitle(pc.name).setMessage(R.string.forget_hint)
                .setNegativeButton(R.string.close, null)
                .setPositiveButton(R.string.forget, (v,i) -> host.trusted.forget(pc)).show())
            .show();
    }

    private void emptyState() {
        boolean disabled = host.tag == null && !host.preferences.getBoolean("discover", true);
        boolean retry = disabled || timedOut || discovery.failed;
        int title = host.tag == null ? R.string.searching : R.string.nfc_wait;
        if (timedOut) title = R.string.no_devices;
        if (discovery.failed) title = R.string.search_failed;
        if (disabled) title = R.string.search_off;
        ((TextView)root.findViewById(R.id.search)).setText(title);
        TextView hint = root.findViewById(R.id.hint);
        hint.setVisibility(disabled ? View.GONE : View.VISIBLE);
        hint.setText(retry || host.tag != null ? R.string.network_hint : R.string.search_info);
        Button button = root.findViewById(R.id.retry);
        button.setText(disabled ? R.string.enable : R.string.retry);
        button.setVisibility(retry ? View.VISIBLE : View.GONE);
        root.findViewById(R.id.refresh).setVisibility(retry ? View.INVISIBLE : View.VISIBLE);
    }

    void message(int id) {
        TextView notice = root.findViewById(R.id.notice);
        notice.setVisibility(id == 0 ? View.GONE : View.VISIBLE);
        if (id != 0) notice.setText(id);
    }

    private void toggle(int id, String key) {
        Switch sw = root.findViewById(id);
        sw.setChecked(host.preferences.getBoolean(key, true));
        sw.setOnCheckedChangeListener((button, on) -> host.preferences.edit().putBoolean(key, on).apply());
    }

    private void preferences() {
        root.findViewById(R.id.logo).setVisibility(View.GONE);
        root.findViewById(R.id.settings).setVisibility(View.GONE);
        root.findViewById(R.id.back).setVisibility(View.VISIBLE);
        tool(R.id.back, () -> host.settings(false));
        ((TextView)root.findViewById(R.id.brand)).setText(R.string.settings);
        inflater.inflate(R.layout.preferences, primary);
        toggle(R.id.discover, "discover");
        if (host.supportsNfc()) toggle(R.id.nfc, "nfc");
        else root.findViewById(R.id.nfc).setVisibility(View.GONE);
        String[] languages = {ui.getString(R.string.system_language), "Русский", "English"};
        int selected = host.language();
        row(primary, R.drawable.ic_language, ui.getString(R.string.language),
            languages[selected], () -> selectLanguage(languages, selected));
        LinearLayout padColumn = ui.getResources().getConfiguration().screenWidthDp >= 680 ? secondary : primary;
        inflater.inflate(R.layout.remote_sizes, padColumn);
        if (padColumn == primary) root.findViewById(R.id.pad_section).setPadding(0,dp(20),0,0);
        if (padColumn == secondary) {
            inflater.inflate(R.layout.updates, primary);
            root.findViewById(R.id.updates_heading).setPadding(0,dp(20),0,0);
        } else inflater.inflate(R.layout.updates, secondary);
        new TouchpadSettings(host, root, host.padDraft);
        ((TextView)root.findViewById(R.id.version)).setText(updates.version);
        toggle(R.id.automatic, "automatic");
        tool(R.id.check, updates::action);
        updateStatus();
    }

    private void selectLanguage(String[] labels, int selected) {
        new AlertDialog.Builder(host).setTitle(ui.getString(R.string.language))
            .setSingleChoiceItems(labels, selected, (dialog, index) -> {
                dialog.dismiss();
                host.language(index);
            }).setNegativeButton(ui.getString(R.string.cancel), null).show();
    }

    void updateStatus() {
        Button check = root.findViewById(R.id.check);
        if (check == null) return;
        TextView status = root.findViewById(R.id.update_status);
        String message = updates.message();
        status.setVisibility(message.isEmpty() ? View.GONE : View.VISIBLE);
        status.setText(message);
        check.setText(updates.label());
        check.setEnabled(!updates.busy);
    }
}
