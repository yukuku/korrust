use korrust::{SourceInput, compile_batch_with_classpath};
use std::path::PathBuf;
use std::process::{Command, Output};

fn run(command: &mut Command) -> Output {
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{command:?}\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

#[test]
fn local_delegates_preserve_operator_order_captures_and_property_metadata() {
    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(check)
        .unwrap()
        .join()
        .unwrap();
}

fn check() {
    let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let fixtures = project.join("tests/local_delegates");
    let work = std::env::temp_dir().join(format!(
        "korrust-local-delegates-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let dependency = work.join("dependency");
    let official = work.join("official");
    let candidate = work.join("candidate");
    let callers = work.join("callers");
    let standard = project.join("references/kotlinc/lib/kotlin-stdlib.jar");
    let reflection = project.join("references/kotlinc/lib/kotlin-reflect.jar");
    let compiler = project.join("references/kotlinc/lib/kotlin-compiler.jar");
    let oracle = project.join("references/kotlinc/bin/kotlinc");
    run(Command::new(&oracle)
        .arg(fixtures.join("Library.kt"))
        .args(["-jvm-target", "1.8", "-d"])
        .arg(&dependency));
    run(Command::new("javac")
        .arg("-cp")
        .arg(std::env::join_paths([&dependency, &standard]).unwrap())
        .arg("-d")
        .arg(&dependency)
        .arg(fixtures.join("java/delegates/library/JavaResultCell.java")));
    let paths = [dependency.clone(), standard.clone()];
    let cp = std::env::join_paths(&paths).unwrap();
    let input = |name: &str| SourceInput {
        identity: fixtures.join(format!("{name}.kt")).display().to_string(),
        file_name: format!("{name}.kt"),
        source: std::fs::read_to_string(fixtures.join(format!("{name}.kt"))).unwrap(),
    };
    run(Command::new(&oracle)
        .arg(fixtures.join("Consumer.kt"))
        .arg("-cp")
        .arg(&cp)
        .args(["-jvm-target", "1.8", "-d"])
        .arg(&official));
    for artifact in compile_batch_with_classpath(&[input("Consumer")], &paths, "local_delegates")
        .unwrap_or_else(|error| panic!("{error:?}"))
    {
        let path = candidate.join(artifact.output.relative_path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, artifact.output.bytes).unwrap();
    }
    run(Command::new("javac")
        .arg("-cp")
        .arg(
            std::env::join_paths([&official, &dependency, &standard, &reflection, &compiler])
                .unwrap(),
        )
        .arg("-d")
        .arg(&callers)
        .args([
            fixtures.join("Caller.java"),
            fixtures.join("MetadataCheck.java"),
        ]));
    for provider in [&official, &candidate] {
        for (main, expected) in [
            ("Caller", "local-delegates-runtime-ok\n"),
            ("MetadataCheck", "local-delegates-metadata-ok\n"),
        ] {
            let output = run(Command::new("java")
                .args(["-Xverify:all", "-cp"])
                .arg(
                    std::env::join_paths([
                        &callers,
                        provider,
                        &dependency,
                        &standard,
                        &reflection,
                        &compiler,
                    ])
                    .unwrap(),
                )
                .arg(format!("localdelegates.{main}")));
            assert_eq!(output.stdout, expected.as_bytes());
        }
    }
    for (name, code) in [
        ("NonOperator", "OPERATOR_MODIFIER_REQUIRED"),
        ("MissingSet", "NO_APPLICABLE_EXTENSION"),
        ("WrongSetType", "TYPE_MISMATCH"),
        ("WrongThis", "TYPE_MISMATCH"),
        ("WrongGetType", "TYPE_MISMATCH"),
        ("ValWrite", "VAL_REASSIGNMENT"),
        ("Smartcast", "NO_APPLICABLE_EXTENSION"),
    ] {
        let official = Command::new(&oracle)
            .arg(fixtures.join(format!("{name}.kt")))
            .arg("-cp")
            .arg(&cp)
            .args(["-jvm-target", "1.8", "-d"])
            .arg(work.join(name))
            .output()
            .unwrap();
        assert!(!official.status.success(), "official accepted {name}");
        let error = compile_batch_with_classpath(&[input(name)], &paths, "invalid_local_delegate")
            .err()
            .unwrap_or_else(|| panic!("candidate accepted {name}"));
        assert_eq!(error.code, code, "{name}: {error:?}");
    }
    std::fs::remove_dir_all(work).unwrap();
}
