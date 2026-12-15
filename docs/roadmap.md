# LeafNotes Roadmap (`v0.5.x` → `v0.7.x`)

**Rule from Nils:** Stay below `v1.0` (`0.5`, `0.6`, `0.7`, …) until LeafNotes has been used in real university lectures on the Galaxy Tab S11 and proven genuinely awesome.

---

## `v0.5.0` — Safe Core, Real S Pen & OneNote-Clean Navigation
- **Systems (`@ferris`):** Prune stale `.worktrees/` (93 GB) + CI guard; split `leafnotes-core` (`model`, `storage`, `sync`, `crypto`); replace `unwrap()` in `storage.rs`/`sync.rs`/`locks.rs` with typed errors; version Argon2id params (`kdf_v`) in vault header.
- **UI & Drawing (`@pixel` — OneNote-inspired):** Collapsible Notebook → Section tabs → Page rail; tapered Catmull-Rom ink with zero pen-up jump; native S Pen (palm rejection: pen draws / finger pans & zooms, barrel button = temporary eraser, eraser end = stroke eraser); replace emoji glyphs with real vector icons.
- **Quality & Security (`@linus`):** Fail release CI if `ANDROID_KEYSTORE_B64` is missing; pin Rust toolchain (`rust-toolchain.toml`) + `--locked`; `cargo audit` on PRs; full vault negative tests (wrong key, tampered ciphertext, truncated lock, version downgrade).
- **Sync (`@quartermaster`):** Replace unsafe `.sync.lock` with atomic lease lock (TTL + device ID + heartbeat); encrypt attachments (PDFs/images/audio) in locked sections; add redacted sync diagnostics log; `proptest` `sync.rs` merge logic.

## `v0.6.0` — Gets Out of the Way & Rock-Solid Sync
- **Systems (`@ferris`):** Bounded job runner with cancellation tokens + LRU PDF & ink tile caching (memory-capped); move sync onto the runner.
- **UI & Drawing (`@pixel`):** Auto-hiding floating ink toolbar (edge-tap recall, 3 pen presets + color/width flyout); dark-mode ink inversion (black ink reads white on dark pages without mutating stored color); lasso select & move; pressure-width curves + tilt-aware highlighter.
- **Quality & CI (`@linus`):** Nightly Android emulator smoke test (launch → create note → reopen), `cargo deny`, backup/restore round-trip test.
- **Sync (`@quartermaster`):** Harden WebDAV / Folder / Drive (retries with backoff, resumable uploads, conflict-copy UX, clock-skew handling, fault-injection CI harness, sync health panel).

## `v0.7.0` — Lecture-Hall Daily Driver Polish (Pre-1.0)
- **Systems (`@ferris`):** Crash-safe WAL + vault format fuzzing, versioned on-disk & sync v2 migrations.
- **UI & Drawing (`@pixel`):** Shape snapping, ruler, grid/ruled page backgrounds, vector PDF annotation & export, predicted-stroke latency tuning + S Pen hover preview.
- **Quality (`@linus`):** Batched Galaxy Tab S11 lecture-hall sign-off checklist, cross-version migration tests, SBOM + signed checksums, manual crypto review.
- **Sync (`@quartermaster`):** Optional self-hosted zero-knowledge sync relay (reusing `lemmata-relay`'s proven pattern) + disaster-recovery runbook.

## `v1.0.0` Gate
- Only tagged after Nils uses LeafNotes in real lectures on Galaxy Tab S11 and signs off that it's genuinely awesome.
