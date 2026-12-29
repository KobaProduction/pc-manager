package com.kobaproduction.remote;

import android.app.AlertDialog;
import android.content.Context;
import android.content.pm.PackageManager;
import android.os.Build;
import android.view.*;
import android.widget.*;
import java.util.LinkedHashMap;
import java.util.Map;
import com.kobaproduction.remote.PhoneService.Computer;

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
    private final Map<String, TrustedComputers.Computer> sessions = new LinkedHashMap<>();
    private Map<String, PhoneService.Listing> visible = new LinkedHashMap<>();
    private void searchExpired() {
        timedOut = true;
        if (host.waitingForTap()) {
            host.clearTap();
            host.refresh();
            message(R.string.nfc_not_found);
        }
        devices();
    }
    private final Runnable timeout = this::searchExpired;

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
            ui.getString(R.string.manual_hint), () -> host.openManual(null));
        beginSearch();
    }

    private void restart() {
        host.clearTap();
        message(0);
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
        sessions.clear();
        for (TrustedComputers.Computer pc : host.trusted.devices()) sessions.put(pc.id, pc);
        visible = PhoneService.visible(discovery.devices(), sessions.keySet());
        showSessions();
        showNearby();
    }

    private void showSessions() {
        saved.removeAllViews();
        for (TrustedComputers.Computer pc : sessions.values()) {
            PhoneService.Listing found = visible.get(pc.id);
            String detail = found != null ? ui.getString(found.pairingOnly() ? R.string.pair_available : R.string.saved_online)
                : ui.getString(R.string.last_address) + " · " + pc.address;
            row(saved, R.drawable.ic_pc, pc.name, detail, () -> host.select(found, pc));
        }
        root.findViewById(R.id.saved_group).setVisibility(sessions.isEmpty() ? View.GONE : View.VISIBLE);
    }

    private void showNearby() {
        computers.removeAllViews();
        for (PhoneService.Listing item : visible.values()) {
            Computer pc = item.pairing;
            if (pc == null || sessions.containsKey(pc.id)) continue;
            int detail = pc.nearby() ? R.string.pc_online
                : "password".equals(pc.auth) ? R.string.password : R.string.pin;
            row(computers, R.drawable.ic_pc, pc.name, ui.getString(detail), () -> host.select(item, null));
        }
        boolean onlySessions = !visible.isEmpty() && computers.getChildCount() == 0;
        TextView heading = root.findViewById(R.id.nearby_title);
        heading.setText(onlySessions ? R.string.saved_pcs : R.string.nearby);
        root.findViewById(R.id.saved_title).setVisibility(onlySessions ? View.GONE : View.VISIBLE);
        root.findViewById(R.id.empty).setVisibility(visible.isEmpty() ? View.VISIBLE : View.GONE);
        if (visible.isEmpty()) emptyState();
        else root.findViewById(R.id.refresh).setVisibility(View.VISIBLE);
    }

    void selectTag() {
        String id = PhoneService.selected(discovery.devices(), host.tag);
        if (id == null) return;
        PhoneService.Listing target = visible.get(id);
        if (target != null) host.select(target, sessions.get(id));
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
