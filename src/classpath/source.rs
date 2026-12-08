#[path = "source_enums.rs"]
mod enums;
use super::*;
use crate::syntax::{ConstValue, Function, Module, TypeArgument};

pub(super) fn resolve(ty: &Type, module: &Module, cp: &Classpath) -> Type {
    fn name(name: &str, module: &Module, cp: &Classpath) -> String {
        if let Some((_, path, _)) = module.imports.iter().find(|(alias, _, _)| alias == name) {
            return path.clone();
        }
        if let Some((root, nested)) = name.split_once('/') {
            if let Some(owner) = module
                .imports
                .iter()
                .find(|(alias, _, _)| alias == root)
                .map(|(_, owner, _)| owner)
                .filter(|owner| !owner.contains("::"))
            {
                return format!("{owner}${}", nested.replace('/', "$"));
            }
            let parts = name.split('/').collect::<Vec<_>>();
            let package = module.package.replace('.', "/");
            let relative = (!package.is_empty()).then(|| (format!("{package}/{root}"), 1));
            for (owner, split) in relative.into_iter().chain(
                (1..parts.len())
                    .rev()
                    .map(|split| (parts[..split].join("/"), split)),
            ) {
                let Ok(mut class) = cp.load(&owner) else {
                    continue;
                };
                for member in &parts[split..] {
                    let Ok(Some((nested, _))) = cp.java_member_class(&class.name, member) else {
                        return name.into();
                    };
                    class = nested;
                }
                return class.name;
            }
            return name.into();
        }
        match name {
            "List" | "MutableList" => "java/util/List".into(),
            "Set" | "MutableSet" => "java/util/Set".into(),
            "Map" | "MutableMap" => "java/util/Map".into(),
            "Collection" | "MutableCollection" => "java/util/Collection".into(),
            "Iterable" | "MutableIterable" => "java/lang/Iterable".into(),
            "ThreadLocal" => "java/lang/ThreadLocal".into(),
            "Any" => "java/lang/Object".into(),
            "Throwable" => "java/lang/Throwable".into(),
            _ if cp
                .load(&format!("java/lang/{name}"))
                .is_ok_and(|class| class.access & 1 != 0) =>
            {
                format!("java/lang/{name}")
            }
            _ if module.package.is_empty() => name.into(),
            _ => format!("{}/{}", module.package.replace('.', "/"), name),
        }
    }
    match ty {
        Type::Java(n) => Type::Java(name(n, module, cp)),
        Type::Parameterized { name: n, arguments }
            if matches!(n.as_str(), "List" | "kotlin/collections/List")
                && matches!(
                    arguments.as_slice(),
                    [TypeArgument {
                        variance: crate::syntax::Variance::Out,
                        ty: Some(_)
                    }]
                ) =>
        {
            Type::List(Box::new(resolve(
                arguments[0].ty.as_ref().unwrap(),
                module,
                cp,
            )))
        }
        Type::Parameterized { name: n, arguments } => Type::Parameterized {
            name: name(n, module, cp),
            arguments: arguments
                .iter()
                .map(|a| TypeArgument {
                    variance: a.variance,
                    ty: a.ty.as_ref().map(|t| resolve(t, module, cp)),
                })
                .collect(),
        },
        Type::Nullable(t) => Type::Nullable(Box::new(resolve(t, module, cp))),
        Type::Platform(t) => Type::Platform(Box::new(resolve(t, module, cp))),
        Type::List(t) => Type::List(Box::new(resolve(t, module, cp))),
        Type::MutableList(t) => Type::MutableList(Box::new(resolve(t, module, cp))),
        Type::FlexibleList(t) => Type::FlexibleList(Box::new(resolve(t, module, cp))),
        Type::Array(t) => Type::Array(Box::new(resolve(t, module, cp))),
        Type::OutArray(t) => Type::OutArray(Box::new(resolve(t, module, cp))),
        Type::ThreadLocal(t) => Type::Parameterized {
            name: "java/lang/ThreadLocal".into(),
            arguments: vec![TypeArgument {
                variance: crate::syntax::Variance::Invariant,
                ty: Some(resolve(t, module, cp)),
            }],
        },
        Type::Parameter { name, upper_bound } => Type::Parameter {
            name: name.clone(),
            upper_bound: Box::new(resolve(upper_bound, module, cp)),
        },
        Type::SuspendFunction { params, result } => Type::SuspendFunction {
            params: params.iter().map(|t| resolve(t, module, cp)).collect(),
            result: Box::new(resolve(result, module, cp)),
        },
        Type::Function { params, result } => Type::Function {
            params: params.iter().map(|t| resolve(t, module, cp)).collect(),
            result: Box::new(resolve(result, module, cp)),
        },
        Type::SuspendReceiverFunction {
            receiver,
            params,
            result,
        } => Type::SuspendReceiverFunction {
            receiver: Box::new(resolve(receiver, module, cp)),
            params: params.iter().map(|t| resolve(t, module, cp)).collect(),
            result: Box::new(resolve(result, module, cp)),
        },
        Type::ReceiverFunction {
            receiver,
            params,
            result,
        } => Type::ReceiverFunction {
            receiver: Box::new(resolve(receiver, module, cp)),
            params: params.iter().map(|t| resolve(t, module, cp)).collect(),
            result: Box::new(resolve(result, module, cp)),
        },
        _ => ty.clone(),
    }
}

fn method(
    function: &Function,
    module: &Module,
    owner: &str,
    access: u16,
    cp: &Classpath,
) -> JavaMethod {
    let params = function
        .params
        .iter()
        .enumerate()
        .map(|(i, (name, ty))| {
            (
                name.clone(),
                resolve(ty, module, cp),
                function.defaults.get(i).is_some_and(Option::is_some),
            )
        })
        .collect::<Vec<_>>();
    let result = resolve(&function.result, module, cp);
    let receiver = function.receiver.as_ref().map(|t| resolve(t, module, cp));
    let descriptor = format!(
        "({}{}{}){}",
        receiver.as_ref().map(Type::descriptor).unwrap_or_default(),
        params
            .iter()
            .map(|(_, t, _)| t.descriptor())
            .collect::<String>(),
        if function.suspend_ {
            "Lkotlin/coroutines/Continuation;"
        } else {
            ""
        },
        if function.suspend_ {
            "Ljava/lang/Object;".into()
        } else {
            result.descriptor()
        }
    );
    JavaMethod {
        library: Some(LibraryMethod {
            java_array_paths: None,
            compose: None,
            stable_result: false,
            default_code: None,
            vararg_index: None,
            contracts: Vec::new(),
            value_dispatch: false,
            suspend_: function.suspend_,
            kotlin_declared: true,
            has_annotations: !function.annotations.is_empty()
                || function.param_annotations.iter().any(|a| !a.is_empty()),
            parameter_modes: function.parameter_modes.clone(),
            reified_arguments: Vec::new(),
            abstract_: access & 0x400 != 0,
            builtin_array: false,
            kotlin_public: !function.private && !function.protected && !function.internal,
            source_name: function.name.clone(),
            type_parameters: function
                .type_params
                .iter()
                .map(|parameter| crate::syntax::TypeParameter {
                    only_input_types: parameter.only_input_types,
                    reified: parameter.reified,
                    name: parameter.name.clone(),
                    variance: parameter.variance,
                    bounds: parameter
                        .bounds
                        .iter()
                        .map(|bound| resolve(bound, module, cp))
                        .collect(),
                })
                .collect(),
            receiver,
            infix: function.infix,
            operator: function.operator,
            inline: function.inline,
            code: None,
        }),
        owner: owner.into(),
        name: function.name.clone(),
        descriptor,
        access: (if function.private {
            (access & !1) | 2
        } else if function.protected {
            (access & !1) | 4
        } else {
            access
        }) | if function.vararg { 0x80 } else { 0 },
        unsupported: false,
        source_property: function
            .extension_property
            .as_ref()
            .map(|property| property.name.clone()),
        kotlin_params: Some(params),
        kotlin_result: Some(result),
        kotlin_internal: function.internal,
    }
}

fn accessor(owner: &str, name: &str, ty: Type, mutable: bool, private: bool) -> Vec<JavaMethod> {
    let make = |setter: bool| JavaMethod {
        library: None,
        owner: owner.into(),
        name: if setter {
            crate::check::setter_name(name)
        } else {
            crate::check::getter_name(name)
        },
        descriptor: if setter {
            format!("({})V", ty.descriptor())
        } else {
            format!("(){}", ty.descriptor())
        },
        access: if private { 2 } else { 1 },
        unsupported: false,
        source_property: Some(name.into()),
        kotlin_params: Some(if setter {
            vec![("value".into(), ty.clone(), false)]
        } else {
            Vec::new()
        }),
        kotlin_result: Some(if setter { Type::Unit } else { ty.clone() }),
        kotlin_internal: false,
    };
    let mut result = vec![make(false)];
    if mutable {
        result.push(make(true));
    }
    result
}

#[allow(clippy::too_many_arguments)]
fn property_accessors(
    cp: &Classpath,
    owner: &str,
    storage_owner: &str,
    name: &str,
    ty: Type,
    mutable: bool,
    getter: crate::syntax::PropertyVisibility,
    setter: crate::syntax::PropertyVisibility,
    default_getter: bool,
    default_setter: bool,
    static_field: bool,
) -> Vec<JavaMethod> {
    use crate::syntax::PropertyVisibility;
    let mut methods = accessor(
        owner,
        name,
        ty.clone(),
        mutable,
        getter == PropertyVisibility::Private,
    );
    for (index, method) in methods.iter_mut().enumerate() {
        let visibility = if index == 0 { getter } else { setter };
        method.access = visibility.access();
        method.kotlin_internal = visibility == PropertyVisibility::Internal;
        if visibility == PropertyVisibility::Private
            && if index == 0 {
                default_getter
            } else {
                default_setter
            }
        {
            cp.source_default_accessors.borrow_mut().insert(
                (owner.into(), method.name.clone()),
                SourceBackingField {
                    owner: storage_owner.into(),
                    name: name.into(),
                    ty: ty.clone(),
                    is_static: static_field,
                    companion_bridge: owner != storage_owner,
                },
            );
        }
    }
    methods
}

fn empty(owner: &str) -> JavaClass {
    JavaClass {
        sealed_: false,
        sealed_subclasses: Vec::new(),
        annotation_definition: None,
        kotlin_fun_interface: false,
        library: None,
        name: owner.into(),
        access: 0x11,
        super_name: Some("java/lang/Object".into()),
        interfaces: Vec::new(),
        methods: Vec::new(),
        fields: Vec::new(),
        kotlin_class: true,
        unsupported: false,
        kotlin_interface: false,
    }
}

fn exposed_property_field(
    owner: &str,
    name: &str,
    ty: Type,
    mutable: bool,
    visibility: crate::syntax::PropertyVisibility,
) -> JavaField {
    JavaField {
        java_type: None,
        kotlin: Some(KotlinField {
            stable: false,
            name: name.into(),
            ty: ty.clone(),
            visibility: (visibility.metadata() >> 1) as u8,
            constant: false,
        }),
        constant: None,
        owner: owner.into(),
        name: name.into(),
        descriptor: ty.descriptor(),
        access: visibility.access() | if mutable { 0 } else { 0x10 },
        unsupported: false,
    }
}

pub(super) fn header(module: &Module, owner: &str, cp: &Classpath) -> Result<JavaClass> {
    if module.annotation_decl.is_some() {
        return crate::annotation_declarations::header(module, owner, cp);
    }
    if module.enum_decl.is_some() {
        return enums::header(module, owner, cp);
    }
    let mut context = module.clone();
    let name = context
        .class_decl
        .as_ref()
        .map(|d| d.name.clone())
        .or_else(|| context.object_decl.as_ref().map(|d| d.name.clone()))
        .or_else(|| context.interface_decl.as_ref().map(|d| d.name.clone()))
        .or_else(|| context.enum_decl.as_ref().map(|d| d.name.clone()));
    if let Some(name) = name {
        context.imports.insert(0, (name, owner.into(), 0));
    }
    let module = &context;
    let mut class = empty(owner);
    class.sealed_ = module.class_decl.as_ref().is_some_and(|d| d.sealed_)
        || module.interface_decl.as_ref().is_some_and(|d| d.sealed_);
    let imports = module
        .imports
        .iter()
        .map(|(a, b, _)| (a.clone(), b.clone()))
        .collect::<std::collections::HashMap<_, _>>();
    let source_supertypes = module
        .class_decl
        .as_ref()
        .map(|d| d.super_types.as_slice())
        .or_else(|| {
            module
                .interface_decl
                .as_ref()
                .map(|d| d.super_types.as_slice())
        })
        .unwrap_or(&[]);
    let resolved_supertypes = source_supertypes
        .iter()
        .map(|ty| {
            let expanded = cp.expand_type_alias(ty, &imports, DEFAULT_KOTLIN_PACKAGES)?;
            let name = match ty {
                Type::Java(n) | Type::Parameterized { name: n, .. } => n.clone(),
                _ => return Err(invalid()),
            };
            Ok((name, resolve(&expanded, module, cp)))
        })
        .collect::<Result<Vec<_>>>()?;
    let super_owner = |name: &str| -> String {
        resolved_supertypes
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, t)| {
                t.descriptor()
                    .strip_prefix('L')
                    .unwrap()
                    .strip_suffix(';')
                    .unwrap()
                    .into()
            })
            .unwrap_or_else(|| {
                resolve(&Type::Java(name.into()), module, cp)
                    .descriptor()
                    .strip_prefix('L')
                    .unwrap()
                    .strip_suffix(';')
                    .unwrap()
                    .into()
            })
    };

    let generic = module
        .class_decl
        .as_ref()
        .map(|d| (&d.type_params, &d.super_types))
        .or_else(|| {
            module
                .interface_decl
                .as_ref()
                .map(|d| (&d.type_params, &d.super_types))
        });
    if let Some((parameters, _)) = generic {
        class.library = Some(LibraryClass {
            compose_stability: if module
                .interface_decl
                .as_ref()
                .is_some_and(|declaration| declaration.annotations.is_empty())
            {
                crate::classpath::compose_abi::Stability::UnmarkedInterface
            } else {
                crate::classpath::compose_abi::Stability::Unknown
            },
            value_class: None,
            companion_name: None,
            kotlin_visibility: None,
            type_aliases: Vec::new(),
            type_parameters: parameters
                .iter()
                .map(|p| crate::syntax::TypeParameter {
                    only_input_types: p.only_input_types,
                    reified: p.reified,
                    name: p.name.clone(),
                    variance: p.variance,
                    bounds: p.bounds.iter().map(|t| resolve(t, module, cp)).collect(),
                })
                .collect(),
            supertypes: resolved_supertypes.iter().map(|(_, t)| t.clone()).collect(),
            package: None,
            multifile_facade: None,
        });
    }

    if let Some(source) = &module.class_decl {
        if source.value_ {
            class.library.as_mut().unwrap().value_class = Some(crate::value_abi::ValueClassInfo {
                property: source.params[0].0.clone(),
                carrier: resolve(&source.params[0].1, module, cp),
            });
        }
        if source.sealed_
            && (!source.secondary_constructors.is_empty()
                || source.defaults.iter().any(Option::is_some))
        {
            return Err(Diagnostic::new(
                source.offset,
                "Sealed secondary constructors and default constructor parameters are unsupported",
            )
            .with_kind(
                crate::DiagnosticKind::UnsupportedLanguage,
                "SEALED_CONSTRUCTOR_DEFAULTS_UNSUPPORTED",
            ));
        }
        class.access = if source.abstract_ {
            0x401
        } else if source.open {
            1
        } else {
            0x11
        };
        class.super_name = Some(
            source
                .super_class
                .as_ref()
                .map(|(n, _)| super_owner(n))
                .unwrap_or("java/lang/Object".into()),
        );
        class.interfaces = source.interfaces.iter().map(|n| super_owner(n)).collect();
        let params = source
            .params
            .iter()
            .enumerate()
            .map(|(i, (n, t))| {
                (
                    n.clone(),
                    resolve(t, module, cp),
                    source.defaults.get(i).is_some_and(Option::is_some),
                )
            })
            .collect::<Vec<_>>();
        if source.inner {
            let outer = owner
                .rsplit_once('$')
                .map(|(outer, _)| outer)
                .ok_or_else(invalid)?;
            class.fields.push(JavaField {
                java_type: None,
                kotlin: None,
                constant: None,
                owner: owner.into(),
                name: "this$0".into(),
                descriptor: format!("L{outer};"),
                access: 0x1010,
                unsupported: false,
            });
        }
        if source.primary_constructor {
            class.methods.push(JavaMethod {
                library: None,
                owner: owner.into(),
                name: "<init>".into(),
                descriptor: format!(
                    "({}{})V",
                    if source.inner {
                        format!("L{};", owner.rsplit_once('$').unwrap().0)
                    } else {
                        String::new()
                    },
                    params
                        .iter()
                        .map(|(_, t, _)| t.descriptor())
                        .collect::<String>()
                ),
                access: if source.sealed_ {
                    4
                } else {
                    source.constructor_visibility.max(1)
                } | if source.constructor_vararg { 0x80 } else { 0 },
                unsupported: false,
                source_property: None,
                kotlin_params: Some(params),
                kotlin_result: Some(Type::Unit),
                kotlin_internal: source.internal || source.constructor_visibility == 0,
            });
        }
        for ctor in &source.secondary_constructors {
            let params = ctor
                .params
                .iter()
                .enumerate()
                .map(|(i, (n, t))| {
                    (
                        n.clone(),
                        resolve(t, module, cp),
                        ctor.defaults.get(i).is_some_and(Option::is_some),
                    )
                })
                .collect::<Vec<_>>();
            class.methods.push(JavaMethod {
                library: None,
                owner: owner.into(),
                name: "<init>".into(),
                descriptor: format!(
                    "({})V",
                    params
                        .iter()
                        .map(|(_, t, _)| t.descriptor())
                        .collect::<String>()
                ),
                access: 1,
                unsupported: false,
                source_property: None,
                kotlin_params: Some(params),
                kotlin_result: Some(Type::Unit),
                kotlin_internal: false,
            });
        }
        let mut annotation_imports = imports.clone();
        for annotation in source.param_annotations.iter().flatten().chain(
            source
                .properties
                .iter()
                .flat_map(|property| &property.annotations),
        ) {
            if !annotation_imports.contains_key(&annotation.name) && !module.package.is_empty() {
                let local = format!("{}/{}", module.package.replace('.', "/"), annotation.name);
                if cp.load(&local).is_ok() {
                    annotation_imports.insert(annotation.name.clone(), local);
                }
            }
        }
        for (index, (name, ty)) in source.params.iter().enumerate() {
            if source.param_properties.contains(name) {
                if crate::check::has_jvm_field(
                    source
                        .param_annotations
                        .get(index)
                        .map_or(&[], Vec::as_slice),
                    cp,
                    &annotation_imports,
                ) {
                    class.fields.push(exposed_property_field(
                        owner,
                        name,
                        resolve(ty, module, cp),
                        source.mutable_params.contains(name),
                        crate::syntax::PropertyVisibility::Public,
                    ));
                    continue;
                }
                let mut methods = accessor(
                    owner,
                    name,
                    resolve(ty, module, cp),
                    source.mutable_params.contains(name),
                    !source.public_params.contains(name),
                );
                if !source.mutable_params.contains(name) {
                    cp.source_stable_getters
                        .borrow_mut()
                        .insert((owner.to_owned(), methods[0].name.clone()));
                }
                if !source.override_params.contains(name) {
                    for method in &mut methods {
                        method.access |= 0x10;
                    }
                }
                class.methods.extend(methods);
            }
        }
        for property in &source.properties {
            let ty = (!property.inferred).then(|| resolve(&property.ty, module, cp));
            if let Some(ty) = ty {
                if crate::check::has_jvm_field(&property.annotations, cp, &annotation_imports) {
                    class.fields.push(exposed_property_field(
                        owner,
                        &property.name,
                        ty,
                        property.mutable,
                        property.visibility(),
                    ));
                    continue;
                }
                let mut methods = property_accessors(
                    cp,
                    owner,
                    owner,
                    &property.name,
                    ty,
                    property.mutable,
                    property.getter_visibility(),
                    property.setter_visibility(),
                    property.body.is_empty() && property.delegate.is_none() && !property.lateinit,
                    property.setter.is_none() && property.delegate.is_none() && !property.lateinit,
                    false,
                );
                if !property.mutable
                    && property.body.is_empty()
                    && property.delegate.is_none()
                    && !property.lateinit
                {
                    cp.source_stable_getters
                        .borrow_mut()
                        .insert((owner.to_owned(), methods[0].name.clone()));
                }
                if !property.open {
                    for method in &mut methods {
                        method.access |= 0x10;
                    }
                }
                class.methods.extend(methods);
            }
        }
        class.methods.extend(
            source
                .methods
                .iter()
                .filter(|m| !m.function.result_inferred)
                .map(|m| {
                    method(
                        &m.function,
                        module,
                        owner,
                        if !m.has_body {
                            0x401
                        } else if m.open {
                            1
                        } else {
                            0x11
                        },
                        cp,
                    )
                }),
        );
        if source.data {
            for (index, (_, ty)) in source.params.iter().enumerate() {
                let ty = resolve(ty, module, cp);
                let name = format!("component{}", index + 1);
                class.methods.push(JavaMethod {
                    library: Some(LibraryMethod {
                        java_array_paths: None,
                        compose: None,
                        stable_result: false,
                        default_code: None,
                        vararg_index: None,
                        contracts: Vec::new(),
                        value_dispatch: false,
                        suspend_: false,
                        kotlin_declared: true,
                        has_annotations: false,
                        parameter_modes: Vec::new(),
                        reified_arguments: Vec::new(),
                        abstract_: false,
                        builtin_array: false,
                        kotlin_public: true,
                        source_name: name.clone(),
                        type_parameters: Vec::new(),
                        receiver: None,
                        infix: false,
                        operator: true,
                        inline: false,
                        code: None,
                    }),
                    owner: owner.into(),
                    name,
                    descriptor: format!("(){}", ty.descriptor()),
                    access: 0x11,
                    unsupported: false,
                    source_property: None,
                    kotlin_params: Some(Vec::new()),
                    kotlin_result: Some(ty),
                    kotlin_internal: false,
                });
            }
            let params = source
                .params
                .iter()
                .map(|(n, t)| (n.clone(), resolve(t, module, cp), true))
                .collect::<Vec<_>>();
            class.methods.push(JavaMethod {
                library: None,
                owner: owner.into(),
                name: "copy".into(),
                descriptor: format!(
                    "({})L{owner};",
                    params
                        .iter()
                        .map(|(_, t, _)| t.descriptor())
                        .collect::<String>()
                ),
                access: 0x11,
                unsupported: false,
                source_property: None,
                kotlin_params: Some(params),
                kotlin_result: Some(Type::Java(owner.into())),
                kotlin_internal: false,
            });
        }
        if let Some(companion) = &source.companion {
            let companion_owner = format!("{owner}$Companion");
            let mut nested = empty(&companion_owner);
            if companion.private {
                nested.access &= !1;
            }
            nested.library = Some(LibraryClass {
                compose_stability: crate::classpath::compose_abi::Stability::Unknown,
                value_class: None,
                companion_name: None,
                kotlin_visibility: Some(if companion.private { 1 } else { 3 }),
                type_aliases: Vec::new(),
                type_parameters: Vec::new(),
                supertypes: Vec::new(),
                package: None,
                multifile_facade: None,
            });
            cp.register_lexical_parent(&companion_owner, owner);
            constants(&mut class, &companion.constants)?;
            let mut companion_constants = empty(owner);
            constants(&mut companion_constants, &companion.constants)?;
            nested.fields.extend(companion_constants.fields);
            nested.methods.extend(
                companion
                    .methods
                    .iter()
                    .filter(|m| !m.function.result_inferred)
                    .map(|m| method(&m.function, module, &companion_owner, 0x11, cp)),
            );
            for p in &companion.properties {
                if let Some(ty) = p.ty.as_ref().map(|t| resolve(t, module, cp)) {
                    if crate::check::has_jvm_field(&p.annotations, cp, &imports) {
                        let mut field =
                            exposed_property_field(owner, &p.name, ty, p.mutable, p.visibility());
                        field.access |= 8;
                        nested.fields.push(field.clone());
                        class.fields.push(field);
                        continue;
                    }
                    nested.methods.extend(property_accessors(
                        cp,
                        &companion_owner,
                        owner,
                        &p.name,
                        ty,
                        p.mutable,
                        p.getter_visibility(),
                        p.setter_visibility(),
                        p.body.is_empty() && p.delegate.is_none() && !p.lateinit,
                        p.setter.is_none() && p.delegate.is_none() && !p.lateinit,
                        true,
                    ));
                }
            }
            cp.register_source(nested);
        }
        if source.companion.is_some() {
            class.fields.push(JavaField {
                java_type: None,
                kotlin: None,
                constant: None,
                owner: owner.into(),
                name: "Companion".into(),
                descriptor: format!("L{owner}$Companion;"),
                access: if source.companion.as_ref().is_some_and(|c| c.private) {
                    0x1a
                } else {
                    0x19
                },
                unsupported: false,
            });
        }
    } else if let Some(source) = &module.interface_decl {
        class.kotlin_fun_interface = source.fun_interface;
        class.access = 0x601;
        class.kotlin_interface = true;
        class.interfaces = source.interfaces.iter().map(|n| super_owner(n)).collect();
        for p in &source.properties {
            let mut methods =
                accessor(owner, &p.name, resolve(&p.ty, module, cp), p.mutable, false);
            if p.body.is_none() {
                for method in &mut methods {
                    method.access |= 0x400;
                }
            }
            if !p.annotations.is_empty() {
                for method in &mut methods {
                    method.library = Some(LibraryMethod {
                        java_array_paths: None,
                        compose: None,
                        stable_result: false,
                        default_code: None,
                        vararg_index: None,
                        contracts: Vec::new(),
                        value_dispatch: false,
                        suspend_: false,
                        parameter_modes: Vec::new(),
                        reified_arguments: Vec::new(),
                        kotlin_declared: true,
                        has_annotations: true,
                        abstract_: method.access & 0x400 != 0,
                        builtin_array: false,
                        kotlin_public: true,
                        source_name: method.name.clone(),
                        type_parameters: Vec::new(),
                        receiver: None,
                        infix: false,
                        operator: false,
                        inline: false,
                        code: None,
                    });
                }
            }
            class.methods.extend(methods);
        }
        class.methods.extend(
            source
                .methods
                .iter()
                .filter(|m| !m.function.result_inferred)
                .map(|m| {
                    method(
                        &m.function,
                        module,
                        owner,
                        if m.has_body { 1 } else { 0x401 },
                        cp,
                    )
                }),
        );
        if let Some(companion) = &source.companion {
            let companion_owner = format!("{owner}$Companion");
            let mut nested = empty(&companion_owner);
            constants(
                &mut class,
                &companion
                    .constants
                    .iter()
                    .filter(|constant| !constant.private)
                    .cloned()
                    .collect::<Vec<_>>(),
            )?;
            let mut companion_constants = empty(&companion_owner);
            constants(&mut companion_constants, &companion.constants)?;
            nested.fields.extend(companion_constants.fields);
            nested.methods.extend(
                companion
                    .methods
                    .iter()
                    .filter(|m| !m.function.result_inferred)
                    .map(|m| method(&m.function, module, &companion_owner, 0x11, cp)),
            );
            for property in &companion.fields {
                if let Some(ty) = &property.ty {
                    nested.methods.extend(property_accessors(
                        cp,
                        &companion_owner,
                        &companion_owner,
                        &property.name,
                        resolve(ty, module, cp),
                        property.mutable,
                        property.getter_visibility(),
                        property.setter_visibility(),
                        property.body.is_empty()
                            && property.delegate.is_none()
                            && !property.lateinit,
                        property.setter.is_none()
                            && property.delegate.is_none()
                            && !property.lateinit,
                        true,
                    ));
                }
            }
            for property in &companion.properties {
                let ty = match &property.value {
                    crate::syntax::CompanionValue::StringArray(_) => Type::StringArray,
                    crate::syntax::CompanionValue::Object(class) => {
                        resolve(&Type::Java(class.interfaces[0].clone()), module, cp)
                    }
                };
                nested.methods.extend(accessor(
                    &companion_owner,
                    &property.name,
                    ty,
                    false,
                    property.private,
                ));
            }
            cp.register_source(nested);
            class.fields.push(JavaField {
                java_type: None,
                kotlin: None,
                constant: None,
                owner: owner.into(),
                name: "Companion".into(),
                descriptor: format!("L{companion_owner};"),
                access: 0x19,
                unsupported: false,
            });
        }
    } else if let Some(source) = &module.object_decl {
        class.interfaces = source
            .interfaces
            .iter()
            .map(
                |name| match resolve(&Type::Java(name.clone()), module, cp) {
                    Type::Java(name) => name,
                    _ => unreachable!(),
                },
            )
            .collect();
        class.fields.push(JavaField {
            java_type: None,
            kotlin: None,
            constant: None,
            owner: owner.into(),
            name: "INSTANCE".into(),
            descriptor: format!("L{owner};"),
            access: 0x19,
            unsupported: false,
        });
        class.methods.extend(
            source
                .methods
                .iter()
                .filter(|m| !m.function.result_inferred)
                .map(|m| {
                    method(
                        &m.function,
                        module,
                        owner,
                        if m.jvm_static { 0x19 } else { 0x11 },
                        cp,
                    )
                }),
        );
        for p in &source.fields {
            if let Some(ty) = p.ty.as_ref().map(|t| resolve(t, module, cp)) {
                if crate::check::has_jvm_field(&p.annotations, cp, &imports) {
                    let mut field =
                        exposed_property_field(owner, &p.name, ty, p.mutable, p.visibility());
                    field.access |= 8;
                    class.fields.push(field);
                    continue;
                }
                class.methods.extend(property_accessors(
                    cp,
                    owner,
                    owner,
                    &p.name,
                    ty,
                    p.mutable,
                    p.getter_visibility(),
                    p.setter_visibility(),
                    p.body.is_empty() && p.delegate.is_none() && !p.lateinit,
                    p.setter.is_none() && p.delegate.is_none() && !p.lateinit,
                    true,
                ));
            }
        }
        constants(&mut class, &source.constants)?;
    } else {
        class.library = Some(LibraryClass {
            compose_stability: crate::classpath::compose_abi::Stability::Unknown,
            value_class: None,
            companion_name: None,
            kotlin_visibility: None,
            type_aliases: module
                .type_aliases
                .iter()
                .map(|alias| LibraryTypeAlias {
                    name: if alias.private {
                        format!("{}#{}", owner.rsplit('/').next().unwrap(), alias.name)
                    } else {
                        alias.name.clone()
                    },
                    type_parameters: alias
                        .type_params
                        .iter()
                        .map(|parameter| crate::syntax::TypeParameter {
                            only_input_types: parameter.only_input_types,
                            reified: parameter.reified,
                            name: parameter.name.clone(),
                            variance: parameter.variance,
                            bounds: parameter
                                .bounds
                                .iter()
                                .map(|bound| resolve(bound, module, cp))
                                .collect(),
                        })
                        .collect(),
                    expanded: resolve(&alias.expanded, module, cp),
                })
                .collect(),
            type_parameters: Vec::new(),
            supertypes: Vec::new(),
            package: Some(module.package.clone()),
            multifile_facade: None,
        });
        class.methods.extend(
            module
                .functions
                .iter()
                .filter(|f| !f.result_inferred)
                .map(|f| method(f, module, owner, 9, cp)),
        );
        for property in &module.properties {
            if !property.inferred {
                let mut methods = property_accessors(
                    cp,
                    owner,
                    owner,
                    &property.name,
                    resolve(&property.ty, module, cp),
                    property.mutable,
                    property.getter_visibility(),
                    property.setter_visibility(),
                    property.body.is_empty() && property.delegate.is_none() && !property.lateinit,
                    property.setter.is_none() && property.delegate.is_none() && !property.lateinit,
                    true,
                );
                for method in &mut methods {
                    method.access |= 8;
                }
                class.methods.extend(methods);
            }
        }
        constants(&mut class, &module.constants)?;
    }
    let visibility = module
        .class_decl
        .as_ref()
        .map(|d| d.internal)
        .or_else(|| module.interface_decl.as_ref().map(|d| d.internal))
        .or_else(|| module.object_decl.as_ref().map(|d| d.internal));
    if let (Some(internal), Some(library)) = (visibility, &mut class.library) {
        library.kotlin_visibility = Some(if internal { 0 } else { 3 });
    }
    if let Some(library) = &mut class.library {
        let companion = module
            .class_decl
            .as_ref()
            .is_some_and(|source| source.companion.is_some())
            || module
                .interface_decl
                .as_ref()
                .is_some_and(|source| source.companion.is_some())
            || module
                .enum_decl
                .as_ref()
                .is_some_and(|source| source.body.companion.is_some());
        library.companion_name = companion.then(|| "Companion".into());
    }
    if let Some(source) = &module.class_decl {
        for delegate in &source.interface_delegates {
            let ty = resolve(&delegate.ty, module, cp);
            for mut method in crate::check::source_delegated_members(cp, &ty)? {
                let (params, result) = crate::check::class_method_types(&method)?;
                if class.methods.iter().any(|own| {
                    own.name == method.name
                        && crate::check::class_method_types(own).is_ok_and(|(a, _)| {
                            a.iter()
                                .map(Type::descriptor)
                                .eq(params.iter().map(Type::descriptor))
                        })
                }) {
                    continue;
                }
                method.owner = owner.into();
                method.access = 1;
                method.descriptor = format!(
                    "({}){}",
                    params.iter().map(Type::descriptor).collect::<String>(),
                    result.descriptor()
                );
                if let Some(library) = &mut method.library {
                    library.abstract_ = false;
                    library.inline = false;
                    library.code = None;
                } else {
                    method.library = Some(LibraryMethod {
                        java_array_paths: None,
                        compose: None,
                        stable_result: false,
                        default_code: None,
                        vararg_index: None,
                        contracts: Vec::new(),
                        value_dispatch: false,
                        suspend_: false,
                        parameter_modes: Vec::new(),
                        reified_arguments: Vec::new(),
                        kotlin_declared: true,
                        has_annotations: false,
                        abstract_: false,
                        builtin_array: false,
                        kotlin_public: true,
                        source_name: method.name.clone(),
                        type_parameters: Vec::new(),
                        receiver: None,
                        infix: false,
                        operator: false,
                        inline: false,
                        code: None,
                    });
                }
                class.methods.push(method);
            }
        }
    }
    if module.class_decl.is_some() {
        let supertypes = class
            .library
            .as_ref()
            .map(|l| l.supertypes.clone())
            .unwrap_or_default();
        for method in &mut class.methods {
            if !method.name.starts_with('<') && method.access & 8 == 0 {
                if let Some(result) = crate::check::source_jvm_result(cp, &supertypes, method)? {
                    let prefix = method.descriptor.split(')').next().unwrap();
                    method.descriptor = format!("{prefix}){}", result.descriptor());
                }
            }
        }
    }
    if let Some(library) = &mut class.library {
        if library.supertypes.is_empty() {
            library.supertypes = class
                .super_name
                .iter()
                .chain(&class.interfaces)
                .map(|name| Type::Java(name.clone()))
                .collect();
        }
    }
    let declared = module
        .class_decl
        .as_ref()
        .map(|value| (&value.name, value.internal))
        .or_else(|| {
            module
                .object_decl
                .as_ref()
                .map(|value| (&value.name, value.internal))
        })
        .or_else(|| {
            module
                .interface_decl
                .as_ref()
                .map(|value| (&value.name, value.internal))
        });
    if let Some((name, internal)) = declared {
        let named = !name.contains('$') && owner.rsplit(['/', '$']).next() == Some(name.as_str());
        let supertypes = class
            .super_name
            .iter()
            .chain(&class.interfaces)
            .cloned()
            .map(Type::Java)
            .collect();
        let library = class.library.get_or_insert_with(|| LibraryClass {
            compose_stability: crate::classpath::compose_abi::Stability::Unknown,
            value_class: None,
            companion_name: None,
            kotlin_visibility: None,
            type_aliases: Vec::new(),
            type_parameters: Vec::new(),
            supertypes,
            package: None,
            multifile_facade: None,
        });
        library.kotlin_visibility =
            named.then_some(if module.class_decl.as_ref().is_some_and(|d| d.private) {
                1
            } else if internal {
                0
            } else {
                3
            });
    }
    Ok(class)
}

fn constants(class: &mut JavaClass, constants: &[crate::syntax::ConstDecl]) -> Result<()> {
    for c in constants {
        let (ty, constant) = match &c.value {
            ConstValue::Int(n) => (Type::Int, JavaConstant::Int(*n)),
            ConstValue::Long(n) => (Type::Long, JavaConstant::Long(*n)),
            ConstValue::Float(n) => (Type::Float, JavaConstant::Float(*n)),
            ConstValue::Double(n) => (Type::Double, JavaConstant::Double(*n)),
            ConstValue::Boolean(n) => (Type::Boolean, JavaConstant::Int(i32::from(*n))),
            ConstValue::Char(n) => (Type::Char, JavaConstant::Int(i32::from(*n))),
            ConstValue::String(s) => (Type::String, JavaConstant::String(s.clone())),
            ConstValue::Expression { .. } => {
                return Err(Diagnostic::new(
                    c.offset,
                    "Constant expressions must be evaluated before source headers are built",
                )
                .with_kind(
                    crate::DiagnosticKind::UnsupportedLanguage,
                    "UNEVALUATED_CONSTANT",
                ));
            }
        };
        class.fields.push(JavaField {
            java_type: None,
            kotlin: Some(KotlinField {
                stable: false,
                name: c.name.clone(),
                ty: ty.clone(),
                visibility: if c.private {
                    1
                } else if c.internal {
                    0
                } else {
                    3
                },
                constant: true,
            }),
            constant: Some(constant),
            owner: class.name.clone(),
            name: c.name.clone(),
            descriptor: ty.descriptor(),
            access: if c.private { 0x1a } else { 0x19 },
            unsupported: false,
        });
    }
    Ok(())
}

pub(super) fn defaults(module: &mut Module, cp: &Classpath, owner: &str) -> Result<()> {
    if let Some(mut enumeration) = module.enum_decl.take() {
        let mut context = module.clone();
        context.class_decl = Some(enumeration.body.clone());
        defaults(&mut context, cp, owner)?;
        enumeration.body = context.class_decl.take().unwrap();
        for entry in enumeration.entry_bodies.iter_mut().flatten() {
            context.class_decl = Some(entry.clone());
            defaults(&mut context, cp, owner)?;
            *entry = context.class_decl.take().unwrap();
        }
        module.imports = context.imports;
        module.enum_decl = Some(enumeration);
        return Ok(());
    }
    fn ty(value: &Type, names: &mut std::collections::BTreeSet<String>) {
        match value {
            Type::Java(name) => {
                names.insert(name.clone());
            }
            Type::Parameterized { name, arguments } => {
                names.insert(name.clone());
                for argument in arguments {
                    if let Some(value) = &argument.ty {
                        ty(value, names);
                    }
                }
            }
            Type::Array(value)
            | Type::OutArray(value)
            | Type::Nullable(value)
            | Type::Platform(value)
            | Type::List(value)
            | Type::MutableList(value)
            | Type::FlexibleList(value)
            | Type::ThreadLocal(value) => ty(value, names),
            Type::Parameter { upper_bound, .. } => ty(upper_bound, names),
            Type::Function { params, result } | Type::SuspendFunction { params, result } => {
                for value in params {
                    ty(value, names);
                }
                ty(result, names);
            }
            Type::ReceiverFunction {
                receiver,
                params,
                result,
            }
            | Type::SuspendReceiverFunction {
                receiver,
                params,
                result,
            } => {
                ty(receiver, names);
                for value in params {
                    ty(value, names);
                }
                ty(result, names);
            }
            _ => {}
        }
    }
    fn annotations(
        values: &[crate::syntax::AnnotationUse],
        names: &mut std::collections::BTreeSet<String>,
    ) {
        names.extend(values.iter().map(|value| value.name.clone()));
    }
    fn function(value: &Function, names: &mut std::collections::BTreeSet<String>) {
        annotations(&value.annotations, names);
        for parameter in &value.param_annotations {
            annotations(parameter, names);
        }

        if let Some(receiver) = &value.receiver {
            ty(receiver, names);
        }
        for (_, value) in &value.params {
            ty(value, names);
        }
        ty(&value.result, names);
        for parameter in &value.type_params {
            for bound in &parameter.bounds {
                ty(bound, names);
            }
        }
    }
    fn property(
        value: &crate::syntax::ClassCompanionProperty,
        names: &mut std::collections::BTreeSet<String>,
    ) {
        annotations(&value.annotations, names);
        if let Some(value) = &value.ty {
            ty(value, names);
        }
    }
    fn declaration(
        value: &crate::syntax::Declaration,
        names: &mut std::collections::BTreeSet<String>,
    ) {
        match value {
            crate::syntax::Declaration::Class(value) => {
                for parameter in &value.type_params {
                    for bound in &parameter.bounds {
                        ty(bound, names);
                    }
                }
                for supertype in &value.super_types {
                    ty(supertype, names);
                }
                annotations(&value.annotations, names);
                annotations(&value.constructor_annotations, names);
                for parameter in &value.param_annotations {
                    annotations(parameter, names);
                }
                if let Some((name, _)) = &value.super_class {
                    ty(&Type::Java(name.clone()), names);
                }
                for name in &value.interfaces {
                    ty(&Type::Java(name.clone()), names);
                }
                for (_, value) in &value.params {
                    ty(value, names);
                }
                for value in &value.properties {
                    annotations(&value.annotations, names);
                    ty(&value.ty, names);
                }
                for value in &value.methods {
                    function(&value.function, names);
                }
                for value in &value.secondary_constructors {
                    for (_, value) in &value.params {
                        ty(value, names);
                    }
                }
                if let Some(value) = &value.companion {
                    for value in &value.properties {
                        property(value, names);
                    }
                    for value in &value.methods {
                        function(&value.function, names);
                    }
                }
            }
            crate::syntax::Declaration::Object(value) => {
                annotations(&value.annotation_uses, names);
                for name in &value.interfaces {
                    ty(&Type::Java(name.clone()), names);
                }
                for value in &value.fields {
                    annotations(&value.annotations, names);
                    if let Some(value) = &value.ty {
                        ty(value, names);
                    }
                }
                for value in &value.methods {
                    function(&value.function, names);
                }
            }
            crate::syntax::Declaration::Interface(value) => {
                for parameter in &value.type_params {
                    for bound in &parameter.bounds {
                        ty(bound, names);
                    }
                }
                for supertype in &value.super_types {
                    ty(supertype, names);
                }
                annotations(&value.annotations, names);
                for name in &value.interfaces {
                    ty(&Type::Java(name.clone()), names);
                }
                for value in &value.properties {
                    annotations(&value.annotations, names);
                    ty(&value.ty, names);
                }
                for value in &value.methods {
                    function(&value.function, names);
                }
                if let Some(value) = &value.companion {
                    for value in &value.fields {
                        property(value, names);
                    }
                    for value in &value.methods {
                        function(&value.function, names);
                    }
                }
            }
            crate::syntax::Declaration::Annotation(_) | crate::syntax::Declaration::Enum(_) => {}
        }
    }
    let mut names = std::collections::BTreeSet::new();
    for value in &module.functions {
        function(value, &mut names);
    }
    for value in &module.properties {
        annotations(&value.annotations, &mut names);
        ty(&value.ty, &mut names);
    }
    for value in &module.constants {
        annotations(&value.annotations, &mut names);
    }
    if let Some(value) = &module.class_decl {
        declaration(
            &crate::syntax::Declaration::Class(value.clone()),
            &mut names,
        );
    }
    if let Some(value) = &module.object_decl {
        declaration(
            &crate::syntax::Declaration::Object(value.clone()),
            &mut names,
        );
    }
    if let Some(value) = &module.interface_decl {
        declaration(
            &crate::syntax::Declaration::Interface(value.clone()),
            &mut names,
        );
    }
    let direct_names = names.clone();
    names.extend(
        module
            .type_locations
            .iter()
            .map(|(name, _)| name)
            .filter(|name| {
                Type::primitive_array_named(name).is_none()
                    && !matches!(
                        name.as_str(),
                        "Int"
                            | "Long"
                            | "Byte"
                            | "Short"
                            | "Char"
                            | "Boolean"
                            | "Float"
                            | "Double"
                            | "String"
                            | "Unit"
                            | "Array"
                            | "List"
                            | "MutableList"
                            | "StringArray"
                    )
            })
            .cloned(),
    );
    names.extend(
        names
            .iter()
            .filter_map(|name| name.split_once('/').map(|(root, _)| root.to_owned()))
            .collect::<Vec<_>>(),
    );
    let inherited_names = names
        .iter()
        .cloned()
        .chain(
            module
                .imports
                .iter()
                .filter(|(alias, _, _)| alias != "*")
                .map(|(alias, _, _)| alias.clone()),
        )
        .collect::<std::collections::BTreeSet<_>>();
    for name in inherited_names {
        if !name.contains('/')
            && !name.contains('.')
            && !name.contains('$')
            && let Some(class) = cp.scoped_member_classifier(owner, &name)?
        {
            module.imports.retain(|(alias, _, _)| alias != &name);
            module.imports.push((name, class.name, 0));
        }
    }
    for name in names {
        if name.contains('/')
            || name.contains('.')
            || name.contains('$')
            || module.imports.iter().any(|(alias, _, _)| alias == &name)
        {
            continue;
        }
        let own = module
            .class_decl
            .as_ref()
            .is_some_and(|value| value.name == name)
            || module
                .object_decl
                .as_ref()
                .is_some_and(|value| value.name == name)
            || module
                .interface_decl
                .as_ref()
                .is_some_and(|value| value.name == name);
        if own {
            continue;
        }
        let path = |package: &str| {
            if package.is_empty() {
                name.clone()
            } else {
                format!("{package}/{name}")
            }
        };
        let classifier = |package: &str| -> Result<bool> {
            Ok(cp.load(&path(package)).is_ok_and(|class| {
                class.access & 1 != 0 && (!class.unsupported || direct_names.contains(&name))
            }) || cp.type_alias(package, &name)?.is_some())
        };
        let source_package = module.package.replace('.', "/");
        if classifier(&source_package)? {
            module
                .imports
                .push((name.clone(), path(&source_package), 0));
            continue;
        }
        let mut wildcard: Option<(String, usize)> = None;
        for (_, package, offset) in module.imports.iter().filter(|(alias, _, _)| alias == "*") {
            let package = package.strip_suffix("/*").unwrap_or(package);
            if classifier(package)? {
                let candidate = path(package);
                if wildcard
                    .as_ref()
                    .is_some_and(|(previous, _)| previous != &candidate)
                {
                    return Err(
                        Diagnostic::new(*offset, "Ambiguous wildcard classifier import").with_kind(
                            crate::DiagnosticKind::InvalidKotlin,
                            "AMBIGUOUS_CLASSIFIER_IMPORT",
                        ),
                    );
                }
                wildcard = Some((candidate, *offset));
            }
        }
        if let Some((candidate, offset)) = wildcard {
            module.imports.push((name, candidate, offset));
            continue;
        }
        for package in std::iter::once("java/lang").chain(DEFAULT_KOTLIN_PACKAGES.iter().copied()) {
            if classifier(package)? {
                module.imports.push((name.clone(), path(package), 0));
                break;
            }
        }
    }
    Ok(())
}

pub(super) fn expand_aliases(module: &mut Module, cp: &Classpath) -> Result<()> {
    if let Some(mut enumeration) = module.enum_decl.take() {
        let mut context = module.clone();
        context.class_decl = Some(enumeration.body.clone());
        let result = expand_aliases(&mut context, cp);
        module.imports = context.imports;
        module.type_aliases = context.type_aliases;
        enumeration.body = context.class_decl.unwrap();
        module.enum_decl = Some(enumeration);
        return result;
    }
    let imports = module
        .imports
        .iter()
        .map(|(alias, path, _)| (alias.clone(), path.clone()))
        .collect::<std::collections::HashMap<_, _>>();
    let expand = |ty: &mut Type| -> Result<()> {
        *ty = cp.expand_type_alias(ty, &imports, DEFAULT_KOTLIN_PACKAGES)?;
        Ok(())
    };
    fn function(value: &mut Function, expand: &impl Fn(&mut Type) -> Result<()>) -> Result<()> {
        if let Some(ty) = &mut value.receiver {
            expand(ty)?;
        }
        for (_, ty) in &mut value.params {
            expand(ty)?;
        }
        expand(&mut value.result)?;
        for parameter in &mut value.type_params {
            for bound in &mut parameter.bounds {
                expand(bound)?;
            }
        }
        Ok(())
    }
    fn state(
        value: &mut crate::syntax::ClassCompanion,
        expand: &impl Fn(&mut Type) -> Result<()>,
    ) -> Result<()> {
        for property in &mut value.properties {
            if let Some(ty) = &mut property.ty {
                expand(ty)?;
            }
        }
        for method in &mut value.methods {
            function(&mut method.function, expand)?;
        }
        Ok(())
    }
    fn declaration(
        value: &mut crate::syntax::Declaration,
        expand: &impl Fn(&mut Type) -> Result<()>,
    ) -> Result<()> {
        match value {
            crate::syntax::Declaration::Class(value) => {
                for (_, ty) in &mut value.params {
                    expand(ty)?;
                }
                for property in &mut value.properties {
                    expand(&mut property.ty)?;
                }
                for method in &mut value.methods {
                    function(&mut method.function, expand)?;
                }
                for constructor in &mut value.secondary_constructors {
                    for (_, ty) in &mut constructor.params {
                        expand(ty)?;
                    }
                }
                if let Some(companion) = &mut value.companion {
                    state(companion, expand)?;
                }
                for child in &mut value.nested {
                    declaration(child, expand)?;
                }
            }
            crate::syntax::Declaration::Object(value) => {
                for property in &mut value.fields {
                    if let Some(ty) = &mut property.ty {
                        expand(ty)?;
                    }
                }
                for method in &mut value.methods {
                    function(&mut method.function, expand)?;
                }
                for child in &mut value.nested {
                    declaration(child, expand)?;
                }
            }
            crate::syntax::Declaration::Interface(value) => {
                for property in &mut value.properties {
                    expand(&mut property.ty)?;
                }
                for method in &mut value.methods {
                    function(&mut method.function, expand)?;
                }
                if let Some(companion) = &mut value.companion {
                    for property in &mut companion.fields {
                        if let Some(ty) = &mut property.ty {
                            expand(ty)?;
                        }
                    }
                    for method in &mut companion.methods {
                        function(&mut method.function, expand)?;
                    }
                }
                for child in &mut value.declarations {
                    declaration(child, expand)?;
                }
            }
            crate::syntax::Declaration::Annotation(_) | crate::syntax::Declaration::Enum(_) => {}
        }
        Ok(())
    }
    for alias in &mut module.type_aliases {
        expand(&mut alias.expanded).map_err(|mut error| {
            error.offset = alias.offset;
            error
        })?;
    }
    for function_value in &mut module.functions {
        function(function_value, &expand)?;
    }
    for property in &mut module.properties {
        expand(&mut property.ty)?;
    }
    if let Some(value) = module.class_decl.take() {
        let mut value = crate::syntax::Declaration::Class(value);
        declaration(&mut value, &expand)?;
        if let crate::syntax::Declaration::Class(value) = value {
            module.class_decl = Some(value);
        }
    }
    if let Some(value) = module.object_decl.take() {
        let mut value = crate::syntax::Declaration::Object(value);
        declaration(&mut value, &expand)?;
        if let crate::syntax::Declaration::Object(value) = value {
            module.object_decl = Some(value);
        }
    }
    if let Some(value) = module.interface_decl.take() {
        let mut value = crate::syntax::Declaration::Interface(value);
        declaration(&mut value, &expand)?;
        if let crate::syntax::Declaration::Interface(value) = value {
            module.interface_decl = Some(value);
        }
    }
    Ok(())
}

pub(super) fn validate_private_signatures(
    module: &Module,
    owner: &str,
    cp: &Classpath,
) -> Result<()> {
    let nonpublic_scope = |scope: &str| {
        let mut current = scope.to_owned();
        for _ in 0..64 {
            if cp.is_local_class(&current) {
                return true;
            }
            if cp.load(&current).is_ok_and(|class| {
                class
                    .library
                    .as_ref()
                    .is_some_and(|library| matches!(library.kotlin_visibility, Some(0 | 1 | 4)))
            }) {
                return true;
            }
            let Some(parent) = cp.lexical_parents.borrow().get(&current).cloned() else {
                return false;
            };
            current = parent;
        }
        false
    };
    let signature =
        |ty: &Type, private: bool, internal: bool, scope: &str, offset: usize| -> Result<()> {
            let ty = resolve(ty, module, cp);
            cp.check_type_visibility(scope, &ty, offset)?;
            let domain = if private {
                Some(scope.to_owned())
            } else {
                cp.private_domain(scope)
            };
            if cp
                .check_type_visibility(domain.as_deref().unwrap_or(""), &ty, offset)
                .is_err()
            {
                return Err(Diagnostic::new(
                    offset,
                    "Declaration exposes a private nested classifier",
                )
                .with_kind(
                    crate::DiagnosticKind::InvalidKotlin,
                    "EXPOSED_PRIVATE_CLASSIFIER",
                ));
            }
            if !private
                && !internal
                && !nonpublic_scope(scope)
                && cp.check_public_type_visibility(&ty, offset).is_err()
            {
                return Err(
                    Diagnostic::new(offset, "Declaration exposes an internal classifier")
                        .with_kind(
                            crate::DiagnosticKind::InvalidKotlin,
                            "EXPOSED_INTERNAL_CLASSIFIER",
                        ),
                );
            }
            Ok(())
        };
    let function = |f: &Function, scope: &str| -> Result<()> {
        for (_, ty) in &f.params {
            signature(ty, f.private, f.internal, scope, f.offset)?;
        }
        signature(&f.result, f.private, f.internal, scope, f.offset)?;
        if let Some(receiver) = &f.receiver {
            signature(receiver, f.private, f.internal, scope, f.offset)?;
        }
        for parameter in &f.type_params {
            for bound in &parameter.bounds {
                signature(bound, f.private, f.internal, scope, f.offset)?;
            }
        }
        Ok(())
    };
    for alias in &module.type_aliases {
        signature(&alias.expanded, alias.private, false, owner, alias.offset)?;
        for parameter in &alias.type_params {
            for bound in &parameter.bounds {
                signature(bound, alias.private, false, owner, alias.offset)?;
            }
        }
    }
    if let Some(annotation) = &module.annotation_decl {
        for parameter in &annotation.parameters {
            signature(&parameter.ty, false, false, owner, parameter.offset)?;
        }
    }
    for f in &module.functions {
        function(f, owner)?;
    }
    for property in &module.properties {
        signature(
            &property.ty,
            property.private,
            property.internal,
            owner,
            property.offset,
        )?;
    }
    let class = module
        .class_decl
        .as_ref()
        .or_else(|| module.enum_decl.as_ref().map(|d| &d.body));
    if let Some(class) = class {
        for (name, ty) in &class.params {
            let exposed_property = class.public_params.contains(name);
            signature(
                ty,
                class.constructor_visibility == 2 && !exposed_property,
                class.constructor_visibility == 0 && !exposed_property,
                owner,
                class.offset,
            )?;
        }
        for constructor in &class.secondary_constructors {
            for (_, ty) in &constructor.params {
                signature(ty, false, false, owner, constructor.offset)?;
            }
        }
        for property in &class.properties {
            signature(
                &property.ty,
                property.private,
                property.internal,
                owner,
                property.offset,
            )?;
        }
        for f in &class.methods {
            function(&f.function, owner)?;
        }
        for ty in &class.super_types {
            let resolved = resolve(ty, module, cp);
            let interface = match &resolved {
                Type::Java(name) | Type::Parameterized { name, .. } => {
                    cp.load(name).is_ok_and(|class| class.access & 0x200 != 0)
                }
                _ => false,
            };
            signature(ty, false, interface, owner, class.offset)?;
        }
        for parameter in &class.type_params {
            for bound in &parameter.bounds {
                signature(bound, false, false, owner, class.offset)?;
            }
        }
        if let Some(companion) = &class.companion {
            let scope = format!("{owner}$Companion");
            for f in &companion.methods {
                function(&f.function, &scope)?;
            }
            for property in &companion.properties {
                if let Some(ty) = &property.ty {
                    signature(
                        ty,
                        property.private,
                        property.internal,
                        &scope,
                        property.offset,
                    )?;
                }
            }
        }
    }
    if let Some(object) = &module.object_decl {
        for f in &object.methods {
            function(&f.function, owner)?;
        }
        for property in &object.fields {
            if let Some(ty) = &property.ty {
                signature(
                    ty,
                    property.private,
                    property.internal,
                    owner,
                    property.offset,
                )?;
            }
        }
    }
    if let Some(interface) = &module.interface_decl {
        for f in &interface.methods {
            function(&f.function, owner)?;
        }
        for property in &interface.properties {
            signature(&property.ty, false, false, owner, property.offset)?;
        }
        for ty in &interface.super_types {
            signature(ty, false, false, owner, interface.offset)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod import_priority_tests {
    use super::*;

    #[test]
    fn wildcard_candidates_are_deduplicated_and_conflicting_classifiers_are_rejected() {
        let classpath = Classpath::new(&[]).unwrap();
        classpath.register_source(empty("one/Collision"));
        classpath.register_source(empty("two/Collision"));
        let mut module = crate::syntax::parse(
            "package use\nimport one.*\nimport two.*\nclass Holder(val value: Collision)",
        )
        .unwrap();
        let error = defaults(&mut module, &classpath, "use/Holder").unwrap_err();
        assert_eq!(error.kind, crate::DiagnosticKind::InvalidKotlin);
        assert_eq!(error.code, "AMBIGUOUS_CLASSIFIER_IMPORT");
        let mut module = crate::syntax::parse(
            "package use\nimport one.*\nimport one.*\nclass Holder(val value: Collision)",
        )
        .unwrap();
        defaults(&mut module, &classpath, "use/Holder").unwrap();
        assert!(
            module
                .imports
                .iter()
                .any(|(alias, owner, _)| alias == "Collision" && owner == "one/Collision")
        );
    }
}
