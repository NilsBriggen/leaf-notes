//! Release and Android settings that are easy to lose in an edit and only show up on a device or
//! in a published release: the configuration changes the activity handles itself (Samsung DeX,
//! multi-window), the fingerprint permission, and the release's checksums and build provenance.
use std::path::Path;

fn read(rel: &str) -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}")).replace("\r\n", "\n")
}

/// The value of `key = "…"` in the `[package.metadata.android.application.activity]` table.
fn activity_value(toml: &str, key: &str) -> Option<String> {
    let start = toml.find("[package.metadata.android.application.activity]\n")?;
    let table = &toml[start..];
    let end = table[1..].find("\n[").map_or(table.len(), |i| i + 1);
    table[..end].lines().find_map(|l| l.strip_prefix(&format!("{key} = ")).map(|v| v.trim().trim_matches('"').to_string()))
}

/// Every change a DeX or multi-window session brings: a restart for any of them would throw away the
/// note being typed, the stroke under the pen, undo and the opened locked sections.
const DEX_CHANGES: &[&str] = &[
    "orientation",
    "screenSize",
    "screenLayout",
    "smallestScreenSize",
    "density",
    "touchscreen",
    "keyboard",
    "keyboardHidden",
    "navigation",
    "uiMode",
    "colorMode",
];

#[test]
fn the_activity_handles_every_dex_and_multi_window_change_itself() {
    let toml = read("Cargo.toml");
    let changes = activity_value(&toml, "config_changes").expect("config_changes in the activity table");
    let have: Vec<&str> = changes.split('|').collect();
    for c in DEX_CHANGES {
        assert!(have.contains(c), "config_changes lacks {c}: {changes}");
    }
    assert_eq!(activity_value(&toml, "resizeable_activity").as_deref(), Some("true"));
    assert!(toml.contains("name = \"com.samsung.android.keepalive.density\""));
    assert!(toml.contains("name = \"android.permission.USE_BIOMETRIC\""), "BiometricPrompt needs USE_BIOMETRIC");
}

#[test]
fn a_release_publishes_checksums_and_signed_build_provenance() {
    let yml = read(".github/workflows/build.yml");
    for needle in [
        "sha256sum -- * > SHA256SUMS",
        "tools/provenance.py",
        "actions/attest-build-provenance@",
        "attestations: write",
        "id-token: write",
        "gh attestation verify",
        "cosign sign-blob",
        "name: build-provenance",
    ] {
        assert!(yml.contains(needle), "build.yml lost: {needle}");
    }
    let release = &yml[yml.find("\n  release:").expect("the release job")..];
    assert!(release.contains("provenance]"), "the release waits for the provenance job");
}

#[test]
fn the_java_side_wipes_key_material_when_the_app_leaves_the_screen() {
    let act = read("android/java/org/leafnotes/app/LeafActivity.java");
    let bio = read("android/java/org/leafnotes/app/BioVault.java");
    assert!(act.contains("protected void onStop()") && act.contains("bio.cancel()"));
    assert!(act.contains("protected void onPause()") && act.contains("bio.wipe()"));
    assert!(bio.contains("setUserAuthenticationRequired(true)"));
    assert!(bio.contains("setInvalidatedByBiometricEnrollment(true)"));
    assert!(bio.contains("BIOMETRIC_STRONG"));
    assert!(bio.contains("Arrays.fill"), "key bytes are wiped");
}
