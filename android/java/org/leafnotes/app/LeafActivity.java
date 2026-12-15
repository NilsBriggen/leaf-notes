package org.leafnotes.app;

import android.app.NativeActivity;
import android.content.ActivityNotFoundException;
import android.content.ClipData;
import android.content.ContentResolver;
import android.content.ClipboardManager;
import android.content.ContentValues;
import android.content.Intent;
import android.database.Cursor;
import android.graphics.Color;
import android.graphics.Insets;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.Looper;
import android.provider.MediaStore;
import android.provider.OpenableColumns;
import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyProperties;
import android.util.Base64;
import android.view.DisplayCutout;
import android.util.Log;
import android.view.View;
import android.view.ViewGroup;
import android.view.Window;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.view.WindowManager;
import android.widget.Toast;

import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.io.OutputStream;
import java.security.KeyStore;
import java.util.ArrayList;
import java.util.List;
import java.util.Locale;
import java.util.concurrent.ConcurrentLinkedQueue;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;

import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import javax.crypto.spec.GCMParameterSpec;

/**
 * The few things a native app can't do on Android without Java: the system file picker (its
 * answer comes back to an Activity method), files shared into the app, opening attachments in
 * other apps, the hardware-backed key store, window insets, and the system language. Everything else is Rust.
 */
public class LeafActivity extends NativeActivity {
    private static final int PICK = 4200;
    private static final int CAMERA = 4400;
    /** Where the camera app writes the photo being taken (Pictures/Leaf Notes, so it's in the gallery too). */
    private Uri photo;
    /** Files that arrived (picked or shared), as "kind|displayName|path", collected by the Rust side. */
    private final ConcurrentLinkedQueue<String> incoming = new ConcurrentLinkedQueue<>();
    /** The soft keyboard's InputConnection (NativeActivity has none). */
    private ImeView ime;

    /** A text field is being edited: show the keyboard. secret: an API key or password; restart: a different field. */
    public void imeShow(final boolean secret, final boolean restart) {
        runOnUiThread(new Runnable() { public void run() { if (ime != null) ime.show(secret, restart); } });
    }

    /** No text field is being edited: hide the keyboard. */
    public void imeHide() {
        runOnUiThread(new Runnable() { public void run() { if (ime != null) ime.hide(); } });
    }

    /** The cursor was moved by hand: the keyboard starts a fresh word. */
    public void imeMoved() {
        runOnUiThread(new Runnable() { public void run() { if (ime != null) ime.moved(); } });
    }

    /** What the keyboard did since the last call (JSON, "" when nothing). */
    public String imeTake() { return ime == null ? "" : ime.take(); }

    @Override protected void onCreate(Bundle state) {
        // lifecycle lines under one tag: tools/android-smoke.sh counts them to prove an activity relaunch really happened
        Log.i("LeafNotes", "onCreate (pid " + android.os.Process.myPid() + ", restored: " + (state != null) + ")");
        super.onCreate(state);
        bio = new BioVault(this);
        edgeToEdge();
        // the keyboard talks to this view (see ImeView); it is invisible and only takes focus while a text field is edited
        ime = new ImeView(this);
        addContentView(ime, new ViewGroup.LayoutParams(1, 1));
        tidyInbox();
        if (state != null) photo = state.getParcelable("photo");
        takeShared(getIntent());
    }

    @Override protected void onDestroy() {
        Log.i("LeafNotes", "onDestroy (finishing: " + isFinishing() + ", changing configurations: " + isChangingConfigurations() + ")");
        super.onDestroy(); // NativeActivity: waits here until the native side has saved and returned from android_main
        Log.i("LeafNotes", "onDestroy done");
    }

    @Override protected void onSaveInstanceState(Bundle out) {
        super.onSaveInstanceState(out);
        if (photo != null) out.putParcelable("photo", photo);
    }

    @Override protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
        takeShared(intent);
    }

    /** Show the system file picker; kind is passed back with the result. */
    public void pickFile(final int kind, final String mime, final boolean many) {
        runOnUiThread(new Runnable() { public void run() {
            Intent i = new Intent(Intent.ACTION_OPEN_DOCUMENT);
            i.addCategory(Intent.CATEGORY_OPENABLE);
            i.setType(mime);
            if (mime.contains(",")) { i.setType("*/*"); i.putExtra(Intent.EXTRA_MIME_TYPES, mime.split(",")); }
            i.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, many);
            try { startActivityForResult(i, PICK + kind); }
            catch (ActivityNotFoundException e) { toast("No file picker is available on this device."); }
        }});
    }

    /** Take a photo with the camera app; it arrives like a picked picture (kind 1). */
    public void takePhoto() {
        runOnUiThread(new Runnable() { public void run() {
            try {
                if (Build.VERSION.SDK_INT < 29) {
                    File f = new File(FileShare.dir(LeafActivity.this), "photo-" + System.currentTimeMillis() + ".jpg");
                    f.createNewFile();
                    photo = FileShare.uri(f);
                } else {
                    ContentValues v = new ContentValues();
                    v.put(MediaStore.MediaColumns.DISPLAY_NAME, "Leaf Notes " + System.currentTimeMillis() + ".jpg");
                    v.put(MediaStore.MediaColumns.MIME_TYPE, "image/jpeg");
                    v.put(MediaStore.MediaColumns.RELATIVE_PATH, "Pictures/Leaf Notes");
                    photo = getContentResolver().insert(MediaStore.Images.Media.EXTERNAL_CONTENT_URI, v);
                }
                Intent i = new Intent(MediaStore.ACTION_IMAGE_CAPTURE).putExtra(MediaStore.EXTRA_OUTPUT, photo)
                    .addFlags(Intent.FLAG_GRANT_WRITE_URI_PERMISSION | Intent.FLAG_GRANT_READ_URI_PERMISSION);
                startActivityForResult(i, CAMERA);
            } catch (Exception e) { toast("No camera app is available."); }
        }});
    }

    @Override protected void onActivityResult(int request, int result, Intent data) {
        super.onActivityResult(request, result, data);
        if (request == CAMERA && photo != null) {
            final Uri u = photo;
            photo = null;
            final boolean own = FileShare.AUTHORITY.equals(u.getAuthority());
            if (result != RESULT_OK) { try { if (own) FileShare.file(this, u).delete(); else getContentResolver().delete(u, null, null); } catch (Exception e) { /* nothing to tidy */ } return; }
            new Thread(new Runnable() { public void run() {
                String[] copied = copyIn(u);
                if (copied != null) incoming.add("1|" + copied[0] + "|" + copied[1]);
                if (own) try { FileShare.file(LeafActivity.this, u).delete(); } catch (Exception e) { /* gone already */ }
            } }).start();
            return;
        }
        if (request < PICK || request > PICK + 99 || result != RESULT_OK || data == null) return;
        final int kind = request - PICK;
        final List<Uri> uris = new ArrayList<>();
        if (data.getClipData() != null) for (int k = 0; k < data.getClipData().getItemCount(); k++) uris.add(data.getClipData().getItemAt(k).getUri());
        else if (data.getData() != null) uris.add(data.getData());
        new Thread(new Runnable() { public void run() {
            for (Uri u : uris) {
                String[] copied = copyIn(u);
                if (copied != null) incoming.add(kind + "|" + copied[0] + "|" + copied[1]);
            }
        } }).start();
    }

    /** "Share to Leaf Notes" from other apps: files and text. */
    private void takeShared(Intent it) {
        if (it == null) return;
        String action = it.getAction();
        if (Intent.ACTION_SEND.equals(action)) {
            Uri u = it.getParcelableExtra(Intent.EXTRA_STREAM);
            String text = it.getStringExtra(Intent.EXTRA_TEXT);
            if (u != null) new Thread(new Runnable() { public void run() {
                String[] copied = copyIn(u);
                if (copied != null) incoming.add("0|" + copied[0] + "|" + copied[1]);
            } }).start();
            else if (text != null) {
                try {
                    // first line: what the other app calls it (Chrome: the page title), then the text itself
                    String subject = it.getStringExtra(Intent.EXTRA_SUBJECT);
                    if (subject == null || subject.trim().isEmpty()) {
                        CharSequence title = it.getCharSequenceExtra(Intent.EXTRA_TITLE);
                        subject = title == null ? "" : title.toString();
                    }
                    subject = subject.replace('\r', ' ').replace('\n', ' ').trim();
                    File f = new File(inbox(), System.nanoTime() + "-shared.txt");
                    try (OutputStream o = new FileOutputStream(f)) { o.write((subject + "\n" + text).getBytes("UTF-8")); }
                    incoming.add("10|shared.txt|" + f.getAbsolutePath());
                } catch (Exception e) { /* nothing arrives */ }
            }
        } else if (Intent.ACTION_SEND_MULTIPLE.equals(action)) {
            final ArrayList<Uri> us = it.getParcelableArrayListExtra(Intent.EXTRA_STREAM);
            if (us != null) new Thread(new Runnable() { public void run() {
                for (Uri u : us) {
                    String[] copied = copyIn(u);
                    if (copied != null) incoming.add("0|" + copied[0] + "|" + copied[1]);
                }
            } }).start();
        }
        it.setAction(null); // handled once
    }

    /** Something arrived (the app is woken to collect it). */
    public boolean hasIncoming() { return !incoming.isEmpty(); }

    /** Everything that arrived since the last call, one "kind|name|path" per line. */
    public String takeIncoming() {
        StringBuilder b = new StringBuilder();
        for (String s; (s = incoming.poll()) != null; ) b.append(s).append('\n');
        return b.toString();
    }

    private File inbox() { File d = new File(getCacheDir(), "incoming"); d.mkdirs(); return d; }

    /** Remove stale abandoned files in cache/incoming older than 24 hours. */
    private void tidyInbox() {
        File[] files = inbox().listFiles();
        if (files == null) return;
        long now = System.currentTimeMillis();
        for (File f : files) {
            if (now - f.lastModified() > 86_400_000L) f.delete();
        }
    }

    /** Copy a picked or shared document into the app, returning {cleanDisplayName, absolutePath}. */
    private String[] copyIn(Uri uri) {
        String name = "file";
        try (Cursor c = getContentResolver().query(uri, new String[]{OpenableColumns.DISPLAY_NAME}, null, null, null)) {
            if (c != null && c.moveToFirst() && c.getString(0) != null) name = c.getString(0);
        } catch (Exception e) { /* keep the default name */ }
        name = name.replaceAll("[^A-Za-z0-9._ -]", "_").replace('|', '_').trim();
        if (name.isEmpty()) name = "file";
        if (!name.contains(".")) {
            String type = getContentResolver().getType(uri), ext = type == null ? null : android.webkit.MimeTypeMap.getSingleton().getExtensionFromMimeType(type);
            if (ext != null) name = name + "." + ext;
        }
        File f = new File(inbox(), System.nanoTime() + "-" + name);
        try (InputStream in = getContentResolver().openInputStream(uri); OutputStream out = new FileOutputStream(f)) {
            if (in == null) return null;
            byte[] buf = new byte[65536];
            for (int n; (n = in.read(buf)) > 0; ) out.write(buf, 0, n);
            return new String[]{name, f.getAbsolutePath()};
        } catch (Exception e) {
            f.delete();
            return null;
        }
    }

    // ---- edge-to-edge drawing and window insets ----
    // The window is drawn under the system bars, the cutout and the keyboard. Every change of the insets is pushed to the
    // Rust side (src/insets.rs), which wakes the app: the next frame lays out with it. Nothing is polled on the native side.

    /** The latest insets as {top, bottom, left, right, ime, imeVisible (0/1)}; null until the system has dispatched any.
     *  top..right: system bars + display cutout (not the keyboard); ime: how far the keyboard reaches up from the bottom edge
     *  (0 for a floating keyboard, which takes no room). */
    private volatile int[] lastInsets;
    /** Android 8 to 10: the system UI flags in force (layout flags + light bars). */
    private int sysUi;

    @SuppressWarnings("deprecation")
    private void edgeToEdge() {
        final Window w = getWindow();
        // The keyboard is an inset, not a reason to move the window around. (Before Android 11 this is also what makes the
        // system count the keyboard in the window insets at all: the fallback when WindowInsets.Type.ime() isn't there.)
        w.setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE);
        w.setStatusBarColor(Color.TRANSPARENT);
        w.setNavigationBarColor(Color.TRANSPARENT);
        if (Build.VERSION.SDK_INT >= 29) { w.setStatusBarContrastEnforced(false); w.setNavigationBarContrastEnforced(false); }
        if (Build.VERSION.SDK_INT >= 28) {
            WindowManager.LayoutParams lp = w.getAttributes();
            lp.layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES;
            w.setAttributes(lp);
        }
        View decor = w.getDecorView();
        if (Build.VERSION.SDK_INT >= 30) w.setDecorFitsSystemWindows(false);
        else decor.setSystemUiVisibility(sysUi = View.SYSTEM_UI_FLAG_LAYOUT_STABLE | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION);
        decor.setOnApplyWindowInsetsListener(new View.OnApplyWindowInsetsListener() {
            @Override public WindowInsets onApplyWindowInsets(View v, WindowInsets wi) {
                pushInsets(wi);
                return wi; // not consumed, and not applied as padding: the app draws under the bars itself
            }
        });
        decor.requestApplyInsets();
    }

    @SuppressWarnings("deprecation")
    private static int[] computeInsets(WindowInsets wi) {
        if (Build.VERSION.SDK_INT >= 30) {
            Insets bars = wi.getInsets(WindowInsets.Type.systemBars() | WindowInsets.Type.displayCutout());
            Insets ime = wi.getInsets(WindowInsets.Type.ime());
            return new int[]{bars.top, bars.bottom, bars.left, bars.right, ime.bottom, wi.isVisible(WindowInsets.Type.ime()) ? 1 : 0};
        }
        // Android 8 to 10: with adjustResize the keyboard is part of the system window insets but not of the stable ones
        int top = wi.getSystemWindowInsetTop(), left = wi.getSystemWindowInsetLeft(), right = wi.getSystemWindowInsetRight();
        int bottom = wi.getStableInsetBottom(), ime = Math.max(0, wi.getSystemWindowInsetBottom() - wi.getStableInsetBottom());
        if (Build.VERSION.SDK_INT >= 28) {
            DisplayCutout dc = wi.getDisplayCutout();
            if (dc != null) {
                top = Math.max(top, dc.getSafeInsetTop()); bottom = Math.max(bottom, dc.getSafeInsetBottom());
                left = Math.max(left, dc.getSafeInsetLeft()); right = Math.max(right, dc.getSafeInsetRight());
            }
        }
        return new int[]{top, bottom, left, right, ime, ime > 0 ? 1 : 0};
    }

    private void pushInsets(WindowInsets wi) {
        int[] v = computeInsets(wi);
        lastInsets = v;
        try { ImeView.nativeInsets(v[0], v[1], v[2], v[3], v[4], v[5] != 0); }
        catch (UnsatisfiedLinkError e) { /* the Rust library isn't up yet: it asks once with getInsets() */ }
    }

    /** The latest insets (see lastInsets), or null before the system has dispatched any. */
    public int[] getInsets() { return lastInsets; }

    /** The app draws the bars' background: dark icons for a light page, light icons for a dark page. */
    @SuppressWarnings("deprecation")
    public void barsLight(final boolean light) {
        runOnUiThread(new Runnable() { public void run() {
            View decor = getWindow().getDecorView();
            if (Build.VERSION.SDK_INT >= 30) {
                WindowInsetsController c = decor.getWindowInsetsController();
                int both = WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS | WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS;
                if (c != null) c.setSystemBarsAppearance(light ? both : 0, both);
                return;
            }
            int flags = (Build.VERSION.SDK_INT >= 23 ? View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR : 0) | (Build.VERSION.SDK_INT >= 26 ? View.SYSTEM_UI_FLAG_LIGHT_NAVIGATION_BAR : 0);
            sysUi = light ? (sysUi | flags) : (sysUi & ~flags);
            decor.setSystemUiVisibility(sysUi);
        }});
    }

    @Override protected void onResume() {
        super.onResume();
        View decor = getWindow().getDecorView();
        if (decor != null) decor.requestApplyInsets(); // whatever changed while the app was away is dispatched (and pushed) again
    }

    /** Writing mode asked for the system bars to go (or come back). */
    private boolean immersive;

    /** Hide the status and navigation bars (a swipe from the edge shows them for a moment), or show them again.
     *  The window is edge to edge either way, so the insets that follow make the app lay out over the whole screen. */
    public void immersive(final boolean on) {
        runOnUiThread(new Runnable() { public void run() { immersive = on; applyImmersive(); } });
    }

    @SuppressWarnings("deprecation")
    private void applyImmersive() {
        View decor = getWindow().getDecorView();
        if (Build.VERSION.SDK_INT >= 30) {
            WindowInsetsController c = decor.getWindowInsetsController();
            if (c == null) return;
            if (immersive) {
                c.setSystemBarsBehavior(WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
                c.hide(WindowInsets.Type.systemBars());
            } else {
                c.show(WindowInsets.Type.systemBars());
            }
            return;
        }
        int flags = View.SYSTEM_UI_FLAG_HIDE_NAVIGATION | View.SYSTEM_UI_FLAG_FULLSCREEN | View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY;
        sysUi = immersive ? (sysUi | flags) : (sysUi & ~flags);
        decor.setSystemUiVisibility(sysUi);
    }

    /** The system takes immersive mode away when the window loses focus (a dialog, the share sheet): put it back. */
    @Override public void onWindowFocusChanged(boolean hasFocus) {
        super.onWindowFocusChanged(hasFocus);
        if (hasFocus && immersive) applyImmersive();
    }

    /** A copy of the file in Downloads/Leaf Notes, which other apps may read (null if that failed).
     *  Android 8 and 9: a copy other apps may read through FileShare instead. */
    private Uri toDownloads(String path, String name, String mime) throws Exception {
        if (Build.VERSION.SDK_INT < 29) {
            FileShare.tidy(this);
            File f = new File(FileShare.dir(this), name.replaceAll("[/\\\\]", "_").replaceFirst("^\\.+", "_"));
            try (InputStream in = new FileInputStream(path); OutputStream out = new FileOutputStream(f)) {
                byte[] buf = new byte[65536];
                for (int n; (n = in.read(buf)) > 0; ) out.write(buf, 0, n);
            }
            return FileShare.uri(f);
        }
        ContentResolver r = getContentResolver();
        ContentValues v = new ContentValues();
        v.put(MediaStore.MediaColumns.DISPLAY_NAME, name);
        v.put(MediaStore.MediaColumns.MIME_TYPE, mime);
        v.put(MediaStore.MediaColumns.RELATIVE_PATH, "Download/Leaf Notes");
        Uri u = r.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, v);
        if (u == null) { toast("Couldn't copy the file to Downloads."); return null; }
        try (InputStream in = new FileInputStream(path); OutputStream out = r.openOutputStream(u)) {
            if (out == null) throw new Exception("Couldn't open Downloads stream.");
            byte[] buf = new byte[65536];
            for (int n; (n = in.read(buf)) > 0; ) out.write(buf, 0, n);
        } catch (Exception e) {
            // Delete orphaned MediaStore row if copying failed.
            try { r.delete(u, null, null); } catch (Exception ignored) {}
            throw e;
        }
        return u;
    }

    /** Open an attachment in another app. */
    public void openFile(final String path, final String name, final String mime) {
        new Thread(new Runnable() { public void run() {
            try {
                final Uri u = toDownloads(path, name, mime);
                if (u == null) return;
                runOnUiThread(new Runnable() { public void run() {
                    Intent view = new Intent(Intent.ACTION_VIEW).setDataAndType(u, mime).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
                    try { startActivity(view); } catch (ActivityNotFoundException e) { toast("No app here can open this file. It's in Downloads/Leaf Notes."); }
                }});
            } catch (Exception e) { toast("Couldn't open the file: " + e.getMessage()); }
        }}).start();
    }

    /** Hand an exported file to the share menu (mail, Drive, Files…); a copy also stays in Downloads/Leaf Notes. */
    public void shareFile(final String path, final String name, final String mime) {
        new Thread(new Runnable() { public void run() {
            final Uri u;
            try { u = toDownloads(path, name, mime); } catch (Exception e) { toast("Couldn't share the file: " + e.getMessage()); return; }
            if (u == null) return;
            runOnUiThread(new Runnable() { public void run() {
            try {
                Intent send = new Intent(Intent.ACTION_SEND).setType(mime).putExtra(Intent.EXTRA_STREAM, u).putExtra(Intent.EXTRA_TITLE, name).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
                send.setClipData(ClipData.newUri(getContentResolver(), name, u));
                Intent chooser = Intent.createChooser(send, name);
                chooser.setClipData(send.getClipData());
                chooser.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
                chooser.putExtra(Intent.EXTRA_EXCLUDE_COMPONENTS, new android.content.ComponentName[] { new android.content.ComponentName(LeafActivity.this, LeafActivity.class) });
                startActivity(chooser);
            } catch (Exception e) { toast("Couldn't share the file: " + e.getMessage()); }
            }});
        }}).start();
    }

    private void toast(final String s) { runOnUiThread(new Runnable() { public void run() { Toast.makeText(LeafActivity.this, s, Toast.LENGTH_LONG).show(); } }); }

    /** Ask for microphone (and notification permission on Android 13+ so the foreground recording notice shows). */
    public void requestMic() {
        runOnUiThread(new Runnable() { public void run() {
            if (Build.VERSION.SDK_INT >= 33) {
                requestPermissions(new String[]{
                    android.Manifest.permission.RECORD_AUDIO,
                    "android.permission.POST_NOTIFICATIONS"
                }, 7);
            } else {
                requestPermissions(new String[]{android.Manifest.permission.RECORD_AUDIO}, 7);
            }
        }});
    }

    /** A recording started or stopped: hold the app in the foreground meanwhile (see RecordService). */
    public void recording(final boolean on) {
        runOnUiThread(new Runnable() { public void run() {
            Intent i = new Intent(LeafActivity.this, RecordService.class);
            try { if (on) startForegroundService(i); else stopService(i); }
            catch (Exception e) { if (on) toast("Recording may stop when the screen turns off."); }
        }});
    }

    // ---- clipboard (the native side has none on Android; see src/clip.rs) ----

    /** The clipboard's text; "" when it is empty or holds something that isn't text; null when it couldn't be read.
     *  ClipboardManager is used on the UI thread; the native render thread waits for it (briefly). */
    public String getClipboardText() {
        final String[] out = new String[1];
        final CountDownLatch done = new CountDownLatch(1);
        Runnable read = new Runnable() { public void run() {
            try {
                ClipboardManager cm = (ClipboardManager) getSystemService(CLIPBOARD_SERVICE);
                ClipData d = cm == null ? null : cm.getPrimaryClip();
                if (d == null || d.getItemCount() == 0 || d.getDescription() == null || !d.getDescription().hasMimeType("text/*")) out[0] = "";
                else { CharSequence t = d.getItemAt(0).coerceToText(LeafActivity.this); out[0] = t == null ? "" : t.toString(); }
            } catch (Exception e) { out[0] = null; /* e.g. Android refuses the read */ }
            finally { done.countDown(); }
        }};
        if (Looper.myLooper() == Looper.getMainLooper()) read.run();
        else {
            runOnUiThread(read);
            try { if (!done.await(1500, TimeUnit.MILLISECONDS)) return null; } catch (InterruptedException e) { Thread.currentThread().interrupt(); return null; }
        }
        return out[0];
    }

    /** Put text on the clipboard. */
    public void setClipboardText(final String text) {
        runOnUiThread(new Runnable() { public void run() {
            try {
                ClipboardManager cm = (ClipboardManager) getSystemService(CLIPBOARD_SERVICE);
                if (cm != null) cm.setPrimaryClip(ClipData.newPlainText("Leaf Notes", text));
            } catch (Exception e) { /* too large for the system, or refused: the in-app copy still works */ }
        }});
    }

    /** The system language ("de", "fr", "en" …). */
    public String language() { return Locale.getDefault().getLanguage(); }

    // ---- secrets: AES-GCM under a key that lives in the Android key store and never leaves it ----

    private SecretKey key() throws Exception {
        KeyStore ks = KeyStore.getInstance("AndroidKeyStore");
        ks.load(null);
        if (ks.containsAlias("leafnotes-secrets")) return ((KeyStore.SecretKeyEntry) ks.getEntry("leafnotes-secrets", null)).getSecretKey();
        KeyGenerator g = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore");
        g.init(new KeyGenParameterSpec.Builder("leafnotes-secrets", KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM).setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE).setKeySize(256).build());
        return g.generateKey();
    }

    /** Encrypt a secret; "" if the key store isn't available (the caller then keeps it as before). */
    public String protect(String plain) {
        try {
            Cipher c = Cipher.getInstance("AES/GCM/NoPadding");
            c.init(Cipher.ENCRYPT_MODE, key());
            byte[] iv = c.getIV(), data = c.doFinal(plain.getBytes("UTF-8"));
            byte[] out = new byte[iv.length + data.length];
            System.arraycopy(iv, 0, out, 0, iv.length);
            System.arraycopy(data, 0, out, iv.length, data.length);
            return Base64.encodeToString(out, Base64.NO_WRAP);
        } catch (Exception e) { return ""; }
    }

    /** Decrypt what protect() made; "" if it can't be (e.g. the app was reinstalled). */
    public String unprotect(String b64) {
        try {
            byte[] all = Base64.decode(b64, Base64.NO_WRAP);
            Cipher c = Cipher.getInstance("AES/GCM/NoPadding");
            c.init(Cipher.DECRYPT_MODE, key(), new GCMParameterSpec(128, all, 0, 12));
            return new String(c.doFinal(all, 12, all.length - 12), "UTF-8");
        } catch (Exception e) { return ""; }
    }

    // ---- fingerprint unlock of locked sections (BioVault; the rules are in src/biometric.rs) ----

    private BioVault bio;

    public boolean bioAvailable() { return bio != null && bio.available(); }
    public boolean bioEnrolled(long section, String salt) { return bio != null && bio.enrolled(section, salt); }
    /** key: a copy made for this call by the native side; BioVault wipes it. */
    public void bioEnroll(long section, String salt, byte[] key) { if (bio != null) bio.enroll(section, salt, key); else java.util.Arrays.fill(key, (byte) 0); }
    public void bioUnlock(long section) { if (bio != null) bio.unlock(section); }
    public String bioTake() { String s = bio == null ? null : bio.take(); return s == null ? "" : s; }
    public byte[] bioTakeKey(long section) { return bio == null ? null : bio.takeKey(section); }
    public void bioForget(long section) { if (bio != null) bio.forget(section); }

    @Override protected void onPause() {
        // a key unwrapped but not yet taken is wiped; a prompt on screen (which can pause the activity) stays up
        if (bio != null && !bio.prompting) bio.wipe();
        super.onPause();
    }

    @Override protected void onStop() {
        // out of sight: no prompt stays up and no key material is left on this side
        if (bio != null) bio.cancel();
        super.onStop();
    }
}
