use korrust::{CompileOptions, DiagnosticKind, SourceInput, compile_batch_with_options};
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
fn local_named_holders_preserve_scopes_jvm_identity_and_kotlin_metadata() {
    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(check)
        .unwrap()
        .join()
        .unwrap();
}

fn check() {
    let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let fixtures = project.join("tests/local_named_classes");
    let work = std::env::temp_dir().join(format!(
        "korrust-local-named-classes-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let official = work.join("official");
    let candidate = work.join("candidate");
    let callers = work.join("callers");
    let standard = project.join("references/kotlinc/lib/kotlin-stdlib.jar");
    let compiler_library = project.join("references/kotlinc/lib/kotlin-compiler.jar");
    let oracle = project.join("references/kotlinc/bin/kotlinc");
    let options = CompileOptions {
        module_name: "local_holders".into(),
        friend_paths: Vec::new(),
    };
    let input = |name: &str| SourceInput {
        identity: fixtures.join(format!("{name}.kt")).display().to_string(),
        file_name: format!("{name}.kt"),
        source: std::fs::read_to_string(fixtures.join(format!("{name}.kt"))).unwrap(),
    };
    let official_command = |name: &str| {
        let mut command = Command::new(&oracle);
        command
            .arg(fixtures.join(format!("{name}.kt")))
            .args(["-jvm-target", "1.8", "-module-name", "local_holders", "-d"])
            .arg(work.join(name));
        command
    };
    run(Command::new(&oracle)
        .arg(fixtures.join("Source.kt"))
        .args(["-jvm-target", "1.8", "-module-name", "local_holders", "-d"])
        .arg(&official));
    for artifact in compile_batch_with_options(
        &[input("Source")],
        std::slice::from_ref(&standard),
        &options,
    )
    .unwrap_or_else(|error| panic!("{error:?}"))
    {
        assert_eq!(
            artifact.source_identity,
            fixtures.join("Source.kt").display().to_string()
        );
        let path = candidate.join(artifact.output.relative_path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, artifact.output.bytes).unwrap();
    }
    run(Command::new("javac")
        .arg("-cp")
        .arg(std::env::join_paths([&official, &standard, &compiler_library]).unwrap())
        .arg("-d")
        .arg(&callers)
        .arg(fixtures.join("Caller.java"))
        .arg(fixtures.join("MetadataCheck.java")));
    for provider in [&official, &candidate] {
        let cp = std::env::join_paths([&callers, provider, &standard, &compiler_library]).unwrap();
        for (main, expected) in [
            ("localholders.Caller", "local-named-classes-ok\n"),
            ("localholders.MetadataCheck", "local-class-metadata-ok\n"),
        ] {
            let output = run(Command::new("java")
                .args(["-Xverify:all", "-cp"])
                .arg(&cp)
                .arg(main));
            assert_eq!(output.stdout, expected.as_bytes());
        }
    }
    for name in [
        "Duplicate",
        "OutOfScope",
        "DoWhileScope",
        "BeforeDeclaration",
        "WrongArgument",
        "UnrelatedPrivate",
        "ValWrite",
    ] {
        let official = official_command(name).output().unwrap();
        assert!(!official.status.success(), "official accepted {name}");
        let error =
            compile_batch_with_options(&[input(name)], std::slice::from_ref(&standard), &options)
                .err()
                .unwrap_or_else(|| panic!("candidate accepted {name}"));
        if matches!(name, "Duplicate" | "WrongArgument" | "UnrelatedPrivate") {
            assert_eq!(
                error.kind,
                DiagnosticKind::InvalidKotlin,
                "{name}: {error:?}"
            );
        }
        if name == "Duplicate" {
            assert_eq!(error.code, "LOCAL_CLASS_REDECLARATION", "{error:?}");
        }
    }
    for (name, code) in [
        ("Body", "LOCAL_CLASS_SHAPE_UNSUPPORTED"),
        ("Generic", "LOCAL_CLASS_SHAPE_UNSUPPORTED"),
        ("Default", "LOCAL_CLASS_SHAPE_UNSUPPORTED"),
        ("Data", "LOCAL_CLASS_SHAPE_UNSUPPORTED"),
        ("SelfType", "LOCAL_CLASS_SHAPE_UNSUPPORTED"),
        ("SiblingType", "LOCAL_CLASS_SHAPE_UNSUPPORTED"),
        ("FunctionTypeCapture", "LOCAL_CLASS_CAPTURE_UNSUPPORTED"),
        ("ClassTypeCapture", "LOCAL_CLASS_CAPTURE_UNSUPPORTED"),
        ("LambdaContext", "LOCAL_CLASS_CONTEXT_UNSUPPORTED"),
        ("LocalFunctionContext", "LOCAL_CLASS_CONTEXT_UNSUPPORTED"),
    ] {
        run(&mut official_command(name));
        let error =
            compile_batch_with_options(&[input(name)], std::slice::from_ref(&standard), &options)
                .err()
                .unwrap_or_else(|| panic!("unsupported {name} was accepted"));
        assert_eq!(
            error.kind,
            DiagnosticKind::UnsupportedLanguage,
            "{name}: {error:?}"
        );
        assert_eq!(error.code, code, "{name}: {error:?}");
    }
    std::fs::remove_dir_all(work).unwrap();
}
