package org.leafnotes.app;

import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.text.Editable;
import android.text.InputType;
import android.text.Selection;
import android.view.View;
import android.view.inputmethod.BaseInputConnection;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import android.view.inputmethod.InputMethodManager;

import org.json.JSONArray;
import org.json.JSONObject;

import java.util.concurrent.ConcurrentLinkedQueue;

/**
 * Gives the soft keyboard a real InputConnection. NativeActivity has none, so keyboards only sent raw key
 * events (no clipboard chip, suggestions, glide typing or dictation). This 1x1 invisible view takes the
 * focus while a text field is being edited; what the keyboard does to it (setComposingText, commitText,
 * deleteSurroundingText, the editor action, the paste menu action) is queued as JSON for the Rust side
 * (src/ime.rs), which feeds it to egui as IME events. Key events the keyboard sends still travel through
 * the normal input queue, as before.
 *
 * The Rust side owns the real text, so this view only mirrors what the keyboard did since the field was
 * focused (or the cursor last moved), enough for the keyboard's own context (capital letters after a full
 * stop, the previous word for predictions). Re-composing an earlier word is refused (setComposingRegion
 * returns false): egui could not replace text it did not mark as being composed.
 */
public class ImeView extends View {
    /** Wakes the Rust side (it then collects take()); implemented in src/droid.rs. NativeActivity loads the library
     *  by itself, which doesn't register it for JNI name lookup, so ask the class loader as well (the same
     *  library, already loaded: this only registers it). */
    private static native void nativeWake();
    /** The window insets changed (see LeafActivity.pushInsets); implemented in src/droid.rs. */
    static native void nativeInsets(int top, int bottom, int left, int right, int ime, boolean imeVisible);
    static { System.loadLibrary("leafnotes"); }

    /** The mirror starts with this, so a keyboard doesn't capitalise the first letter typed into the
     *  middle of a note (it can't see the real text before the cursor). */
    private static final String SEED = "a ";
    private static final int KEEP = 256;

    private final ConcurrentLinkedQueue<String> out = new ConcurrentLinkedQueue<>();
    private Conn conn;
    private boolean secret;

    public ImeView(Context c) {
        super(c);
        setImportantForAutofill(IMPORTANT_FOR_AUTOFILL_NO);
        setFocusableInTouchMode(false);
        setFocusable(false); // only focusable while a text field is edited: a focused editor would pop the keyboard up by itself
    }

    @Override public boolean onCheckIsTextEditor() { return true; }

    @Override public InputConnection onCreateInputConnection(EditorInfo ei) {
        if (conn != null) conn.dead = true;
        conn = new Conn(this);
        if (secret) {
            // API keys and passwords: shown as typed (egui draws the dots), no learning, no suggestions
            ei.inputType = InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS;
            ei.imeOptions = EditorInfo.IME_ACTION_DONE | EditorInfo.IME_FLAG_NO_EXTRACT_UI | EditorInfo.IME_FLAG_NO_FULLSCREEN | EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING;
        } else {
            ei.inputType = InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_MULTI_LINE | InputType.TYPE_TEXT_FLAG_CAP_SENTENCES | InputType.TYPE_TEXT_FLAG_AUTO_CORRECT;
            ei.imeOptions = EditorInfo.IME_ACTION_NONE | EditorInfo.IME_FLAG_NO_EXTRACT_UI | EditorInfo.IME_FLAG_NO_FULLSCREEN;
            conn.seed();
        }
        Editable e = conn.getEditable();
        ei.initialSelStart = Selection.getSelectionStart(e);
        ei.initialSelEnd = Selection.getSelectionEnd(e);
        ei.initialCapsMode = conn.getCursorCapsMode(ei.inputType);
        return conn;
    }

    /** A text field got (or kept) focus. restart: it is a different field or kind of field, start over. UI thread. */
    void show(boolean isSecret, boolean restart) {
        InputMethodManager imm = (InputMethodManager) getContext().getSystemService(Context.INPUT_METHOD_SERVICE);
        if (imm == null) return;
        if (secret != isSecret) restart = true;
        secret = isSecret;
        if (!isFocusable()) { setFocusable(true); setFocusableInTouchMode(true); }
        if (!hasFocus()) requestFocus(); // gaining focus starts the input connection by itself
        if (restart) {
            if (conn != null) { conn.dead = true; conn.wipe(); } // what the old connection still reports belongs to the old field (and may be a key)
            imm.restartInput(this);
        }
        imm.showSoftInput(this, 0);
    }

    /** No text field is edited any more. UI thread. */
    void hide() {
        InputMethodManager imm = (InputMethodManager) getContext().getSystemService(Context.INPUT_METHOD_SERVICE);
        if (imm != null) imm.hideSoftInputFromWindow(getWindowToken(), 0);
        if (conn != null) { conn.dead = true; conn.wipe(); } // a typed API key mustn't linger in the mirror
        clearFocus();
        setFocusable(false);
    }

    /** The cursor was moved by hand: the keyboard's context and composition no longer match. UI thread. */
    void moved() {
        if (conn == null || conn.dead) return;
        InputMethodManager imm = (InputMethodManager) getContext().getSystemService(Context.INPUT_METHOD_SERVICE);
        conn.reset();
        if (imm != null) {
            Editable e = conn.getEditable();
            imm.updateSelection(this, Selection.getSelectionStart(e), Selection.getSelectionEnd(e), -1, -1);
        }
    }

    /** Everything the keyboard did since the last call, as a JSON array ("" when nothing). */
    String take() {
        JSONArray a = new JSONArray();
        for (String s; (s = out.poll()) != null; ) {
            try { a.put(new JSONObject(s)); } catch (Exception e) { /* not ours */ }
        }
        return a.length() == 0 ? "" : a.toString();
    }

    private void emit(String kind, String text, int before, int after) {
        try {
            JSONObject o = new JSONObject().put("k", kind).put("t", text == null ? "" : text);
            if (before > 0 || after > 0) o.put("b", before).put("a", after);
            out.add(o.toString());
        } catch (Exception e) { return; }
        try { nativeWake(); } catch (UnsatisfiedLinkError e) { /* the Rust library isn't up yet: ime_take only runs once IME_PENDING is set, so this message waits in the queue until the next wake-up or a later keyboard message */ }
    }

    private final class Conn extends BaseInputConnection {
        /** Replaced by a newer connection or the field is gone: the keyboard may still call, nothing is passed on. */
        volatile boolean dead;

        /** Where the mirror's real text starts (what comes before is the seed). */
        private int base;

        Conn(View v) { super(v, true); }

        void seed() { reset(); }

        /** Forget everything the mirror holds (a field was left, a typed secret must not stay in memory). */
        void wipe() {
            Editable e = getEditable();
            removeComposingSpans(e);
            e.clear();
            base = 0;
        }

        /** Start the mirror afresh. */
        void reset() {
            Editable e = getEditable();
            removeComposingSpans(e);
            e.clear();
            if (!secret) e.append(SEED);
            base = e.length();
            Selection.setSelection(e, e.length());
        }

        /** Tell the keyboard where the cursor is now (as a text view does after every change). */
        void sync() {
            if (dead) return;
            InputMethodManager imm = (InputMethodManager) getContext().getSystemService(Context.INPUT_METHOD_SERVICE);
            Editable e = getEditable();
            if (imm != null) imm.updateSelection(ImeView.this, Selection.getSelectionStart(e), Selection.getSelectionEnd(e), getComposingSpanStart(e), getComposingSpanEnd(e));
        }

        private void trim() {
            Editable e = getEditable();
            if (e.length() > 2 * KEEP && getComposingSpanStart(e) < 0) {
                int cut = e.length() - KEEP;
                e.delete(0, cut);
                base = Math.max(0, base - cut);
            }
        }

        /** The mirror takes a key press the keyboard sent as a key event (egui gets the event itself). */
        private void mirrorKey(android.view.KeyEvent ev) {
            Editable e = getEditable();
            int a = Math.min(Selection.getSelectionStart(e), Selection.getSelectionEnd(e)), b = Math.max(Selection.getSelectionStart(e), Selection.getSelectionEnd(e));
            switch (ev.getKeyCode()) {
                case android.view.KeyEvent.KEYCODE_DEL:
                    if (a != b) { e.delete(a, b); }
                    else if (a > base) { int n = Character.charCount(Character.codePointBefore(e, a)); e.delete(a - n, a); }
                    break;
                case android.view.KeyEvent.KEYCODE_ENTER:
                    e.replace(a, b, "\n");
                    break;
                case android.view.KeyEvent.KEYCODE_FORWARD_DEL: case android.view.KeyEvent.KEYCODE_DPAD_LEFT: case android.view.KeyEvent.KEYCODE_DPAD_RIGHT:
                case android.view.KeyEvent.KEYCODE_DPAD_UP: case android.view.KeyEvent.KEYCODE_DPAD_DOWN: case android.view.KeyEvent.KEYCODE_MOVE_HOME:
                case android.view.KeyEvent.KEYCODE_MOVE_END: case android.view.KeyEvent.KEYCODE_PAGE_UP: case android.view.KeyEvent.KEYCODE_PAGE_DOWN:
                    reset(); // the cursor went somewhere the mirror can't follow
                    break;
                default: {
                    int u = ev.getUnicodeChar();
                    if (u > 0 && (ev.getMetaState() & (android.view.KeyEvent.META_CTRL_ON | android.view.KeyEvent.META_ALT_ON | android.view.KeyEvent.META_META_ON)) == 0) e.replace(a, b, new String(Character.toChars(u)));
                }
            }
        }

        @Override public boolean setComposingText(CharSequence text, int newCursorPosition) {
            if (dead) return false;
            boolean ok = super.setComposingText(text, newCursorPosition);
            emit("preedit", text.toString(), 0, 0);
            sync();
            return ok;
        }

        @Override public boolean commitText(CharSequence text, int newCursorPosition) {
            if (dead) return false;
            boolean ok = super.commitText(text, newCursorPosition);
            emit("commit", text.toString(), 0, 0);
            trim();
            sync();
            return ok;
        }

        @Override public boolean finishComposingText() {
            if (dead) return false;
            Editable e = getEditable();
            int s = getComposingSpanStart(e), f = getComposingSpanEnd(e);
            String composed = s >= 0 && f > s ? e.subSequence(s, f).toString() : null;
            boolean ok = super.finishComposingText();
            if (composed != null) emit("commit", composed, 0, 0); // ends it on the Rust side, the text stays
            sync();
            return ok;
        }

        @Override public boolean deleteSurroundingText(int before, int after) {
            if (dead) return false;
            Editable e = getEditable();
            int a = Selection.getSelectionStart(e), b = Selection.getSelectionEnd(e);
            int cs = getComposingSpanStart(e), ce = getComposingSpanEnd(e);
            if (cs >= 0 && ce >= 0) { a = Math.min(a, Math.min(cs, ce)); b = Math.max(b, Math.max(cs, ce)); }
            int from = Math.max(0, a - Math.max(0, before)), to = Math.min(e.length(), b + Math.max(0, after));
            // egui counts characters (code points), Android UTF-16 units
            int nb = before > 0 ? Character.codePointCount(e, from, a) + Math.max(0, before - a + from) : 0;
            int na = after > 0 ? Character.codePointCount(e, b, to) + Math.max(0, after - to + b) : 0;
            boolean ok = super.deleteSurroundingText(before, after);
            base = Math.min(base, from);
            emit("delete", "", nb, na);
            sync();
            return ok;
        }

        @Override public boolean deleteSurroundingTextInCodePoints(int before, int after) {
            if (dead) return false;
            boolean ok = super.deleteSurroundingTextInCodePoints(before, after);
            Editable e = getEditable();
            base = Math.min(base, Selection.getSelectionStart(e));
            emit("delete", "", Math.max(0, before), Math.max(0, after));
            sync();
            return ok;
        }

        /**
         * The keyboard takes the word before the cursor up again to correct it (the usual thing after Backspace
         * over a word). egui can only replace text it knows to be composed, so: delete those characters there
         * and start the same word as a composition. Only possible for text typed since the field was focused
         * (or the cursor last moved), ending at the cursor; otherwise declined.
         */
        @Override public boolean setComposingRegion(int start, int end) {
            if (dead) return false;
            Editable e = getEditable();
            int s = Math.min(start, end), f = Math.max(start, end);
            if (s < base || f > e.length() || s >= f) return false;
            if (Selection.getSelectionStart(e) != f || Selection.getSelectionEnd(e) != f) return false;
            finishComposingText(); // what was composed so far stays as it is
            String word = e.subSequence(s, f).toString();
            if (!super.setComposingRegion(s, f)) return false;
            emit("recompose", word, word.codePointCount(0, word.length()), 0);
            sync();
            return true;
        }

        /** Moving the cursor (a swipe on the space bar): the same number of arrow key presses. Selections can't be driven from here. */
        @Override public boolean setSelection(int start, int end) {
            if (dead) return false;
            Editable e = getEditable();
            int a = Selection.getSelectionStart(e), b = Selection.getSelectionEnd(e);
            if (start != end || a != b || start < base || start > e.length()) return false;
            if (start == a) return true;
            finishComposingText();
            int left = start < a ? Character.codePointCount(e, start, a) : 0, right = start > a ? Character.codePointCount(e, a, start) : 0;
            if (!super.setSelection(start, end)) return false;
            emit("move", "", left, right);
            sync();
            return true;
        }

        @Override public boolean performEditorAction(int action) {
            if (dead) return false;
            emit("enter", "", 0, 0);
            return true;
        }

        @Override public boolean performContextMenuAction(int id) {
            if (dead) return false;
            if (id == android.R.id.paste || id == android.R.id.pasteAsPlainText) {
                ClipboardManager cm = (ClipboardManager) getContext().getSystemService(Context.CLIPBOARD_SERVICE);
                ClipData clip = cm == null ? null : cm.getPrimaryClip();
                if (clip == null || clip.getItemCount() == 0) return false;
                CharSequence t = clip.getItemAt(0).coerceToText(getContext());
                if (t == null || t.length() == 0) return false;
                emit("paste", t.toString(), 0, 0);
                return true;
            }
            return false;
        }

        /** Key presses from the keyboard (Backspace, Enter, arrows) go through the normal input queue to egui, as before. */
        @Override public boolean sendKeyEvent(android.view.KeyEvent event) {
            if (dead) return false;
            if (event.getAction() == android.view.KeyEvent.ACTION_DOWN) { mirrorKey(event); sync(); }
            return super.sendKeyEvent(event);
        }

        @Override public boolean commitCompletion(android.view.inputmethod.CompletionInfo c) { return false; }
        @Override public boolean requestCursorUpdates(int mode) { return false; }
    }
}
