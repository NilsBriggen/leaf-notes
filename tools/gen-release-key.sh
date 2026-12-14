#!/bin/sh
# Make the Android release key ONCE, outside the repository.
#   sh tools/gen-release-key.sh
# Writes leafnotes-release.keystore, .keystore.pass and .keystore.b64 into ~/.local/share/leafnotes-signing
# (override with LEAFNOTES_SIGNING_DIR). If that directory already holds any of them, that is the LIVE release
# key: the script refuses and touches nothing. Losing the password means losing the ability to update installed
# apps, so it never overwrites.
set -eu
dir=${LEAFNOTES_SIGNING_DIR:-$HOME/.local/share/leafnotes-signing}
umask 077
mkdir -p "$dir"
chmod 700 "$dir"
cd "$dir"
for f in leafnotes-release.keystore leafnotes-release.keystore.pass leafnotes-release.keystore.b64; do
  if [ -e "$f" ] || [ -L "$f" ]; then
    echo "gen-release-key: $dir/$f already exists. That is the live release key; not overwriting. Stop." >&2
    exit 1
  fi
done
set -C   # noclobber: a second line of defence, every > below fails instead of overwriting
# if anything below fails, remove the partial files (the guard above proved none existed before)
trap 'rc=$?; [ "$rc" -eq 0 ] || rm -f leafnotes-release.keystore leafnotes-release.keystore.pass leafnotes-release.keystore.b64' EXIT
head -c 36 /dev/urandom | base64 -w0 | tr '+/' '-_' | tr -d '=' > leafnotes-release.keystore.pass
keytool -genkeypair -keystore leafnotes-release.keystore -storetype PKCS12 \
  -storepass:file leafnotes-release.keystore.pass -keypass:file leafnotes-release.keystore.pass \
  -alias leafnotes -keyalg RSA -keysize 4096 -validity 10000 -dname "CN=Leaf Notes, O=Leaf Notes"
base64 -w0 leafnotes-release.keystore > leafnotes-release.keystore.b64
echo "Made leafnotes-release.keystore, .pass and .b64 in $dir. Put the keystore and password in your password manager and back them up."
