//! Keeps the CI stub manifest in step with the hand-written native bindings.

use std::collections::BTreeSet;

const MANIFEST: &str = include_str!("fixtures/ci_native_manifest.json");
const CODEGEN: &str = include_str!("../src/codegen.rs");

/// Every `crate::module::function` that a generated stub can forward to.
fn forwarder_targets() -> BTreeSet<&'static str> {
    let mut targets = BTreeSet::new();
    let mut rest = CODEGEN;
    while let Some(start) = rest.find("crate::") {
        let tail = &rest[start..];
        let end = tail
            .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_' || ch == ':'))
            .unwrap_or(tail.len());
        let path = &tail[..end];
        // Skip helpers such as `crate::wide_argument` and test strings.
        if path.matches("::").count() == 2 {
            targets.insert(path);
        }
        rest = &tail[end..];
    }
    targets
}

#[test]
fn ci_manifest_reaches_every_native_binding() {
    let stubs =
        oh_scriptcore::codegen::generate_stubs(MANIFEST).expect("fixture manifest is valid");
    let targets = forwarder_targets();
    assert!(targets.len() > 10, "found only {targets:?}");
    let missing: Vec<_> = targets
        .iter()
        .filter(|target| !stubs.rust_source.contains(**target))
        .collect();
    assert!(
        missing.is_empty(),
        "add these bindings to tests/fixtures/ci_native_manifest.json: {missing:?}"
    );
    assert!(
        !stubs.aliases.is_empty(),
        "the manifest should exercise an ABI alias"
    );
}
