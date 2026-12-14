# Crypto and privacy audit, 0.7 line (December 2026)

Scope: `src/vault.rs` (locked-section pages), `src/attach.rs` (encrypted attachments), key handling and
zeroization (`src/locks.rs`, `src/state.rs`, the attachment key ring), and the sync diagnostics log
(`src/diag.rs`). Question asked: can a secret or a locked section's plain text end up in a log, on disk or
left behind in memory? Reviewed on the merge of the 0.5.0 sync/attachment line (0c548f3) with the CI/security
line (dd8241f).

## Fixed here (each with a regression test that fails without the fix)

| # | Finding | Severity | Fix | Test |
|---|---|---|---|---|
| F1 | Attachments of a page deleted from a locked section with ≤ 0.4.1 stay plain files forever, on disk and in every sync target: the bin entry is a closed locked section nothing ever opens again. Found by the 0.4.1 migration fixture. | High (plaintext of a locked section at rest) | Opening the section the page came from encrypts them (same password and salt, so the same key) and the next save removes the plain copies (`locks.rs: seal_binned_attachments`). | `locks::tests::opening_a_section_encrypts_files_of_its_pages_in_the_bin`, `migration_tests::v0_4_1_folders_upgrade_losslessly` |
| F2 | `vault::Key` kept its 32 bytes inline. Every move (the open-section `HashMap` rehashing, the attachment key-ring `Vec` growing, channel sends from the unlock thread, returns) left an unscrubbed copy; `ZeroizeOnDrop` only scrubs the last one. KDF output went through a stack temporary first. | Medium (key material in freed memory) | The bytes live in their own heap allocation, derived straight into it (`Key::derive_with`); moves move a pointer. `Debug` prints `Key(<redacted>)`. | `vault::tests::key_bytes_stay_put_when_the_key_moves`, `keys_scrub_clone_and_never_print` |
| F3 | Argon2id's 19 MiB working memory was freed unscrubbed (`hash_password_into` allocates and drops it); its last block is one BLAKE2b away from the key. The `argon2` crate's `zeroize` feature was off. | Medium | Our own `Zeroizing` working memory (`hash_password_into_with_memory`), and the feature on (it also scrubs argon2's temporaries; `Block: Zeroize` needs it, so dropping the feature fails the build). Output unchanged (test compares with the plain call). | `keys_scrub_clone_and_never_print` |
| F4 | `seal` serialized pages with `serde_json::to_vec`, whose buffer grows by doubling: each grow frees an unscrubbed partial copy of the plain text. | Medium | Exact size measured first; written into a `Zeroizing` buffer with room for the tag, never reallocated. | `vault::tests::page_json_is_built_without_reallocating` |
| F5 | `attach::read` returned the decrypted bytes of a whole attachment in a plain `Vec`. | Low | Returns `Zeroizing<Vec<u8>>`, allocated at its final size. | existing attach/locks/sync tests (type change) |
| F6 | Sync log redaction missed: later pairs of a bare query/form string (`grant_type=…&refresh_token=…&client_secret=…`), secrets written with a space (`token: x`, `password = x`), text in backticks (serde's quoting of data it couldn't parse). | Medium (secrets in an exportable log) | Each `&`/`;` pair is checked; a sensitive `key:`/`key=` word redacts the next word; backticks are treated as quotes; the Basic-auth form of the WebDAV sign-in is scrubbed too. | `diag::tests::redacts_form_strings_spaced_pairs_backticks_and_basic_credentials` |
| F7 | Verified (the suspicion in the first draft): egui's `TextEdit` feeds a clone of its text to an undo history on every frame, `.password(true)` included, and keeps it in memory for the session. A password typed into the lock prompt, the unlock box, or an API key / WebDAV password box stayed in egui's memory in clear after the app had zeroized its own `String`. | Medium (secret in long-lived memory) | `fields::scrub_undo` drops the history right after each of those boxes is drawn (so a copy lives for one frame); `fields::forget_edit` resets the boxes when the lock prompt closes or an unlock/lock succeeds. Side effect: Ctrl+Z does nothing inside those boxes. | `fields::tests::egui_keeps_what_is_typed_into_a_password_box_in_its_undo_history` (the control: without scrubbing the text is there), `scrubbing_leaves_nothing_of_the_text_in_egui`, `a_secret_field_forgets_what_was_typed_into_it`, `headless::clickthrough::passwords_typed_into_the_lock_and_unlock_boxes_do_not_stay_in_egui` |
| F8 | Crash reports stripped quoted text only; a panic message with a token, an e-mail address or a URL path went into `crash-*.txt` (which the user may send). | Low | `welcome::redact` runs the message through `diag::redact` (no secrets list) before cutting it to 300 characters. | `welcome::tests::a_crash_report_drops_tokens_addresses_and_url_paths` |

Also fixed in passing: the release job downloaded every CI artifact into the release, including the
`layout-shots` PNGs; it now takes `LeafNotes-*` only.

## Checked and fine

- Pages: AES-256-GCM, fresh 96-bit random nonce per seal, AAD binds section id, salt and version; v0→v1
  downgrade, splicing between sections, truncation, every bit flip and future versions are refused with
  fixed messages that never quote plain text (tests from t_2352f800 plus the new ones).
- Attachments (`LNENC` v1): per-file random 64-bit nonce prefix + 32-bit chunk counter; AAD = full header,
  chunk index, last-chunk flag, so reordering, dropping, truncating and header edits fail; files written via
  temp + rename with mode 0600; decrypted copies for other apps live in `opened/`, emptied on relock and at start.
- Key hierarchy: password → Argon2id (19 MiB, t=2, p=1) → section key → HKDF-SHA256 → file key; the key id
  in file names is a domain-separated SHA-256 prefix of the file key, not the key.
- Locking scrubs `pages/`, `history/`, the search index, the bin and every backup/sync-base copy of the
  section; a seal failure keeps the old lock (fails closed); unlock password buffers are `Zeroizing` and the
  prompt fields are zeroized after use.
- Sync log: file mode 0600, redacted on write and again on export, rotation bounded.

## Not fixed (residual risk, follow-ups)

- `ring`'s `LessSafeKey` and HKDF `Prk` keep the expanded key (AES round keys / HMAC state) without scrubbing
  it when dropped. The fix is a different AEAD/HKDF implementation (RustCrypto `aes-gcm`/`hkdf` with their
  `zeroize` features); that is a crypto swap and gets its own card and review.
- While a locked section is open its pages are ordinary `String`s (undo stack, layout caches, textures,
  decoded pictures and PDFs) and are not scrubbed on relock beyond dropping them. Inherent to an editor;
  the derived caches are already cleared on every lock change.
- Residual after F7: the history's copies are dropped every frame, not overwritten: the freed heap memory keeps
  the text until it is reused (the `Undoer` has no way to scrub its entries), and egui hands the typed text
  through its own input events for one frame. The `String`s the app owns stay scrubbed.
- Plain attachments of a closed ≤ 0.4.1 locked section stay plain until the section is opened once (there is
  no key before that), and anything a sync provider kept in its own version history can't be removed by the
  app. Bin entries from legacy v0 (PBKDF2) sections are not covered by F1 (their key differs).
- Deleting a plain copy is an unlink, not an overwrite (meaningless on SSDs and copy-on-write file systems).
- Secrets shorter than 3 characters are not literally scrubbed from the sync log (they would mangle it).
