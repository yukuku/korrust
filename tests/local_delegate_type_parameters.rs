use std::path::{Path, PathBuf};
use std::process::Command;

fn run(command: &mut Command) -> String {
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{command:?}\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn classpath(paths: &[&Path]) -> std::ffi::OsString {
    std::env::join_paths(paths).unwrap()
}

#[test]
fn local_property_metadata_declares_lexical_type_parameters() {
    let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let fixtures = project.join("tests/local_delegate_type_parameters");
    let oracle = project.join("references/kotlinc/bin/kotlinc");
    let stdlib = project.join("references/kotlinc/lib/kotlin-stdlib.jar");
    let reflect = project.join("references/kotlinc/lib/kotlin-reflect.jar");
    let work = std::env::temp_dir().join(format!(
        "korrust-delegate-type-parameters-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let library = work.join("library");
    let reference = work.join("reference");
    let candidate = work.join("candidate");
    let caller = work.join("caller");
    run(Command::new(&oracle)
        .arg(fixtures.join("Cell.kt"))
        .arg("-d")
        .arg(&library));
    let dependency = classpath(&[&library, &stdlib]);
    for (compiler, output) in [
        (oracle.as_path(), &reference),
        (Path::new(env!("CARGO_BIN_EXE_korrust")), &candidate),
    ] {
        run(Command::new(compiler)
            .arg(fixtures.join("Properties.kt"))
            .arg("-cp")
            .arg(&dependency)
            .arg("-d")
            .arg(output));
    }
    run(Command::new("javac")
        .arg("-cp")
        .arg(classpath(&[&reference, &library, &stdlib]))
        .arg("-d")
        .arg(&caller)
        .arg(fixtures.join("Driver.java")));
    for output in [&reference, &candidate] {
        assert_eq!(
            run(Command::new("java")
                .args(["-Xverify:all", "-cp"])
                .arg(classpath(&[&caller, output, &library, &stdlib, &reflect]))
                .arg("genericdelegates.Driver")),
            "OK\n"
        );
    }
    let dependent = fixtures.join("Dependent.kt");
    run(Command::new(&oracle)
        .arg(&dependent)
        .arg("-cp")
        .arg(&dependency)
        .arg("-d")
        .arg(work.join("dependent-reference")));
    let failure = Command::new(env!("CARGO_BIN_EXE_korrust"))
        .arg(&dependent)
        .arg("-cp")
        .arg(&dependency)
        .arg("-d")
        .arg(work.join("dependent-candidate"))
        .args(["--diagnostic-format", "json"])
        .output()
        .unwrap();
    assert!(!failure.status.success());
    let diagnostic = String::from_utf8(failure.stderr).unwrap();
    assert!(
        diagnostic.contains(r#""category":"unsupported_language""#)
            && diagnostic.contains(r#""code":"LOCAL_DELEGATED_TYPE_UNSUPPORTED""#),
        "{diagnostic}"
    );
    std::fs::remove_dir_all(work).unwrap();
}
