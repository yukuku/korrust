use korrust::{CompileOptions, DiagnosticKind, SourceInput, compile_batch_with_options};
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

fn u2(bytes: &[u8], position: &mut usize) -> usize {
    let value = u16::from_be_bytes(bytes[*position..*position + 2].try_into().unwrap());
    *position += 2;
    usize::from(value)
}

fn member_end(bytes: &[u8], start: usize) -> usize {
    let mut position = start + 6;
    let attributes = u2(bytes, &mut position);
    for _ in 0..attributes {
        position += 2;
        let length = u32::from_be_bytes(bytes[position..position + 4].try_into().unwrap());
        position += 4 + length as usize;
    }
    position
}

fn remove_default_bridge(path: &Path) {
    let bytes = std::fs::read(path).unwrap();
    let mut position = 8;
    let count = u2(&bytes, &mut position);
    let mut names = vec![None; count];
    let mut index = 1;
    while index < count {
        let tag = bytes[position];
        position += 1;
        match tag {
            1 => {
                let length = u2(&bytes, &mut position);
                names[index] =
                    Some(String::from_utf8_lossy(&bytes[position..position + length]).into_owned());
                position += length;
            }
            3 | 4 | 9 | 10 | 11 | 12 | 17 | 18 => position += 4,
            5 | 6 => {
                position += 8;
                index += 1;
            }
            7 | 8 | 16 | 19 | 20 => position += 2,
            15 => position += 3,
            _ => panic!("unexpected constant pool tag {tag}"),
        }
        index += 1;
    }
    position += 6;
    let interfaces = u2(&bytes, &mut position);
    position += interfaces * 2;
    let fields = u2(&bytes, &mut position);
    for _ in 0..fields {
        position = member_end(&bytes, position);
    }
    let count_position = position;
    let methods = u2(&bytes, &mut position);
    let mut retained = Vec::new();
    for _ in 0..methods {
        let start = position;
        let mut name_position = position + 2;
        let name = u2(&bytes, &mut name_position);
        position = member_end(&bytes, start);
        if names[name].as_deref() != Some("read$default") {
            retained.push(&bytes[start..position]);
        }
    }
    assert_eq!(retained.len() + 1, methods);
    let mut updated = bytes[..count_position].to_vec();
    updated.extend(u16::try_from(retained.len()).unwrap().to_be_bytes());
    for method in retained {
        updated.extend(method);
    }
    updated.extend(&bytes[position..]);
    std::fs::write(path, updated).unwrap();
}

#[test]
fn binary_default_bridges_preserve_receivers_masks_dispatch_and_suspension() {
    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(check)
        .unwrap()
        .join()
        .unwrap();
}

fn check() {
    let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let fixtures = project.join("tests/binary_default_dispatch");
    let work = std::env::temp_dir().join(format!(
        "korrust-binary-default-dispatch-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&work).unwrap();
    let standard = project.join("references/kotlinc/lib/kotlin-stdlib.jar");
    let compiler = project.join("references/kotlinc/bin/kotlinc");
    let callers = work.join("callers");
    let options = CompileOptions {
        module_name: "binary_default_dispatch_consumer".into(),
        friend_paths: Vec::new(),
    };
    let input = |name: &str| SourceInput {
        identity: fixtures.join(format!("{name}.kt")).display().to_string(),
        file_name: format!("{name}.kt"),
        source: std::fs::read_to_string(fixtures.join(format!("{name}.kt"))).unwrap(),
    };
    for mode in ["no-compatibility", "disable"] {
        let dependency = work.join(mode).join("dependency");
        let official = work.join(mode).join("official");
        let candidate = work.join(mode).join("candidate");
        run(Command::new(&compiler)
            .arg(fixtures.join("Library.kt"))
            .arg(fixtures.join("FacadePart.kt"))
            .args(["-jvm-target", "1.8", "-jvm-default", mode, "-d"])
            .arg(&dependency));
        let paths = [dependency.clone(), standard.clone()];
        let cp = std::env::join_paths(&paths).unwrap();
        run(Command::new(&compiler)
            .arg(fixtures.join("Consumer.kt"))
            .arg("-cp")
            .arg(&cp)
            .args([
                "-jvm-target",
                "1.8",
                "-jvm-default",
                mode,
                "-module-name",
                &options.module_name,
                "-d",
            ])
            .arg(&official));
        let outputs = compile_batch_with_options(&[input("Consumer")], &paths, &options)
            .unwrap_or_else(|error| panic!("{mode}: {error:?}"));
        for artifact in outputs {
            let path = candidate.join(artifact.output.relative_path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, artifact.output.bytes).unwrap();
        }
        if !callers.exists() {
            run(Command::new("javac")
                .arg("-cp")
                .arg(std::env::join_paths([&official, &dependency, &standard]).unwrap())
                .arg("-d")
                .arg(&callers)
                .arg(fixtures.join("Calls.java")));
        }
        for provider in [&official, &candidate] {
            let result = run(Command::new("java")
                .args(["-Xverify:all", "-cp"])
                .arg(std::env::join_paths([&callers, provider, &dependency, &standard]).unwrap())
                .arg("dispatch.consumer.Calls"));
            assert_eq!(result.stdout, b"binary-default-dispatch-ok\n", "{mode}");
        }
        for name in ["WrongArgument", "NullArgument", "SuspendContext"] {
            let result = Command::new(&compiler)
                .arg(fixtures.join(format!("{name}.kt")))
                .arg("-cp")
                .arg(&cp)
                .arg("-d")
                .arg(work.join(mode).join(name))
                .output()
                .unwrap();
            assert!(!result.status.success(), "official accepted {name}");
            let error = compile_batch_with_options(&[input(name)], &paths, &options)
                .err()
                .unwrap_or_else(|| panic!("candidate accepted {name}"));
            assert_eq!(
                error.kind,
                DiagnosticKind::InvalidKotlin,
                "{mode}/{name}: {error:?}"
            );
        }
    }
    let broken = work.join("broken");
    run(Command::new(&compiler)
        .arg(fixtures.join("Broken.kt"))
        .args([
            "-jvm-target",
            "1.8",
            "-jvm-default",
            "no-compatibility",
            "-d",
        ])
        .arg(&broken));
    remove_default_bridge(&broken.join("dispatch/broken/Broken.class"));
    let error =
        compile_batch_with_options(&[input("MissingBridge")], &[broken, standard], &options)
            .err()
            .expect("missing binary default bridge was accepted");
    assert_eq!(error.kind, DiagnosticKind::UnsupportedLanguage, "{error:?}");
    assert_eq!(
        error.code, "KOTLIN_DEFAULT_ARGUMENT_ABI_UNSUPPORTED",
        "{error:?}"
    );
    std::fs::remove_dir_all(work).unwrap();
}
