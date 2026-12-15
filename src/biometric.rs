//! Opening a locked section with a fingerprint or face instead of its password (Android 11+, class 3
//! "strong" biometrics only).
//!
//! After a section has been opened with its password, the person can choose "Unlock with fingerprint
//! next time". Its key is then wrapped (AES-256-GCM) by a key in the Android key store that the system
//! only lets the app use right after a strong biometric check, and destroys when fingerprints or faces
//! are added or removed (`LeafActivity`/`BioVault.java`). Unwrapping hands the 32 key bytes back here;
//! they are checked against the section (same salt, the AES-GCM tag of its pages) before it opens, and
//! scrubbed on every path.
//!
//! The platform part is behind [`BioStore`], so the rules here run in the desktop tests with
//! [`FakeBio`] standing in for the key store.
use crate::*;
use zeroize::{Zeroize, Zeroizing};

/// What the key store reports back (one prompt at a time). The desktop has no key store, so only the
/// Android build and the tests ever make one.
#[cfg_attr(not(any(target_os = "android", test)), allow(dead_code))]
pub(crate) enum BioEvent {
    /// The section's key is now kept for fingerprint unlock.
    Enrolled,
    /// The check passed: the section's key, and the salt it was kept for.
    Unlocked {
        section: u64,
        salt: String,
        key: Zeroizing<Vec<u8>>,
    },
    /// The person chose the password instead, or closed the prompt.
    Cancelled,
    Failed {
        section: u64,
        why: String,
    },
    /// Fingerprints or faces changed on the device: the system destroyed the wrapping key, so every
    /// kept section key is gone and the password is needed again.
    Invalidated,
}

/// The device's biometric key store, as the app needs it.
pub(crate) trait BioStore {
    /// Strong biometrics are set up on this device.
    fn available(&mut self) -> bool;
    /// A key is kept for `section`, made for the lock with this `salt`.
    fn enrolled(&mut self, section: u64, salt: &str) -> bool;
    /// Ask for a fingerprint and keep `key` for `section` (an [`BioEvent::Enrolled`] follows).
    fn enroll(&mut self, section: u64, salt: &str, key: &vault::Key);
    /// Ask for a fingerprint and hand back the kept key (an [`BioEvent::Unlocked`] follows).
    fn unlock(&mut self, section: u64);
    fn poll(&mut self) -> Option<BioEvent>;
    fn forget(&mut self, section: u64);
}

/// Desktop: no biometric key store.
#[cfg_attr(target_os = "android", allow(dead_code))]
pub(crate) struct NoBio;

impl BioStore for NoBio {
    fn available(&mut self) -> bool {
        false
    }
    fn enrolled(&mut self, _: u64, _: &str) -> bool {
        false
    }
    fn enroll(&mut self, _: u64, _: &str, _: &vault::Key) {}
    fn unlock(&mut self, _: u64) {}
    fn poll(&mut self) -> Option<BioEvent> {
        None
    }
    fn forget(&mut self, _: u64) {}
}

/// The key store this build has.
pub(crate) fn platform() -> Box<dyn BioStore> {
    #[cfg(target_os = "android")]
    {
        Box::new(android::AndroidBio::default())
    }
    #[cfg(not(target_os = "android"))]
    {
        Box::new(NoBio)
    }
}

#[cfg(target_os = "android")]
mod android {
    use super::*;
    use crate::audio::with_activity;
    use jni::objects::{JByteArray, JString};
    use jni::strings::JNIString;

    /// `LeafActivity.bio*` over JNI. Whether a section is enrolled is asked once and remembered (the
    /// answer only changes through this app).
    #[derive(Default)]
    pub(crate) struct AndroidBio {
        enrolled: HashMap<(u64, String), bool>,
        available: Option<bool>,
    }

    impl BioStore for AndroidBio {
        fn available(&mut self) -> bool {
            *self.available.get_or_insert_with(|| {
                with_activity(|env, act| env.call_method(&act, JNIString::new("bioAvailable"), jni::jni_sig!("()Z"), &[])?.z()).unwrap_or(false)
            })
        }

        fn enrolled(&mut self, section: u64, salt: &str) -> bool {
            if let Some(&b) = self.enrolled.get(&(section, salt.to_string())) {
                return b;
            }
            let b = with_activity(|env, act| {
                let s = env.new_string(salt)?;
                env.call_method(&act, JNIString::new("bioEnrolled"), jni::jni_sig!("(JLjava/lang/String;)Z"), &[(section as i64).into(), (&s).into()])?.z()
            })
            .unwrap_or(false);
            self.enrolled.insert((section, salt.to_string()), b);
            b
        }

        fn enroll(&mut self, section: u64, salt: &str, key: &vault::Key) {
            self.enrolled.retain(|(s, _), _| *s != section);
            let r = with_activity(|env, act| {
                let s = env.new_string(salt)?;
                let arr = env.new_byte_array(32)?;
                // the bytes cross into a Java array: BioVault wraps them and wipes that array at once
                let mut tmp = Zeroizing::new([0i8; 32]);
                for (d, &b) in tmp.iter_mut().zip(key.as_bytes()) {
                    *d = b as i8;
                }
                arr.set_region(env, 0, &tmp[..])?;
                env.call_method(
                    &act,
                    JNIString::new("bioEnroll"),
                    jni::jni_sig!("(JLjava/lang/String;[B)V"),
                    &[(section as i64).into(), (&s).into(), (&arr).into()],
                )?;
                Ok(())
            });
            if let Err(e) = r {
                crate::droid_log(&format!("fingerprint enrol didn't start: {e}"));
            }
        }

        fn unlock(&mut self, section: u64) {
            let _ = with_activity(|env, act| {
                env.call_method(&act, JNIString::new("bioUnlock"), jni::jni_sig!("(J)V"), &[(section as i64).into()])?;
                Ok(())
            });
        }

        fn poll(&mut self) -> Option<BioEvent> {
            let line = with_activity(|env, act| {
                let o = env.call_method(&act, JNIString::new("bioTake"), jni::jni_sig!("()Ljava/lang/String;"), &[])?.l()?;
                let s = env.cast_local::<JString>(o)?;
                s.try_to_string(env)
            })
            .ok()
            .filter(|l| !l.is_empty())?;
            // "kind|section|status|detail"
            let mut it = line.splitn(4, '|');
            let (kind, section, status, detail) = (it.next()?, it.next()?.parse::<u64>().ok()?, it.next()?, it.next().unwrap_or(""));
            Some(match (kind, status) {
                (_, "invalid") => {
                    self.enrolled.clear();
                    BioEvent::Invalidated
                }
                ("enroll", "ok") => {
                    self.enrolled.insert((section, detail.to_string()), true);
                    BioEvent::Enrolled
                }
                ("unlock", "ok") => {
                    let key = take_key(section)?;
                    BioEvent::Unlocked { section, salt: detail.to_string(), key }
                }
                (_, "cancelled") => BioEvent::Cancelled,
                _ => BioEvent::Failed { section, why: detail.to_string() },
            })
        }

        fn forget(&mut self, section: u64) {
            self.enrolled.retain(|(s, _), _| *s != section);
            let _ = with_activity(|env, act| {
                env.call_method(&act, JNIString::new("bioForget"), jni::jni_sig!("(J)V"), &[(section as i64).into()])?;
                Ok(())
            });
        }
    }

    /// The unwrapped key, copied out of the Java array, which is then overwritten with zeros.
    fn take_key(section: u64) -> Option<Zeroizing<Vec<u8>>> {
        with_activity(|env, act| {
            let o = env.call_method(&act, JNIString::new("bioTakeKey"), jni::jni_sig!("(J)[B"), &[(section as i64).into()])?.l()?;
            if o.is_null() {
                return Ok(None);
            }
            let arr = env.cast_local::<JByteArray>(o)?;
            let n = arr.len(env)?;
            let mut tmp = Zeroizing::new(vec![0i8; n]);
            arr.get_region(env, 0, &mut tmp[..])?;
            arr.set_region(env, 0, &vec![0i8; n])?;
            Ok(Some(Zeroizing::new(tmp.iter().map(|&b| b as u8).collect::<Vec<u8>>())))
        })
        .ok()
        .flatten()
    }
}

/// The tests' key store: keeps keys in memory and answers prompts the way the test says. Clones
/// share one state, so a test keeps a handle to what it gave the app.
#[cfg(test)]
#[derive(Clone, Default)]
pub(crate) struct FakeBio(pub std::rc::Rc<std::cell::RefCell<FakeInner>>);

#[cfg(test)]
#[derive(Default)]
pub(crate) struct FakeInner {
    pub kept: HashMap<u64, (String, Zeroizing<Vec<u8>>)>,
    pub events: std::collections::VecDeque<BioEvent>,
    /// What the next prompt does: pass (true) or get cancelled (false).
    pub finger_ok: bool,
    pub prompts: usize,
}

#[cfg(test)]
impl BioStore for FakeBio {
    fn available(&mut self) -> bool {
        true
    }
    fn enrolled(&mut self, section: u64, salt: &str) -> bool {
        self.0.borrow().kept.get(&section).is_some_and(|(s, _)| s == salt)
    }
    fn enroll(&mut self, section: u64, salt: &str, key: &vault::Key) {
        let mut f = self.0.borrow_mut();
        f.prompts += 1;
        if f.finger_ok {
            f.kept.insert(section, (salt.to_string(), Zeroizing::new(key.as_bytes().to_vec())));
            f.events.push_back(BioEvent::Enrolled);
        } else {
            f.events.push_back(BioEvent::Cancelled);
        }
    }
    fn unlock(&mut self, section: u64) {
        let mut f = self.0.borrow_mut();
        f.prompts += 1;
        let ev = match (f.finger_ok, f.kept.get(&section)) {
            (true, Some((salt, key))) => BioEvent::Unlocked { section, salt: salt.clone(), key: key.clone() },
            (true, None) => BioEvent::Failed { section, why: "nothing kept".into() },
            (false, _) => BioEvent::Cancelled,
        };
        f.events.push_back(ev);
    }
    fn poll(&mut self) -> Option<BioEvent> {
        self.0.borrow_mut().events.pop_front()
    }
    fn forget(&mut self, section: u64) {
        self.0.borrow_mut().kept.remove(&section);
    }
}

/// For an opened locked section's menu: `Some(false)` offers "Unlock with fingerprint next time",
/// `Some(true)` "Stop unlocking with fingerprint", `None` neither (no strong biometrics on this device,
/// a closed or legacy lock, or the lock changed under the key in memory).
pub(crate) fn enroll_state(locks: &mut LockState, section: u64, lock: &Lock) -> Option<bool> {
    let salt = locks.keys.get(&section).map(|(salt, _)| salt.clone())?;
    if lock.v != vault::V_ARGON2 || lock.salt != salt || !locks.bio.available() {
        return None;
    }
    Some(locks.bio.enrolled(section, &salt))
}

impl NotesApp {
    fn bio_lock(&self, section: u64) -> Option<Lock> {
        self.store.notebooks.iter().flat_map(|n| &n.sections).find(|s| s.id == section).and_then(|s| s.lock.clone())
    }

    /// "Unlock with fingerprint next time" makes sense for this section: it's open, its lock is current,
    /// the device has strong biometrics, and its key isn't kept yet.
    #[cfg(test)]
    pub(crate) fn bio_can_enroll(&mut self, section: u64) -> bool {
        let Some(lock) = self.bio_lock(section) else { return false };
        enroll_state(&mut self.st.locks, section, &lock) == Some(false)
    }

    /// The section is closed and its key is kept: offer the fingerprint.
    pub(crate) fn bio_can_unlock(&mut self, section: u64) -> bool {
        if self.st.locks.keys.contains_key(&section) {
            return false;
        }
        let Some(lock) = self.bio_lock(section) else { return false };
        self.st.locks.bio.available() && self.st.locks.bio.enrolled(section, &lock.salt)
    }

    pub(crate) fn start_bio_enroll(&mut self, section: u64) {
        if let Some((salt, key)) = self.st.locks.keys.get(&section) {
            self.st.locks.bio.enroll(section, salt, key);
        }
    }

    pub(crate) fn start_bio_unlock(&mut self, section: u64) {
        if self.st.locks.pending.is_none() && self.bio_can_unlock(section) {
            self.st.locks.unlock_err.clear();
            self.st.locks.bio.unlock(section);
        }
    }

    pub(crate) fn bio_forget(&mut self, section: u64) {
        self.st.locks.bio.forget(section);
    }

    /// Handle what the key store answered (once per frame).
    pub(crate) fn poll_bio(&mut self) {
        while let Some(ev) = self.st.locks.bio.poll() {
            match ev {
                BioEvent::Enrolled => self.st.say("Next time, this section opens with your fingerprint."),
                BioEvent::Cancelled => {}
                BioEvent::Failed { section, why } => {
                    let why = if why.is_empty() { tr("Fingerprint unlock didn't work. Use the password.").to_string() } else { why };
                    // under the unlock box when it's this section's, as a message otherwise
                    if self.section().id == section && self.section().sealed() {
                        self.st.locks.unlock_err = why;
                    } else {
                        self.st.warn(why);
                    }
                }
                BioEvent::Invalidated => {
                    self.st.warn("Fingerprints or faces changed on this device, so fingerprint unlock is off. Open your sections with their passwords, then turn it on again.");
                }
                BioEvent::Unlocked { section, salt, mut key } => self.bio_open(section, &salt, &mut key),
            }
        }
    }

    /// Open `section` with a key the key store gave back. Anything that doesn't fit (the section was
    /// locked again with a new password, re-keyed on another device, or the key is wrong) turns
    /// fingerprint unlock off for it and asks for the password; the key bytes are scrubbed either way.
    fn bio_open(&mut self, section: u64, salt: &str, raw: &mut [u8]) {
        let lock = self.bio_lock(section);
        let busy = self.st.locks.pending.is_some() || self.st.locks.keys.contains_key(&section);
        let opened = match lock {
            Some(lock) if !busy && lock.salt == salt => {
                vault::restore_key(raw, &lock).ok().and_then(|key| vault::open(&key, section, &lock).ok().map(|pages| (key, pages)))
            }
            _ => None,
        };
        raw.zeroize();
        match opened {
            Some((key, pages)) => {
                self.finish_unlock_section(section, salt.to_string(), key, pages, None);
                self.st.say("Section unlocked until you lock it again or close Leaf Notes.");
            }
            None if busy => {}
            None => {
                self.bio_forget(section);
                self.st.locks.unlock_err = tr("Fingerprint unlock doesn't fit this section any more (its password was changed). Use the password.").to_string();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An app with one locked, closed section holding one page, and a handle on its fake key store.
    fn app_with_locked() -> (NotesApp, u64, FakeBio) {
        let mut app = crate::safety::tests::app();
        let bio = FakeBio::default();
        bio.0.borrow_mut().finger_ok = true;
        app.st.locks.bio = Box::new(bio.clone());
        let id = app.store.notebooks[0].sections[0].id;
        app.store.notebooks[0].sections[0].pages[0].title = "Exam plan".into();
        app.lock_section(id, "hunter22").unwrap();
        (app, id, bio)
    }

    fn title(app: &NotesApp, id: u64) -> String {
        app.store.notebooks.iter().flat_map(|n| &n.sections).find(|s| s.id == id).unwrap().pages[0].title.clone()
    }

    #[test]
    fn enrol_after_a_password_unlock_then_open_with_the_finger() {
        let (mut app, id, bio) = app_with_locked();
        assert!(!app.bio_can_enroll(id), "a closed section can't be enrolled");
        assert!(!app.bio_can_unlock(id), "nothing kept yet");
        app.unlock_section(id, "hunter22").unwrap();
        assert!(app.bio_can_enroll(id));
        app.start_bio_enroll(id);
        app.poll_bio();
        assert!(!app.bio_can_enroll(id) && bio.0.borrow().kept.contains_key(&id));

        app.relock(id);
        assert!(app.bio_can_unlock(id));
        app.start_bio_unlock(id);
        app.poll_bio();
        assert!(app.st.locks.keys.contains_key(&id), "open again, without the password");
        assert_eq!(title(&app, id), "Exam plan");
        // an edit made after the fingerprint unlock seals with that key and opens with the password
        app.store.notebooks[0].sections[0].pages[0].title = "Exam plan v2".into();
        app.relock(id);
        app.unlock_section(id, "hunter22").unwrap();
        assert_eq!(title(&app, id), "Exam plan v2");
        assert_eq!(bio.0.borrow().prompts, 2);
    }

    #[test]
    fn a_cancelled_prompt_leaves_the_section_closed() {
        let (mut app, id, bio) = app_with_locked();
        app.unlock_section(id, "hunter22").unwrap();
        app.start_bio_enroll(id);
        app.poll_bio();
        app.relock(id);
        bio.0.borrow_mut().finger_ok = false;
        app.start_bio_unlock(id);
        app.poll_bio();
        assert!(!app.st.locks.keys.contains_key(&id));
        assert!(bio.0.borrow().kept.contains_key(&id), "cancelling isn't forgetting");
    }

    #[test]
    fn a_kept_key_for_an_old_password_is_refused_and_forgotten() {
        let (mut app, id, bio) = app_with_locked();
        app.unlock_section(id, "hunter22").unwrap();
        app.start_bio_enroll(id);
        app.poll_bio();
        let old_salt = app.bio_lock(id).unwrap().salt;
        let old_key = bio.0.borrow().kept[&id].1.clone();
        // the lock is taken off and put on again with a new password: a new salt and key
        app.remove_lock(id);
        assert!(!bio.0.borrow().kept.contains_key(&id), "taking the lock off forgets the kept key");
        app.lock_section(id, "new password").unwrap();
        bio.0.borrow_mut().kept.insert(id, (old_salt.clone(), old_key.clone()));
        assert!(!app.bio_can_unlock(id), "kept for another salt: not offered");
        // even if the key store answers anyway, the salt check refuses it
        bio.0.borrow_mut().events.push_back(BioEvent::Unlocked { section: id, salt: old_salt, key: old_key });
        app.poll_bio();
        assert!(!app.st.locks.keys.contains_key(&id));
        assert!(!bio.0.borrow().kept.contains_key(&id), "forgotten");
        assert!(!app.st.locks.unlock_err.is_empty(), "the person is told to use the password");
    }

    #[test]
    fn a_wrong_key_with_the_right_salt_is_refused_by_the_tag() {
        let (mut app, id, bio) = app_with_locked();
        let salt = app.bio_lock(id).unwrap().salt;
        bio.0.borrow_mut().kept.insert(id, (salt, Zeroizing::new(vec![0x5a; 32])));
        app.start_bio_unlock(id);
        app.poll_bio();
        assert!(!app.st.locks.keys.contains_key(&id), "AES-GCM said no");
        assert!(!bio.0.borrow().kept.contains_key(&id));
    }

    #[test]
    fn errors_and_a_changed_fingerprint_set_are_reported_not_swallowed() {
        let (mut app, id, bio) = app_with_locked();
        // the section on screen: the error goes under its unlock box
        app.sec = 0;
        bio.0.borrow_mut().events.push_back(BioEvent::Failed { section: id, why: String::new() });
        app.poll_bio();
        assert!(!app.st.locks.unlock_err.is_empty());
        // another section: as a message
        app.st.locks.unlock_err.clear();
        bio.0.borrow_mut().events.push_back(BioEvent::Failed { section: id + 1, why: "Too many attempts".into() });
        app.poll_bio();
        assert!(app.st.locks.unlock_err.is_empty() && app.st.status.contains("Too many attempts"), "{}", app.st.status);
        bio.0.borrow_mut().events.push_back(BioEvent::Invalidated);
        app.poll_bio();
        assert!(app.st.status.contains("passwords"), "{}", app.st.status);
        assert!(!app.st.locks.keys.contains_key(&id), "nothing opened along the way");
    }

    #[test]
    fn the_desktop_has_no_fingerprint_unlock() {
        let (mut app, id, _) = app_with_locked();
        app.st.locks.bio = Box::new(NoBio);
        app.unlock_section(id, "hunter22").unwrap();
        assert!(!app.bio_can_enroll(id));
        app.relock(id);
        assert!(!app.bio_can_unlock(id));
    }
}
