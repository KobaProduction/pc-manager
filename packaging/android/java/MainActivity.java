package com.kobaproduction.remote;

import android.app.*;
import android.content.*;
import android.content.res.Configuration;
import android.content.pm.PackageManager;
import android.graphics.Color;
import android.nfc.NfcAdapter;
import android.nfc.Tag;
import android.os.*;
import android.view.*;
import android.widget.*;
import java.util.Locale;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

public final class MainActivity extends NativeActivity {
    static { System.loadLibrary("pc_manager_android"); }
    private native boolean pair(String address, String value, boolean password);
    private int attempt;
    private String pendingComputer;
    private native boolean stored(int generation);
    private native boolean confirm(int number, int generation);
    boolean confirm(int number) { return confirm(number, attempt); }
    private native void control(int action, int generation);
    private void control(int action) { control(action, attempt); }
    private native boolean resumeDevice(String address, String id, String key);
    TrustedComputers trusted;
    private TrustedComputers.Computer restoring;
    private String address;

    private Dialog home;
    private RemotePanel remote;
    private ConnectPage page;
    private Discovery discovery;
    private Scanner scanner;
    private AndroidUpdates updates;
    SharedPreferences preferences;
    TouchpadSettings.Draft padDraft;
    private boolean foreground, ready, connected, connecting, settings;
    Context localized;
    private ConnectionDialog form;
    private boolean ru;
    String tag;
    private NfcAdapter nfc;
    private final ExecutorService tagReader = Executors.newSingleThreadExecutor();
    private boolean readerEnabled, readingTag;

    int language() {
        int fallback=preferences.contains("ru") ? (preferences.getBoolean("ru",false)?1:2) : 0;
        return preferences.getInt("language",fallback);
    }

    private void configureLocale() {
        Locale locale=language()==0 ? getResources().getConfiguration().getLocales().get(0)
            : language()==1 ? Locale.forLanguageTag("ru") : Locale.ENGLISH;
        ru="ru".equals(locale.getLanguage());
        Configuration config=new Configuration();
        config.setLocale(locale);
        ContextThemeWrapper theme=new ContextThemeWrapper(this,android.R.style.Theme_Material_NoActionBar);
        theme.applyOverrideConfiguration(config);
        localized=theme;
    }

    @Override public void onCreate(Bundle state) {
        super.onCreate(state);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
        preferences=getSharedPreferences("client", MODE_PRIVATE);
        configureLocale();
        trusted = new TrustedComputers(this);
        remote = new RemotePanel(this);
        nfc=NfcAdapter.getDefaultAdapter(this);
        discovery=new Discovery(this, this::devicesChanged);
        updates=new AndroidUpdates(this, () -> { if(page!=null) page.updateStatus(); });
        home=new Dialog(this, android.R.style.Theme_Material_NoActionBar);
        home.setCanceledOnTouchOutside(false);
        home.setOnCancelListener(d -> back());
        home.getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
        home.getWindow().setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE);
        if(Build.VERSION.SDK_INT>=30)home.getWindow().setDecorFitsSystemWindows(false);
        home.getWindow().setStatusBarColor(getColor(R.color.background));
        home.getWindow().setNavigationBarColor(getColor(R.color.background));
        rebuild();
        updates.automatic();
        handleTag(getIntent());
    }

    private void back() {
        if(connecting) closeForm();
        else if(settings) settings(false);
        else { finish(); return; }
        if(!isFinishing()) home.show();
    }

    @Override public void onBackPressed() {
        if(connected) { if (!remote.back()) control(0); } else back();
    }
    @Override public void onConfigurationChanged(Configuration config) {
        super.onConfigurationChanged(config);
        if (page == null) return;
        configureLocale();
        rebuild();
        if (form != null) form.resize();
        if (connected) remote.resize();
    }

    private void rebuild() {
        if (page != null) page.dispose();
        page = new ConnectPage(this, discovery, updates, settings);
        home.setContentView(page.layout());
        if (!connected && !isFinishing() && !home.isShowing()) home.show();
    }

    void settings(boolean open) {
        if (open) clearTap();
        settings = open;
        padDraft = open ? new TouchpadSettings.Draft(preferences) : null;
        rebuild();
        refresh();
    }

    void language(int choice) {
        preferences.edit().putInt("language", choice).apply();
        configureLocale();
        control(ru ? 2 : 1);
        rebuild();
    }

    private void devicesChanged() {
        if (page == null) return;
        page.devices();
        if (!waitingForTap() || !foreground || !ready || settings || form != null || connecting || connected) return;
        page.selectTag();
    }

    void select(PhoneService.Listing item, TrustedComputers.Computer saved) {
        showForm(item, null, saved);
    }

    void pairAgain(PhoneService.Computer pc) {
        if (connecting || connected || pc == null) return;
        dismissForm();
        PhoneService.Listing item = new PhoneService.Listing();
        item.pairing = pc;
        select(item, null);
    }

    void openManual(String qr) {
        showForm(null, qr, null);
    }

    private void showForm(PhoneService.Listing item, String qr, TrustedComputers.Computer saved) {
        if (form != null || settings || connecting || connected) return;
        clearTap();
        page.message(0);
        form = new ConnectionDialog(this, item, qr, saved);
        form.open(ready);
        refresh();
    }

    void closeForm() {
        if (connecting) {
            control(0);
            finishStorage(false);
            attempt++;
        }
        connecting = false;
        restoring = null;
        dismissForm();
        clearTap();
        page.beginSearch();
        refresh();
    }
    boolean waitingForTap() { return tag != null; }
    void clearTap() {
        tag = null;
    }

    private void dismissForm() {
        if (form != null) form.close();
        form = null;
    }

    void connect(String ip, String key, boolean password) {
        if (!ready || connecting || connected || form == null) return;
        attempt++;
        if (!pair(ip, key, password)) {
            form.message(R.string.invalid);
            return;
        }
        address = ip;
        connecting = true;
        form.busy(true);
        refresh();
    }

    public void rememberDevice(int generation, String pc, String name, String id, String key) {
        if (generation != attempt || !connecting || page == null) return;
        pendingComputer = pc;
        trusted.stage(generation, pc, name, id, key, address);
    }
    void staged(int generation) {
        if (generation != attempt || !connecting || page == null) return;
        if (!stored(generation)) saveFailed(generation, 0);
    }
    private void finishStorage(boolean accepted) {
        if (pendingComputer == null) return;
        trusted.finish(attempt, pendingComputer, accepted);
        pendingComputer = null;
    }
    public void saveFailed(int generation, int ignored) {
        if (generation != attempt || page == null) return;
        if (connecting) closeForm();
        Toast.makeText(localized, R.string.save_failed, Toast.LENGTH_LONG).show();
    }
    void savedChanged() {
        if (page != null) page.devices();
    }
    void restore(TrustedComputers.Computer pc, String ip) {
        if (!ready || connecting || connected || form == null || settings) return;
        attempt++;
        restoring = pc;
        connecting = true;
        address = ip;
        form.busy(true);
        refresh();
        trusted.resume(attempt, pc, ip);
    }
    void startSaved(int generation, TrustedComputers.Computer pc, String ip, String data) {
        if (generation != attempt || restoring != pc || page == null || !connecting) return;
        if (data.length() != 96 || !resumeDevice(ip, data.substring(0,32), data.substring(32)))
            savedError(generation, pc);
    }
    void savedError(int generation, TrustedComputers.Computer pc) {
        if (generation != attempt || page == null || pc != restoring) return;
        restoring = null;
        connecting = false;
        if (form != null) {
            form.busy(false);
            form.message(R.string.access_removed);
        }
        refresh();
    }
    public void remoteUi(int generation, int action) {
        if (generation != attempt) return;
        if (connected && !isDestroyed() && !isFinishing()) remote.handle(action);
    }

    // Only the Rust session can report successful authentication.
    public void linkStatus(int generation, int status) {
        if (generation != attempt) return;
        if (isFinishing() || isDestroyed() || page == null) return;
        if (status >= 100) {
            if (form != null) form.compare(status - 100);
            return;
        }
        boolean first = !ready;
        if (first) control(ru ? 2 : 1);
        ready = true;
        connecting = false;
        connected = status == 1;
        finishStorage(connected);
        if (connected) {
            if (form != null && restoring == null) form.remember();
            if (restoring != null) trusted.connected(restoring, address);
            restoring = null;
            dismissForm();
            tag = null;
            home.dismiss();
            remote.start();
        } else {
            boolean saved = restoring != null;
            restoring = null;
            remote.stop();
            if (!home.isShowing() && foreground) home.show();
            int error = status == 2 ? R.string.unreachable : status == 3 ? R.string.disconnected
                : status == 4 ? R.string.rejected : 0;
            if (form != null) {
                form.busy(false);
                form.message(saved && status == 4 ? R.string.access_removed : error);
            } else if (error != 0) page.message(saved && status == 4 ? R.string.access_removed : error);
        }
        refresh();
        if (first) devicesChanged();
    }
    @Override public void onResume() {
        super.onResume();
        foreground=true;
        devicesChanged();
        if(!connected && home!=null && !home.isShowing()) home.show();
        refresh();
    }
    @Override public void onPause() {
        foreground=false;
        remote.pause();
        if(scanner!=null) scanner.close();
        refresh();
        super.onPause();
    }
    @Override public void onDestroy() {
        finishStorage(false);
        remote.stop();
        dismissForm();
        if(page!=null) page.dispose();
        discovery.stop();
        tagReader.shutdownNow();
        updates.close();
        home.dismiss();
        page=null;
        super.onDestroy();
    }
    void refresh() {
        boolean active =foreground && !settings && !connected && !connecting;
        if(active && (tag!=null || preferences.getBoolean("discover",true))) discovery.start();
        else discovery.stop();
        if (nfc == null) return;
        boolean enable = active && form == null && preferences.getBoolean("nfc", true);
        if (enable == readerEnabled) return;
        try {
            if (enable) {
                int flags = NfcAdapter.FLAG_READER_NFC_V | NfcAdapter.FLAG_READER_NFC_A
                    | NfcAdapter.FLAG_READER_NFC_B | NfcAdapter.FLAG_READER_NFC_F;
                nfc.enableReaderMode(this, found -> runOnUiThread(() -> {
                    if (readerEnabled && foreground) readTag(found, null);
                }), flags, null);
            } else nfc.disableReaderMode(this);
            readerEnabled = enable;
        } catch (IllegalStateException | SecurityException unavailable) {
            readerEnabled = false;
        }
    }

    boolean supportsNfc(){return nfc!=null;}
    @Override protected void onNewIntent(Intent intent){
        super.onNewIntent(intent);
        handleTag(intent);
    }

    @SuppressWarnings("deprecation")
    private void handleTag(Intent intent) {
        if (!NfcAdapter.ACTION_NDEF_DISCOVERED.equals(intent.getAction())
            || connected || connecting || page == null) return;
        try {
            Parcelable source = intent.getParcelableExtra(NfcAdapter.EXTRA_TAG);
            Parcelable[] data = intent.getParcelableArrayExtra(NfcAdapter.EXTRA_NDEF_MESSAGES);
            if (settings) settings(false);
            readTag(source instanceof Tag ? (Tag)source : null, data);
        } catch (RuntimeException malformed) {
            clearTap();
            refresh();
            page.message(R.string.nfc_unreadable);
        }
    }

    private void readTag(Tag source, Parcelable[] data) {
        if (page == null || settings || connecting || connected || readingTag || form != null) return;
        clearTap();
        refresh();
        readingTag = true;
        page.message(0);
        tagReader.execute(() -> {
            PairingTag result = NfcReader.read(source, data);
            runOnUiThread(() -> tapped(result));
        });
    }

    private void tapped(PairingTag result) {
        readingTag = false;
        if (page == null || settings || connecting || connected || form != null) return;
        tag = result.token;
        switch (result.status) {
            case MISSING: page.message(R.string.bad_tag); break;
            case INVALID: page.message(R.string.nfc_invalid); break;
            case LOST: page.message(R.string.nfc_lost); break;
            case UNREADABLE: page.message(R.string.nfc_unreadable); break;
            case READY: page.message(0); break;
        }
        refresh();
        if (!waitingForTap()) return;
        page.beginSearch();
        devicesChanged();
    }
    void scan() {
        if(checkSelfPermission(android.Manifest.permission.CAMERA)!=PackageManager.PERMISSION_GRANTED) {
            requestPermissions(new String[]{android.Manifest.permission.CAMERA},7);
        } else openScanner();
    }
    @Override public void onRequestPermissionsResult(int code,String[] permissions,int[] grants) {
        super.onRequestPermissionsResult(code,permissions,grants);
        if(code!=7 || page==null) return;
        if(grants.length>0 && grants[0]==PackageManager.PERMISSION_GRANTED) openScanner();
        else page.message(R.string.no_camera);
    }
    private void openScanner(){
        if(scanner!=null) scanner.close();
        scanner=new Scanner(this, value -> {
            if(value==null) page.message(R.string.camera_error);
            else openManual(value);
        });
        scanner.open();
    }
}
