use korrust::{DiagnosticKind, SourceInput, compile_batch_with_classpath};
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

fn java_files(directory: &Path, sources: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            java_files(&path, sources);
        } else if path
            .extension()
            .is_some_and(|extension| extension == "java")
        {
            sources.push(path);
        }
    }
}

#[test]
fn java_array_overrides_preserve_platform_choices_and_strict_kotlin_contracts() {
    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(check)
        .unwrap()
        .join()
        .unwrap();
}

fn check() {
    let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let fixtures = project.join("tests/java_array_overrides");
    let work = std::env::temp_dir().join(format!(
        "korrust-java-array-overrides-{}-{}",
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
    let mut java = Vec::new();
    java_files(&fixtures.join("java"), &mut java);
    java.sort();
    run(Command::new("javac")
        .args(["--release", "8", "-cp"])
        .arg(&annotations)
        .arg("-d")
        .arg(&dependency)
        .args(java));
    run(Command::new(&oracle)
        .arg(fixtures.join("KotlinLibrary.kt"))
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
        compile_batch_with_classpath(&[input("Consumer")], &paths, "java_array_overrides")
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
            .arg("Caller"));
        assert_eq!(result.stdout, b"java-array-overrides-ok\n");
    }
    for name in [
        "WrongElement",
        "WrongDepth",
        "SubstitutedProjection",
        "BoxedSubstitutedProjection",
        "NullableRequiredReturn",
        "NullableRequiredParameter",
        "NullableStrictComponent",
        "KotlinProjection",
        "KotlinNullableRoot",
        "KotlinNullableComponent",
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
        let error = compile_batch_with_classpath(&[input(name)], &paths, "invalid_array_override")
            .err()
            .unwrap_or_else(|| panic!("candidate accepted {name}"));
        assert_eq!(
            error.kind,
            DiagnosticKind::InvalidKotlin,
            "{name}: {error:?}"
        );
        assert!(
            matches!(
                error.code,
                "OVERRIDE_SIGNATURE_INVALID" | "NOTHING_TO_OVERRIDE"
            ),
            "{name}: {error:?}"
        );
    }
    let source = "KotlinAnonymousProjection";
    let result = Command::new(&oracle)
        .arg(fixtures.join(format!("{source}.kt")))
        .arg("-cp")
        .arg(&cp)
        .arg("-d")
        .arg(work.join(source))
        .output()
        .unwrap();
    assert!(!result.status.success(), "official accepted {source}");
    let error = compile_batch_with_classpath(&[input(source)], &paths, "strict_anonymous_array")
        .err()
        .expect("anonymous Kotlin projection change was accepted");
    assert_eq!(error.kind, DiagnosticKind::UnsupportedLanguage, "{error:?}");
    assert_eq!(
        error.code, "ANONYMOUS_OBJECT_SHAPE_UNSUPPORTED",
        "{error:?}"
    );
    std::fs::remove_dir_all(work).unwrap();
}
