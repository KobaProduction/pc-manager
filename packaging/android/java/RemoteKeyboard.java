package com.kobaproduction.remote;

import android.graphics.PixelFormat;
import android.text.InputType;
import android.view.*;
import android.view.inputmethod.*;
import java.nio.charset.StandardCharsets;

// A focus target in the activity's own window. All visible keys belong to the IME.
final class RemoteKeyboard extends View {
    interface Sink { boolean send(int action, String text); }
    private final MainActivity host;
    private final Sink sink;
    private final InputMethodManager ime;
    private boolean open;

    RemoteKeyboard(MainActivity host, Sink sink) {
        super(host);
        this.host = host;
        this.sink = sink;
        ime = host.getSystemService(InputMethodManager.class);
        setFocusableInTouchMode(true);
        setImportantForAutofill(IMPORTANT_FOR_AUTOFILL_NO);
        setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
    }
    void show() {
        if (!open) {
            int flags = WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE
                | WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL | WindowManager.LayoutParams.FLAG_SECURE;
            WindowManager.LayoutParams panel = new WindowManager.LayoutParams(1,1,
                WindowManager.LayoutParams.TYPE_APPLICATION_PANEL,flags,PixelFormat.TRANSLUCENT);
            panel.token = host.getWindow().getDecorView().getWindowToken();
            panel.gravity = Gravity.TOP | Gravity.START;
            panel.softInputMode = WindowManager.LayoutParams.SOFT_INPUT_STATE_ALWAYS_VISIBLE
                | WindowManager.LayoutParams.SOFT_INPUT_ADJUST_NOTHING;
            host.getWindowManager().addView(this,panel);
            open = true;
        }
        requestFocus();
        post(() -> { if (open) ime.showSoftInput(this, InputMethodManager.SHOW_IMPLICIT); });
    }
    void hide() {
        if (!open) return;
        open = false;
        ime.hideSoftInputFromWindow(getWindowToken(),0);
        host.getWindowManager().removeViewImmediate(this);
    }

    @Override public boolean onCheckIsTextEditor() { return true; }
    @Override public InputConnection onCreateInputConnection(EditorInfo info) {
        info.inputType = InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
            | InputType.TYPE_TEXT_FLAG_MULTI_LINE;
        info.imeOptions = EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING | EditorInfo.IME_FLAG_NO_EXTRACT_UI
            | EditorInfo.IME_FLAG_NO_FULLSCREEN | EditorInfo.IME_ACTION_NONE;
        info.initialSelStart = info.initialSelEnd = 0;
        return new Keys();
    }

    @Override public boolean onKeyDown(int code, KeyEvent event) {
        if (!open) return false;
        if (code == KeyEvent.KEYCODE_DEL) return sink.send(1,"");
        if (code == KeyEvent.KEYCODE_ENTER || code == KeyEvent.KEYCODE_NUMPAD_ENTER) return sink.send(2,"");
        if (code == KeyEvent.KEYCODE_BACK) { hide(); return true; }
        int value = event.getUnicodeChar();
        return value > 0 && !Character.isISOControl(value)
            && sink.send(0,new String(Character.toChars(value)));
    }

    private final class Keys extends BaseInputConnection {
        private String composing = "";
        private boolean closed;
        Keys() { super(RemoteKeyboard.this,true); }
        @Override public void closeConnection() {
            closed = true;
            composing = "";
            super.closeConnection();
        }
        @Override public boolean setComposingText(CharSequence text, int cursor) {
            return replace(text.toString(), true);
        }
        @Override public boolean finishComposingText() {
            composing = "";
            return true;
        }
        @Override public boolean commitText(CharSequence text, int cursor) {
            return replace(text.toString(), false);
        }
        private boolean replace(String value, boolean partial) {
            if (!open || closed || value.getBytes(StandardCharsets.UTF_8).length > 1024) return false;
            // A composing update replaces its previous text. Forward only the changed suffix.
            int common = 0;
            while (common < composing.length() && common < value.length()
                    && composing.codePointAt(common) == value.codePointAt(common)) {
                common += Character.charCount(value.codePointAt(common));
            }
            int remove = composing.codePointCount(common,composing.length());
            composing = "";
            if (!erase(remove)) return false;
            String suffix = value.substring(common);
            String[] lines = suffix.replace("\r\n","\n").replace('\r','\n').split("\n",-1);
            for (int i=0; i<lines.length; i++) {
                if (i>0 && !sink.send(2,"")) return false;
                if (!lines[i].isEmpty() && !sink.send(0,lines[i])) return false;
            }
            if (partial) composing = value;
            return true;
        }
        private boolean erase(int count) {
            if (!open || closed || count < 0 || count > 128) return false;
            for (int i=0;i<count;i++) if (!sink.send(1,"")) return false;
            return true;
        }
        @Override public boolean deleteSurroundingText(int before, int after) {
            if (after != 0) return false;
            composing = "";
            return erase(before);
        }
        @Override public boolean deleteSurroundingTextInCodePoints(int before, int after) {
            return deleteSurroundingText(before,after);
        }
        @Override public boolean performEditorAction(int action) {
            composing = "";
            return open && !closed && sink.send(2,"");
        }
        @Override public boolean sendKeyEvent(KeyEvent event) {
            if (!open || closed) return false;
            composing = "";
            return event.getAction() != KeyEvent.ACTION_DOWN
                || RemoteKeyboard.this.onKeyDown(event.getKeyCode(),event);
        }
    }
}
