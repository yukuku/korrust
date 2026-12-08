use korrust::{DiagnosticKind, SourceInput, compile_batch_with_classpath};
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
fn java_platform_array_values_keep_flexible_components_and_strict_kotlin_inputs() {
    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(check)
        .unwrap()
        .join()
        .unwrap();
}

fn check() {
    let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let fixtures = project.join("tests/java_array_platform_calls");
    let work = std::env::temp_dir().join(format!(
        "korrust-java-array-platform-calls-{}-{}",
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
    let annotations = project.join("references/kotlinc/lib/annotations-13.0.jar");
    let oracle = project.join("references/kotlinc/bin/kotlinc");
    run(Command::new("javac")
        .args(["--release", "8", "-cp"])
        .arg(&annotations)
        .arg("-d")
        .arg(&dependency)
        .args(
            ["Api.java", "GenericApi.java", "Box.java"]
                .map(|name| fixtures.join("java/callsprobe").join(name)),
        ));
    run(Command::new(&oracle)
        .arg(fixtures.join("Library.kt"))
        .args(["-jvm-target", "1.8", "-d"])
        .arg(&dependency));
    let paths = [dependency.clone(), standard.clone(), annotations.clone()];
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
    for artifact in
        compile_batch_with_classpath(&[input("Consumer")], &paths, "java_array_platform_calls")
            .unwrap_or_else(|error| panic!("{error:?}"))
    {
        let path = candidate.join(artifact.output.relative_path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, artifact.output.bytes).unwrap();
    }
    run(Command::new("javac")
        .arg("-cp")
        .arg(std::env::join_paths([&official, &dependency, &standard, &annotations]).unwrap())
        .arg("-d")
        .arg(&callers)
        .arg(fixtures.join("Caller.java")));
    for provider in [&official, &candidate] {
        let result = run(Command::new("java")
            .args(["-Xverify:all", "-cp"])
            .arg(
                std::env::join_paths([&callers, provider, &dependency, &standard, &annotations])
                    .unwrap(),
            )
            .arg("arraycalls.Caller"));
        assert_eq!(result.stdout, b"java-array-platform-calls-ok\n");
    }
    for name in [
        "WrongElement",
        "WrongDepth",
        "AnnotatedNullableRoot",
        "KotlinNullableComponent",
        "KotlinProjection",
        "KotlinNestedNullable",
        "KotlinNestedProjection",
        "KotlinGenericNullable",
        "SubstitutedNullable",
        "SubstitutedProjection",
        "BoxedSubstitution",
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
        let error = compile_batch_with_classpath(&[input(name)], &paths, "invalid_platform_array")
            .err()
            .unwrap_or_else(|| panic!("candidate accepted {name}"));
        if name != "KotlinGenericNullable" {
            assert_eq!(
                error.kind,
                DiagnosticKind::InvalidKotlin,
                "{name}: {error:?}"
            );
        }
    }
    std::fs::remove_dir_all(work).unwrap();
}
