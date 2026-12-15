# Leaf Notes

A notetaking app for Linux, Windows and Android, built for students: write with a pen or type, mix in maths, pictures and recordings, and study from flashcards. Everything works offline; AI and sync are optional.

![Leaf Notes](packaging/leafnotes.png)

## What it does

- **Notebooks › sections › pages**, with subpages, favourites, recent pages, page links (`[[Page name]]`) and backlinks, tags, a task list across all notes, search, and a quick switcher (Ctrl+K).
- **Free-form pages**: click anywhere to type. Notes can be text with Markdown-style formatting, checklists, tables, code, LaTeX equations, pictures, files and links. Type `/` for the insert menu.
- **Pen and ink**: pen, pencil, highlighter, eraser, lasso, and shapes that snap into place. Supports pressure and smoothing; scribble over ink to erase it. Choose a background: plain, ruled, grid, dots, Cornell or music staves.
- **Made for touch too**: phone and tablet layouts, palm rejection while the stylus writes, two-finger tap to undo (three to redo), pinch to zoom, and photos straight from the camera on Android.
- **Handwriting to text and to LaTeX**, offline (a small built-in recognizer), or with your AI if you prefer.
- **PDF printouts**: put a PDF's pages on a page and write on them, then export as a PDF with your notes on top.
- **Audio recording linked to notes**: tap something you wrote to hear what was being said at that moment; play back at 0.75× to 2×.
- **Flashcard decks** as their own page type, with spaced repetition. Make a deck by hand, from your notes, or with AI.
- **AI with your own key** (Anthropic, or any OpenAI-compatible server, including local ones): chat about a page, summarise, rewrite, make cards.
- **Sync** through Google Drive, a synced folder (Dropbox, OneDrive, Syncthing…) or a WebDAV server (Nextcloud…). Changes merge note by note; a page changed on two devices at once is kept in both versions.

## Download

Every push to `main` builds three files under **Actions ▸ Build ▸ Artifacts**:

| Platform | File |
|---|---|
| Linux | `LeafNotes-<version>-x86_64.AppImage`: make it executable (`chmod +x`) and run it |
| Windows | `LeafNotes-<version>-x86_64.msi`: installer |
| Android (arm64) | `LeafNotes-<version>-arm64.apk`: allow installing from this source |

Push a version tag (`git tag v0.1.0 && git push --tags`) to publish the three files as a GitHub release. Its description comes from that version's section in [CHANGELOG.md](CHANGELOG.md), so add the section first (the release stops if it's missing).

Each release also has a CycloneDX SBOM (`LeafNotes-<version>.cdx.json`: every crate in the app, for all platforms, checked against `Cargo.lock` by `tools/sbom-check.py`) and `SHA256SUMS` for all its files, signed with [Sigstore](https://www.sigstore.dev) by the release workflow itself (no key to keep: the signature names this repository, `build.yml` and the tag). To check a download, with [cosign](https://docs.sigstore.dev/cosign/system_config/installation/) installed and `SHA256SUMS` and `SHA256SUMS.sigstore.json` next to it:

```sh
cosign verify-blob SHA256SUMS --bundle SHA256SUMS.sigstore.json \
  --certificate-identity https://github.com/NilsBriggen/leaf-notes/.github/workflows/build.yml@refs/tags/v<version> \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com
sha256sum -c --ignore-missing SHA256SUMS
```

Every release file also has a [SLSA](https://slsa.dev) build provenance attestation, signed by GitHub for this workflow and kept with the repository (a copy is `LeafNotes-<version>.intoto.sigstore.json`); `LeafNotes-<version>.provenance.json` (made by `tools/provenance.py`) says in plain JSON which commit, workflow run, Rust toolchain and `Cargo.lock` built each file. With the [GitHub CLI](https://cli.github.com):

```sh
gh attestation verify LeafNotes-<version>-arm64.apk --repo NilsBriggen/leaf-notes
```

Builds that aren't releases publish `SHA256SUMS` and `build-provenance.json` for their files as the `build-provenance` artifact of the run.

Upgrades are tested against notes folders written by older releases (`src/fixtures/`, `src/migration_tests.rs`). When a release ships, freeze one for it with `sh tools/fixtures/freeze.sh v<version> v<version>` and add it to the list in `src/migration_tests.rs`; never regenerate an existing one.

## Build from source

You need [Rust](https://rustup.rs); `rust-toolchain.toml` pins the compiler version, and rustup fetches it on the first build. On Linux, also the ALSA headers (`libasound2-dev` / `alsa-lib-devel`).

```sh
cargo run --release
cargo test --release --workspace   # the app and the headless core
cargo run --release -- --screenshot shot.png   # renders a preview picture and exits
```

`--screenshot` also takes `--size WxH` (in dp), `--ppp N` (pixels per dp) and `--touch` (finger/stylus layout);
any of them draws without a window, so the picture is the same on every machine and needs no display. A phone and a
Galaxy Tab S11, both ways round (`sh tools/layout-shots.sh [dir] [prefix]` draws all of them, CI uploads them as the
`layout-shots` artifact; run it before and after a mobile-layout change and attach both sets to the PR):

```sh
cargo run --release -- --screenshot phone.png --size 411x891 --ppp 2.625 --touch   # 891x411 for landscape
cargo run --release -- --screenshot tab.png --size 800x1280 --ppp 2 --touch        # 1280x800 for landscape
```

The layout checks (`src/headless.rs`, `LAYOUT_FLOOR`) run with `cargo test`: the writing area's share of the screen
height and the number of finger targets under 44 dp may not get worse at those sizes. The numbers are today's state;
mobile-layout cards tighten them toward 70 % in portrait and zero small targets. `layout_report` lists the offenders:
`cargo test --release layout_report -- --ignored --nocapture`.

CI builds with `--locked` (exactly the versions in `Cargo.lock`) and runs `cargo audit` on every push and pull request: a known vulnerability rated high or critical (or one that has no rating) fails the build and blocks a release (`tools/audit-gate.py`). It also runs `cargo deny --locked check` (`deny.toml`: advisories, licences, banned duplicates/wildcards, crate sources); an error there fails the build and blocks a release too, and every accepted exception is listed in `deny.toml` with its reason.

Every night (and by hand from the Actions tab), `android-smoke.yml` builds an x86_64 APK, boots Android emulators (API 26 and 34), installs it, starts Leaf Notes, taps around and fails on a crash, a native crash, an ANR or the app not staying in front. Halfway through it switches a font overlay on and off (`cmd overlay`, `SMOKE_OVERLAY`), which makes Android destroy and recreate the activity twice (the same relaunch a wallpaper or Material You change causes); the app must survive that in the same process. Logcat, a screenshot and the verdict are kept as artifacts. The same check against a local emulator: `sh tools/android-smoke.sh LeafNotes.apk` (build with `cargo apk build --release --lib --target x86_64-linux-android`, then `tools/android-java.sh`).

Android (needs the Android SDK, NDK 27 and `cargo install cargo-apk --version 0.10.0 --locked`):

```sh
rustup target add aarch64-linux-android
export ANDROID_HOME=~/Android/Sdk ANDROID_NDK_ROOT=~/Android/Sdk/ndk/27.1.12297006
sh tools/android-build.sh   # cargo apk build + the small Java part (file picker, sharing, key store, soft-keyboard bridge), signed with the key from the environment or a local debug key (see Credentials)
```

Pen, palm and keyboard input is tested by replaying recorded `MotionEvent` sequences in `cargo test` plus a checklist for the tablet: see [docs/input-test-protocol.md](docs/input-test-protocol.md) (`tools/adb-ime-paste.sh` drives the keyboard and paste flow over adb).

## Credentials (not in the repository)

| What | Locally | In GitHub Actions (repository secret) |
|---|---|---|
| Google Drive sign-in: the client secret of the Desktop OAuth client | `.cargo/config.toml` → `[env] LEAFNOTES_GOOGLE_SECRET = "…"` | `LEAFNOTES_GOOGLE_SECRET` |
| Android signing key | `CARGO_APK_RELEASE_KEYSTORE` (path) and `CARGO_APK_RELEASE_KEYSTORE_PASSWORD`; or none, then `tools/android-build.sh` makes an untracked debug key in `android/` | `ANDROID_KEYSTORE_B64` (the keystore, base64-encoded) and `ANDROID_KEYSTORE_PASSWORD` |
| Windows code signing (optional) | — | `WINDOWS_CERT_PFX_B64` (the .pfx certificate, base64) and `WINDOWS_CERT_PASSWORD` |

Without the Google secret, the app builds fine but its Google Drive option says it isn't set up. Without the two keystore secrets, CI signs pull-request APKs with a throwaway key (so they can't update an installed copy) and refuses to build a tagged release.

```sh
gh secret set LEAFNOTES_GOOGLE_SECRET            # paste the GOCSPX-… value
gh secret set ANDROID_KEYSTORE_B64 < ~/.local/share/leafnotes-signing/leafnotes-release.keystore.b64
gh secret set ANDROID_KEYSTORE_PASSWORD < ~/.local/share/leafnotes-signing/leafnotes-release.keystore.pass   # the file holds just the password, no trailing newline
```

**The Android release key is not in the repository** (neither the keystore nor its password). Make it once, **outside the repository**, keep the keystore and password in your password manager plus a backup, and never commit them (as a safety net, `.gitignore` ignores `*.keystore`, `*.keystore.pass`, `*.keystore.b64` and `*.jks` anywhere in the tree):

```sh
sh tools/gen-release-key.sh
```

It writes `leafnotes-release.keystore`, `.keystore.pass` and `.keystore.b64` into `~/.local/share/leafnotes-signing` (mode 700/600; set `LEAFNOTES_SIGNING_DIR` to use another directory outside the repo). It is a plain `sh` script, so it behaves the same whether you start it from bash, fish or zsh.

**If that directory already holds a `leafnotes-release.keystore*`, it is the live release key.** The script refuses to overwrite it, prints an error and touches nothing. Don't work around that: losing the password means losing the ability to update installed apps.

The key must never change once users have installed an APK signed with it: Android refuses to update an app signed with a different key (the app has to be uninstalled first, so export or sync your notes). Local builds with `sh tools/android-build.sh` use a random debug key made on first run, so they can't update a CI build either; to sign locally with the release key, set `CARGO_APK_RELEASE_KEYSTORE` (path to `leafnotes-release.keystore`) and `CARGO_APK_RELEASE_KEYSTORE_PASSWORD`. To see which key an APK carries: `apksigner verify --print-certs LeafNotes.apk`. With a Windows code-signing certificate in the two Windows secrets above, CI signs the program and the installer, so Windows no longer warns about an unknown publisher.

For Google Drive, the Google Cloud project also needs the **Google Drive API** turned on. While its consent screen is in "Testing", Google ends sign-ins after 7 days; publish the app (the `drive.file` scope needs no review) to avoid that.

## Where your notes live

- Linux: `~/.local/share/LeafNotes`
- Windows: `%APPDATA%\LeafNotes`
- Android: the app's private storage

- Anywhere else: set `LEAFNOTES_DATA=/some/folder` (portable use)

- `library.json`: notebooks, sections, page titles and Recently deleted (with a `.backup` from before each session)
- `pages/`: one file per page, rewritten only when that page changes
- `history/`: earlier versions of each page (⋯ ▸ Page history)
- `files/`: pictures, PDFs and recordings
- `search-index.json`: text read from handwriting and PDFs, for search (rebuilt when missing)
- `backups/`: a copy of the notes from each of the last 7 days (Settings ▸ Your data ▸ Daily backups)
- `.lock`: held while Leaf Notes is open, so a second window doesn't save over the first

Every file is written safely (a temporary file, then a rename), and a damaged file costs one page, never everything. Older versions stored everything in `notebooks.json`; it is split up on the first start and kept as `notebooks.json.before-split`. Settings ▸ Your data saves and restores backups: a JSON file of the notes, or an **encrypted backup** (`.leafbak`) of the whole folder, pictures, PDFs, recordings and page history included, under a password of its own (Argon2id, then AES-256-GCM in authenticated 64 KiB chunks; format in `crates/leafnotes-core/src/leafbak.rs`). The pages of locked sections are stored, synced and backed up only in encrypted form, and so are the pictures, PDFs and recordings on them (`files/<name>_e<key id>.<ext>`, AES-256-GCM in 64 KiB chunks under a key derived from the section's). Settings ▸ Sync ▸ Sync diagnostics keeps a redacted log of sync rounds in `logs/sync.log`.

Your AI key, WebDAV password and Google sign-in are kept in the system keyring: Windows Credential Manager, or the Secret Service on Linux (GNOME Keyring, KWallet). The settings files keep an empty field. On Android they are encrypted with a key held by Android's key store. If no keyring is running on Linux, they stay in the app's own folder.

[Privacy policy](https://leafnotes.briggen.dev/privacy) · [Terms](https://leafnotes.briggen.dev/terms)

## Project layout

```
crates/leafnotes-core/   the headless core, no egui: `cargo test -p leafnotes-core`
  src/model.rs   notebooks, pages, notes, flashcards, the data folder     src/lines.rs  list/heading prefixes
  src/storage.rs files on disk, page history, recovery     src/vault.rs  (also `crypto`) locked sections:
                 Argon2id + AES-256-GCM, the `kdf` header holds the version and cost of the key
  src/sync/      sync: settings, url, merge, run, remote_{folder,dav,drive} behind a Remote trait, oauth
  src/i18n.rs    languages (tr, tf!)     src/error.rs  VaultError, StorageError, SyncError
src/main.rs      start-up and --screenshot
src/lib.rs       the app struct and start-up
src/app/         NotesApp behaviour by topic: pages, import, export, undo, save (+ sync glue),
                 input, assistant (AI jobs), study, recording, frame (the eframe loop)
src/chrome.rs    title bar, toolbar tabs, side panels, dialogs
src/settings.rs  the Settings window
src/canvas.rs    the page: paper, notes, ink, deck editor
src/rich.rs      text formatting      src/math.rs   LaTeX rendering
src/hw.rs        offline handwriting recognition (models in assets/)
src/ai.rs       AI providers
src/audio.rs     recording/playback   src/export.rs PDF export
src/locks.rs     the lock/unlock windows and workers    src/saveworker.rs  background autosave
src/safety.rs    restore, import, conflict compare   src/index.rs  search in ink and PDFs
src/welcome.rs   tour, help, What's new, crash reports   src/updates.rs  update notice
src/transcribe.rs  recording transcripts   src/droid.rs + src/ime.rs + android/java  Android platform parts (ImeView is the keyboard bridge)
src/headless.rs  drawing without a window; click-through tests
tools/handwriting/train.py   trains the handwriting models
```

## Publishing

Ready-made files in `packaging/`: `dev.briggen.LeafNotes.metainfo.xml` (software centres, validated with appstreamcli), `flatpak/` (Flathub manifest; generate `cargo-sources.json` first), `winget/make.sh` (Windows Package Manager manifests for a release), `fdroid/` (F-Droid metadata draft) and `website/download.html` (a download page for leafnotes.briggen.dev). Submitting them needs your accounts at each store.

## License

Leaf Notes is free software, licensed under the [GNU General Public License v3.0](LICENSE).
