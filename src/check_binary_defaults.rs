use super::*;

struct BinaryDefaultLayout {
    target: JavaMethod,
    storage: Vec<Type>,
    value_parameters: usize,
    reserved: usize,
    interface: bool,
}

fn unsupported(offset: usize, message: &str) -> Diagnostic {
    Diagnostic::new(offset, message).with_kind(
        crate::DiagnosticKind::UnsupportedLanguage,
        "KOTLIN_DEFAULT_ARGUMENT_ABI_UNSUPPORTED",
    )
}

impl Checker<'_> {
    fn binary_default_layout(
        &self,
        method: &JavaMethod,
        offset: usize,
    ) -> Result<Option<BinaryDefaultLayout>> {
        if !method
            .library
            .as_ref()
            .is_some_and(|library| library.kotlin_declared)
        {
            return Ok(None);
        }
        let mut declarations = self.classpath.methods(&method.owner)?;
        let authoritative = |candidate: &JavaMethod| {
            candidate.name == method.name
                && candidate.descriptor == method.descriptor
                && candidate.kotlin_params.is_some()
                && candidate
                    .library
                    .as_ref()
                    .is_some_and(|library| library.kotlin_declared)
        };
        if method.access & 8 != 0 && !declarations.iter().any(authoritative) {
            let package = method
                .owner
                .rsplit_once('/')
                .map_or("", |(package, _)| package);
            declarations.extend(
                self.classpath
                    .package_methods(package, method.source_name())?
                    .into_iter()
                    .filter(|candidate| candidate.owner == method.owner),
            );
        }
        let canonical = declarations
            .iter()
            .find(|candidate| authoritative(candidate))
            .unwrap_or(method);
        let original = if canonical.access & 8 != 0 {
            canonical.clone()
        } else {
            library::default_argument_method(self.classpath, canonical)?
        };
        if self.classpath.is_source(&original.owner) {
            return Ok(None);
        }
        let library = original.library.as_ref().ok_or_else(|| {
            unsupported(offset, "Kotlin default declaration metadata is unavailable")
        })?;
        let parameters = original.kotlin_params.as_ref().ok_or_else(|| {
            unsupported(
                offset,
                "Kotlin default declaration parameters are unavailable",
            )
        })?;
        if parameters.len() > 64 {
            return Err(unsupported(
                offset,
                "Kotlin default calls exceed the supported mask width",
            ));
        }
        let (storage, _) = crate::jvm_descriptor::method_types(&original.descriptor)?;
        let mut storage = crate::value_abi::default_storage(
            parameters,
            &storage,
            usize::from(library.suspend_),
            &self.classpath.value_classes(),
        )
        .ok_or_else(|| unsupported(offset, "Kotlin default argument storage is invalid"))?;
        if original.access & 8 == 0 {
            storage.insert(0, Type::Java(original.owner.clone()));
        }
        let result = &original.descriptor[original.descriptor.find(')').unwrap() + 1..];
        let descriptor = format!(
            "({}{}Ljava/lang/Object;){result}",
            storage.iter().map(Type::descriptor).collect::<String>(),
            "I".repeat(parameters.len().div_ceil(32)),
        );
        let name = format!("{}$default", original.name);
        let declaring = self.classpath.load(&original.owner)?;
        let mut owners = vec![original.owner.clone()];
        if declaring.kotlin_interface {
            owners.push(format!("{}$DefaultImpls", original.owner));
        }
        let mut target = None;
        for owner in owners {
            let owner = if owner == original.owner {
                declaring.clone()
            } else {
                match self.classpath.load(&owner) {
                    Ok(class) => class,
                    Err(_) => continue,
                }
            };
            let methods = if owner.access & 0x200 != 0 {
                owner.methods.clone()
            } else {
                self.classpath.methods(&owner.name)?
            };
            if let Some(candidate) = methods.iter().find(|candidate| {
                candidate.name == name
                    && candidate.descriptor == descriptor
                    && candidate.access & 0x1008 == 0x1008
            }) {
                target = Some((candidate.clone(), owner.access & 0x200 != 0));
                break;
            }
        }
        let (mut target, interface) = target.ok_or_else(|| {
            unsupported(
                offset,
                "Kotlin default bridge does not match the resolved binary",
            )
        })?;
        if !interface
            && original.access & 8 != 0
            && self.classpath.load(&target.owner)?.access & 1 == 0
            && relations::as_supertype(
                self.classpath,
                &Type::Java(method.owner.clone()),
                &target.owner,
            )
            .is_some()
        {
            target.owner = method.owner.clone();
        }
        if library.suspend_ {
            storage.pop();
        }
        let reserved = usize::from(original.access & 8 == 0)
            + usize::from(library.receiver.is_some())
            + usize::from(library.value_dispatch);
        if storage.len() != parameters.len() + reserved {
            return Err(unsupported(
                offset,
                "Kotlin default receiver layout is unsupported",
            ));
        }
        let mut logical_storage = storage.clone();
        logical_storage.extend((0..parameters.len().div_ceil(32)).map(|_| Type::Int));
        logical_storage.push(Type::Java("java/lang/Object".into()));
        target.kotlin_params = Some(
            logical_storage
                .into_iter()
                .enumerate()
                .map(|(index, ty)| (format!("p{index}"), ty, false))
                .collect(),
        );
        target.kotlin_result = method
            .kotlin_result
            .clone()
            .or_else(|| original.kotlin_result.clone());
        let mut metadata = method.library.clone().unwrap();
        metadata.receiver = None;
        metadata.value_dispatch = false;
        metadata.vararg_index = None;
        metadata.suspend_ = library.suspend_;
        metadata.inline = false;
        metadata.source_name = target.name.clone();
        metadata.code = None;
        metadata.default_code = None;
        target.library = Some(metadata);
        target.unsupported = false;
        Ok(Some(BinaryDefaultLayout {
            target,
            storage,
            value_parameters: parameters.len(),
            reserved,
            interface,
        }))
    }

    pub(super) fn binary_default_descriptor(
        &self,
        method: &JavaMethod,
        offset: usize,
    ) -> Result<Option<String>> {
        Ok(self
            .binary_default_layout(method, offset)?
            .map(|layout| layout.target.descriptor))
    }

    pub(super) fn binary_default_call(
        &self,
        method: &JavaMethod,
        values: &mut Vec<Value>,
        mask: u64,
        offset: usize,
    ) -> Result<Option<ValueKind>> {
        let Some(layout) = self.binary_default_layout(method, offset)? else {
            return Ok(None);
        };
        if values.len() != layout.storage.len() {
            return Err(unsupported(
                offset,
                "Kotlin default argument storage does not match its JVM declaration",
            ));
        }
        for index in 0..layout.value_parameters.div_ceil(32) {
            values.push(Value {
                ty: Type::Int,
                kind: ValueKind::Int((mask >> (index * 32)) as i32),
            });
        }
        values.push(Value {
            ty: Type::Java("java/lang/Object".into()),
            kind: ValueKind::Null,
        });
        let args = std::mem::take(values);
        Ok(Some(if layout.interface {
            ValueKind::MemberCall {
                method: layout.target,
                interface: true,
                args,
            }
        } else {
            ValueKind::JavaCall {
                method: layout.target,
                args,
            }
        }))
    }

    pub(super) fn physical_default_values(
        &self,
        method: &JavaMethod,
        values: &mut [Value],
        mask: u64,
        offset: usize,
    ) -> Result<()> {
        if mask == 0 {
            return Ok(());
        }
        let Some(layout) = self.binary_default_layout(method, offset)? else {
            return Ok(());
        };
        if values.len() != layout.storage.len() {
            return Err(unsupported(
                offset,
                "Kotlin default argument storage does not match its JVM declaration",
            ));
        }
        for (index, storage) in layout.storage.into_iter().enumerate().skip(layout.reserved) {
            let parameter = index - layout.reserved;
            if parameter < 64 && mask & (1u64 << parameter) != 0 {
                values[index] = zero_value(&storage);
            }
        }
        Ok(())
    }
}
