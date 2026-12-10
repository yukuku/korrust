use korrust::{DiagnosticKind, SourceInput, compile_batch_with_classpath};
use std::path::PathBuf;

#[test]
fn reflective_local_delegated_references_remain_an_explicit_boundary() {
    let standard =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("references/kotlinc/lib/kotlin-stdlib.jar");
    for source in [
        "fun f() { val value by lazy { 1 }; val reference: () -> Int = ::value }",
        "fun f() { val value by lazy { 1 }; val reference = ::value }",
    ] {
        let input = SourceInput {
            identity: "Local.kt".into(),
            file_name: "Local.kt".into(),
            source: source.into(),
        };
        let error = compile_batch_with_classpath(
            &[input],
            std::slice::from_ref(&standard),
            "local_boundary",
        )
        .err()
        .unwrap();
        assert_eq!(error.kind, DiagnosticKind::UnsupportedLanguage, "{error:?}");
        assert_eq!(error.code, "LOCAL_DELEGATED_REFERENCE_UNSUPPORTED");
    }
}
