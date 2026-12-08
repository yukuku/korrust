use super::*;

#[path = "anonymous_context.rs"]
mod anonymous_context;

pub fn emit_lambdas(
    files: &mut Vec<crate::ClassFile>,
    module: &Module,
    facade: &str,
    file: &str,
    values: &crate::value_abi::Registry,
) -> Result<()> {
    let mut exposed = HashSet::new();
    if let Some(class) = &module.class_decl
        && let Some(companion) = &class.companion
    {
        exposed.extend(
            companion
                .properties
                .iter()
                .filter(|field| field.jvm_field)
                .map(|field| (facade.to_owned(), field.name.clone())),
        );
    }
    if let Some(object) = &module.object_decl {
        exposed.extend(
            object
                .fields
                .iter()
                .filter(|field| field.jvm_field)
                .map(|field| (object.owner.clone(), field.name.clone())),
        );
    }
    let contexts = anonymous_context::collect(module, facade);
    let mut children = std::collections::BTreeMap::<String, Vec<String>>::new();
    for lambda in &module.lambdas {
        if lambda.anonymous_super.is_some()
            && let Some(context) = contexts.get(&lambda.owner)
        {
            children
                .entry(context.owner.clone())
                .or_default()
                .push(lambda.owner.clone());
        }
        files.push(emit_in(
            lambda,
            &module.functions,
            facade,
            file,
            &module.lambdas,
            values,
            &exposed,
            contexts.get(&lambda.owner),
        )?);
        if let Some(key) = lambda.composable_key {
            files.push(super::compose_lambdas::emit(lambda, key, file)?);
        }
        let implementations = lambda
            .anonymous_methods
            .as_deref()
            .unwrap_or(std::slice::from_ref(&lambda.function));
        if implementations.iter().any(|function| function.suspend_) {
            files.extend(suspend::emit_frames_in(
                implementations,
                &module.functions,
                &lambda.owner,
                file,
                true,
            )?);
        }
    }
    for file in files {
        if let Some(children) = children.get(&file.internal_name) {
            file.bytes = crate::classpath::nested::attributes(&file.bytes, &[], children)?;
        }
    }
    Ok(())
}

pub(super) fn emit(
    lambda: &crate::check::LambdaDecl,
    functions: &[crate::check::Function],
    facade: &str,
    file: &str,
    lambdas: &[crate::check::LambdaDecl],
    values: &crate::value_abi::Registry,
    exposed: &HashSet<(String, String)>,
) -> Result<crate::ClassFile> {
    emit_in(
        lambda, functions, facade, file, lambdas, values, exposed, None,
    )
}

#[allow(clippy::too_many_arguments)]
fn emit_in(
    lambda: &crate::check::LambdaDecl,
    functions: &[crate::check::Function],
    facade: &str,
    file: &str,
    lambdas: &[crate::check::LambdaDecl],
    values: &crate::value_abi::Registry,
    exposed: &HashSet<(String, String)>,
    enclosing: Option<&anonymous_context::Enclosing>,
) -> Result<crate::ClassFile> {
    let enclosing = enclosing.filter(|_| lambda.anonymous_super.is_some());
    if let Some(parent) = &lambda.anonymous_super {
        let mut parameters = HashSet::new();
        for ty in parent
            .supertypes
            .iter()
            .chain(lambda.captures.iter().map(|(_, ty)| ty))
            .chain(parent.property_fields.iter().map(|(_, ty)| ty))
        {
            anonymous_context::parameters(ty, &mut parameters);
        }
        if !parameters.is_empty()
            && lambda
                .anonymous_methods
                .as_ref()
                .is_some_and(|methods| methods.iter().any(|method| method.suspend_))
        {
            return Err(Diagnostic::new(
                0,
                "Anonymous suspend overrides with lexical type variables are unsupported",
            )
            .with_kind(
                crate::DiagnosticKind::UnsupportedLanguage,
                "ANONYMOUS_SUSPEND_TYPE_PARAMETERS_UNSUPPORTED",
            ));
        }
        if !parameters.is_empty()
            && enclosing.is_none_or(|context| {
                !context.supported || !parameters.is_subset(&context.parameters)
            })
        {
            return Err(Diagnostic::new(0, "Anonymous enclosing type parameters require an unambiguous emitted lexical declaration").with_kind(crate::DiagnosticKind::UnsupportedLanguage, "ANONYMOUS_ENCLOSING_TYPE_PARAMETERS_UNSUPPORTED"));
        }
    }
    let function = &lambda.function;
    let arity = function.params.len() + usize::from(function.suspend_);
    if lambda.anonymous_methods.is_none() && arity > 22 {
        return Err(failure("Lambda arities greater than 22 are unsupported"));
    }
    if function
        .params
        .iter()
        .chain(&lambda.captures)
        .any(|(_, ty)| ty.base() == &Type::Unit)
    {
        return Err(failure(
            "Unit-valued lambda parameters and captures are unsupported",
        ));
    }
    let owner = &lambda.owner;
    let mut pool = Pool {
        exposed_static_fields: exposed.clone(),
        value_classes: values.clone(),
        ..Pool::default()
    };
    let this = pool.class(owner)?;
    let parent_owner = lambda
        .anonymous_super
        .as_ref()
        .map_or("java/lang/Object", |parent| parent.owner.as_str());
    let parent = pool.class(parent_owner)?;
    let interface = lambda.interface.as_ref().map_or_else(
        || format!("kotlin/jvm/functions/Function{arity}"),
        |method| method.owner.clone(),
    );
    let mut interface_classes = if let Some(parent) = &lambda.anonymous_super {
        parent
            .interfaces
            .iter()
            .map(|name| pool.class(name))
            .collect::<Result<Vec<_>>>()?
    } else {
        vec![pool.class(&interface)?]
    };
    if function.suspend_ && lambda.anonymous_methods.is_none() && lambda.interface.is_none() {
        interface_classes.push(pool.class("kotlin/coroutines/jvm/internal/SuspendFunction")?);
    }
    let mut fields = Vec::new();
    for (name, ty) in &lambda.captures {
        fields.extend(if enclosing.is_some() {
            class_field_scoped(&mut pool, name, ty, 0x1010)?
        } else {
            class_field(&mut pool, name, ty, 0x1010)?
        });
    }
    if let Some(parent) = &lambda.anonymous_super {
        for (name, ty) in &parent.property_fields {
            fields.extend(if enclosing.is_some() {
                class_field_scoped(&mut pool, name, ty, 0x0002)?
            } else {
                class_field(&mut pool, name, ty, 0x0002)?
            });
        }
    }
    let constructor_descriptor = format!(
        "({})V",
        lambda
            .captures
            .iter()
            .map(|(_, ty)| ty.descriptor())
            .collect::<String>()
    );
    let capture_slots = 1 + lambda
        .captures
        .iter()
        .map(|(_, ty)| ty.slots())
        .sum::<usize>();
    if capture_slots > 255 {
        return Err(failure("Lambda captures exceed the JVM parameter limit"));
    }
    let mut constructor = SimpleCode::new(capture_slots.max(3) as u16, capture_slots as u16);
    for ((name, ty), slot) in lambda
        .captures
        .iter()
        .zip(parameter_slots(&lambda.captures, 1))
    {
        constructor
            .bytes
            .extend([0x2a, load_opcode(ty), slot as u8]);
        constructor.reference(0xb5, pool.field(owner, name, &ty.descriptor())?);
    }
    constructor.bytes.push(0x2a);
    let mut super_slot = 1;
    if let Some(parent) = &lambda.anonymous_super {
        for parameter in &parent.params {
            constructor
                .bytes
                .extend([load_opcode(parameter), super_slot as u8]);
            super_slot += parameter.slots();
        }
    }
    let super_descriptor = lambda
        .anonymous_super
        .as_ref()
        .map_or("()V", |parent| parent.descriptor.as_str());
    constructor.reference(0xb7, pool.method(parent_owner, "<init>", super_descriptor)?);
    if lambda.anonymous_methods.as_ref().is_some_and(|methods| {
        methods
            .iter()
            .any(|method| method.name == "$initProperties")
    }) {
        constructor.bytes.push(0x2a);
        constructor.reference(0xb7, pool.method(owner, "$initProperties", "()V")?);
    }
    constructor.bytes.push(0xb1);
    let constructor = simple_method(
        &mut pool,
        0x0001,
        "<init>",
        &constructor_descriptor,
        constructor,
        enclosing
            .and_then(|_| generic_method(&lambda.captures, &Type::Unit))
            .as_deref(),
        false,
    )?;
    let mut methods = vec![constructor];
    let implementations = lambda
        .anonymous_methods
        .as_deref()
        .unwrap_or(std::slice::from_ref(function));
    for (index, function) in implementations.iter().enumerate() {
        if function.suspend_ {
            methods.push(suspend::emit_method_in(
                &mut pool,
                functions,
                lambdas,
                owner,
                facade,
                function,
                index,
                Some(0x0011),
            )?);
            continue;
        }
        let mut code = Code {
            coroutine: false,
            suspension: None,
            inline_markers: false,
            pool: &mut pool,
            functions,
            owner: facade,
            bytes: Vec::new(),
            labels: Vec::new(),
            branches: Vec::new(),
            loops: Vec::new(),
            loop_finally_depths: Vec::new(),
            loop_names: Vec::new(),
            pending_loop_name: None,
            finalizers: Vec::new(),
            exceptions: Vec::new(),
            temporary_count: 0,
            temporary_patches: Vec::new(),
            jump_cleanups: Vec::new(),
            lambdas,
            inline_local_maps: Vec::new(),
            inline_returns: Vec::new(),
            in_lambda: true,
            max_stack: 2,
        };
        for ((name, ty), slot) in function
            .params
            .iter()
            .zip(parameter_slots(&function.params, 1))
        {
            if nonnull(ty) {
                code.bytes.extend([load_opcode(ty), slot as u8]);
                let name = code.pool.string(name)?;
                code.reference(0x13, name);
                code.method_reference(
                    0xb8,
                    "kotlin/jvm/internal/Intrinsics",
                    "checkNotNullParameter",
                    "(Ljava/lang/Object;Ljava/lang/String;)V",
                )?;
            }
        }
        if lambda.anonymous_methods.is_none()
            && inline::contains_nonlocal(function, lambdas, &lambda.owner)
        {
            code.bytes.extend([0x01, 0xbf]);
        } else {
            code.block(&function.body)?;
        }
        let stack = code.max_stack as u16;
        let completed = code.into_simple(function.locals, stack)?;
        let mut scoped_function = function.clone();
        if let Some(context) = enclosing {
            scoped_function
                .class_type_params
                .extend(context.parameters.iter().cloned());
        }
        let signature = generic_function(&scoped_function).map(|mut signature| {
            if function.jvm_result.is_some() {
                signature.truncate(signature.rfind(')').unwrap() + 1);
                signature.push_str(&function.physical_result().descriptor());
            }
            signature
        });
        let implementation = simple_method(
            &mut pool,
            if function.private { 0x0012 } else { 0x0011 },
            function.jvm_name(),
            &function.descriptor(),
            completed,
            signature.as_deref(),
            nonnull(function.physical_result()),
        )?;
        methods.push(implementation);
        if lambda.anonymous_methods.is_some() && function.private {
            methods.push(private_method_bridge(&mut pool, owner, function, false)?);
        }
    }
    let (bridge_name, bridge_descriptor) = lambda.interface.as_ref().map_or_else(
        || {
            (
                "invoke".to_string(),
                format!("({})Ljava/lang/Object;", "Ljava/lang/Object;".repeat(arity)),
            )
        },
        |method| (method.name.clone(), method.descriptor.clone()),
    );
    if lambda.anonymous_methods.is_none()
        && (bridge_name != function.jvm_name() || bridge_descriptor != function.descriptor())
    {
        let (params, result) = invocation_types(&bridge_descriptor)?;
        let mut actual_params = function.params.clone();
        if function.suspend_ {
            actual_params.push((
                "$completion".into(),
                Type::Java("kotlin/coroutines/Continuation".into()),
            ));
        }
        if params.len() != actual_params.len() {
            return Err(failure("SAM bridge parameter count mismatch"));
        }
        let locals = 1 + params.iter().map(Type::slots).sum::<usize>();
        let mut code = Code {
            coroutine: false,
            suspension: None,
            inline_markers: false,
            pool: &mut pool,
            functions,
            owner: facade,
            bytes: vec![0x2a],
            labels: Vec::new(),
            branches: Vec::new(),
            loops: Vec::new(),
            loop_finally_depths: Vec::new(),
            loop_names: Vec::new(),
            pending_loop_name: None,
            finalizers: Vec::new(),
            exceptions: Vec::new(),
            temporary_count: 0,
            temporary_patches: Vec::new(),
            jump_cleanups: Vec::new(),
            lambdas,
            inline_local_maps: Vec::new(),
            inline_returns: Vec::new(),
            in_lambda: true,
            max_stack: 3 + function
                .params
                .iter()
                .map(|(_, ty)| ty.slots())
                .sum::<usize>(),
        };
        let mut slot = 1;
        for (erased, (_, actual)) in params.iter().zip(&actual_params) {
            code.bytes.extend([load_opcode(erased), slot as u8]);
            code.adapt_value(erased, actual)?;
            slot += erased.slots();
        }
        code.method_reference(0xb6, owner, function.jvm_name(), &function.descriptor())?;
        code.adapt_value(function.physical_result(), &result)?;
        code.bytes.push(return_opcode(&result));
        let stack = code.max_stack as u16;
        let completed = code.into_simple(locals as u16, stack)?;
        methods.push(simple_method(
            &mut pool,
            0x1041,
            &bridge_name,
            &bridge_descriptor,
            completed,
            None,
            false,
        )?);
    }
    if let Some(parent) = &lambda.anonymous_super {
        for bridge in &parent.bridges {
            methods.push(generic_override_bridge(&mut pool, owner, bridge)?);
        }
    }
    for default in &lambda.defaults {
        let (params, result) = invocation_types(&default.descriptor)?;
        let slots = 1 + params.iter().map(Type::slots).sum::<usize>();
        let mut code = SimpleCode::new(slots.max(2) as u16, slots as u16);
        code.bytes.push(0x2a);
        let mut slot = 1;
        for parameter in &params {
            code.bytes.extend([load_opcode(parameter), slot as u8]);
            slot += parameter.slots();
        }
        let descriptor = format!("(L{};{}", default.owner, &default.descriptor[1..]);
        code.reference(
            0xb8,
            pool.method(
                &format!("{}$DefaultImpls", default.owner),
                &default.name,
                &descriptor,
            )?,
        );
        code.bytes.push(return_opcode(&result));
        methods.push(simple_method(
            &mut pool,
            0x0011,
            &default.name,
            &default.descriptor,
            code,
            None,
            false,
        )?);
    }
    let signature = lambda.anonymous_super.as_ref().and_then(|parent| {
        classifier_signature(
            &[],
            &HashSet::new(),
            &parent
                .supertypes
                .iter()
                .map(anonymous_context::supertype)
                .collect::<Vec<_>>(),
            &parent.owner,
            &parent.interfaces,
        )
    });
    let signature = signature
        .as_deref()
        .map(|signature| signature_attribute(&mut pool, signature))
        .transpose()?;
    let mut enclosing_attributes = Vec::new();
    if let Some(context) = enclosing {
        u2(&mut enclosing_attributes, pool.utf8("EnclosingMethod")?);
        u4(&mut enclosing_attributes, 4);
        u2(&mut enclosing_attributes, pool.class(&context.owner)?);
        let method = if let Some((name, descriptor)) = &context.method {
            let name = pool.utf8(name)?;
            let descriptor = pool.utf8(descriptor)?;
            pool.add(Constant::NameType(name, descriptor))?
        } else {
            0
        };
        u2(&mut enclosing_attributes, method);
        u2(&mut enclosing_attributes, pool.utf8("InnerClasses")?);
        u4(&mut enclosing_attributes, 10);
        u2(&mut enclosing_attributes, 1);
        u2(&mut enclosing_attributes, this);
        u2(&mut enclosing_attributes, 0);
        u2(&mut enclosing_attributes, 0);
        u2(&mut enclosing_attributes, 0x0019);
    }
    let source_name = pool.utf8("SourceFile")?;
    let source_file = pool.utf8(file)?;
    let mut bytes = Vec::new();
    u4(&mut bytes, 0xcafebabe);
    u2(&mut bytes, 0);
    frames::attach_missing_for_static_interfaces(&mut pool, &mut methods, owner)?;
    u2(&mut bytes, pool.class_version(49));
    pool.write(&mut bytes);
    u2(&mut bytes, 0x1031);
    u2(&mut bytes, this);
    u2(&mut bytes, parent);
    u2(&mut bytes, interface_classes.len() as u16);
    for interface_class in interface_classes {
        u2(&mut bytes, interface_class);
    }
    u2(
        &mut bytes,
        (lambda.captures.len()
            + lambda
                .anonymous_super
                .as_ref()
                .map_or(0, |parent| parent.property_fields.len())) as u16,
    );
    bytes.extend(fields);
    u2(&mut bytes, methods.len() as u16);
    for method in methods {
        bytes.extend(method);
    }
    u2(
        &mut bytes,
        1 + u16::from(signature.is_some()) + 2 * u16::from(enclosing.is_some()),
    );
    bytes.extend(enclosing_attributes);
    if let Some(signature) = signature {
        bytes.extend(signature);
    }
    u2(&mut bytes, source_name);
    u4(&mut bytes, 2);
    u2(&mut bytes, source_file);
    Ok(crate::ClassFile {
        internal_name: owner.clone(),
        bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local(slot: u8, ty: Type) -> Value {
        Value {
            ty,
            kind: ValueKind::Local(slot),
        }
    }

    fn function(
        params: Vec<(String, Type)>,
        result: Type,
        body: Vec<Statement>,
        locals: u16,
    ) -> crate::check::Function {
        crate::check::Function {
            suspend_: false,
            inline: false,
            extension_receiver: false,
            class_type_params: Vec::new(),
            jvm_result: None,
            jvm_signature: None,
            jvm_name: None,
            annotations: Vec::new(),
            vararg: false,
            type_params: Vec::new(),
            defaults: Vec::new(),
            name: "invoke".into(),
            private: false,
            is_override: false,
            params,
            result,
            locals,
            body,
        }
    }

    #[test]
    fn compiled_inline_methods_verify_in_classes_objects_and_interfaces() {
        let project = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let compiler = project.join("references/kotlinc/bin/kotlinc");
        let stdlib = project.join("references/kotlinc/lib/kotlin-stdlib.jar");
        let root = std::env::temp_dir().join(format!(
            "korrust-inline-method-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let library = root.join("library");
        let official = root.join("official");
        let candidate = root.join("candidate");
        let driver = root.join("driver");
        fn success(command: &mut std::process::Command) -> Vec<u8> {
            let output = command.output().unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            output.stdout
        }
        let library_source = root.join("InlineLibrary.kt");
        std::fs::write(&library_source, "package inlinetest\ninline fun gate(block: () -> Int): Int = block() + 9\ninline fun twice(block: () -> Int): Int = block() + block()\ninline fun transform(value: Int, block: (Int) -> Int): Int = block(value) + 7\n").unwrap();
        success(
            std::process::Command::new(&compiler)
                .arg(&library_source)
                .arg("-d")
                .arg(&library),
        );
        let inputs = [
            (
                "InlineMethods.kt",
                "import inlinetest.*\nclass InlineMethods { fun capture(base: Int): Int { val offset = base + 2; return transform(3) { value -> value + offset } }; fun nonlocal(): Long { gate { return 1234567890123L }; return -1L }; fun mutable(): Int { var count = 0; val result = twice { count++; count }; return result * 10 + count } }",
            ),
            (
                "InlineObject.kt",
                "import inlinetest.*\nobject InlineObject { fun run(value: Int): Int = transform(value) { it + 1 } }",
            ),
            (
                "InlineInterface.kt",
                "import inlinetest.*\ninterface InlineInterface { fun run(value: Int): Int = transform(value) { it + 1 } }",
            ),
        ];
        let cp = std::env::join_paths([library.as_path(), stdlib.as_path()]).unwrap();
        let mut official_command = std::process::Command::new(&compiler);
        for (name, source) in inputs {
            let path = root.join(name);
            std::fs::write(&path, source).unwrap();
            official_command.arg(path);
            for file in crate::compile_outputs_with_classpath(
                source,
                name,
                &[library.clone(), stdlib.clone()],
            )
            .unwrap()
            {
                let path = candidate.join(file.relative_path);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, file.bytes).unwrap();
            }
        }
        success(
            official_command
                .arg("-cp")
                .arg(&cp)
                .arg("-d")
                .arg(&official),
        );
        let caller = root.join("InlineMethodCheck.java");
        std::fs::write(&caller, "class InlineMethodCheck { public static void main(String[] args) { InlineMethods value = new InlineMethods(); if (value.capture(5) != 17 || value.nonlocal() != 1234567890123L || value.mutable() != 32 || InlineObject.INSTANCE.run(4) != 12 || new InlineInterface() {}.run(4) != 12) throw new AssertionError(); System.out.println(\"OK\"); } }").unwrap();
        let cp = std::env::join_paths([official.as_path(), library.as_path(), stdlib.as_path()])
            .unwrap();
        success(
            std::process::Command::new("javac")
                .arg("-cp")
                .arg(cp)
                .arg("-d")
                .arg(&driver)
                .arg(&caller),
        );
        for provider in [&official, &candidate] {
            let cp = std::env::join_paths([
                provider.as_path(),
                driver.as_path(),
                library.as_path(),
                stdlib.as_path(),
            ])
            .unwrap();
            let stdout = success(
                std::process::Command::new("java")
                    .arg("-Xverify:all")
                    .arg("-cp")
                    .arg(cp)
                    .arg("InlineMethodCheck"),
            );
            assert_eq!(stdout, b"OK\n");
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn nullable_type_arguments_survive_official_kotlin_consumers() {
        let project = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let compiler = project.join("references/kotlinc/bin/kotlinc");
        let stdlib = project.join("references/kotlinc/lib/kotlin-stdlib.jar");
        let root = std::env::temp_dir().join(format!(
            "korrust-generic-null-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let candidate = root.join("candidate");
        let official = root.join("official");
        let consumer = root.join("consumer");
        std::fs::create_dir_all(&root).unwrap();
        let source = "fun <T> id(value: T): T = value\nfun <T: Any> strict(value: T): T = value\nfun probe(): String? = id<String?>(null)\n";
        let provider = root.join("GenericNull.kt");
        std::fs::write(&provider, source).unwrap();
        for file in crate::compile_outputs_with_classpath(source, "GenericNull.kt", &[]).unwrap() {
            let path = candidate.join(file.relative_path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, file.bytes).unwrap();
        }
        fn success(command: &mut std::process::Command) -> Vec<u8> {
            let output = command.output().unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            output.stdout
        }
        success(
            std::process::Command::new(&compiler)
                .arg(&provider)
                .arg("-d")
                .arg(&official),
        );
        let caller = root.join("GenericNullConsumer.kt");
        std::fs::write(&caller, "fun main() { check(probe() == null); check(id<String?>(null) == null); check(id(\"OK\") == \"OK\"); check(strict(\"OK\") == \"OK\"); println(\"OK\") }").unwrap();
        success(
            std::process::Command::new(&compiler)
                .arg(&caller)
                .arg("-cp")
                .arg(&candidate)
                .arg("-d")
                .arg(&consumer),
        );
        for provider in [&official, &candidate] {
            let cp =
                std::env::join_paths([provider.as_path(), consumer.as_path(), stdlib.as_path()])
                    .unwrap();
            let stdout = success(
                std::process::Command::new("java")
                    .arg("-Xverify:all")
                    .arg("-cp")
                    .arg(cp)
                    .arg("GenericNullConsumerKt"),
            );
            assert_eq!(stdout, b"OK\n");
        }
        let cp = std::env::join_paths([candidate.as_path(), stdlib.as_path()]).unwrap();
        let output = success(
            std::process::Command::new("javap")
                .arg("-v")
                .arg("-cp")
                .arg(cp)
                .arg("GenericNullKt"),
        );
        let output = String::from_utf8(output).unwrap();
        let identity = output
            .split(" T id(T);")
            .nth(1)
            .unwrap()
            .split("public static")
            .next()
            .unwrap();
        assert!(!identity.contains("RuntimeInvisibleAnnotations"));
        assert!(!identity.contains("RuntimeInvisibleParameterAnnotations"));
        let strict = output
            .split(" T strict(T);")
            .nth(1)
            .unwrap()
            .split("public static")
            .next()
            .unwrap();
        assert!(strict.contains("checkNotNullParameter"));
        assert!(strict.contains("org.jetbrains.annotations.NotNull"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn generated_bridges_execute_with_jvm_verification() {
        let long = crate::check::LambdaDecl {
            composable_key: None,
            anonymous_methods: None,
            anonymous_super: None,
            defaults: Vec::new(),
            owner: "CaptureLong".into(),
            captures: vec![("base".into(), Type::Long)],
            function: function(
                vec![("value".into(), Type::Long)],
                Type::Long,
                vec![Statement::Return(Value {
                    ty: Type::Long,
                    kind: ValueKind::Binary(
                        "+".into(),
                        Box::new(local(1, Type::Long)),
                        Box::new(Value {
                            ty: Type::Long,
                            kind: ValueKind::JavaField {
                                descriptor: None,
                                owner: "CaptureLong".into(),
                                name: "base".into(),
                                receiver: Some(Box::new(local(
                                    0,
                                    Type::Java("CaptureLong".into()),
                                ))),
                            },
                        }),
                    ),
                })],
                3,
            ),
            interface: None,
        };
        let unit = crate::check::LambdaDecl {
            composable_key: None,
            anonymous_methods: None,
            anonymous_super: None,
            defaults: Vec::new(),
            owner: "ReturnUnit".into(),
            captures: Vec::new(),
            function: function(
                Vec::new(),
                Type::Unit,
                vec![Statement::Return(Value {
                    ty: Type::Unit,
                    kind: ValueKind::Unit,
                })],
                1,
            ),
            interface: None,
        };
        let sam = crate::check::LambdaDecl {
            composable_key: None,
            anonymous_methods: None,
            anonymous_super: None,
            defaults: Vec::new(),
            owner: "StringSam".into(),
            captures: Vec::new(),
            function: function(
                vec![("value".into(), Type::String)],
                Type::String,
                vec![Statement::Return(local(1, Type::String))],
                2,
            ),
            interface: Some(crate::classpath::JavaMethod {
                library: None,
                owner: "java/util/function/UnaryOperator".into(),
                name: "apply".into(),
                descriptor: "(Ljava/lang/Object;)Ljava/lang/Object;".into(),
                access: 0x0401,
                unsupported: false,
                source_property: None,
                kotlin_params: None,
                kotlin_result: None,
                kotlin_internal: false,
            }),
        };
        let root = std::env::temp_dir().join(format!(
            "korrust-lambda-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        for lambda in [long, unit, sam] {
            let class = emit(
                &lambda,
                &[],
                "Unused",
                "Lambda.kt",
                &[],
                &Default::default(),
                &HashSet::new(),
            )
            .unwrap();
            std::fs::write(
                root.join(format!("{}.class", class.internal_name)),
                class.bytes,
            )
            .unwrap();
        }
        let source = root.join("Check.java");
        std::fs::write(&source, r#"class Check {
            public static void main(String[] args) {
                kotlin.jvm.functions.Function1<Long, Long> longFn = new CaptureLong(7L);
                if (longFn.invoke(3L) != 10L) throw new AssertionError("long capture or bridge");
                kotlin.jvm.functions.Function0<kotlin.Unit> unitFn = new ReturnUnit();
                if (unitFn.invoke() != kotlin.Unit.INSTANCE) throw new AssertionError("Unit bridge");
                java.util.function.UnaryOperator<String> sam = new StringSam();
                if (!sam.apply("OK").equals("OK")) throw new AssertionError("SAM bridge");
            }
        }"#).unwrap();
        let stdlib = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("references/kotlinc/lib/kotlin-stdlib.jar");
        let classpath = std::env::join_paths([root.as_path(), stdlib.as_path()]).unwrap();
        let output = std::process::Command::new("java")
            .arg("-Xverify:all")
            .arg("-cp")
            .arg(classpath)
            .arg(&source)
            .output()
            .expect("JDK must be installed");
        let _ = std::fs::remove_dir_all(&root);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
