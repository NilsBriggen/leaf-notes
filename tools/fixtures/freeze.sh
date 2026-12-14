#!/bin/sh
# Freeze a migration fixture: run tools/fixtures/gen_fixture.rs with the code of an OLD release, so
# src/fixtures/<version>/ holds exactly what that release writes to disk.
#
#   sh tools/fixtures/freeze.sh v0.4.1 v0.4.1
#   sh tools/fixtures/freeze.sh 0c548f3 v0.5.0
#
# Freeze each release once, when it ships, and never regenerate an existing fixture: the point is
# that today's code must still read what yesterday's code wrote. src/migration_tests.rs lists the
# fixture folders it checks; add the new one there.
set -eu

ref="${1:?usage: freeze.sh <git-ref> <version>}"
version="${2:?usage: freeze.sh <git-ref> <version>}"
repo="$(git rev-parse --show-toplevel)"
dest="$repo/src/fixtures/$version"
if [ -e "$dest" ]; then
    echo "error: $dest already exists; fixtures are frozen, delete it by hand if you really mean it" >&2
    exit 1
fi

work="$(mktemp -d "${TMPDIR:-/tmp}/ln-freeze.XXXXXX")"
tree="$work/tree"
cleanup() {
    git -C "$repo" worktree remove --force "$tree" 2>/dev/null || true
    rm -rf "$work"
}
trap cleanup EXIT INT TERM

git -C "$repo" worktree add --detach "$tree" "$ref" >/dev/null

if grep -q "mod fixture_gen;" "$tree/src/lib.rs"; then
    # this commit or later: the release builds the generator with its tests and has its own
    # fixture_hook.rs; run today's generator (the one src/migration_tests.rs expects) in it
    cp "$repo/tools/fixtures/gen_fixture.rs" "$tree/tools/fixtures/gen_fixture.rs"
else
cp "$repo/tools/fixtures/gen_fixture.rs" "$tree/src/fixture_gen.rs"

# The few calls that differ between releases.
if grep -q "files_dir" "$tree/src/state.rs"; then
    # 0.5.0 and later: locked-section attachments are encrypted (attach.rs)
    cat > "$tree/src/fixture_hook.rs" <<'EOF'
pub fn set_files_dir(app: &mut crate::NotesApp, files: &std::path::Path) {
    app.st.locks.files_dir = Some(files.to_path_buf());
}
pub fn after_save(home: &std::path::Path, store: &crate::Store) {
    crate::storage::remove_stale_plaintexts(home, store);
}
pub fn read_plain(path: &std::path::Path) -> Vec<u8> {
    crate::attach::read(path).unwrap().to_vec()
}
EOF
else
    # 0.4.x: attachments are always plain files
    cat > "$tree/src/fixture_hook.rs" <<'EOF'
pub fn set_files_dir(_app: &mut crate::NotesApp, _files: &std::path::Path) {}
pub fn after_save(_home: &std::path::Path, _store: &crate::Store) {}
pub fn read_plain(path: &std::path::Path) -> Vec<u8> {
    std::fs::read(path).unwrap()
}
EOF
fi
printf '\n#[cfg(test)]\nmod fixture_gen;\n#[cfg(test)]\nmod fixture_hook;\n' >> "$tree/src/lib.rs"
fi

out="$work/out"
mkdir -p "$out"
commit="$(git -C "$tree" rev-parse HEAD)"
(
    cd "$tree"
    CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$repo/target/fixtures}" LEAFNOTES_FIXTURE_OUT="$out" \
        cargo test --lib --locked fixture_gen::write_fixture -- --ignored --exact --test-threads 1
)

mkdir -p "$dest"
cp -R "$out/data" "$dest/data"
cp "$out/backup.json" "$out/expected.json" "$dest/"
# where it came from, for the record
printf 'version: %s\nref: %s\ncommit: %s\n' "$version" "$ref" "$commit" > "$dest/FROZEN"
echo "froze $version ($commit) into $dest"
