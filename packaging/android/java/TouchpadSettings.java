package com.kobaproduction.remote;

import android.content.SharedPreferences;
import android.view.View;
import android.widget.SeekBar;
import android.widget.TextView;

/** Draft survives layout and locale changes. Only Apply changes the next session. */
final class TouchpadSettings implements SeekBar.OnSeekBarChangeListener {
    private static final int BUTTON = 56, RAIL = 52;
    static int height(SharedPreferences prefs) { return prefs.getInt("mouseHeight", BUTTON); }
    static int rail(SharedPreferences prefs) { return prefs.getInt("scrollWidth", RAIL); }

    static final class Draft {
        int buttonHeight, railWidth;
        Draft(SharedPreferences prefs) {
            buttonHeight = height(prefs);
            railWidth = rail(prefs);
        }
    }

    private final SharedPreferences prefs;
    private final Draft draft;
    private final SeekBar button, width;
    private final TextView heightValue, widthValue;
    private final View actions, scroll, reset, apply;
    private final float density;

    TouchpadSettings(MainActivity host, View root, Draft draft) {
        this.draft = draft;
        prefs = host.preferences;
        density = root.getResources().getDisplayMetrics().density;
        button = root.findViewById(R.id.height);
        width = root.findViewById(R.id.width);
        heightValue = root.findViewById(R.id.height_value);
        widthValue = root.findViewById(R.id.width_value);
        actions = root.findViewById(R.id.preview_buttons);
        scroll = root.findViewById(R.id.preview_scroll);
        apply = root.findViewById(R.id.apply);
        reset = root.findViewById(R.id.defaults);
        button.setProgress(draft.buttonHeight);
        width.setProgress(draft.railWidth);
        button.setOnSeekBarChangeListener(this);
        width.setOnSeekBarChangeListener(this);
        apply.setOnClickListener(v -> save());
        reset.setOnClickListener(v -> {
            button.setProgress(BUTTON);
            width.setProgress(RAIL);
        });
        render();
    }

    private void save() {
        prefs.edit().putInt("mouseHeight", draft.buttonHeight)
            .putInt("scrollWidth", draft.railWidth).apply();
        render();
    }
    private void render() {
        draft.buttonHeight = button.getProgress();
        draft.railWidth = width.getProgress();
        actions.getLayoutParams().height = Math.round(draft.buttonHeight * density);
        scroll.getLayoutParams().width = Math.round(draft.railWidth * density);
        actions.requestLayout();
        scroll.requestLayout();
        heightValue.setText(draft.buttonHeight + " dp");
        widthValue.setText(draft.railWidth + " dp");
        enable(reset, draft.buttonHeight != BUTTON || draft.railWidth != RAIL);
        enable(apply, draft.buttonHeight != height(prefs) || draft.railWidth != rail(prefs));
    }
    private static void enable(View button, boolean enabled) {
        button.setEnabled(enabled);
        button.setAlpha(enabled ? 1f : .45f);
    }

    @Override public void onStartTrackingTouch(SeekBar s) {}
    @Override public void onStopTrackingTouch(SeekBar s) {}
    @Override public void onProgressChanged(SeekBar s, int progress, boolean fromUser) { render(); }
}
