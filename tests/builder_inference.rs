use std::path::{Path, PathBuf};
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

fn classpath(paths: &[&Path]) -> std::ffi::OsString {
    std::env::join_paths(paths).unwrap()
}

#[test]
fn receiver_builder_inference_uses_ordinary_declarations_and_jvm_calls() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let fixtures = root.join("tests/builder_inference");
    let temporary =
        std::env::temp_dir().join(format!("korrust-builder-inference-{}", std::process::id()));
    std::fs::create_dir_all(&temporary).unwrap();
    let kotlin = root.join("references/kotlinc/bin/kotlinc");
    let standard = root.join("references/kotlinc/lib/kotlin-stdlib.jar");
    let dependency = temporary.join("dependency");
    run(Command::new(&kotlin)
        .arg(fixtures.join("Dependencies.kt"))
        .args(["-jvm-target", "1.8", "-d"])
        .arg(&dependency));
    let dependencies = classpath(&[&dependency, &standard]);
    let official = temporary.join("official");
    let candidate = temporary.join("candidate");
    run(Command::new(&kotlin)
        .arg(fixtures.join("Models.kt"))
        .args(["-jvm-target", "1.8", "-cp"])
        .arg(&dependencies)
        .arg("-d")
        .arg(&official));
    run(Command::new(env!("CARGO_BIN_EXE_korrust"))
        .arg(fixtures.join("Models.kt"))
        .arg("-cp")
        .arg(&dependencies)
        .arg("-d")
        .arg(&candidate));
    let callers = temporary.join("callers");
    run(Command::new("javac")
        .arg("-cp")
        .arg(classpath(&[&official, &dependency, &standard]))
        .arg("-d")
        .arg(&callers)
        .arg(fixtures.join("Calls.java")));
    for output in [&official, &candidate] {
        let result = run(Command::new("java")
            .arg("-Xverify:all")
            .arg("-cp")
            .arg(classpath(&[&callers, output, &dependency, &standard]))
            .arg("builderinference.Calls"));
        assert_eq!(result.stdout, b"builder-inference-ok\n");
    }
    let mut signatures = Vec::new();
    for output in [&official, &candidate] {
        signatures.push(
            run(Command::new("javap")
                .args(["-public", "-s", "-cp"])
                .arg(output)
                .arg("builderinference.ModelsKt"))
            .stdout,
        );
        let consumer = output.join("consumer");
        run(Command::new(&kotlin)
            .arg(fixtures.join("Consumer.kt"))
            .args(["-jvm-target", "1.8", "-cp"])
            .arg(classpath(&[output, &dependency, &standard]))
            .arg("-d")
            .arg(&consumer));
        run(Command::new("javac")
            .arg("-cp")
            .arg(classpath(&[&consumer, &standard]))
            .arg("-d")
            .arg(&consumer)
            .arg(fixtures.join("ConsumerCalls.java")));
        let result = run(Command::new("java")
            .arg("-Xverify:all")
            .arg("-cp")
            .arg(classpath(&[&consumer, output, &dependency, &standard]))
            .arg("ConsumerCalls"));
        assert_eq!(result.stdout, b"builder-consumer-ok\n");
    }
    let public_api = |bytes: &[u8]| {
        String::from_utf8_lossy(bytes)
            .lines()
            .filter(|line| line.trim_start().starts_with("public ") && !line.contains("access$"))
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    assert_eq!(public_api(&signatures[0]), public_api(&signatures[1]));
    for (name, source) in [
        (
            "fixed",
            "fun invalid(): List<String> = buildList { add(1) }",
        ),
        ("explicit", "fun invalid() = buildList<String> { add(1) }"),
        ("empty", "fun invalid() { val result = buildList { } }"),
        (
            "bound",
            r#"fun invalid() = builderinference.dependency.numeric { accept("text") }"#,
        ),
    ] {
        let source_path = temporary.join(format!("{name}.kt"));
        std::fs::write(&source_path, source).unwrap();
        for compiler in [&kotlin, Path::new(env!("CARGO_BIN_EXE_korrust"))] {
            let result = Command::new(compiler)
                .arg(&source_path)
                .arg("-cp")
                .arg(&dependencies)
                .arg("-d")
                .arg(temporary.join(format!("invalid-{name}")))
                .output()
                .unwrap();
            assert!(!result.status.success(), "{name}: {compiler:?}");
        }
    }
    for (name, source) in [
        (
            "multi",
            "fun unsupported() { val value = builderinference.dependency.paired({ accept(1) }, { accept(2) }) }",
        ),
        (
            "nested",
            "fun unsupported() { val value = buildList { addAll(buildList { add(1) }) } }",
        ),
        (
            "read",
            "fun unsupported() { val value = buildList { val item: String = get(0); add(item) } }",
        ),
    ] {
        let result = korrust::compile_outputs_with_classpath(
            source,
            &format!("{name}.kt"),
            &[dependency.clone(), standard.clone()],
        )
        .err()
        .unwrap();
        assert_eq!(
            result.kind,
            korrust::DiagnosticKind::UnsupportedLanguage,
            "{name}: {result:?}"
        );
    }
    std::fs::remove_dir_all(temporary).unwrap();
}
