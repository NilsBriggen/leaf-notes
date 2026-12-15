//! What `tools/fixtures/gen_fixture.rs` needs that differs between releases, for this release.
//! (`tools/fixtures/freeze.sh` writes the matching file into checkouts of releases older than this one.)
pub fn set_files_dir(app: &mut crate::NotesApp, files: &std::path::Path) {
    app.st.locks.files_dir = Some(files.to_path_buf());
}

pub fn after_save(home: &std::path::Path, store: &crate::Store) {
    crate::storage::remove_stale_plaintexts(home, store);
}

pub fn read_plain(path: &std::path::Path) -> Vec<u8> {
    crate::attach::read(path).unwrap().to_vec()
}
