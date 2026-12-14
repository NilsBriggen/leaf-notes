//! Android: calls into LeafActivity (android/java) for the file picker, files shared into the app,
//! opening attachments, the key store, the clipboard and the system language.
use crate::audio::with_activity;
use jni::{
    objects::{JObject, JString},
    strings::JNIString,
    Env,
};
use std::path::{Path, PathBuf};

fn string(env: &mut Env<'_>, o: JObject<'_>) -> jni::errors::Result<String> {
    let s = env.cast_local::<JString>(o)?;
    s.try_to_string(env)
}

/// Show the system file picker; the result arrives through `incoming` with this kind.
pub fn pick(kind: i32, mime: &str, many: bool) -> Result<(), String> {
    with_activity(|env, act| {
        let m = env.new_string(mime)?;
        env.call_method(
            &act,
            JNIString::new("pickFile"),
            jni::jni_sig!("(ILjava/lang/String;Z)V"),
            &[kind.into(), (&m).into(), many.into()],
        )?;
        Ok(())
    })
}

/// Take a photo with the camera app; it arrives with the picked files, as a picture.
pub fn take_photo() -> Result<(), String> {
    with_activity(|env, act| {
        env.call_method(&act, JNIString::new("takePhoto"), jni::jni_sig!("()V"), &[])?;
        Ok(())
    })
}

/// Files picked or shared since the last call: `(kind, clean_display_name, where_the_copy_is)`.
pub fn incoming() -> Vec<(i32, String, PathBuf)> {
    let text = with_activity(|env, act| {
        let o = env
            .call_method(
                &act,
                JNIString::new("takeIncoming"),
                jni::jni_sig!("()Ljava/lang/String;"),
                &[],
            )?
            .l()?;
        string(env, o)
    })
    .unwrap_or_default();
    text.lines()
        .filter_map(|l| {
            let (k, rest) = l.split_once('|')?;
            let kind: i32 = k.parse().ok()?;
            let (name, path) = match rest.split_once('|') {
                Some((n, p)) => (n.to_string(), PathBuf::from(p)),
                None => {
                    let p = PathBuf::from(rest);
                    let n = p
                        .file_name()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    (n, p)
                }
            };
            Some((kind, name, path))
        })
        .collect()
}

/// Something was picked or shared and waits to be collected.
pub fn has_incoming() -> bool {
    with_activity(|env, act| {
        env.call_method(
            &act,
            JNIString::new("hasIncoming"),
            jni::jni_sig!("()Z"),
            &[],
        )?
        .z()
    })
    .unwrap_or(false)
}

/// Open a file in another app (via a copy in Downloads/Leaf Notes).
pub fn open(path: &Path, name: &str) {
    call_file("openFile", path, name)
}

/// Show the share menu for an exported file (a copy also lands in Downloads/Leaf Notes).
pub fn share(path: &Path) {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    call_file("shareFile", path, &name)
}

fn call_file(method: &str, path: &Path, name: &str) {
    let mime = match path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase()
        .as_str()
    {
        "pdf" => "application/pdf",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "txt" => "text/plain",
        "md" | "markdown" => "text/markdown",
        "json" => "application/json",
        "wav" => "audio/wav",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "zip" => "application/zip",
        _ => "application/octet-stream",
    };
    let _ = with_activity(|env, act| {
        let (p, n, m) = (
            env.new_string(path.to_string_lossy())?,
            env.new_string(name)?,
            env.new_string(mime)?,
        );
        env.call_method(
            &act,
            JNIString::new(method),
            jni::jni_sig!("(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V"),
            &[(&p).into(), (&n).into(), (&m).into()],
        )?;
        Ok(())
    });
}

/// A recording started or stopped: Android keeps the microphone on with the screen off only while
/// the app shows a "recording" notification (a foreground service in LeafActivity).
pub fn recording(on: bool) {
    let _ = with_activity(|env, act| {
        env.call_method(
            &act,
            JNIString::new("recording"),
            jni::jni_sig!("(Z)V"),
            &[on.into()],
        )?;
        Ok(())
    });
}

/// The system language ("de", "fr", …).
pub fn language() -> Option<String> {
    with_activity(|env, act| {
        let o = env
            .call_method(
                &act,
                JNIString::new("language"),
                jni::jni_sig!("()Ljava/lang/String;"),
                &[],
            )?
            .l()?;
        string(env, o)
    })
    .ok()
}

/// Send the app to the background, as Back does in other apps when there is nothing left to close.
pub fn to_background() {
    let _ = with_activity(|env, act| {
        env.call_method(
            &act,
            JNIString::new("moveTaskToBack"),
            jni::jni_sig!("(Z)Z"),
            &[true.into()],
        )?;
        Ok(())
    });
}

fn crypt(method: &str, input: &str) -> Option<String> {
    with_activity(|env, act| {
        let s = env.new_string(input)?;
        let o = env
            .call_method(
                &act,
                JNIString::new(method),
                jni::jni_sig!("(Ljava/lang/String;)Ljava/lang/String;"),
                &[(&s).into()],
            )?
            .l()?;
        string(env, o)
    })
    .ok()
    .filter(|r| !r.is_empty())
}

/// Encrypt with a key that lives in the Android key store (None: not available).
pub fn protect(plain: &str) -> Option<String> {
    crypt("protect", plain)
}
pub fn unprotect(sealed: &str) -> Option<String> {
    crypt("unprotect", sealed)
}

/// What the system clipboard holds as text: `Some("")` when it is empty or holds something else (a picture, say),
/// `None` when it can't be asked.
pub fn clipboard_text() -> Option<String> {
    with_activity(|env, act| {
        let o = env
            .call_method(
                &act,
                JNIString::new("getClipboardText"),
                jni::jni_sig!("()Ljava/lang/String;"),
                &[],
            )?
            .l()?;
        if o.is_null() {
            return Ok(None);
        }
        string(env, o).map(Some)
    })
    .ok()
    .flatten()
}

/// Put text on the system clipboard (false: the call didn't go through).
pub fn set_clipboard_text(text: &str) -> bool {
    with_activity(|env, act| {
        let s = env.new_string(text)?;
        env.call_method(
            &act,
            JNIString::new("setClipboardText"),
            jni::jni_sig!("(Ljava/lang/String;)V"),
            &[(&s).into()],
        )?;
        Ok(())
    })
    .is_ok()
}

// ---- the soft keyboard (ImeView in android/java; the events are translated in ime.rs) ----

static IME_WAKE: std::sync::Mutex<Option<egui::Context>> = std::sync::Mutex::new(None);
static IME_PENDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Remember the egui context, so the keyboard can wake the app the moment it types something.
pub fn ime_attach(ctx: &egui::Context) {
    if let Ok(mut c) = IME_WAKE.lock() {
        if c.as_ref() != Some(ctx) {
            *c = Some(ctx.clone());
        }
    }
}

/// The keyboard did something since the last time this returned true.
pub fn ime_pending() -> bool {
    IME_PENDING.swap(false, std::sync::atomic::Ordering::AcqRel)
}

/// Called by `ImeView` (Java, UI thread) after it queued something from the keyboard.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_leafnotes_app_ImeView_nativeWake(
    _env: *mut std::ffi::c_void,
    _class: *mut std::ffi::c_void,
) {
    IME_PENDING.store(true, std::sync::atomic::Ordering::Release);
    if let Some(c) = IME_WAKE.lock().ok().and_then(|c| c.clone()) {
        c.request_repaint();
    }
}

/// A text field is being edited: show the keyboard. `secret`: an API key or password (shown as typed, no
/// suggestions). `restart`: a different field or kind of field, so the keyboard starts over.
pub fn ime_show(secret: bool, restart: bool) {
    let _ = with_activity(|env, act| {
        env.call_method(
            &act,
            JNIString::new("imeShow"),
            jni::jni_sig!("(ZZ)V"),
            &[secret.into(), restart.into()],
        )?;
        Ok(())
    });
}

/// No text field is being edited any more: hide the keyboard.
pub fn ime_hide() {
    let _ = with_activity(|env, act| {
        env.call_method(&act, JNIString::new("imeHide"), jni::jni_sig!("()V"), &[])?;
        Ok(())
    });
}

/// The cursor was moved by hand: the keyboard must not carry on with the word it was composing.
pub fn ime_moved() {
    let _ = with_activity(|env, act| {
        env.call_method(&act, JNIString::new("imeMoved"), jni::jni_sig!("()V"), &[])?;
        Ok(())
    });
}

/// What the keyboard did since the last call (a JSON array, "" when nothing).
pub fn ime_take() -> String {
    with_activity(|env, act| {
        let o = env
            .call_method(
                &act,
                JNIString::new("imeTake"),
                jni::jni_sig!("()Ljava/lang/String;"),
                &[],
            )?
            .l()?;
        string(env, o)
    })
    .unwrap_or_default()
}

// ---- window insets (LeafActivity listens for them and pushes every change; see insets.rs) ----

/// Called by `LeafActivity` (Java, UI thread) whenever the window insets change: system bars + display cutout
/// (top, bottom, left, right), the keyboard's height, and whether the system says a keyboard is showing.
/// Wakes the app, so the next frame already lays out with them.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_leafnotes_app_ImeView_nativeInsets(
    _env: *mut std::ffi::c_void,
    _class: *mut std::ffi::c_void,
    top: i32,
    bottom: i32,
    left: i32,
    right: i32,
    ime: i32,
    ime_visible: u8,
) {
    let i = crate::insets::Insets {
        top,
        bottom,
        left,
        right,
        ime,
        ime_visible: ime_visible != 0,
    };
    if crate::insets::push(i) {
        if let Some(c) = IME_WAKE.lock().ok().and_then(|c| c.clone()) {
            c.request_repaint();
        }
    }
}

/// Ask once for the insets known so far: the first frame can come before the first push.
pub fn insets_pull() {
    let v = with_activity(|env, act| {
        let o = env
            .call_method(
                &act,
                JNIString::new("getInsets"),
                jni::jni_sig!("()[I"),
                &[],
            )?
            .l()?;
        if o.is_null() {
            return Ok(None);
        }
        let arr = env.cast_local::<jni::objects::JIntArray>(o)?;
        let mut v = [0i32; 6];
        arr.get_region(env, 0, &mut v)?;
        Ok(Some(v))
    });
    if let Ok(Some([top, bottom, left, right, ime, vis])) = v {
        crate::insets::push(crate::insets::Insets {
            top,
            bottom,
            left,
            right,
            ime,
            ime_visible: vis != 0,
        });
    }
}

/// Writing mode: hide the system bars too (a swipe from the screen's edge shows them for a moment), or bring them back.
pub fn immersive(on: bool) {
    let _ = with_activity(|env, act| {
        env.call_method(
            &act,
            JNIString::new("immersive"),
            jni::jni_sig!("(Z)V"),
            &[on.into()],
        )?;
        Ok(())
    });
}

/// The system bars are drawn by the app now (edge to edge): light icons for a dark page, dark ones for a light page.
pub fn bars_light(light: bool) {
    let _ = with_activity(|env, act| {
        env.call_method(
            &act,
            JNIString::new("barsLight"),
            jni::jni_sig!("(Z)V"),
            &[light.into()],
        )?;
        Ok(())
    });
}
