package org.leafnotes.app;

import android.app.Activity;
import android.content.Context;
import android.content.DialogInterface;
import android.content.SharedPreferences;
import android.hardware.biometrics.BiometricManager;
import android.hardware.biometrics.BiometricPrompt;
import android.os.Build;
import android.os.CancellationSignal;
import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyPermanentlyInvalidatedException;
import android.security.keystore.KeyProperties;
import android.util.Base64;

import java.security.KeyStore;
import java.util.Arrays;
import java.util.concurrent.ConcurrentLinkedQueue;

import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import javax.crypto.spec.GCMParameterSpec;

/**
 * Fingerprint (or face) unlock of locked sections: Android 11+ and class 3 ("strong") biometrics only.
 *
 * A section's 32-byte key is wrapped with AES-256-GCM under a key in the Android key store that
 * - can only be used inside a BiometricPrompt that passed a strong biometric check (per use, no time window),
 * - is destroyed by the system when fingerprints or faces are added or removed (setInvalidatedByBiometricEnrollment),
 * - never leaves the key store (hardware-backed where the device has it).
 * The wrapped key, its IV and the section's salt sit in this app's private SharedPreferences; without the
 * person's finger they're useless. Plain key bytes only ever live in arrays that are wiped as soon as they've
 * been handed on, and on onStop (see LeafActivity). Results go to the native side through a queue of
 * "kind|section|status|detail" lines (src/biometric.rs).
 */
final class BioVault {
    private static final String ALIAS = "leafnotes-bio-v1";
    private static final String PREFS = "leafnotes-bio";
    private final Activity act;
    private final ConcurrentLinkedQueue<String> events = new ConcurrentLinkedQueue<>();
    private CancellationSignal cancel;
    /** The unwrapped key of the last unlock, until the native side takes it (or onStop wipes it). */
    private byte[] unlocked;
    private long unlockedSection = -1;
    /** A prompt is on screen (it may pause the activity: that must not cancel it). */
    volatile boolean prompting;

    BioVault(Activity a) { act = a; }

    /** Strong biometrics are set up and this Android can bind a key to them. */
    boolean available() {
        if (Build.VERSION.SDK_INT < 30) return false;
        BiometricManager m = act.getSystemService(BiometricManager.class);
        return m != null && m.canAuthenticate(BiometricManager.Authenticators.BIOMETRIC_STRONG) == BiometricManager.BIOMETRIC_SUCCESS;
    }

    private SharedPreferences prefs() { return act.getSharedPreferences(PREFS, Context.MODE_PRIVATE); }

    private static KeyStore store() throws Exception {
        KeyStore ks = KeyStore.getInstance("AndroidKeyStore");
        ks.load(null);
        return ks;
    }

    boolean enrolled(long section, String salt) {
        String v = prefs().getString("s" + section, null);
        if (v == null || !v.endsWith("|" + salt)) return false;
        try { return store().containsAlias(ALIAS); } catch (Exception e) { return false; }
    }

    void forget(long section) { prefs().edit().remove("s" + section).apply(); }

    /** Biometrics changed: the wrapping key is gone for good, and with it every kept section key. */
    private void invalidated() {
        prefs().edit().clear().apply();
        try { store().deleteEntry(ALIAS); } catch (Exception e) { /* already gone */ }
        events.add("any|0|invalid|");
    }

    private SecretKey wrappingKey() throws Exception {
        KeyStore ks = store();
        if (ks.containsAlias(ALIAS)) return ((KeyStore.SecretKeyEntry) ks.getEntry(ALIAS, null)).getSecretKey();
        KeyGenerator g = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore");
        g.init(new KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .setUserAuthenticationRequired(true)
            // every single use needs a strong biometric check in a prompt (0 s: no time window after it)
            .setUserAuthenticationParameters(0, KeyProperties.AUTH_BIOMETRIC_STRONG)
            .setInvalidatedByBiometricEnrollment(true)
            .build());
        return g.generateKey();
    }

    private interface Passed { void run(Cipher c) throws Exception; }

    private void prompt(final String kind, final long section, String title, final Cipher c, final Passed passed, final byte[] wipe) {
        final CancellationSignal signal = new CancellationSignal();
        cancel = signal;
        prompting = true;
        BiometricPrompt p = new BiometricPrompt.Builder(act)
            .setTitle(title)
            .setSubtitle("Leaf Notes")
            .setAllowedAuthenticators(BiometricManager.Authenticators.BIOMETRIC_STRONG)
            .setConfirmationRequired(false)
            .setNegativeButton("Use password", act.getMainExecutor(), new DialogInterface.OnClickListener() {
                public void onClick(DialogInterface d, int w) {
                    prompting = false;
                    if (wipe != null) Arrays.fill(wipe, (byte) 0);
                    events.add(kind + "|" + section + "|cancelled|");
                }
            })
            .build();
        p.authenticate(new BiometricPrompt.CryptoObject(c), signal, act.getMainExecutor(), new BiometricPrompt.AuthenticationCallback() {
            @Override public void onAuthenticationSucceeded(BiometricPrompt.AuthenticationResult r) {
                prompting = false;
                try { passed.run(r.getCryptoObject().getCipher()); }
                catch (Exception e) { events.add(kind + "|" + section + "|error|"); }
                finally { if (wipe != null) Arrays.fill(wipe, (byte) 0); }
            }
            @Override public void onAuthenticationError(int code, CharSequence msg) {
                prompting = false;
                if (wipe != null) Arrays.fill(wipe, (byte) 0);
                boolean cancelled = code == BiometricPrompt.BIOMETRIC_ERROR_USER_CANCELED || code == BiometricPrompt.BIOMETRIC_ERROR_CANCELED;
                events.add(kind + "|" + section + (cancelled ? "|cancelled|" : "|error|" + String.valueOf(msg).replace('|', ' ')));
            }
            // onAuthenticationFailed: a finger that didn't match; the prompt stays up for another try
        });
    }

    /** Keep `secret` (the section's key, a copy made for this call) for fingerprint unlock. Wiped whatever happens. */
    void enroll(final long section, final String salt, final byte[] secret) {
        act.runOnUiThread(new Runnable() { public void run() {
            Cipher c;
            try {
                c = Cipher.getInstance("AES/GCM/NoPadding");
                try { c.init(Cipher.ENCRYPT_MODE, wrappingKey()); }
                catch (KeyPermanentlyInvalidatedException e) { invalidated(); c.init(Cipher.ENCRYPT_MODE, wrappingKey()); }
            } catch (Exception e) {
                Arrays.fill(secret, (byte) 0);
                events.add("enroll|" + section + "|error|Fingerprint unlock isn't available on this device.");
                return;
            }
            prompt("enroll", section, "Unlock this section with your fingerprint", c, new Passed() {
                public void run(Cipher c) throws Exception {
                    byte[] iv = c.getIV(), wrapped = c.doFinal(secret);
                    byte[] all = new byte[iv.length + wrapped.length];
                    System.arraycopy(iv, 0, all, 0, iv.length);
                    System.arraycopy(wrapped, 0, all, iv.length, wrapped.length);
                    prefs().edit().putString("s" + section, Base64.encodeToString(all, Base64.NO_WRAP) + "|" + salt).apply();
                    events.add("enroll|" + section + "|ok|" + salt);
                }
            }, secret);
        }});
    }

    /** Ask for the finger and unwrap the key kept for `section`; the result waits in `unlocked`. */
    void unlock(final long section) {
        act.runOnUiThread(new Runnable() { public void run() {
            String v = prefs().getString("s" + section, null);
            int bar = v == null ? -1 : v.indexOf('|');
            if (bar < 0) { events.add("unlock|" + section + "|error|"); return; }
            final String salt = v.substring(bar + 1);
            final byte[] all = Base64.decode(v.substring(0, bar), Base64.NO_WRAP);
            Cipher c;
            try {
                c = Cipher.getInstance("AES/GCM/NoPadding");
                c.init(Cipher.DECRYPT_MODE, wrappingKey(), new GCMParameterSpec(128, all, 0, 12));
            } catch (KeyPermanentlyInvalidatedException e) {
                invalidated();
                return;
            } catch (Exception e) {
                events.add("unlock|" + section + "|error|");
                return;
            }
            prompt("unlock", section, "Unlock this section", c, new Passed() {
                public void run(Cipher c) throws Exception {
                    byte[] key = c.doFinal(all, 12, all.length - 12);
                    synchronized (BioVault.this) {
                        if (unlocked != null) Arrays.fill(unlocked, (byte) 0);
                        unlocked = key;
                        unlockedSection = section;
                    }
                    events.add("unlock|" + section + "|ok|" + salt);
                }
            }, null);
        }});
    }

    /** The next result line, or null. */
    String take() { return events.poll(); }

    /** The unwrapped key for `section`, handed over once (the native side copies it and overwrites this array). */
    synchronized byte[] takeKey(long section) {
        if (unlocked == null || unlockedSection != section) return null;
        byte[] k = unlocked;
        unlocked = null;
        unlockedSection = -1;
        return k;
    }

    /** Forget a key nobody took. */
    synchronized void wipe() {
        if (unlocked != null) Arrays.fill(unlocked, (byte) 0);
        unlocked = null;
        unlockedSection = -1;
    }

    /** The app left the screen: close a prompt that is still up, and wipe what it may have produced. */
    void cancel() {
        CancellationSignal s = cancel;
        cancel = null;
        if (s != null && !s.isCanceled()) s.cancel();
        prompting = false;
        wipe();
    }
}
