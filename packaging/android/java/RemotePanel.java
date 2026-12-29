package com.kobaproduction.remote;

import android.app.Dialog;
import android.content.res.Configuration;
import android.content.pm.ActivityInfo;
import android.graphics.Color;
import android.graphics.drawable.ColorDrawable;
import android.os.Build;
import android.view.*;
import android.widget.*;

final class RemotePanel {
    private final MainActivity host;
    private Dialog dialog;
    private final RemoteKeyboard keyboard;
    private boolean full, active;
    private final View decor;
    private native boolean submit(int action, String text);
    private native void sizes(int height, int rail);
    private native void insets(int[] edges);

    RemotePanel(MainActivity activity) {
        host = activity;
        keyboard = new RemoteKeyboard(host,this::key);
        decor = host.getWindow().getDecorView();
    }

    void start() {
        active = true;
        sizes(TouchpadSettings.height(host.preferences), TouchpadSettings.rail(host.preferences));
        decor.addOnLayoutChangeListener(layout);
        resize();
    }
    void stop() {
        if (!active) return;
        active = false;
        decor.removeOnLayoutChangeListener(layout);
        if (dialog != null) dialog.dismiss();
        reset();
    }
    private final View.OnLayoutChangeListener layout = (v,l,t,r,b,ol,ot,or,ob) -> {
        if (r != or || b != ob) resize();
    };
    void resize() {
        if (dialog != null) {
            float density = host.getResources().getDisplayMetrics().density;
            Configuration config = host.getResources().getConfiguration();
            int width = Math.min(config.screenWidthDp - 32,448);
            dialog.getWindow().setLayout(Math.round(width * density), WindowManager.LayoutParams.WRAP_CONTENT);
        }
        decor.post(this::reportInsets);
    }
    @SuppressWarnings("deprecation")
    private void reportInsets() {
        WindowInsets safe = decor.getRootWindowInsets();
        if (!active || safe == null) return;
        insets(new int[]{safe.getStableInsetTop(),safe.getStableInsetRight(),
            safe.getStableInsetBottom(),safe.getStableInsetLeft()});
    }
    // WindowAction in keyboard.rs. Only an authenticated session opens panels.
    void handle(int action) {
        switch (action) {
            case 1: keyboard.show(); break;
            case 3: power(); break;
            case 4: rotate(); break;
            case 5: immersive(true); break;
            case 6: immersive(false); break;
            case 8: notice(R.string.input_denied); break;
            case 9: notice(R.string.input_slow); break;
            case 10: reset(); break;
            case 11: keyboard.hide(); break;
            case 12: if (dialog != null) dialog.dismiss(); break;
        }
    }

    boolean back() { return full && submit(5, ""); }
    private void reset() {
        keyboard.hide();
        if (full) immersive(false);
        host.setRequestedOrientation(ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED);
    }
    private void rotate() {
        boolean wide = host.getResources().getConfiguration().orientation == Configuration.ORIENTATION_LANDSCAPE;
        host.setRequestedOrientation(wide ? ActivityInfo.SCREEN_ORIENTATION_SENSOR_PORTRAIT
            : ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE);
    }
    @SuppressWarnings("deprecation")
    private void immersive(boolean enabled) {
        full = enabled;
        if (Build.VERSION.SDK_INT >= 30) {
            WindowInsetsController c = decor.getWindowInsetsController();
            if (c != null) {
                c.setSystemBarsBehavior(WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
                if (full) c.hide(WindowInsets.Type.systemBars());
                else c.show(WindowInsets.Type.systemBars());
            }
        } else {
            decor.setSystemUiVisibility(full ? View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY |
                View.SYSTEM_UI_FLAG_FULLSCREEN | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION : View.SYSTEM_UI_FLAG_VISIBLE);
        }
        resize();
    }

    private View open(int content, int title) {
        if (dialog != null) dialog.dismiss();
        Dialog panel = new Dialog(host,android.R.style.Theme_Material_Dialog_NoActionBar);
        View body = LayoutInflater.from(host.localized).inflate(R.layout.remote_panel,null);
        LinearLayout stack = body.findViewById(R.id.remote_body);
        LayoutInflater.from(host.localized).inflate(content,stack,true);
        panel.setContentView(body);
        ((TextView)body.findViewById(R.id.dialog_title)).setText(title);
        body.findViewById(R.id.close).setOnClickListener(v -> panel.dismiss());
        Window window = panel.getWindow();
        window.addFlags(WindowManager.LayoutParams.FLAG_SECURE);
        window.setBackgroundDrawable(new ColorDrawable(Color.TRANSPARENT));
        window.setDimAmount(.5f);
        panel.setOnDismissListener(d -> {
            if (panel == dialog) {
                dialog = null;
                if (full && active) immersive(true);
            }
        });
        dialog = panel;
        return body;
    }
    private void show() {
        dialog.show();
        resize();
    }
    void pause() { keyboard.hide(); }
    private void notice(int error) {
        Toast.makeText(host,host.localized.getString(error),Toast.LENGTH_SHORT).show();
    }
    private boolean key(int action, String text) {
        if (!active) return false;
        if (submit(action,text)) return true;
        notice(R.string.input_slow);
        return false;
    }
    private void power() {
        keyboard.hide();
        View body = open(R.layout.remote_power, R.string.remote_power);
        body.findViewById(R.id.sleep).setOnClickListener(v -> confirm(false));
        body.findViewById(R.id.shutdown).setOnClickListener(v -> confirm(true));
        show();
    }
    private void confirm(boolean shutdown) {
        View body = open(R.layout.remote_confirm,shutdown ? R.string.ask_shutdown : R.string.ask_sleep);
        body.findViewById(R.id.cancel).setOnClickListener(v -> dialog.dismiss());
        Button apply = body.findViewById(R.id.apply);
        apply.setText(shutdown ? R.string.pc_shutdown : R.string.pc_sleep);
        apply.setOnClickListener(v -> {
            apply.setEnabled(false);
            key(shutdown ? 4 : 3,"");
            dialog.dismiss();
        });
        show();
    }
}
