#[path = "../codec_source.rs"]
mod codec_source;

const BASE: &str = "ab2eecdbffc31120b5ad6d899f6fc67cf21ede39";
const FROZEN_FINGERPRINT: &str = "291edf7cc7c1835b967d1d47d049487f505ea7d684062ae2c91f8583fb2acc91";
const BASELINE_GIT_SOURCE: &str = "git+https://github.com/HakanSeven12/opencadcodec.git?rev=ab2eecd#ab2eecdbffc31120b5ad6d899f6fc67cf21ede39";
// Fixed bytes of the two literal fixture files below, not recalculated from
// mutable test inputs. Production provenance is FROZEN_FINGERPRINT above.
const FIXTURE_BASELINE_FINGERPRINT: &str =
    "41634f6556ab6efdb6b7c7c2eb9470b56b825b6df56621d3d6cdef339f6b20a6";

#[test]
fn frozen_baseline_source_preserves_original_plugin_compatibility() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vendor/opencadcodec");
    let actual = codec_source::local_codec_source(&root, BASE, FROZEN_FINGERPRINT).unwrap();
    let bytes_match_frozen = actual.contains(&format!("sha256={FROZEN_FINGERPRINT}#"));
    assert_eq!(
        ocs_plugin_api::version_info::acadrust_sources_compatible(BASELINE_GIT_SOURCE, &actual),
        bytes_match_frozen,
        "original Git-token plugins must remain compatible exactly while the frozen bytes match"
    );
}

#[test]
fn local_identity_tracks_source_and_ignores_checkout_location() {
    let temp = std::env::temp_dir().join(format!("tyrex-codec-identity-{}", std::process::id()));
    let a = temp.join("a");
    let b = temp.join("b");
    for root in [&a, &b] {
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("Cargo.toml"), "[package]\nname = 'codec'\n").unwrap();
        std::fs::write(root.join("src/lib.rs"), "pub struct Entity;\n").unwrap();
    }
    let identity = |root: &std::path::Path| {
        codec_source::local_codec_source(root, BASE, FIXTURE_BASELINE_FINGERPRINT).unwrap()
    };
    let original = identity(&a);
    assert!(ocs_plugin_api::version_info::acadrust_sources_compatible(
        BASELINE_GIT_SOURCE,
        &original
    ));
    assert_eq!(original, identity(&b));
    assert!(ocs_plugin_api::version_info::acadrust_sources_compatible(
        &original,
        &identity(&b)
    ));
    std::fs::write(b.join("src/lib.rs"), "pub struct Entity { pub id: u64 }\n").unwrap();
    assert_ne!(original, identity(&b));
    assert!(!ocs_plugin_api::version_info::acadrust_sources_compatible(
        BASELINE_GIT_SOURCE,
        &identity(&b)
    ));
    std::fs::write(b.join("src/lib.rs"), "pub struct Entity;\n").unwrap();
    std::fs::write(b.join("src/new.rs"), "pub struct NewEntity;\n").unwrap();
    assert_ne!(original, identity(&b));
    assert!(!ocs_plugin_api::version_info::acadrust_sources_compatible(
        BASELINE_GIT_SOURCE,
        &identity(&b)
    ));
    std::fs::remove_file(b.join("src/new.rs")).unwrap();
    assert_eq!(original, identity(&b));
    assert!(ocs_plugin_api::version_info::acadrust_sources_compatible(
        BASELINE_GIT_SOURCE,
        &identity(&b)
    ));
    std::fs::remove_dir_all(temp).unwrap();
}

#[test]
fn embedded_identity_matches_the_actual_owned_codec() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vendor/opencadcodec");
    let actual = codec_source::local_codec_source(&root, BASE, FROZEN_FINGERPRINT).unwrap();
    assert_eq!(actual, ocs_plugin_api::version_info::host_acadrust_source());
    println!("R1_EMBEDDED_HOST_SOURCE={actual}");
}

#[test]
fn invalid_frozen_provenance_cannot_fall_back_to_the_baseline() {
    let error =
        codec_source::local_codec_source(std::path::Path::new("unused"), BASE, "").unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
}
