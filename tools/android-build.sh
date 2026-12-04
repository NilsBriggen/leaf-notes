#!/bin/sh
# Local release build of the Android APK: cargo apk build + the Java part, signed with the key from the environment.
#   sh tools/android-build.sh            -> target/release/apk/LeafNotes.apk
# Key: CARGO_APK_RELEASE_KEYSTORE (path) + CARGO_APK_RELEASE_KEYSTORE_PASSWORD, if you set them (e.g. your real
# release key). Otherwise a local debug key is made once in android/debug.keystore (+ .pass); both are untracked
# (.gitignore) and random per machine. An APK signed with it can't update one signed with the CI release key.
set -e
cd "$(dirname "$0")/.."
if [ -z "$CARGO_APK_RELEASE_KEYSTORE" ]; then
  KS=android/debug.keystore
  if [ ! -f "$KS" ]; then
    (
      umask 077
      head -c 24 /dev/urandom | base64 -w0 | tr '+/' '-_' | tr -d '=' > "$KS.pass"
      keytool -genkeypair -keystore "$KS" -storetype PKCS12 -storepass:file "$KS.pass" -keypass:file "$KS.pass" \
        -alias leafnotes-debug -keyalg RSA -keysize 2048 -validity 10000 -dname "CN=Leaf Notes debug" > /dev/null
    )
    echo "Made a local debug key: $KS (untracked)"
  fi
  CARGO_APK_RELEASE_KEYSTORE=$PWD/$KS
  CARGO_APK_RELEASE_KEYSTORE_PASSWORD=$(cat "$KS.pass")
  export CARGO_APK_RELEASE_KEYSTORE CARGO_APK_RELEASE_KEYSTORE_PASSWORD
fi
cargo apk build --release --lib
sh tools/android-java.sh target/release/apk/LeafNotes.apk
