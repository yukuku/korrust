mod suspend;
mod suspend_regions;
pub(crate) use suspend::{frames as emit_suspend_frames, validate as validate_suspend};
pub(crate) mod annotation_classes;
pub(crate) mod annotation_files;
mod annotations;
use crate::jvm_descriptor::method_types as invocation_types;
use crate::{
    Diagnostic, Result,
    check::{Module, Statement, StringMethod, Value, ValueKind},
    syntax::{ConstValue, EnumDecl, ObjectDecl, Type},
};
use std::collections::{HashMap, HashSet};
use std::{cell::RefCell, rc::Rc};

mod class_companion;
mod compose_lambdas;
mod data;
mod defaults;
mod enums;
mod frames;
mod inline;
mod interfaces;
mod lambdas;
mod objects;
mod value_classes;
pub(crate) use enums::emit as emit_checked_enum;
pub use interfaces::emit_interfaces;
pub use lambdas::emit_lambdas;
pub use objects::emit_dynamic_object;

fn failure(message: &str) -> Diagnostic {
    Diagnostic::new(0, message)
}
fn package_name(owner: &str) -> &str {
    owner.rsplit_once('/').map_or("", |(package, _)| package)
}
fn u2(out: &mut Vec<u8>, value: u16) {
    out.extend(value.to_be_bytes());
}
fn u4(out: &mut Vec<u8>, value: u32) {
    out.extend(value.to_be_bytes());
}

fn load_opcode(ty: &Type) -> u8 {
    if ty.is_reference() {
        0x19
    } else if ty == &Type::Long {
        0x16
    } else if ty == &Type::Double {
        0x18
    } else if ty == &Type::Float {
        0x17
    } else {
        0x15
    }
}
fn store_opcode(ty: &Type) -> u8 {
    if ty.is_reference() {
        0x3a
    } else if ty == &Type::Long {
        0x37
    } else if ty == &Type::Double {
        0x39
    } else if ty == &Type::Float {
        0x38
    } else {
        0x36
    }
}
fn return_opcode(ty: &Type) -> u8 {
    if ty.base() == &Type::Unit {
        0xb1
    } else if ty.is_reference() {
        0xb0
    } else if ty == &Type::Long {
        0xad
    } else if ty == &Type::Double {
        0xaf
    } else if ty == &Type::Float {
        0xae
    } else {
        0xac
    }
}

fn parameter_slots(params: &[(String, Type)], start: usize) -> Vec<usize> {
    let mut slot = start;
    params
        .iter()
        .map(|(_, ty)| {
            let current = slot;
            slot += ty.slots();
            current
        })
        .collect()
}

fn nonnull(ty: &Type) -> bool {
    match ty {
        Type::Parameter { upper_bound, .. } => nonnull(upper_bound),
        _ => ty.is_reference() && !ty.is_nullable() && !matches!(ty, Type::Platform(_)),
    }
}

fn nullability_annotation(ty: &Type) -> Option<&'static str> {
    if !ty.is_reference() {
        None
    } else if ty.is_nullable() {
        Some("Lorg/jetbrains/annotations/Nullable;")
    } else if nonnull(ty) {
        Some("Lorg/jetbrains/annotations/NotNull;")
    } else {
        None
    }
}

fn generic_type(ty: &Type) -> String {
    match ty {
        Type::ComposableUnitFunction => generic_type(&Type::composable_runtime()),
        Type::Parameter { name, .. } => format!("T{name};"),
        Type::SuspendReceiverFunction {
            receiver,
            params,
            result,
        } => {
            let mut all = vec![receiver.as_ref().clone()];
            all.extend(params.clone());
            generic_type(&Type::suspend_runtime(&all, result))
        }
        Type::ReceiverFunction {
            receiver,
            params,
            result,
        } => {
            let mut all = vec![receiver.as_ref().clone()];
            all.extend(params.clone());
            generic_type(&Type::Function {
                params: all,
                result: result.clone(),
            })
        }
        Type::Nullable(inner) if !inner.is_reference() => boxed_descriptor(inner).into(),
        Type::Nullable(inner) | Type::Platform(inner) => generic_type(inner),
        Type::List(inner) | Type::MutableList(inner) | Type::FlexibleList(inner) => {
            format!("Ljava/util/List<{}>;", generic_argument(inner))
        }
        Type::Array(inner) | Type::OutArray(inner) => format!("[{}", generic_argument(inner)),
        Type::SuspendFunction { params, result } => {
            generic_type(&Type::suspend_runtime(params, result))
        }
        Type::Function { params, result } => format!(
            "Lkotlin/jvm/functions/Function{}<{}{}>;",
            params.len(),
            params.iter().map(generic_argument).collect::<String>(),
            if result.base() == &Type::Unit {
                "Lkotlin/Unit;".into()
            } else {
                generic_argument(result)
            }
        ),
        Type::Parameterized { name, arguments } => format!(
            "L{name}<{}>;",
            arguments
                .iter()
                .map(|arg| match &arg.ty {
                    None => "*".into(),
                    Some(ty) => format!(
                        "{}{}",
                        match arg.variance {
                            crate::syntax::Variance::Invariant => "",
                            crate::syntax::Variance::In => "-",
                            crate::syntax::Variance::Out if name == "java/util/List" =>
                                covariant_wildcard(ty),
                            crate::syntax::Variance::Out => "+",
                        },
                        generic_argument(ty)
                    ),
                })
                .collect::<String>()
        ),
        _ => ty.descriptor(),
    }
}

fn boxed_owner(ty: &Type) -> &'static str {
    match ty.base() {
        Type::Int => "java/lang/Integer",
        Type::Long => "java/lang/Long",
        Type::Float => "java/lang/Float",
        Type::Double => "java/lang/Double",
        Type::Byte => "java/lang/Byte",
        Type::Short => "java/lang/Short",
        Type::Char => "java/lang/Character",
        Type::Boolean => "java/lang/Boolean",
        Type::Unit => "kotlin/Unit",
        _ => "java/lang/Object",
    }
}
fn boxed_descriptor(ty: &Type) -> &'static str {
    match ty.base() {
        Type::Int => "Ljava/lang/Integer;",
        Type::Long => "Ljava/lang/Long;",
        Type::Float => "Ljava/lang/Float;",
        Type::Double => "Ljava/lang/Double;",
        Type::Byte => "Ljava/lang/Byte;",
        Type::Short => "Ljava/lang/Short;",
        Type::Char => "Ljava/lang/Character;",
        Type::Boolean => "Ljava/lang/Boolean;",
        Type::Unit => "Lkotlin/Unit;",
        _ => "Ljava/lang/Object;",
    }
}
fn generic_argument(ty: &Type) -> String {
    if ty.base() == &Type::Unit {
        "Lkotlin/Unit;".into()
    } else if ty.is_reference() {
        generic_type(ty)
    } else {
        boxed_descriptor(ty).into()
    }
}

fn covariant_wildcard(ty: &Type) -> &'static str {
    match ty.base() {
        Type::Nullable(inner) => covariant_wildcard(inner),
        Type::Int
        | Type::Long
        | Type::Float
        | Type::Double
        | Type::Byte
        | Type::Short
        | Type::Char
        | Type::Boolean
        | Type::String
        | Type::Unit
        | Type::IntArray
        | Type::ByteArray
        | Type::ShortArray
        | Type::CharArray
        | Type::StringArray => "",
        _ => "+",
    }
}

fn generic_parameter(ty: &Type) -> String {
    match ty {
        Type::ComposableUnitFunction => generic_parameter(&Type::composable_runtime()),
        Type::List(inner) if covariant_parameter_type(inner) => {
            format!("Ljava/util/List<+{}>;", generic_parameter(inner))
        }
        Type::SuspendReceiverFunction {
            receiver,
            params,
            result,
        } => {
            let mut all = vec![receiver.as_ref().clone()];
            all.extend(params.clone());
            generic_parameter(&Type::suspend_runtime(&all, result))
        }
        Type::ReceiverFunction {
            receiver,
            params,
            result,
        } => {
            let mut all = vec![receiver.as_ref().clone()];
            all.extend(params.clone());
            generic_parameter(&Type::Function {
                params: all,
                result: result.clone(),
            })
        }
        Type::Nullable(inner) | Type::Platform(inner) if inner.is_reference() => {
            generic_parameter(inner)
        }
        Type::SuspendFunction { params, result } => {
            generic_parameter(&Type::suspend_runtime(params, result))
        }
        Type::Function { params, result } => format!(
            "Lkotlin/jvm/functions/Function{}<{}{}{}>;",
            params.len(),
            params
                .iter()
                .map(|t| format!("-{}", generic_argument(t)))
                .collect::<String>(),
            covariant_wildcard(result),
            if result.base() == &Type::Unit {
                "Lkotlin/Unit;".into()
            } else {
                generic_argument(result)
            }
        ),
        _ => generic_type(ty),
    }
}

fn covariant_parameter_type(ty: &Type) -> bool {
    match ty {
        Type::Nullable(inner) | Type::Platform(inner) => covariant_parameter_type(inner),
        Type::List(_)
        | Type::MutableList(_)
        | Type::FlexibleList(_)
        | Type::Function { .. }
        | Type::ReceiverFunction { .. }
        | Type::SuspendReceiverFunction { .. }
        | Type::Parameter { .. } => true,
        _ => false,
    }
}

fn generic_method(params: &[(String, Type)], result: &Type) -> Option<String> {
    let signature = format!(
        "({}){}",
        params
            .iter()
            .map(|(_, ty)| generic_parameter(ty))
            .collect::<String>(),
        generic_type(result)
    );
    let descriptor = format!(
        "({}){}",
        params
            .iter()
            .map(|(_, ty)| ty.descriptor())
            .collect::<String>(),
        result.descriptor()
    );
    (signature != descriptor).then_some(signature)
}

fn erase_generic_variables(ty: &Type) -> Type {
    match ty {
        Type::Parameter { upper_bound, .. } => erase_generic_variables(upper_bound),
        Type::Nullable(t) => Type::Nullable(Box::new(erase_generic_variables(t))),
        Type::Platform(t) => Type::Platform(Box::new(erase_generic_variables(t))),
        Type::Array(t) => Type::Array(Box::new(erase_generic_variables(t))),
        Type::OutArray(t) => Type::OutArray(Box::new(erase_generic_variables(t))),
        Type::List(t) => Type::List(Box::new(erase_generic_variables(t))),
        Type::MutableList(t) => Type::MutableList(Box::new(erase_generic_variables(t))),
        Type::FlexibleList(t) => Type::FlexibleList(Box::new(erase_generic_variables(t))),
        Type::Parameterized { name, arguments } => Type::Parameterized {
            name: name.clone(),
            arguments: arguments
                .iter()
                .map(|a| crate::syntax::TypeArgument {
                    variance: a.variance,
                    ty: a.ty.as_ref().map(erase_generic_variables),
                })
                .collect(),
        },
        Type::SuspendFunction { params, result } => Type::SuspendFunction {
            params: params.iter().map(erase_generic_variables).collect(),
            result: Box::new(erase_generic_variables(result)),
        },
        Type::Function { params, result } => Type::Function {
            params: params.iter().map(erase_generic_variables).collect(),
            result: Box::new(erase_generic_variables(result)),
        },
        Type::SuspendReceiverFunction {
            receiver,
            params,
            result,
        } => Type::SuspendReceiverFunction {
            receiver: Box::new(erase_generic_variables(receiver)),
            params: params.iter().map(erase_generic_variables).collect(),
            result: Box::new(erase_generic_variables(result)),
        },
        Type::ReceiverFunction {
            receiver,
            params,
            result,
        } => Type::ReceiverFunction {
            receiver: Box::new(erase_generic_variables(receiver)),
            params: params.iter().map(erase_generic_variables).collect(),
            result: Box::new(erase_generic_variables(result)),
        },
        _ => ty.clone(),
    }
}

fn generic_function(function: &crate::check::Function) -> Option<String> {
    if let Some(signature) = &function.jvm_signature {
        return Some(signature.clone());
    }
    if function.suspend_ {
        return Some(format!(
            "({}{})Ljava/lang/Object;",
            function
                .params
                .iter()
                .map(|(_, ty)| generic_parameter(ty))
                .collect::<String>(),
            generic_parameter(&Type::continuation(
                &function.result,
                crate::syntax::Variance::In
            ))
        ));
    }
    if function.type_params.is_empty() && function.class_type_params.is_empty() {
        return generic_method(
            &function
                .params
                .iter()
                .map(|(n, t)| (n.clone(), erase_generic_variables(t)))
                .collect::<Vec<_>>(),
            &erase_generic_variables(&function.result),
        );
    }
    fn scoped(ty: &Type, names: &[&str], argument: bool) -> String {
        match ty {
            Type::Array(inner) | Type::OutArray(inner) => {
                format!("[{}", scoped(inner, names, true))
            }
            Type::SuspendReceiverFunction {
                receiver,
                params,
                result,
            } => {
                let mut all = vec![receiver.as_ref().clone()];
                all.extend(params.clone());
                scoped(&Type::suspend_runtime(&all, result), names, argument)
            }
            Type::ReceiverFunction {
                receiver,
                params,
                result,
            } => {
                let mut all = vec![receiver.as_ref().clone()];
                all.extend(params.clone());
                scoped(
                    &Type::Function {
                        params: all,
                        result: result.clone(),
                    },
                    names,
                    argument,
                )
            }
            Type::Parameter { name, .. } if names.contains(&name.as_str()) => format!("T{name};"),
            Type::Nullable(inner) if !inner.is_reference() => boxed_descriptor(inner).into(),
            Type::Nullable(inner) | Type::Platform(inner) => scoped(inner, names, argument),
            Type::List(inner) | Type::MutableList(inner) | Type::FlexibleList(inner) => {
                format!("Ljava/util/List<{}>;", scoped(inner, names, true))
            }
            Type::Function { params, result } => format!(
                "Lkotlin/jvm/functions/Function{}<{}{}>;",
                params.len(),
                params
                    .iter()
                    .map(|t| scoped(t, names, true))
                    .collect::<String>(),
                scoped(result, names, true)
            ),
            Type::Parameterized { name, arguments } => format!(
                "L{name}<{}>;",
                arguments
                    .iter()
                    .map(|a| match &a.ty {
                        None => "*".into(),
                        Some(t) => format!(
                            "{}{}",
                            match a.variance {
                                crate::syntax::Variance::Invariant => "",
                                crate::syntax::Variance::In => "-",
                                crate::syntax::Variance::Out if name == "java/util/List" =>
                                    covariant_wildcard(t),
                                crate::syntax::Variance::Out => "+",
                            },
                            scoped(t, names, true)
                        ),
                    })
                    .collect::<String>()
            ),
            Type::Unit if argument => "Lkotlin/Unit;".into(),
            _ if argument => generic_argument(ty),
            _ => generic_type(ty),
        }
    }
    let names: Vec<_> = function
        .class_type_params
        .iter()
        .map(String::as_str)
        .chain(function.type_params.iter().map(|t| t.name.as_str()))
        .collect();
    let declarations = function
        .type_params
        .iter()
        .map(|p| {
            let bounds = if p.bounds.is_empty() {
                "Ljava/lang/Object;".into()
            } else {
                p.bounds
                    .iter()
                    .map(|b| scoped(b, &names, true))
                    .collect::<Vec<_>>()
                    .join(":")
            };
            format!("{}:{bounds}", p.name)
        })
        .collect::<String>();
    fn parameter(ty: &Type, names: &[&str]) -> String {
        match ty {
            Type::List(inner) if covariant_parameter_type(inner) => {
                format!("Ljava/util/List<+{}>;", parameter(inner, names))
            }
            Type::SuspendReceiverFunction {
                receiver,
                params,
                result,
            } => {
                let mut all = vec![receiver.as_ref().clone()];
                all.extend(params.clone());
                parameter(&Type::suspend_runtime(&all, result), names)
            }
            Type::ReceiverFunction {
                receiver,
                params,
                result,
            } => {
                let mut all = vec![receiver.as_ref().clone()];
                all.extend(params.clone());
                parameter(
                    &Type::Function {
                        params: all,
                        result: result.clone(),
                    },
                    names,
                )
            }
            Type::Nullable(inner) | Type::Platform(inner) if inner.is_reference() => {
                parameter(inner, names)
            }
            Type::Function { params, result } => format!(
                "Lkotlin/jvm/functions/Function{}<{}{}{}>;",
                params.len(),
                params
                    .iter()
                    .map(|t| format!("-{}", scoped(t, names, true)))
                    .collect::<String>(),
                covariant_wildcard(result),
                scoped(result, names, true)
            ),
            _ => scoped(ty, names, false),
        }
    }
    let declarations = if declarations.is_empty() {
        String::new()
    } else {
        format!("<{declarations}>")
    };
    let signature = format!(
        "{declarations}({}){}",
        function
            .params
            .iter()
            .map(|(_, t)| parameter(t, &names))
            .collect::<String>(),
        scoped(&function.result, &names, false)
    );
    (signature != function.descriptor()).then_some(signature)
}

fn select_signature(signature: Option<&str>, keep: &[bool], prefix: &str) -> Option<String> {
    let signature = signature?;
    let open = signature.find('(')?;
    let bytes = signature.as_bytes();
    let mut cursor = open + 1;
    let mut result = signature[..=open].to_owned();
    result.push_str(prefix);
    let mut index = 0;
    while bytes.get(cursor) != Some(&b')') {
        let start = cursor;
        while bytes.get(cursor) == Some(&b'[') {
            cursor += 1;
        }
        match *bytes.get(cursor)? {
            b'L' => {
                let mut depth = 0;
                loop {
                    match *bytes.get(cursor)? {
                        b'<' => depth += 1,
                        b'>' => depth -= 1,
                        b';' if depth == 0 => {
                            cursor += 1;
                            break;
                        }
                        _ => {}
                    }
                    cursor += 1;
                }
            }
            b'T' => {
                while *bytes.get(cursor)? != b';' {
                    cursor += 1;
                }
                cursor += 1;
            }
            _ => cursor += 1,
        }
        if *keep.get(index).unwrap_or(&true) {
            result.push_str(&signature[start..cursor]);
        }
        index += 1;
    }
    result.push_str(&signature[cursor..]);
    Some(result)
}

fn nullable_result(pool: &mut Pool, method: &mut Vec<u8>, ty: &Type) -> Result<()> {
    if ty.is_reference() && ty.is_nullable() {
        annotations::append_annotations(
            pool,
            method,
            &[crate::check::DeclarationAnnotation {
                descriptor: "Lorg/jetbrains/annotations/Nullable;".into(),
                runtime: false,
                values: Vec::new(),
            }],
        )?;
    }
    Ok(())
}

fn reference_class(ty: &Type) -> Result<String> {
    let descriptor = ty.descriptor();
    if descriptor.starts_with('L') && descriptor.ends_with(';') {
        Ok(descriptor[1..descriptor.len() - 1].into())
    } else if descriptor.starts_with('[') {
        Ok(descriptor)
    } else {
        Err(failure("Expected a reference type"))
    }
}

fn cast_class(ty: &Type) -> Result<String> {
    if ty.is_reference() {
        reference_class(ty)
    } else {
        Ok(boxed_owner(ty).into())
    }
}

fn cast_type_name(ty: &Type) -> String {
    match ty.base() {
        Type::Int => "kotlin.Int".into(),
        Type::Long => "kotlin.Long".into(),
        Type::Float => "kotlin.Float".into(),
        Type::Double => "kotlin.Double".into(),
        Type::Byte => "kotlin.Byte".into(),
        Type::Short => "kotlin.Short".into(),
        Type::Char => "kotlin.Char".into(),
        Type::Boolean => "kotlin.Boolean".into(),
        Type::String => "kotlin.String".into(),
        Type::Java(name) => crate::classpath::kotlin_mapped_classifier(name)
            .unwrap_or(name)
            .replace(['/', '$'], "."),
        Type::Parameterized { name, arguments } => {
            let arguments = arguments
                .iter()
                .map(|arg| {
                    let Some(ty) = &arg.ty else {
                        return "*".to_owned();
                    };
                    let prefix = match arg.variance {
                        crate::syntax::Variance::In => "in ",
                        crate::syntax::Variance::Out => "out ",
                        crate::syntax::Variance::Invariant => "",
                    };
                    format!("{prefix}{}", cast_type_name(ty))
                })
                .collect::<Vec<_>>()
                .join(", ");
            let classifier = crate::classpath::kotlin_mapped_classifier(name)
                .unwrap_or(name)
                .replace(['/', '$'], ".");
            format!("{classifier}<{arguments}>")
        }
        Type::Nullable(inner) => format!("{}?", cast_type_name(inner)),
        Type::Array(inner) => format!("kotlin.Array<{}>", cast_type_name(inner)),
        Type::OutArray(inner) => format!("kotlin.Array<out {}>", cast_type_name(inner)),
        Type::Parameter { name, .. } => name.clone(),
        Type::IntArray => "kotlin.IntArray".into(),
        Type::ByteArray => "kotlin.ByteArray".into(),
        Type::ShortArray => "kotlin.ShortArray".into(),
        Type::CharArray => "kotlin.CharArray".into(),
        Type::LongArray => "kotlin.LongArray".into(),
        Type::BooleanArray => "kotlin.BooleanArray".into(),
        Type::FloatArray => "kotlin.FloatArray".into(),
        Type::DoubleArray => "kotlin.DoubleArray".into(),

        Type::StringArray => "kotlin.Array<kotlin.String>".into(),
        Type::List(inner) => format!("kotlin.collections.List<{}>", cast_type_name(inner)),
        Type::MutableList(inner) => {
            format!("kotlin.collections.MutableList<{}>", cast_type_name(inner))
        }
        _ => format!("{ty:?}"),
    }
}

fn primitive_array_type(ty: &Type) -> Result<u8> {
    match ty.primitive_array_element() {
        Some(Type::Boolean) => Ok(4),
        Some(Type::Char) => Ok(5),
        Some(Type::Float) => Ok(6),
        Some(Type::Double) => Ok(7),
        Some(Type::Byte) => Ok(8),
        Some(Type::Short) => Ok(9),
        Some(Type::Int) => Ok(10),
        Some(Type::Long) => Ok(11),
        _ => Err(failure("Unsupported primitive array type")),
    }
}

fn array_load_opcode(array: &Type) -> Result<u8> {
    match array.primitive_array_element() {
        Some(Type::Int) => Ok(0x2e),
        Some(Type::Long) => Ok(0x2f),
        Some(Type::Float) => Ok(0x30),
        Some(Type::Double) => Ok(0x31),
        Some(Type::Byte | Type::Boolean) => Ok(0x33),
        Some(Type::Short) => Ok(0x35),
        Some(Type::Char) => Ok(0x34),
        _ if matches!(
            array.base(),
            Type::Array(_) | Type::OutArray(_) | Type::StringArray
        ) =>
        {
            Ok(0x32)
        }
        _ => Err(failure("Unsupported array component")),
    }
}

fn array_store_opcode(array: &Type) -> Result<u8> {
    Ok(array_load_opcode(array)? + 0x21)
}

#[derive(Clone, Hash, Eq, PartialEq)]
enum Constant {
    Utf8(Vec<u8>),
    Integer(i32),
    Float(u32),
    Double(u64),
    Long(i64),
    Reserved,
    Class(u16),
    String(u16),
    NameType(u16, u16),
    Method(u16, u16),
    InterfaceMethod(u16, u16),
    Field(u16, u16),
}
#[derive(Default)]
struct Pool {
    static_interface_calls: bool,
    exposed_static_fields: HashSet<(String, String)>,
    value_classes: crate::value_abi::Registry,
    entries: Vec<Constant>,
    indices: HashMap<Constant, u16>,
}
impl Pool {
    fn class_version(&self, baseline: u16) -> u16 {
        baseline.max(if self.static_interface_calls { 52 } else { 49 })
    }

    fn static_interface_method(
        &mut self,
        owner: &str,
        name: &str,
        descriptor: &str,
    ) -> Result<u16> {
        self.static_interface_calls = true;
        self.interface_method(owner, name, descriptor)
    }

    fn add(&mut self, entry: Constant) -> Result<u16> {
        if let Some(index) = self.indices.get(&entry) {
            return Ok(*index);
        }
        let width = if matches!(entry, Constant::Long(_) | Constant::Double(_)) {
            2
        } else {
            1
        };
        if self.entries.len() + width > 65534 {
            return Err(failure("JVM constant pool limit exceeded"));
        }
        let index = (self.entries.len() + 1) as u16;
        self.entries.push(entry.clone());
        if width == 2 {
            self.entries.push(Constant::Reserved);
        }
        self.indices.insert(entry, index);
        Ok(index)
    }
    fn utf8(&mut self, value: &str) -> Result<u16> {
        self.utf16(&value.encode_utf16().collect::<Vec<_>>())
    }
    fn utf16(&mut self, value: &[u16]) -> Result<u16> {
        let mut bytes = Vec::new();
        for &unit in value {
            match unit {
                1..=0x7f => bytes.push(unit as u8),
                0..=0x7ff => bytes.extend([0xc0 | (unit >> 6) as u8, 0x80 | (unit & 0x3f) as u8]),
                _ => bytes.extend([
                    0xe0 | (unit >> 12) as u8,
                    0x80 | ((unit >> 6) & 0x3f) as u8,
                    0x80 | (unit & 0x3f) as u8,
                ]),
            }
            if bytes.len() > 65535 {
                return Err(failure("JVM constant string exceeds 65535 encoded bytes"));
            }
        }
        self.add(Constant::Utf8(bytes))
    }
    fn string_units(&mut self, value: &[u16]) -> Result<u16> {
        let value = self.utf16(value)?;
        self.add(Constant::String(value))
    }
    fn class(&mut self, name: &str) -> Result<u16> {
        let name = self.utf8(name)?;
        self.add(Constant::Class(name))
    }
    fn string(&mut self, value: &str) -> Result<u16> {
        let value = self.utf8(value)?;
        self.add(Constant::String(value))
    }
    fn method(&mut self, owner: &str, name: &str, descriptor: &str) -> Result<u16> {
        let class = self.class(owner)?;
        let name = self.utf8(name)?;
        let descriptor = self.utf8(descriptor)?;
        let pair = self.add(Constant::NameType(name, descriptor))?;
        self.add(Constant::Method(class, pair))
    }
    fn interface_method(&mut self, owner: &str, name: &str, descriptor: &str) -> Result<u16> {
        let class = self.class(owner)?;
        let name = self.utf8(name)?;
        let descriptor = self.utf8(descriptor)?;
        let pair = self.add(Constant::NameType(name, descriptor))?;
        self.add(Constant::InterfaceMethod(class, pair))
    }
    fn field(&mut self, owner: &str, name: &str, descriptor: &str) -> Result<u16> {
        let class = self.class(owner)?;
        let name = self.utf8(name)?;
        let descriptor = self.utf8(descriptor)?;
        let pair = self.add(Constant::NameType(name, descriptor))?;
        self.add(Constant::Field(class, pair))
    }
    fn write(&self, out: &mut Vec<u8>) {
        u2(out, (self.entries.len() + 1) as u16);
        for entry in &self.entries {
            match entry {
                Constant::Utf8(value) => {
                    out.push(1);
                    u2(out, value.len() as u16);
                    out.extend(value);
                }
                Constant::Integer(value) => {
                    out.push(3);
                    out.extend(value.to_be_bytes());
                }
                Constant::Float(value) => {
                    out.push(4);
                    out.extend(value.to_be_bytes());
                }
                Constant::Double(value) => {
                    out.push(6);
                    out.extend(value.to_be_bytes());
                }
                Constant::Long(value) => {
                    out.push(5);
                    out.extend(value.to_be_bytes());
                }
                Constant::Reserved => {}
                Constant::Class(index) => {
                    out.push(7);
                    u2(out, *index);
                }
                Constant::String(index) => {
                    out.push(8);
                    u2(out, *index);
                }
                Constant::Field(a, b) => {
                    out.push(9);
                    u2(out, *a);
                    u2(out, *b);
                }
                Constant::InterfaceMethod(a, b) => {
                    out.push(11);
                    u2(out, *a);
                    u2(out, *b);
                }
                Constant::Method(a, b) => {
                    out.push(10);
                    u2(out, *a);
                    u2(out, *b);
                }
                Constant::NameType(a, b) => {
                    out.push(12);
                    u2(out, *a);
                    u2(out, *b);
                }
            }
        }
    }
}
struct Code<'a> {
    coroutine: bool,
    suspension: Option<suspend::State>,
    inline_markers: bool,
    pool: &'a mut Pool,
    functions: &'a [crate::check::Function],
    owner: &'a str,
    bytes: Vec<u8>,
    labels: Vec<Option<usize>>,
    branches: Vec<(usize, usize)>,
    loops: Vec<(usize, usize, usize)>,
    loop_finally_depths: Vec<usize>,
    loop_names: Vec<Option<String>>,
    pending_loop_name: Option<String>,
    finalizers: Vec<FinallyFrame>,
    exceptions: Vec<ExceptionHandler>,
    temporary_count: u16,
    temporary_patches: Vec<(usize, u16)>,
    jump_cleanups: Vec<JumpCleanup>,
    max_stack: usize,
    lambdas: &'a [crate::check::LambdaDecl],
    inline_local_maps: Vec<Vec<u16>>,
    inline_returns: Vec<(String, usize, usize)>,
    in_lambda: bool,
}
#[derive(Clone)]
struct FinallyFrame {
    body: FinallyBody,
    exclusions: Rc<RefCell<Vec<(usize, usize)>>>,
    local_maps: Vec<Vec<u16>>,
    inline_returns: Vec<(String, usize, usize)>,
    loops: Vec<(usize, usize, usize)>,
    loop_depths: Vec<usize>,
    loop_names: Vec<Option<String>>,
}
#[derive(Clone)]
enum FinallyBody {
    Source(Vec<Statement>),
    Compiled {
        expansion: Rc<inline::InlineExpansion>,
        handler: usize,
        start: usize,
        end: usize,
    },
}
struct ExceptionHandler {
    start: usize,
    end: usize,
    handler: usize,
    catch_type: u16,
}
fn terminal_block(body: &[Statement]) -> bool {
    match body.last() {
        Some(
            Statement::Return(_)
            | Statement::NonLocalReturn(_)
            | Statement::TargetReturn { .. }
            | Statement::ThrowValue(_)
            | Statement::ThrowException { .. }
            | Statement::Break
            | Statement::Continue
            | Statement::BreakLabel(_)
            | Statement::ContinueLabel(_),
        ) => true,
        Some(Statement::Expression(value)) => terminal_value(value),
        Some(Statement::If(_, yes, no)) => terminal_block(yes) && terminal_block(no),
        Some(Statement::Labeled { body, .. }) => terminal_block(body),
        _ => false,
    }
}
fn terminal_value(value: &Value) -> bool {
    match &value.kind {
        ValueKind::Abrupt(body) => terminal_block(body),
        ValueKind::Let { body, .. } => terminal_value(body),
        ValueKind::Block(body, result) => terminal_block(body) || terminal_value(result),
        ValueKind::Try {
            body,
            result,
            catches,
            finally,
            ..
        } => {
            terminal_block(finally)
                || ((terminal_block(body) || terminal_value(result))
                    && catches
                        .iter()
                        .all(|catch| terminal_block(&catch.body) || terminal_value(&catch.result)))
        }
        ValueKind::If(_, yes, no) => terminal_value(yes) && terminal_value(no),
        _ => false,
    }
}
impl Code<'_> {
    fn captured_field(
        &mut self,
        owner: &str,
        name: &str,
        ty: &Type,
        is_static: bool,
        store: bool,
    ) -> Result<bool> {
        if !self.in_lambda
            || is_static
                && self
                    .pool
                    .exposed_static_fields
                    .contains(&(owner.into(), name.into()))
            || matches!(name, "Companion" | "INSTANCE")
            || !(owner == self.owner || owner.starts_with(&format!("{}$", self.owner)))
            || self.lambdas.iter().any(|lambda| lambda.owner == owner)
        {
            return Ok(false);
        }
        let descriptor = format!(
            "({}{}){}",
            if is_static {
                String::new()
            } else {
                format!("L{owner};")
            },
            if store {
                ty.descriptor()
            } else {
                String::new()
            },
            if store { "V".into() } else { ty.descriptor() }
        );
        self.method_reference(
            0xb8,
            owner,
            &format!("access${}${name}$p", if store { "set" } else { "get" }),
            &descriptor,
        )?;
        Ok(true)
    }
    fn temporary_access(&mut self, opcode: u8, index: u16) {
        self.bytes.push(opcode);
        self.temporary_patches.push((self.bytes.len(), index));
        self.bytes.push(0);
    }
    fn return_with_finalizers(&mut self, ty: &Type) -> Result<()> {
        self.preserve_across_finalizers(ty, 0)?;
        self.bytes.push(return_opcode(ty));
        Ok(())
    }
    fn preserve_across_finalizers(&mut self, ty: &Type, depth: usize) -> Result<()> {
        if self.finalizers.len() == depth {
            return Ok(());
        }
        if suspend_regions::preserve(self, ty, depth)? {
            return Ok(());
        }
        let temporary = self.temporary_count;
        if ty.base() != &Type::Unit {
            self.temporary_count += ty.slots() as u16;
            self.temporary_access(store_opcode(ty), temporary);
        }
        self.emit_finalizers(depth)?;
        if ty.base() != &Type::Unit {
            self.temporary_access(load_opcode(ty), temporary);
        }
        Ok(())
    }
    fn push_loop(&mut self, next: usize, end: usize, name: Option<String>) {
        self.loops.push((next, end, self.bytes.len()));
        self.loop_finally_depths.push(self.finalizers.len());
        self.loop_names.push(name);
    }
    fn pop_loop(&mut self) {
        self.loops.pop();
        self.loop_finally_depths.pop();
        self.loop_names.pop();
    }
    fn finally_marker(&mut self, name: &str, depth: usize) -> Result<()> {
        if self.inline_markers {
            self.integer(
                i32::try_from(depth)
                    .map_err(|_| failure("Finally depth exceeds JVM integer range"))?,
            )?;
            self.method_reference(0xb8, "kotlin/jvm/internal/InlineMarker", name, "(I)V")?;
        }
        Ok(())
    }
    fn emit_finalizers(&mut self, depth: usize) -> Result<()> {
        let saved = self.finalizers.clone();
        for index in (depth..saved.len()).rev() {
            self.finalizers.truncate(index);
            let start = self.bytes.len();
            let local_maps =
                std::mem::replace(&mut self.inline_local_maps, saved[index].local_maps.clone());
            let inline_returns = std::mem::replace(
                &mut self.inline_returns,
                saved[index].inline_returns.clone(),
            );
            let loops = std::mem::replace(&mut self.loops, saved[index].loops.clone());
            let loop_depths = std::mem::replace(
                &mut self.loop_finally_depths,
                saved[index].loop_depths.clone(),
            );
            let loop_names =
                std::mem::replace(&mut self.loop_names, saved[index].loop_names.clone());
            match &saved[index].body {
                FinallyBody::Source(body) => {
                    self.finally_marker("finallyStart", index + 1)?;
                    self.block(body)?;
                    self.finally_marker("finallyEnd", index + 1)?;
                }
                FinallyBody::Compiled {
                    expansion,
                    start,
                    end,
                    ..
                } => {
                    self.emit_inline_region(expansion, *start, *end)?;
                }
            }
            self.inline_local_maps = local_maps;
            self.inline_returns = inline_returns;
            self.loops = loops;
            self.loop_finally_depths = loop_depths;
            self.loop_names = loop_names;
            for frame in &saved[index..] {
                frame
                    .exclusions
                    .borrow_mut()
                    .push((start, self.bytes.len()));
            }
        }
        self.finalizers = saved;
        self.max_stack += 2;
        Ok(())
    }
    fn abrupt_value(&mut self, body: &[Statement]) -> Result<()> {
        let Some((jump, prefix)) = body.split_last() else {
            return Ok(());
        };
        let (label, is_continue) = match jump {
            Statement::Break => (None, false),
            Statement::Continue => (None, true),
            Statement::BreakLabel(label) => (Some(label.as_str()), false),
            Statement::ContinueLabel(label) => (Some(label.as_str()), true),
            _ => return self.block(body),
        };
        self.block(prefix)?;
        self.loop_exit(label, is_continue, true)
    }

    fn loop_exit(
        &mut self,
        label: Option<&str>,
        is_continue: bool,
        expression: bool,
    ) -> Result<()> {
        let index = if let Some(label) = label {
            self.loop_names
                .iter()
                .rposition(|name| name.as_deref() == Some(label))
        } else {
            self.loops.len().checked_sub(1)
        }
        .ok_or_else(|| failure("Loop control requires an enclosing matching loop"))?;
        if expression {
            let start = self.bytes.len();
            let end = start + self.max_stack.max(1);
            self.bytes.resize(end, 0);
            self.jump_cleanups.push(JumpCleanup {
                start,
                end,
                loop_entry: self.loops[index].2,
            });
        }
        self.emit_finalizers(self.loop_finally_depths[index])?;
        self.branch(
            0xa7,
            if is_continue {
                self.loops[index].0
            } else {
                self.loops[index].1
            },
        );
        Ok(())
    }
    fn protected_ranges(
        &mut self,
        start: usize,
        end: usize,
        handler: usize,
        catch_type: u16,
        exclusions: &Rc<RefCell<Vec<(usize, usize)>>>,
    ) {
        let mut cursor = start;
        let mut gaps = exclusions.borrow().clone();
        gaps.sort_unstable();
        for (a, b) in gaps {
            if a >= end || b <= cursor {
                continue;
            }
            if cursor < a {
                self.exceptions.push(ExceptionHandler {
                    start: cursor,
                    end: a.min(end),
                    handler,
                    catch_type,
                });
            }
            cursor = cursor.max(b);
        }
        if cursor < end {
            self.exceptions.push(ExceptionHandler {
                start: cursor,
                end,
                handler,
                catch_type,
            });
        }
    }
    fn adapt_value(&mut self, from: &Type, to: &Type) -> Result<()> {
        if self.adapt_value_class(from, to)? {
            return Ok(());
        }
        if from.base() == &Type::Unit {
            if to.base() != &Type::Unit {
                if !to.is_reference() {
                    return Err(failure("Cannot adapt Unit to a primitive JVM value"));
                }
                self.field_reference(0xb2, "kotlin/Unit", "INSTANCE", "Lkotlin/Unit;")?;
            }
        } else if to.base() == &Type::Unit {
            self.bytes.push(if from.slots() == 2 { 0x58 } else { 0x57 });
        } else if from.is_reference() && !to.is_reference() {
            self.generic_result(to)?;
        } else if !from.is_reference() && to.is_reference() {
            self.box_value(from)?;
            let target = reference_class(to)?;
            if target != "java/lang/Object" && target != boxed_owner(from) {
                self.class_reference(0xc0, &target)?;
            }
        } else if from.is_reference() && to.is_reference() && from.descriptor() != to.descriptor() {
            let target = reference_class(to)?;
            if target != "java/lang/Object" {
                self.class_reference(0xc0, &target)?;
            }
        } else if from.descriptor() != to.descriptor() {
            return Err(failure("Unsupported JVM primitive adaptation"));
        }
        Ok(())
    }
    fn adapt_value_class(&mut self, from: &Type, to: &Type) -> Result<bool> {
        fn nominal(ty: &Type) -> Option<(&str, bool)> {
            match ty.base() {
                Type::Java(owner) => Some((owner, false)),
                Type::Nullable(inner) => match inner.base() {
                    Type::Java(owner) => Some((owner, true)),
                    _ => None,
                },
                _ => None,
            }
        }
        if let Some((owner, nullable)) = nominal(from) {
            if let Some(info) = self.pool.value_classes.get(owner).cloned() {
                let physical = info.physical(owner, nullable);
                if physical.descriptor() == to.descriptor() && from.descriptor() != to.descriptor()
                {
                    let done = nullable.then(|| self.label());
                    if let Some(done) = done {
                        self.bytes.push(0x59);
                        self.branch(0xc6, done);
                    }
                    self.method_reference(
                        0xb6,
                        owner,
                        "unbox-impl",
                        &format!("(){}", info.carrier.descriptor()),
                    )?;
                    if let Some(done) = done {
                        self.mark(done);
                        self.class_reference(0xc0, &reference_class(to)?)?;
                    }
                    return Ok(true);
                }
            }
        }
        if let Some((owner, nullable)) = nominal(to) {
            if let Some(info) = self.pool.value_classes.get(owner).cloned() {
                let physical = info.physical(owner, nullable);
                if physical.descriptor() == from.descriptor()
                    && from.descriptor() != to.descriptor()
                {
                    let done = nullable.then(|| self.label());
                    if let Some(done) = done {
                        self.bytes.push(0x59);
                        self.branch(0xc6, done);
                    }
                    self.method_reference(
                        0xb8,
                        owner,
                        "box-impl",
                        &format!("({})L{owner};", info.carrier.descriptor()),
                    )?;
                    if let Some(done) = done {
                        self.mark(done);
                        self.class_reference(0xc0, &reference_class(to)?)?;
                    }
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
    fn storage_field(&mut self, opcode: u8, owner: &str, name: &str, logical: &Type) -> Result<()> {
        let physical = crate::value_abi::physical(logical, &self.pool.value_classes);
        self.max_stack = self.max_stack.max(4 + physical.slots() + logical.slots());
        if opcode == 0xb5 || opcode == 0xb3 {
            self.adapt_value(logical, &physical)?;
        }
        self.field_reference(opcode, owner, name, &physical.descriptor())?;
        if opcode == 0xb4 || opcode == 0xb2 {
            self.adapt_value(&physical, logical)?;
        }
        Ok(())
    }
    fn call_arguments(&mut self, args: &[Value], params: &[Type]) -> Result<()> {
        if args.len() != params.len() {
            return Err(failure("JVM invocation argument count mismatch"));
        }
        let mut slots = 0;
        for (arg, param) in args.iter().zip(params) {
            self.max_stack = self.max_stack.max(slots + arg.stack() + 2);
            self.value(arg)?;
            self.adapt_value(&arg.ty, param)?;
            slots += param.slots();
        }
        self.max_stack = self.max_stack.max(slots);
        Ok(())
    }
    fn receiver_arguments(&mut self, args: &[Value], params: &[Type]) -> Result<()> {
        let (receiver, args) = args
            .split_first()
            .ok_or_else(|| failure("Instance call requires a receiver"))?;
        self.value(receiver)?;
        if receiver.ty.is_reference() {
            self.class_reference(0xc0, &reference_class(&receiver.ty)?)?;
        } else {
            self.box_value(&receiver.ty)?;
        }
        self.call_arguments(args, params)?;
        self.max_stack += 1;
        Ok(())
    }
    fn box_value(&mut self, ty: &Type) -> Result<()> {
        if ty.base() == &Type::Unit {
            return self.field_reference(0xb2, "kotlin/Unit", "INSTANCE", "Lkotlin/Unit;");
        }
        if self.coroutine {
            let suffix = match ty.base() {
                Type::Int => "Int",
                Type::Long => "Long",
                Type::Byte => "Byte",
                Type::Short => "Short",
                Type::Char => "Char",
                Type::Boolean => "Boolean",
                Type::Float => "Float",
                Type::Double => "Double",
                _ => return Err(failure("Unsupported coroutine primitive boxing type")),
            };
            return self.method_reference(
                0xb8,
                "kotlin/coroutines/jvm/internal/Boxing",
                &format!("box{suffix}"),
                &format!("({}){}", ty.descriptor(), boxed_descriptor(ty)),
            );
        }
        self.method_reference(
            0xb8,
            boxed_owner(ty),
            "valueOf",
            &format!("({}){}", ty.descriptor(), boxed_descriptor(ty)),
        )
    }
    fn unbox_value(&mut self, ty: &Type) -> Result<()> {
        if ty.base() == &Type::Unit {
            self.bytes.push(0x57);
            return Ok(());
        }
        let name = match ty {
            Type::Int => "intValue",
            Type::Long => "longValue",
            Type::Float => "floatValue",
            Type::Double => "doubleValue",
            Type::Byte => "byteValue",
            Type::Short => "shortValue",
            Type::Char => "charValue",
            Type::Boolean => "booleanValue",
            _ => return Err(failure("Unsupported primitive unboxing")),
        };
        self.method_reference(
            0xb6,
            boxed_owner(ty),
            name,
            &format!("(){}", ty.descriptor()),
        )
    }
    fn generic_result(&mut self, ty: &Type) -> Result<()> {
        let ty = ty.base();
        if ty.is_reference() {
            return self.class_reference(0xc0, &reference_class(ty)?);
        }
        let numeric = matches!(
            ty,
            Type::Int | Type::Long | Type::Float | Type::Double | Type::Byte | Type::Short
        );
        let owner = if numeric {
            "java/lang/Number"
        } else {
            boxed_owner(ty)
        };
        self.class_reference(0xc0, owner)?;
        if numeric {
            let name = match ty {
                Type::Int => "intValue",
                Type::Long => "longValue",
                Type::Float => "floatValue",
                Type::Double => "doubleValue",
                Type::Byte => "byteValue",
                Type::Short => "shortValue",
                _ => unreachable!(),
            };
            self.method_reference(0xb6, owner, name, &format!("(){}", ty.descriptor()))
        } else {
            self.unbox_value(ty)
        }
    }
    fn allocate_array(&mut self, ty: &Type) -> Result<()> {
        match ty.base() {
            Type::Array(element) | Type::OutArray(element) => {
                self.class_reference(0xbd, &cast_class(element)?)
            }
            Type::StringArray => self.class_reference(0xbd, "java/lang/String"),
            _ => {
                self.bytes.extend([0xbc, primitive_array_type(ty)?]);
                Ok(())
            }
        }
    }
    fn try_value(&mut self, value: &Value) -> Result<()> {
        let ValueKind::Try {
            body,
            result,
            catches,
            finally,
            exception_slot,
            result_slot,
        } = &value.kind
        else {
            return Err(failure("Expected a checked try expression"));
        };
        let ty = &value.ty;
        let exception_slot = *exception_slot;
        let result_slot = *result_slot;
        let done = self.label();
        let exclusions = Rc::new(RefCell::new(Vec::new()));
        let depth = self.finalizers.len();
        if !finally.is_empty() {
            self.finalizers.push(FinallyFrame {
                body: FinallyBody::Source(finally.to_vec()),
                exclusions: exclusions.clone(),
                local_maps: self.inline_local_maps.clone(),
                inline_returns: self.inline_returns.clone(),
                loops: self.loops.clone(),
                loop_depths: self.loop_finally_depths.clone(),
                loop_names: self.loop_names.clone(),
            });
        }
        let start = self.bytes.len();
        self.bytes.push(0x00);
        self.block(body)?;
        let body_terminal = terminal_block(body) || terminal_value(result);
        if !terminal_block(body) {
            self.value(result)?;
        }
        if let Some(slot) = result_slot {
            if !body_terminal {
                self.bytes
                    .extend([store_opcode(ty), self.local_slot(slot)?]);
            }
        }
        let end = self.bytes.len();
        if !body_terminal {
            self.emit_finalizers(depth)?;
            self.branch(0xa7, done);
        }
        let mut catch_ranges = Vec::new();
        for catch in catches {
            let handler = self.bytes.len();
            let catch_type = self.pool.class(&catch.owner)?;
            self.protected_ranges(start, end, handler, catch_type, &exclusions);
            self.bytes.extend([0x3a, self.local_slot(catch.slot)?]);
            let catch_start = self.bytes.len();
            self.bytes.push(0x00);
            self.block(&catch.body)?;
            let catch_terminal = terminal_block(&catch.body) || terminal_value(&catch.result);
            if !terminal_block(&catch.body) {
                self.value(&catch.result)?;
            }
            if let Some(slot) = result_slot {
                if !catch_terminal {
                    self.bytes
                        .extend([store_opcode(ty), self.local_slot(slot)?]);
                }
            }
            catch_ranges.push((catch_start, self.bytes.len()));
            if !catch_terminal {
                self.emit_finalizers(depth)?;
                self.branch(0xa7, done);
            }
        }
        self.finalizers.truncate(depth);
        if !finally.is_empty() {
            let handler = self.bytes.len();
            self.protected_ranges(start, end, handler, 0, &exclusions);
            for (start, end) in catch_ranges {
                self.protected_ranges(start, end, handler, 0, &exclusions);
            }
            let exception_slot = self.local_slot(exception_slot)?;
            self.bytes.extend([0x3a, exception_slot]);
            self.finally_marker("finallyStart", depth + 1)?;
            self.block(finally)?;
            self.finally_marker("finallyEnd", depth + 1)?;
            self.bytes.extend([0x19, exception_slot, 0xbf]);
        }
        self.mark(done);
        if let Some(slot) = result_slot {
            let all_terminal = body_terminal
                && catches
                    .iter()
                    .all(|catch| terminal_block(&catch.body) || terminal_value(&catch.result));
            if !all_terminal && !terminal_block(finally) {
                self.bytes.extend([load_opcode(ty), self.local_slot(slot)?]);
                if ty.is_reference() {
                    self.class_reference(0xc0, &reference_class(ty)?)?;
                }
            }
        }
        Ok(())
    }
    fn boxed_value(&mut self, value: &Value) -> Result<()> {
        if value.ty.is_reference() {
            return self.value(value);
        }
        match &value.kind {
            ValueKind::If(condition, yes, no) => {
                let otherwise = self.label();
                let end = self.label();
                self.value(condition)?;
                self.branch(0x99, otherwise);
                self.boxed_value(yes)?;
                if !terminal_value(yes) {
                    self.branch(0xa7, end);
                }
                self.mark(otherwise);
                self.boxed_value(no)?;
                self.mark(end);
                return Ok(());
            }
            ValueKind::Let {
                slot,
                value: initializer,
                body,
            } => {
                self.value(initializer)?;
                self.bytes
                    .extend([store_opcode(&initializer.ty), self.local_slot(*slot)?]);
                return self.boxed_value(body);
            }
            ValueKind::Abrupt(body) => return self.abrupt_value(body),
            ValueKind::Unbox(asserted) => {
                if let ValueKind::RequireNotNull(operand) = &asserted.kind {
                    if self.erased_generic_value(operand)? {
                        self.bytes.push(0x59);
                        self.method_reference(
                            0xb8,
                            "kotlin/jvm/internal/Intrinsics",
                            "checkNotNull",
                            "(Ljava/lang/Object;)V",
                        )?;
                        return self.class_reference(0xc0, boxed_owner(&value.ty));
                    }
                }
            }
            _ => {}
        }
        if self.erased_generic_value(value)? {
            return self.class_reference(0xc0, boxed_owner(&value.ty));
        }
        self.value(value)?;
        self.box_value(&value.ty)
    }
    fn erased_generic_value(&mut self, value: &Value) -> Result<bool> {
        if let ValueKind::JavaField {
            descriptor: Some(descriptor),
            ..
        } = &value.kind
        {
            let physical = invocation_types(&format!("(){descriptor}"))?.1;
            if physical.is_reference() {
                self.value(&Value {
                    ty: physical,
                    kind: value.kind.clone(),
                })?;
                return Ok(true);
            }
        }
        let descriptor = match &value.kind {
            ValueKind::JavaCall { method, .. } | ValueKind::MemberCall { method, .. } => {
                Some(method.descriptor.as_str())
            }
            ValueKind::StaticCall { descriptor, .. } => Some(descriptor.as_str()),
            ValueKind::Call(id, _) => {
                let result = invocation_types(&self.functions[*id].descriptor())?.1;
                if result == Type::Java("java/lang/Object".into()) {
                    self.value(&Value {
                        ty: result,
                        kind: value.kind.clone(),
                    })?;
                    return Ok(true);
                }
                None
            }
            _ => None,
        };
        if let Some(descriptor) = descriptor {
            let result = invocation_types(descriptor)?.1;
            if result == Type::Java("java/lang/Object".into()) {
                self.value(&Value {
                    ty: result,
                    kind: value.kind.clone(),
                })?;
                return Ok(true);
            }
        }
        match &value.kind {
            ValueKind::ListGet(receiver, index) => {
                self.value(receiver)?;
                self.value(index)?;
                let method =
                    self.pool
                        .interface_method("java/util/List", "get", "(I)Ljava/lang/Object;")?;
                self.reference(0xb9, method);
                self.bytes.extend([2, 0]);
            }
            ValueKind::ListSet(receiver, index, element) => {
                self.value(receiver)?;
                self.value(index)?;
                self.value(element)?;
                if !element.ty.is_reference() {
                    self.box_value(&element.ty)?;
                }
                let method = self.pool.interface_method(
                    "java/util/List",
                    "set",
                    "(ILjava/lang/Object;)Ljava/lang/Object;",
                )?;
                self.reference(0xb9, method);
                self.bytes.extend([3, 0]);
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
    fn label(&mut self) -> usize {
        let id = self.labels.len();
        self.labels.push(None);
        id
    }
    fn mark(&mut self, label: usize) {
        self.labels[label] = Some(self.bytes.len());
    }
    fn branch(&mut self, opcode: u8, label: usize) {
        self.branches.push((self.bytes.len(), label));
        self.bytes.extend([opcode, 0, 0]);
    }
    fn reference(&mut self, opcode: u8, index: u16) {
        self.bytes.push(opcode);
        u2(&mut self.bytes, index);
    }
    fn method_reference(
        &mut self,
        opcode: u8,
        owner: &str,
        name: &str,
        descriptor: &str,
    ) -> Result<()> {
        let index = self.pool.method(owner, name, descriptor)?;
        self.reference(opcode, index);
        Ok(())
    }
    fn field_reference(
        &mut self,
        opcode: u8,
        owner: &str,
        name: &str,
        descriptor: &str,
    ) -> Result<()> {
        let index = self.pool.field(owner, name, descriptor)?;
        self.reference(opcode, index);
        Ok(())
    }
    fn class_reference(&mut self, opcode: u8, name: &str) -> Result<()> {
        let index = self.pool.class(name)?;
        self.reference(opcode, index);
        Ok(())
    }
    fn integer(&mut self, value: i32) -> Result<()> {
        if (-1..=5).contains(&value) {
            self.bytes.push((value + 3) as u8);
        } else if let Ok(value) = i8::try_from(value) {
            self.bytes.extend([0x10, value as u8]);
        } else if let Ok(value) = i16::try_from(value) {
            self.bytes.push(0x11);
            self.bytes.extend(value.to_be_bytes());
        } else {
            let index = self.pool.add(Constant::Integer(value))?;
            self.reference(0x13, index);
        }
        Ok(())
    }
    fn comparison(&mut self, opcode: u8) {
        let yes = self.label();
        let end = self.label();
        self.branch(opcode, yes);
        self.bytes.push(0x03);
        self.branch(0xa7, end);
        self.mark(yes);
        self.bytes.push(0x04);
        self.mark(end);
    }
    fn reified_marker(&mut self, ty: &Type, operation: i32) -> Result<bool> {
        let (parameter, nullable) = match ty.base() {
            Type::Parameter { name, .. } => (name, false),
            Type::Nullable(inner) => match inner.base() {
                Type::Parameter { name, .. } => (name, true),
                _ => return Ok(false),
            },
            _ => return Ok(false),
        };
        self.integer(operation)?;
        let name = if nullable {
            format!("{parameter}?")
        } else {
            parameter.clone()
        };
        let constant = self.pool.string(&name)?;
        self.reference(0x13, constant);
        self.method_reference(
            0xb8,
            "kotlin/jvm/internal/Intrinsics",
            "reifiedOperationMarker",
            "(ILjava/lang/String;)V",
        )?;
        self.max_stack = self.max_stack.max(4);
        Ok(true)
    }
    fn value(&mut self, value: &Value) -> Result<()> {
        if self.suspension.is_some() && suspend::suspension(value, self.functions) {
            return suspend::emit_value(self, value);
        }
        if !self.coroutine && suspend::suspension(value, self.functions) {
            return Err(
                Diagnostic::new(0, "Suspend calls require a suspend function context").with_kind(
                    crate::DiagnosticKind::InvalidKotlin,
                    "SUSPEND_CALL_CONTEXT_INVALID",
                ),
            );
        }
        self.max_stack = self.max_stack.max(value.stack());
        match &value.kind {
            ValueKind::ClassLiteral(ty) => {
                if self.reified_marker(ty, 4)? {
                    self.class_reference(0x13, "java/lang/Object")?;
                } else if ty.is_reference() || ty.base() == &Type::Unit {
                    let class = self.pool.class(&if ty.base() == &Type::Unit {
                        "kotlin/Unit".into()
                    } else {
                        reference_class(ty)?
                    })?;
                    self.reference(0x13, class);
                } else {
                    self.field_reference(0xb2, boxed_owner(ty), "TYPE", "Ljava/lang/Class;")?;
                }
            }

            ValueKind::SuperCall {
                interface,
                method,
                args,
            } => {
                let (params, result) = invocation_types(&method.descriptor)?;
                let (receiver, args) = args
                    .split_first()
                    .ok_or_else(|| failure("Super call requires a receiver"))?;
                self.value(receiver)?;
                self.call_arguments(args, &params)?;
                self.max_stack += 1;
                if *interface {
                    let reference = self.pool.interface_method(
                        &method.owner,
                        &method.name,
                        &method.descriptor,
                    )?;
                    self.reference(0xb7, reference);
                } else {
                    self.method_reference(0xb7, &method.owner, &method.name, &method.descriptor)?;
                }
                self.adapt_value(&result, &value.ty)?;
            }
            ValueKind::Block(body, result) => {
                self.block(body)?;
                if !terminal_block(body) {
                    self.value(result)?;
                }
            }
            ValueKind::Try { .. } => self.try_value(value)?,
            ValueKind::ArrayInitialize {
                array,
                size,
                initializer,
                array_slot,
                index_slot,
                initializer_slot,
            } => {
                let array_slot = self.local_slot(*array_slot)?;
                let index_slot = self.local_slot(*index_slot)?;
                let initializer_slot = self.local_slot(*initializer_slot)?;
                self.value(size)?;
                self.bytes.extend([0x36, index_slot]);
                self.value(initializer)?;
                self.bytes
                    .extend([0x3a, initializer_slot, 0x15, index_slot]);
                self.allocate_array(array)?;
                self.bytes
                    .extend([0x3a, array_slot, 0x03, 0x36, index_slot]);
                let head = self.label();
                let done = self.label();
                self.mark(head);
                self.bytes
                    .extend([0x15, index_slot, 0x19, array_slot, 0xbe]);
                self.branch(0xa2, done);
                self.bytes.extend([0x19, array_slot, 0x15, index_slot]);
                self.bytes
                    .extend([0x19, initializer_slot, 0x15, index_slot]);
                self.box_value(&Type::Int)?;
                let invoke = self.pool.interface_method(
                    "kotlin/jvm/functions/Function1",
                    "invoke",
                    "(Ljava/lang/Object;)Ljava/lang/Object;",
                )?;
                self.reference(0xb9, invoke);
                self.bytes.extend([2, 0]);
                if let Some(element) = array.primitive_array_element() {
                    self.generic_result(&element)?;
                }
                let store = array_store_opcode(array)?;
                self.bytes.extend([store, 0x84, index_slot, 1]);
                self.branch(0xa7, head);
                self.mark(done);
                self.bytes.extend([0x19, array_slot]);
                self.max_stack = self.max_stack.max(6 + initializer.stack());
            }
            ValueKind::CompiledInline {
                method,
                args,
                local_base,
                lambda_bases,
                reified_temp,
            } => {
                self.compiled_inline(
                    method,
                    args,
                    *local_base,
                    lambda_bases,
                    *reified_temp,
                    &value.ty,
                )?;
            }
            ValueKind::Lambda { owner, captures } => {
                let composable_key = self
                    .lambdas
                    .iter()
                    .find(|lambda| &lambda.owner == owner)
                    .and_then(|lambda| lambda.composable_key);
                if let Some(key) = composable_key {
                    let adapter = compose_lambdas::owner(owner);
                    if captures.is_empty() {
                        self.field_reference(
                            0xb2,
                            &adapter,
                            "INSTANCE",
                            "Lkotlin/jvm/functions/Function2;",
                        )?;
                    } else {
                        self.integer(key)?;
                        self.bytes.push(0x04);
                        self.class_reference(0xbb, &adapter)?;
                        self.bytes.push(0x59);
                        self.class_reference(0xbb, owner)?;
                        self.bytes.push(0x59);
                        for capture in captures {
                            self.value(capture)?;
                        }
                        self.max_stack = self.max_stack.max(
                            6 + captures
                                .iter()
                                .map(|capture| capture.ty.slots())
                                .sum::<usize>(),
                        );
                        self.method_reference(
                            0xb7,
                            owner,
                            "<init>",
                            &format!(
                                "({})V",
                                captures
                                    .iter()
                                    .map(|capture| capture.ty.descriptor())
                                    .collect::<String>(),
                            ),
                        )?;
                        self.method_reference(
                            0xb7,
                            &adapter,
                            "<init>",
                            "(Lkotlin/jvm/functions/Function1;)V",
                        )?;
                        self.method_reference(
                            0xb8,
                            crate::classpath::compose_abi::FACTORY,
                            "composableLambdaInstance",
                            "(IZLjava/lang/Object;)Landroidx/compose/runtime/internal/ComposableLambda;",
                        )?;
                        self.class_reference(0xc0, "kotlin/jvm/functions/Function2")?;
                    }
                    return Ok(());
                }
                self.class_reference(0xbb, owner)?;
                self.bytes.push(0x59);
                for capture in captures {
                    self.value(capture)?;
                }
                self.max_stack = self
                    .max_stack
                    .max(2 + captures.iter().map(|v| v.ty.slots()).sum::<usize>());
                self.method_reference(
                    0xb7,
                    owner,
                    "<init>",
                    &format!(
                        "({})V",
                        captures
                            .iter()
                            .map(|v| v.ty.descriptor())
                            .collect::<String>()
                    ),
                )?;
            }
            ValueKind::FunctionInvoke { function, args } => {
                let arity = match function.ty.base() {
                    Type::ComposableUnitFunction => 2,
                    Type::Function { params, .. } => params.len(),
                    Type::ReceiverFunction { params, .. } => params.len() + 1,
                    _ => return Err(failure("Expected a function type for invoke")),
                };
                if arity != args.len() || arity > 22 {
                    return Err(failure("Unsupported function invocation arity"));
                }
                self.value(function)?;
                for arg in args {
                    self.value(arg)?;
                    self.adapt_value(&arg.ty, &Type::Java("java/lang/Object".into()))?;
                }
                self.max_stack = self.max_stack.max(3 + args.len() * 2);
                let owner = format!("kotlin/jvm/functions/Function{arity}");
                let descriptor =
                    format!("({})Ljava/lang/Object;", "Ljava/lang/Object;".repeat(arity));
                let method = self.pool.interface_method(&owner, "invoke", &descriptor)?;
                self.reference(0xb9, method);
                self.bytes.extend([(args.len() + 1) as u8, 0]);
                self.adapt_value(&Type::Java("java/lang/Object".into()), &value.ty)?;
            }
            ValueKind::Double(bits) => {
                let constant = self.pool.add(Constant::Double(*bits))?;
                self.reference(0x14, constant);
            }
            ValueKind::Float(bits) => {
                let constant = self.pool.add(Constant::Float(*bits))?;
                self.reference(0x13, constant);
            }
            ValueKind::Box(inner) => self.boxed_value(inner)?,
            ValueKind::Unbox(inner) => {
                if let ValueKind::RequireNotNull(operand) = &inner.kind {
                    if self.erased_generic_value(operand)? {
                        self.bytes.push(0x59);
                        self.method_reference(
                            0xb8,
                            "kotlin/jvm/internal/Intrinsics",
                            "checkNotNull",
                            "(Ljava/lang/Object;)V",
                        )?;
                        self.generic_result(&value.ty)?;
                        return Ok(());
                    }
                }
                self.value(inner)?;
                self.unbox_value(&value.ty)?;
            }
            ValueKind::New {
                owner,
                descriptor,
                args,
            } => {
                self.class_reference(0xbb, owner)?;
                self.bytes.push(0x59);
                let (parameters, _) = invocation_types(descriptor)?;
                self.call_arguments(args, &parameters)?;
                self.max_stack += 2;
                self.method_reference(0xb7, owner, "<init>", descriptor)?;
            }
            ValueKind::JavaField {
                descriptor,
                owner,
                name,
                receiver,
            } => {
                if let Some(receiver) = receiver {
                    self.value(receiver)?;
                }
                if self.captured_field(owner, name, &value.ty, receiver.is_none(), false)? {
                    return Ok(());
                }
                if let Some(descriptor) = descriptor {
                    self.field_reference(
                        if receiver.is_some() { 0xb4 } else { 0xb2 },
                        owner,
                        name,
                        descriptor,
                    )?;
                    let physical = invocation_types(&format!("(){descriptor}"))?.1;
                    self.adapt_value(&physical, &value.ty)?;
                    return Ok(());
                }
                let object_cell = owner == "kotlin/jvm/internal/Ref$ObjectRef" && name == "element";
                self.field_reference(
                    if receiver.is_some() { 0xb4 } else { 0xb2 },
                    owner,
                    name,
                    &if object_cell {
                        "Ljava/lang/Object;".into()
                    } else {
                        value.ty.descriptor()
                    },
                )?;
                if object_cell {
                    self.adapt_value(&Type::Java("java/lang/Object".into()), &value.ty)?;
                }
            }
            ValueKind::ListFactory { mutable, elements } => {
                if elements.is_empty() && !mutable {
                    self.method_reference(
                        0xb8,
                        "kotlin/collections/CollectionsKt",
                        "emptyList",
                        "()Ljava/util/List;",
                    )?;
                } else if elements.len() == 1 && !mutable {
                    self.value(&elements[0])?;
                    if !elements[0].ty.is_reference() {
                        self.box_value(&elements[0].ty)?;
                    }
                    self.method_reference(
                        0xb8,
                        "kotlin/collections/CollectionsKt",
                        "listOf",
                        "(Ljava/lang/Object;)Ljava/util/List;",
                    )?;
                } else {
                    self.integer(elements.len() as i32)?;
                    let element_class = match value.ty.base() {
                        Type::List(element)
                        | Type::MutableList(element)
                        | Type::FlexibleList(element) => {
                            if element.is_reference() {
                                reference_class(element)?
                            } else {
                                boxed_owner(element).into()
                            }
                        }
                        _ => return Err(failure("Expected a list factory type")),
                    };
                    self.class_reference(0xbd, &element_class)?;
                    for (index, element) in elements.iter().enumerate() {
                        self.bytes.push(0x59);
                        self.integer(index as i32)?;
                        self.value(element)?;
                        if !element.ty.is_reference() {
                            self.box_value(&element.ty)?;
                        }
                        self.bytes.push(0x53);
                    }
                    self.method_reference(
                        0xb8,
                        "kotlin/collections/CollectionsKt",
                        if *mutable { "mutableListOf" } else { "listOf" },
                        "([Ljava/lang/Object;)Ljava/util/List;",
                    )?;
                }
            }
            ValueKind::Abrupt(body) => self.abrupt_value(body)?,
            ValueKind::DefaultCall(id, args, mask) => {
                self.max_stack = self
                    .max_stack
                    .max(2 + args.iter().map(|value| value.ty.slots()).sum::<usize>());
                let function = &self.functions[*id];
                let (params, result) = invocation_types(&function.descriptor())?;
                self.call_arguments(args, &params)?;
                self.integer(*mask as i32)?;
                self.bytes.push(0x01);
                let descriptor = function
                    .descriptor()
                    .replacen(')', "ILjava/lang/Object;)", 1);
                self.method_reference(
                    0xb8,
                    self.owner,
                    &format!("{}$default", function.jvm_name()),
                    &descriptor,
                )?;
                self.adapt_value(&result, &value.ty)?;
            }
            ValueKind::Unit => {}
            ValueKind::String(units) => {
                let constant = self.pool.string_units(units)?;
                self.reference(0x13, constant);
            }
            ValueKind::StringConcat(a, b) => {
                let class = self.pool.class("java/lang/StringBuilder")?;
                self.reference(0xbb, class);
                self.bytes.push(0x59);
                let constructor = self
                    .pool
                    .method("java/lang/StringBuilder", "<init>", "()V")?;
                self.reference(0xb7, constructor);
                for part in [a, b] {
                    self.value(part)?;
                    let descriptor = if part.ty.is_reference() {
                        if part.ty.base() == &Type::String {
                            "(Ljava/lang/String;)Ljava/lang/StringBuilder;"
                        } else {
                            "(Ljava/lang/Object;)Ljava/lang/StringBuilder;"
                        }
                    } else {
                        match part.ty.base() {
                            Type::Long => "(J)Ljava/lang/StringBuilder;",
                            Type::Float => "(F)Ljava/lang/StringBuilder;",
                            Type::Double => "(D)Ljava/lang/StringBuilder;",
                            Type::Char => "(C)Ljava/lang/StringBuilder;",
                            Type::Boolean => "(Z)Ljava/lang/StringBuilder;",
                            Type::Int | Type::Byte | Type::Short => "(I)Ljava/lang/StringBuilder;",
                            _ => return Err(failure("Unsupported string concatenation operand")),
                        }
                    };
                    let append =
                        self.pool
                            .method("java/lang/StringBuilder", "append", descriptor)?;
                    self.reference(0xb6, append);
                }
                let result = self.pool.method(
                    "java/lang/StringBuilder",
                    "toString",
                    "()Ljava/lang/String;",
                )?;
                self.reference(0xb6, result);
            }
            ValueKind::StringCall(method, args) => {
                for arg in args {
                    self.value(arg)?;
                }
                let (owner, name, descriptor, opcode) = match method {
                    StringMethod::Length => ("java/lang/String", "length", "()I", 0xb6),
                    StringMethod::IsEmpty => ("java/lang/String", "isEmpty", "()Z", 0xb6),
                    StringMethod::RemovePrefix => (
                        "kotlin/text/StringsKt",
                        "removePrefix",
                        "(Ljava/lang/String;Ljava/lang/CharSequence;)Ljava/lang/String;",
                        0xb8,
                    ),
                    StringMethod::StartsWith => (
                        "java/lang/String",
                        "startsWith",
                        "(Ljava/lang/String;)Z",
                        0xb6,
                    ),
                    StringMethod::EndsWith => (
                        "java/lang/String",
                        "endsWith",
                        "(Ljava/lang/String;)Z",
                        0xb6,
                    ),
                    StringMethod::Substring => (
                        "java/lang/String",
                        "substring",
                        "(I)Ljava/lang/String;",
                        0xb6,
                    ),
                    StringMethod::SubstringRange => (
                        "java/lang/String",
                        "substring",
                        "(II)Ljava/lang/String;",
                        0xb6,
                    ),
                    StringMethod::CompareTo => (
                        "java/lang/String",
                        "compareTo",
                        "(Ljava/lang/String;)I",
                        0xb6,
                    ),
                };
                let method = self.pool.method(owner, name, descriptor)?;
                self.reference(opcode, method);
            }
            ValueKind::JavaCall { method, args } => {
                let (params, result) = invocation_types(&method.descriptor)?;
                if method.access & 8 == 0 {
                    self.receiver_arguments(args, &params)?;
                } else {
                    self.call_arguments(args, &params)?;
                }
                if self.in_lambda
                    && method.access & 4 != 0
                    && package_name(&method.owner) != package_name(self.owner)
                {
                    self.method_reference(
                        0xb8,
                        self.owner,
                        &format!("access$protected${}", method.name),
                        &if method.access & 8 != 0 {
                            method.descriptor.clone()
                        } else {
                            format!("(L{};{}", self.owner, &method.descriptor[1..])
                        },
                    )?;
                    self.adapt_value(&result, &value.ty)?;
                    return Ok(());
                }
                if (self.in_lambda
                    || self.owner != method.owner
                        && (method.access & 8 == 0
                            || self.owner.starts_with(&format!("{}$", method.owner))))
                    && method.access & 2 != 0
                {
                    self.method_reference(
                        0xb8,
                        &method.owner,
                        &format!("access${}", method.name),
                        &if method.access & 8 != 0 {
                            method.descriptor.clone()
                        } else {
                            format!("(L{};{}", method.owner, &method.descriptor[1..])
                        },
                    )?;
                    self.adapt_value(&result, &value.ty)?;
                    return Ok(());
                }
                let opcode = if method.access & 8 != 0 { 0xb8 } else { 0xb6 };
                let constant = self
                    .pool
                    .method(&method.owner, &method.name, &method.descriptor)?;
                self.reference(opcode, constant);
                self.adapt_value(&result, &value.ty)?;
            }
            ValueKind::Let { slot, value, body } => {
                self.value(value)?;
                if value.ty.is_reference() {
                    self.class_reference(0xc0, &reference_class(&value.ty)?)?;
                }
                self.bytes
                    .extend([store_opcode(&value.ty), self.local_slot(*slot)?]);
                self.value(body)?;
            }
            ValueKind::NewArray(array_type, size) => {
                self.value(size)?;
                self.allocate_array(array_type)?;
            }
            ValueKind::Convert(target, value) => {
                self.value(value)?;
                match (value.ty.base(), target.base()) {
                    (Type::Int | Type::Byte | Type::Short | Type::Char, Type::Double) => {
                        self.bytes.push(0x87)
                    }
                    (Type::Long, Type::Double) => self.bytes.push(0x8a),
                    (Type::Float, Type::Double) => self.bytes.push(0x8d),
                    (Type::Double, Type::Int | Type::Byte | Type::Short | Type::Char) => {
                        self.bytes.push(0x8e)
                    }
                    (Type::Double, Type::Long) => self.bytes.push(0x8f),
                    (Type::Double, Type::Float) => self.bytes.push(0x90),
                    (Type::Long, Type::Float) => self.bytes.push(0x89),
                    (Type::Long, Type::Int | Type::Byte | Type::Short | Type::Char) => {
                        self.bytes.push(0x88)
                    }
                    (Type::Float, Type::Long) => self.bytes.push(0x8c),
                    (Type::Float, Type::Int | Type::Byte | Type::Short | Type::Char) => {
                        self.bytes.push(0x8b)
                    }
                    (Type::Int | Type::Byte | Type::Short | Type::Char, Type::Long) => {
                        self.bytes.push(0x85)
                    }
                    (Type::Int | Type::Byte | Type::Short | Type::Char, Type::Float) => {
                        self.bytes.push(0x86)
                    }
                    (from, to) if from == to => {}
                    (
                        Type::Int | Type::Byte | Type::Short | Type::Char,
                        Type::Int | Type::Byte | Type::Short | Type::Char,
                    ) => {}
                    _ => return Err(failure("Unsupported primitive conversion")),
                }
                match target.base() {
                    Type::Byte => self.bytes.push(0x91),
                    Type::Short => self.bytes.push(0x93),
                    Type::Char => self.bytes.push(0x92),
                    _ => {}
                }
            }
            ValueKind::StaticField { owner, name } => {
                if !self.captured_field(owner, name, &value.ty, true, false)? {
                    self.field_reference(0xb2, owner, name, &value.ty.descriptor())?;
                }
            }
            ValueKind::ObjectInstance(owner) => {
                self.field_reference(0xb2, owner, "INSTANCE", &format!("L{owner};"))?;
            }
            ValueKind::ThreadLocalGet(receiver, array_type) => {
                self.value(receiver)?;
                self.method_reference(
                    0xb6,
                    "java/lang/ThreadLocal",
                    "get",
                    "()Ljava/lang/Object;",
                )?;
                self.class_reference(0xc0, &array_type.descriptor())?;
            }
            ValueKind::ThreadLocalSet(receiver, value) => {
                self.value(receiver)?;
                self.value(value)?;
                self.method_reference(
                    0xb6,
                    "java/lang/ThreadLocal",
                    "set",
                    "(Ljava/lang/Object;)V",
                )?;
            }
            ValueKind::CopyOf(array, length) => {
                self.value(array)?;
                self.value(length)?;
                let array_type = array.ty.descriptor();
                self.method_reference(
                    0xb8,
                    "java/util/Arrays",
                    "copyOf",
                    &format!("({array_type}I){array_type}"),
                )?;
            }
            ValueKind::StaticCall {
                owner,
                name,
                descriptor,
                args,
            } => {
                let (params, result) = invocation_types(descriptor)?;
                self.call_arguments(args, &params)?;
                self.method_reference(0xb8, owner, name, descriptor)?;
                self.adapt_value(&result, &value.ty)?;
            }
            ValueKind::Increment { slot, prefix } | ValueKind::Decrement { slot, prefix } => {
                let slot = self.local_slot(*slot)?;
                let amount = if matches!(&value.kind, ValueKind::Decrement { .. }) {
                    255
                } else {
                    1
                };
                if *prefix {
                    self.bytes.extend([0x84, slot, amount]);
                }
                self.bytes.extend([0x15, slot]);
                if !*prefix {
                    self.bytes.extend([0x84, slot, amount]);
                }
            }
            ValueKind::CellIncrement { cell, prefix }
            | ValueKind::CellDecrement { cell, prefix } => {
                self.value(cell)?;
                self.bytes.push(0x59);
                self.field_reference(0xb4, "kotlin/jvm/internal/Ref$IntRef", "element", "I")?;
                let operation = if matches!(&value.kind, ValueKind::CellDecrement { .. }) {
                    0x64
                } else {
                    0x60
                };
                if *prefix {
                    self.bytes.extend([0x04, operation, 0x5a]);
                } else {
                    self.bytes.extend([0x5a, 0x04, operation]);
                }
                self.field_reference(0xb5, "kotlin/jvm/internal/Ref$IntRef", "element", "I")?;
            }
            ValueKind::TypeTest {
                value: operand,
                target,
                negated,
            } => {
                self.boxed_value(operand)?;
                if self.reified_marker(target, 3)? {
                    self.class_reference(0xc1, "java/lang/Object")?;
                } else if target.is_nullable() {
                    let null = self.label();
                    let done = self.label();
                    self.bytes.push(0x59);
                    self.branch(0xc6, null);
                    self.class_reference(0xc1, &cast_class(target)?)?;
                    self.branch(0xa7, done);
                    self.mark(null);
                    self.bytes.extend([0x57, 0x04]);
                    self.mark(done);
                } else {
                    self.class_reference(0xc1, &cast_class(target)?)?;
                }
                if *negated {
                    self.bytes.extend([0x04, 0x82]);
                }
            }
            ValueKind::Cast {
                value: operand,
                target,
                safe,
            } => {
                self.boxed_value(operand)?;
                if self.reified_marker(target, if *safe { 2 } else { 1 })? {
                    self.class_reference(0xc0, "java/lang/Object")?;
                    return Ok(());
                }
                let class = cast_class(target)?;
                if *safe {
                    let success = self.label();
                    let done = self.label();
                    self.bytes.push(0x59);
                    self.class_reference(0xc1, &class)?;
                    self.branch(0x9a, success);
                    self.bytes.extend([0x57, 0x01]);
                    self.branch(0xa7, done);
                    self.mark(success);
                    self.class_reference(0xc0, &class)?;
                    self.mark(done);
                } else {
                    if !target.is_nullable() && !matches!(target, Type::Platform(_)) {
                        self.bytes.push(0x59);
                        let message = self.pool.string(&format!(
                            "null cannot be cast to non-null type {}",
                            cast_type_name(target)
                        ))?;
                        self.reference(0x13, message);
                        self.method_reference(
                            0xb8,
                            "kotlin/jvm/internal/Intrinsics",
                            "checkNotNull",
                            "(Ljava/lang/Object;Ljava/lang/String;)V",
                        )?;
                        self.max_stack = self.max_stack.max(operand.stack() + 3);
                    }
                    self.class_reference(0xc0, &class)?;
                    if !target.is_reference() {
                        self.unbox_value(target)?;
                    }
                }
            }
            ValueKind::RequireNotNull(inner) => {
                self.value(inner)?;
                self.bytes.push(0x59);
                self.method_reference(
                    0xb8,
                    "kotlin/jvm/internal/Intrinsics",
                    "checkNotNull",
                    "(Ljava/lang/Object;)V",
                )?;
                self.class_reference(0xc0, &reference_class(&value.ty)?)?;
            }
            ValueKind::If(condition, yes, no) => {
                let otherwise = self.label();
                let end = self.label();
                self.value(condition)?;
                self.branch(0x99, otherwise);
                self.value(yes)?;
                if !terminal_value(yes) {
                    self.branch(0xa7, end);
                }
                self.mark(otherwise);
                self.value(no)?;
                self.mark(end);
            }
            ValueKind::IntToString(value) => {
                self.value(value)?;
                let method = self.pool.method(
                    "java/lang/String",
                    "valueOf",
                    match value.ty {
                        Type::Long => "(J)Ljava/lang/String;",
                        Type::Float => "(F)Ljava/lang/String;",
                        Type::Double => "(D)Ljava/lang/String;",
                        Type::Char => "(C)Ljava/lang/String;",
                        Type::Boolean => "(Z)Ljava/lang/String;",
                        _ => "(I)Ljava/lang/String;",
                    },
                )?;
                self.reference(0xb8, method);
            }
            ValueKind::CompanionArray { owner, name } => {
                let method = self.pool.method(
                    owner,
                    &format!("access$get{name}$p"),
                    "()[Ljava/lang/String;",
                )?;
                self.reference(0xb8, method);
            }
            ValueKind::MemberCall {
                method,
                interface,
                args,
            } => {
                let (params, result) = invocation_types(&method.descriptor)?;
                if method.access & 8 != 0 {
                    self.call_arguments(args, &params)?;
                    let reference = if *interface {
                        self.pool.static_interface_method(
                            &method.owner,
                            &method.name,
                            &method.descriptor,
                        )?
                    } else {
                        self.pool
                            .method(&method.owner, &method.name, &method.descriptor)?
                    };
                    self.reference(0xb8, reference);
                    self.adapt_value(&result, &value.ty)?;
                    return Ok(());
                }
                self.receiver_arguments(args, &params)?;
                if self.in_lambda
                    && method.access & 4 != 0
                    && package_name(&method.owner) != package_name(self.owner)
                {
                    self.method_reference(
                        0xb8,
                        self.owner,
                        &format!("access$protected${}", method.name),
                        &format!("(L{};{}", self.owner, &method.descriptor[1..]),
                    )?;
                    self.adapt_value(&result, &value.ty)?;
                    return Ok(());
                }
                if *interface {
                    let constant = self.pool.interface_method(
                        &method.owner,
                        &method.name,
                        &method.descriptor,
                    )?;
                    self.reference(0xb9, constant);
                    self.bytes.extend([
                        u8::try_from(1 + params.iter().map(Type::slots).sum::<usize>())
                            .map_err(|_| failure("Too many interface call arguments"))?,
                        0,
                    ]);
                } else if (self.in_lambda || self.owner != method.owner) && method.access & 2 != 0 {
                    self.method_reference(
                        0xb8,
                        &method.owner,
                        &format!("access${}", method.name),
                        &format!("(L{};{}", method.owner, &method.descriptor[1..]),
                    )?;
                } else {
                    let constant =
                        self.pool
                            .method(&method.owner, &method.name, &method.descriptor)?;
                    self.reference(if method.access & 2 != 0 { 0xb7 } else { 0xb6 }, constant);
                }
                self.adapt_value(&result, &value.ty)?;
            }
            ValueKind::NewIntArray(size) => {
                self.value(size)?;
                self.bytes.extend([0xbc, 10]);
            }
            ValueKind::CopyInto(args) => {
                for arg in args {
                    self.value(arg)?;
                }
                let method =
                    self.pool
                        .method("kotlin/collections/ArraysKt", "copyInto", "([I[IIII)[I")?;
                self.reference(0xb8, method);
            }
            ValueKind::NotNull(inner, message) => {
                self.value(inner)?;
                self.bytes.push(0x59);
                let check = if message.is_empty() {
                    self.pool.method(
                        "kotlin/jvm/internal/Intrinsics",
                        "checkNotNull",
                        "(Ljava/lang/Object;)V",
                    )?
                } else {
                    let message = self.pool.string(message)?;
                    self.reference(0x13, message);
                    self.pool.method(
                        "kotlin/jvm/internal/Intrinsics",
                        "checkNotNullExpressionValue",
                        "(Ljava/lang/Object;Ljava/lang/String;)V",
                    )?
                };
                self.reference(0xb8, check);
            }
            ValueKind::Int(n) => self.integer(*n)?,
            ValueKind::Long(n) => {
                if matches!(*n, 0 | 1) {
                    self.bytes.push(0x09 + *n as u8);
                } else {
                    let constant = self.pool.add(Constant::Long(*n))?;
                    self.reference(0x14, constant);
                }
            }
            ValueKind::Null => self.bytes.push(0x01),
            ValueKind::IsNull(inner) => {
                self.value(inner)?;
                self.comparison(0xc6);
            }
            ValueKind::ListSize(inner) => {
                self.value(inner)?;
                let method = self
                    .pool
                    .interface_method("java/util/List", "size", "()I")?;
                self.reference(0xb9, method);
                self.bytes.extend([1, 0]);
            }
            ValueKind::ListGet(..) | ValueKind::ListSet(..) => {
                self.erased_generic_value(value)?;
                self.generic_result(&value.ty)?;
            }
            ValueKind::Boolean(b) => self.bytes.push(if *b { 0x04 } else { 0x03 }),
            ValueKind::Field(name, receiver) => {
                self.value(receiver)?;
                let owner = match receiver.ty.base() {
                    Type::Java(owner) => owner.as_str(),
                    _ => self.owner,
                };
                if !self.captured_field(owner, name, &value.ty, false, false)? {
                    self.storage_field(0xb4, owner, name, &value.ty)?;
                }
            }
            ValueKind::Local(slot) => self
                .bytes
                .extend([load_opcode(&value.ty), self.local_slot(*slot)?]),
            ValueKind::Negate(inner) => {
                self.value(inner)?;
                self.bytes.push(if inner.ty == Type::Long {
                    0x75
                } else if inner.ty == Type::Double {
                    0x77
                } else if inner.ty == Type::Float {
                    0x76
                } else {
                    0x74
                });
            }
            ValueKind::Not(inner) => {
                self.value(inner)?;
                self.bytes.extend([0x04, 0x82]);
            }
            ValueKind::Length(inner) => {
                self.value(inner)?;
                if inner.ty.base() == &Type::String {
                    self.method_reference(0xb6, "java/lang/String", "length", "()I")?;
                } else {
                    self.bytes.push(0xbe);
                }
            }
            ValueKind::Index(array, index) => {
                self.value(array)?;
                self.value(index)?;
                if array.ty.base() == &Type::String {
                    self.method_reference(0xb6, "java/lang/String", "charAt", "(I)C")?;
                    return Ok(());
                }
                self.bytes.push(array_load_opcode(&array.ty)?);
                if matches!(array.ty.base(), Type::Array(_) | Type::OutArray(_)) {
                    self.generic_result(&value.ty)?;
                }
            }
            ValueKind::Compare(a, b) => {
                self.value(a)?;
                self.value(b)?;
                let method = self.pool.method("java/lang/Integer", "compare", "(II)I")?;
                self.reference(0xb8, method);
            }
            ValueKind::Call(id, args) => {
                let function = &self.functions[*id];
                let (params, result) = invocation_types(&function.descriptor())?;
                self.call_arguments(args, &params)?;
                let name = function.jvm_name().to_owned();
                let method = self
                    .pool
                    .method(self.owner, &name, &function.descriptor())?;
                self.reference(0xb8, method);
                self.adapt_value(&result, &value.ty)?;
            }
            ValueKind::Binary(op, a, b) if op == "&&" || op == "||" => {
                let short = self.label();
                let end = self.label();
                self.value(a)?;
                self.branch(if op == "&&" { 0x99 } else { 0x9a }, short);
                self.value(b)?;
                self.branch(0xa7, end);
                self.mark(short);
                self.bytes.push(if op == "&&" { 0x03 } else { 0x04 });
                self.mark(end);
            }
            ValueKind::Binary(op, a, b) if matches!(op.as_str(), "===" | "!==") => {
                self.boxed_value(a)?;
                self.boxed_value(b)?;
                self.comparison(if op == "===" { 0xa5 } else { 0xa6 });
                self.max_stack = self.max_stack.max(a.stack().max(2 + b.stack()));
            }
            ValueKind::Binary(op, a, b) if a.ty.base() == &Type::String => {
                self.value(a)?;
                self.value(b)?;
                let equal = self.pool.method(
                    "kotlin/jvm/internal/Intrinsics",
                    "areEqual",
                    "(Ljava/lang/Object;Ljava/lang/Object;)Z",
                )?;
                self.reference(0xb8, equal);
                if op == "!=" {
                    self.bytes.extend([0x04, 0x82]);
                } else if op != "==" {
                    return Err(failure("Unsupported string binary operation"));
                }
            }
            ValueKind::Binary(op, a, b) => {
                self.value(a)?;
                self.value(b)?;
                if matches!(a.ty, Type::Float | Type::Double) {
                    let double = a.ty == Type::Double;
                    let delta = u8::from(double);
                    match op.as_str() {
                        "+" => self.bytes.push(0x62 + delta),
                        "-" => self.bytes.push(0x66 + delta),
                        "*" => self.bytes.push(0x6a + delta),
                        "/" => self.bytes.push(0x6e + delta),
                        "%" => self.bytes.push(0x72 + delta),
                        "==" | "!=" | "<" | ">=" | ">" | "<=" => {
                            self.bytes.push(if matches!(op.as_str(), "<" | "<=") {
                                0x96 + 2 * delta
                            } else {
                                0x95 + 2 * delta
                            });
                            self.comparison(match op.as_str() {
                                "==" => 0x99,
                                "!=" => 0x9a,
                                "<" => 0x9b,
                                ">=" => 0x9c,
                                ">" => 0x9d,
                                _ => 0x9e,
                            });
                        }
                        _ => return Err(failure("Unsupported Float operation")),
                    }
                    return Ok(());
                }
                if a.ty == Type::Long {
                    match op.as_str() {
                        "+" => self.bytes.push(0x61),
                        "-" => self.bytes.push(0x65),
                        "*" => self.bytes.push(0x69),
                        "/" => self.bytes.push(0x6d),
                        "%" => self.bytes.push(0x71),
                        "shl" => self.bytes.push(0x79),
                        "shr" => self.bytes.push(0x7b),
                        "ushr" => self.bytes.push(0x7d),
                        "and" => self.bytes.push(0x7f),
                        "or" => self.bytes.push(0x81),
                        "xor" => self.bytes.push(0x83),
                        "==" | "!=" | "<" | ">=" | ">" | "<=" => {
                            self.bytes.push(0x94);
                            self.comparison(match op.as_str() {
                                "==" => 0x99,
                                "!=" => 0x9a,
                                "<" => 0x9b,
                                ">=" => 0x9c,
                                ">" => 0x9d,
                                _ => 0x9e,
                            });
                        }
                        _ => return Err(failure("Unsupported Long operation")),
                    }
                    return Ok(());
                }
                if a.ty.is_reference() || b.ty.is_reference() {
                    if !matches!(op.as_str(), "==" | "!=") {
                        return Err(failure("Unsupported reference operation"));
                    }
                    self.method_reference(
                        0xb8,
                        "kotlin/jvm/internal/Intrinsics",
                        "areEqual",
                        "(Ljava/lang/Object;Ljava/lang/Object;)Z",
                    )?;
                    if op == "!=" {
                        self.bytes.extend([0x04, 0x82]);
                    }
                    return Ok(());
                }
                match op.as_str() {
                    "+" => self.bytes.push(0x60),
                    "-" => self.bytes.push(0x64),
                    "*" => self.bytes.push(0x68),
                    "/" => self.bytes.push(0x6c),
                    "%" => self.bytes.push(0x70),
                    "shl" => self.bytes.push(0x78),
                    "shr" => self.bytes.push(0x7a),
                    "ushr" => self.bytes.push(0x7c),
                    "and" => self.bytes.push(0x7e),
                    "or" => self.bytes.push(0x80),
                    "xor" => self.bytes.push(0x82),
                    "==" => self.comparison(0x9f),
                    "!=" => self.comparison(0xa0),
                    "<" => self.comparison(0xa1),
                    ">=" => self.comparison(0xa2),
                    ">" => self.comparison(0xa3),
                    "<=" => self.comparison(0xa4),
                    _ => return Err(failure("Unsupported binary operation")),
                }
            }
        }
        Ok(())
    }
    fn block(&mut self, body: &[Statement]) -> Result<()> {
        for statement in body {
            match statement {
                Statement::JavaFieldStore {
                    owner,
                    name,
                    ty,
                    receiver,
                    value,
                } => {
                    let prefix = usize::from(receiver.is_some());
                    self.max_stack = self.max_stack.max(
                        receiver
                            .as_ref()
                            .map_or(0, Value::stack)
                            .max(prefix + value.stack()),
                    );
                    if let Some(receiver) = receiver {
                        self.value(receiver)?;
                    }
                    self.value(value)?;
                    if !self.captured_field(owner, name, ty, receiver.is_none(), true)? {
                        self.field_reference(
                            if receiver.is_some() { 0xb5 } else { 0xb3 },
                            owner,
                            name,
                            &ty.descriptor(),
                        )?;
                    }
                }
                Statement::FieldStore {
                    name,
                    receiver,
                    value,
                } => {
                    self.max_stack = self.max_stack.max(receiver.stack().max(1 + value.stack()));
                    self.value(receiver)?;
                    self.value(value)?;
                    let owner = match receiver.ty.base() {
                        Type::Java(owner) => owner.as_str(),
                        _ => self.owner,
                    };
                    if !self.captured_field(owner, name, &value.ty, false, true)? {
                        self.storage_field(0xb5, owner, name, &value.ty)?;
                    }
                }
                Statement::Store(slot, value) => {
                    self.value(value)?;
                    if value.ty.is_reference() {
                        self.class_reference(0xc0, &reference_class(&value.ty)?)?;
                    }
                    self.bytes
                        .extend([store_opcode(&value.ty), self.local_slot(*slot)?]);
                }
                Statement::Return(value) => {
                    if self.inline_return(value)? {
                        continue;
                    }
                    self.value(value)?;
                    if !terminal_value(value) {
                        self.return_with_finalizers(&value.ty)?;
                    }
                }
                Statement::TargetReturn { target, value } => {
                    if self.inline_return_to(value, Some(target))? {
                        continue;
                    }
                    let value = if self.coroutine {
                        suspend::boxed_return(value)
                    } else {
                        value.clone()
                    };
                    self.value(&value)?;
                    if !terminal_value(&value) {
                        self.return_with_finalizers(&value.ty)?;
                    }
                }
                Statement::NonLocalReturn(value) => {
                    self.value(value)?;
                    if !terminal_value(value) {
                        self.return_with_finalizers(&value.ty)?;
                    }
                }
                Statement::ThrowValue(value) => {
                    self.value(value)?;
                    self.bytes.push(0xbf);
                }
                Statement::ThrowException { owner, message } => {
                    self.max_stack = self
                        .max_stack
                        .max(2 + message.as_ref().map_or(0, Value::stack));
                    self.class_reference(0xbb, owner)?;
                    self.bytes.push(0x59);
                    if let Some(message) = message {
                        self.value(message)?;
                    }
                    self.method_reference(
                        0xb7,
                        owner,
                        "<init>",
                        if message.is_some() {
                            "(Ljava/lang/String;)V"
                        } else {
                            "()V"
                        },
                    )?;
                    self.bytes.push(0xbf);
                }
                Statement::IndexStore(array, index, value) => {
                    self.max_stack = self
                        .max_stack
                        .max(array.stack().max(1 + index.stack()).max(2 + value.stack()));
                    self.value(array)?;
                    self.value(index)?;
                    self.value(value)?;
                    if matches!(array.ty.base(), Type::Array(_) | Type::OutArray(_))
                        && !value.ty.is_reference()
                    {
                        self.box_value(&value.ty)?;
                    }
                    self.bytes.push(array_store_opcode(&array.ty)?);
                }
                Statement::Break => self.loop_exit(None, false, false)?,
                Statement::Continue => self.loop_exit(None, true, false)?,
                Statement::BreakLabel(label) => self.loop_exit(Some(label), false, false)?,
                Statement::ContinueLabel(label) => self.loop_exit(Some(label), true, false)?,
                Statement::Labeled { label, body } => {
                    let previous = self.pending_loop_name.replace(label.clone());
                    self.block(body)?;
                    self.pending_loop_name = previous;
                }
                Statement::ForUntil {
                    slot,
                    start,
                    end_slot,
                    end,
                    body,
                } => {
                    let loop_name = self.pending_loop_name.take();
                    let slot = self.local_slot(*slot)?;
                    let end_slot = self.local_slot(*end_slot)?;
                    self.value(start)?;
                    self.bytes.extend([0x36, slot]);
                    self.value(end)?;
                    self.bytes.extend([0x36, end_slot]);
                    let head = self.label();
                    let step = self.label();
                    let done = self.label();
                    self.mark(head);
                    self.bytes.extend([0x15, slot, 0x15, end_slot]);
                    self.max_stack = self.max_stack.max(2);
                    self.branch(0xa2, done);
                    self.push_loop(step, done, loop_name);
                    self.block(body)?;
                    self.pop_loop();
                    self.mark(step);
                    self.bytes.extend([0x84, slot, 1]);
                    self.branch(0xa7, head);
                    self.mark(done);
                }
                Statement::ForIterator {
                    slot,
                    iterable,
                    iterator_slot,
                    element,
                    body,
                } => {
                    let loop_name = self.pending_loop_name.take();
                    let slot = self.local_slot(*slot)?;
                    let iterator_slot = self.local_slot(*iterator_slot)?;
                    self.value(iterable)?;
                    let iterator = self.pool.interface_method(
                        "java/lang/Iterable",
                        "iterator",
                        "()Ljava/util/Iterator;",
                    )?;
                    self.reference(0xb9, iterator);
                    self.bytes.extend([1, 0]);
                    self.bytes.extend([0x3a, iterator_slot]);
                    let head = self.label();
                    let done = self.label();
                    self.mark(head);
                    self.bytes.extend([0x19, iterator_slot]);
                    let has_next =
                        self.pool
                            .interface_method("java/util/Iterator", "hasNext", "()Z")?;
                    self.reference(0xb9, has_next);
                    self.bytes.extend([1, 0]);
                    self.branch(0x99, done);
                    self.bytes.extend([0x19, iterator_slot]);
                    let next = self.pool.interface_method(
                        "java/util/Iterator",
                        "next",
                        "()Ljava/lang/Object;",
                    )?;
                    self.reference(0xb9, next);
                    self.bytes.extend([1, 0]);
                    self.generic_result(element)?;
                    self.bytes.extend([store_opcode(element), slot]);
                    self.push_loop(head, done, loop_name);
                    self.block(body)?;
                    self.pop_loop();
                    self.branch(0xa7, head);
                    self.mark(done);
                    self.max_stack = self.max_stack.max(element.slots());
                }
                Statement::ForEach {
                    slot,
                    iterable,
                    iterable_slot,
                    index_slot,
                    body,
                } => {
                    let loop_name = self.pending_loop_name.take();
                    let slot = self.local_slot(*slot)?;
                    let iterable_slot = self.local_slot(*iterable_slot)?;
                    let index_slot = self.local_slot(*index_slot)?;
                    let element = match iterable.ty.base() {
                        Type::String => Type::Char,
                        array if array.array_element().is_some() => array.array_element().unwrap(),
                        Type::List(element)
                        | Type::MutableList(element)
                        | Type::FlexibleList(element) => *element.clone(),
                        _ => return Err(failure("Unsupported for-loop iterable type")),
                    };
                    let list = matches!(
                        iterable.ty.base(),
                        Type::List(_) | Type::MutableList(_) | Type::FlexibleList(_)
                    );
                    self.value(iterable)?;
                    if list {
                        let method = self.pool.interface_method(
                            "java/util/List",
                            "iterator",
                            "()Ljava/util/Iterator;",
                        )?;
                        self.reference(0xb9, method);
                        self.bytes.extend([1, 0]);
                    }
                    self.bytes.extend([0x3a, iterable_slot]);
                    if !list {
                        self.bytes.extend([0x03, 0x36, index_slot]);
                    }
                    let head = self.label();
                    let step = self.label();
                    let done = self.label();
                    self.mark(head);
                    if list {
                        self.bytes.extend([0x19, iterable_slot]);
                        let has_next =
                            self.pool
                                .interface_method("java/util/Iterator", "hasNext", "()Z")?;
                        self.reference(0xb9, has_next);
                        self.bytes.extend([1, 0]);
                        self.branch(0x99, done);
                        self.bytes.extend([0x19, iterable_slot]);
                        let next = self.pool.interface_method(
                            "java/util/Iterator",
                            "next",
                            "()Ljava/lang/Object;",
                        )?;
                        self.reference(0xb9, next);
                        self.bytes.extend([1, 0]);
                        self.generic_result(&element)?;
                    } else {
                        self.bytes.extend([0x15, index_slot, 0x19, iterable_slot]);
                        if iterable.ty.base() == &Type::String {
                            self.method_reference(0xb6, "java/lang/String", "length", "()I")?;
                        } else {
                            self.bytes.push(0xbe);
                        }
                        self.branch(0xa2, done);
                        self.bytes.extend([0x19, iterable_slot, 0x15, index_slot]);
                        if iterable.ty.base() == &Type::String {
                            self.method_reference(0xb6, "java/lang/String", "charAt", "(I)C")?;
                        } else {
                            self.bytes.push(array_load_opcode(&iterable.ty)?);
                            if matches!(iterable.ty.base(), Type::Array(_) | Type::OutArray(_)) {
                                self.generic_result(&element)?;
                            }
                        }
                    }
                    self.bytes.extend([store_opcode(&element), slot]);
                    self.push_loop(step, done, loop_name);
                    self.block(body)?;
                    self.pop_loop();
                    self.mark(step);
                    if !list {
                        self.bytes.extend([0x84, index_slot, 1]);
                    }
                    self.branch(0xa7, head);
                    self.mark(done);
                    self.max_stack = self.max_stack.max(3);
                }
                Statement::Expression(value) => {
                    self.value(value)?;
                    if value.ty.base() != &Type::Unit && !terminal_value(value) {
                        self.bytes
                            .push(if value.ty.slots() == 2 { 0x58 } else { 0x57 });
                    }
                }
                Statement::If(cond, yes, no) => {
                    let otherwise = self.label();
                    let end = self.label();
                    self.value(cond)?;
                    self.branch(0x99, otherwise);
                    self.block(yes)?;
                    if !terminal_block(yes) {
                        self.branch(0xa7, end);
                    }
                    self.mark(otherwise);
                    self.block(no)?;
                    self.mark(end);
                }
                Statement::While(cond, body) => {
                    let loop_name = self.pending_loop_name.take();
                    let start = self.label();
                    let end = self.label();
                    self.mark(start);
                    self.value(cond)?;
                    self.branch(0x99, end);
                    self.push_loop(start, end, loop_name);
                    self.block(body)?;
                    self.pop_loop();
                    self.branch(0xa7, start);
                    self.mark(end);
                }
                Statement::DoWhile(cond, body) => {
                    let loop_name = self.pending_loop_name.take();
                    let start = self.label();
                    let condition = self.label();
                    let end = self.label();
                    self.mark(start);
                    self.push_loop(condition, end, loop_name);
                    self.block(body)?;
                    self.pop_loop();
                    self.mark(condition);
                    self.value(cond)?;
                    self.branch(0x9a, start);
                    self.mark(end);
                }
            }
        }
        Ok(())
    }
    fn into_simple(mut self, locals: u16, max_stack: u16) -> Result<SimpleCode> {
        for (position, index) in &self.temporary_patches {
            self.bytes[*position] = u8::try_from(locals + index)
                .map_err(|_| failure("Finally temporaries exceed current JVM local limit"))?;
        }
        let locals = locals
            .checked_add(self.temporary_count)
            .ok_or_else(|| failure("JVM local limit exceeded"))?;
        let exceptions = std::mem::take(&mut self.exceptions);
        let jump_cleanups = std::mem::take(&mut self.jump_cleanups);
        Ok(SimpleCode {
            jump_cleanups,
            bytes: self.finish()?,
            exceptions,
            locals,
            max_stack,
        })
    }
    fn finish(mut self) -> Result<Vec<u8>> {
        self.bytes.extend([0x01, 0xbf]);
        if self.bytes.len() > 65535 {
            return Err(failure("JVM method code size limit exceeded"));
        }
        for (position, label) in self.branches {
            let target = self.labels[label].ok_or_else(|| failure("Unresolved bytecode label"))?;
            let offset = i16::try_from(target as isize - position as isize)
                .map_err(|_| failure("Branch exceeds the currently supported 16-bit range"))?;
            self.bytes[position + 1..position + 3].copy_from_slice(&offset.to_be_bytes());
        }
        Ok(self.bytes)
    }
}
pub(crate) fn emit_with_bridges(
    module: &Module,
    owner: &str,
    file: &str,
    metadata: &crate::metadata::Metadata,
    bridges: &[crate::visibility::Bridge],
) -> Result<Vec<u8>> {
    let mut pool = Pool {
        value_classes: metadata.value_classes.clone(),
        ..Pool::default()
    };
    let class = pool.class(owner)?;
    let parent = pool.class("java/lang/Object")?;
    let source_name = pool.utf8("SourceFile")?;
    let source_file = pool.utf8(file)?;
    let mut methods = Vec::new();
    for (index, function) in module.functions.iter().enumerate() {
        if defaults::annotated(function, "JvmStatic") {
            return Err(
                Diagnostic::new(0, "JvmStatic requires an object or companion member").with_kind(
                    crate::DiagnosticKind::InvalidKotlin,
                    "JVM_STATIC_PLACEMENT_INVALID",
                ),
            );
        }
        if function.suspend_ {
            methods.push(suspend::method(&mut pool, module, owner, index)?);
            if function.private {
                methods.push(suspend::access_bridge(&mut pool, function, owner, index)?);
            }
            continue;
        }
        methods.extend(defaults::overloads(
            &mut pool,
            function,
            owner,
            true,
            if function.private { 0x001a } else { 0x0019 },
        )?);
        let mut code = Code {
            coroutine: false,
            suspension: None,
            inline_markers: function.inline,
            pool: &mut pool,
            functions: &module.functions,
            owner,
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
            lambdas: &module.lambdas,
            inline_local_maps: Vec::new(),
            inline_returns: Vec::new(),
            in_lambda: false,
            max_stack: 2,
        };
        if !function.private {
            for (slot, (name, ty)) in parameter_slots(&function.params, 0)
                .into_iter()
                .zip(&function.params)
            {
                if nonnull(ty) {
                    code.bytes.extend([0x19, slot as u8]);
                    let name = code.pool.string(if name.starts_with("$this$") {
                        "<this>"
                    } else {
                        name
                    })?;
                    code.reference(0x13, name);
                    let check = code.pool.method(
                        "kotlin/jvm/internal/Intrinsics",
                        "checkNotNullParameter",
                        "(Ljava/lang/Object;Ljava/lang/String;)V",
                    )?;
                    code.reference(0xb8, check);
                }
            }
        }
        code.block(&function.body)?;
        let max_stack = u16::try_from(code.max_stack)
            .map_err(|_| failure("JVM operand stack limit exceeded"))?;
        let completed = code.into_simple(function.locals, max_stack)?;
        let mut method = simple_method(
            &mut pool,
            (if function.private { 0x001a } else { 0x0019 })
                | if function.vararg { 0x80 } else { 0 },
            function.jvm_name(),
            &function.descriptor(),
            completed,
            generic_function(function).as_deref(),
            nonnull(function.physical_result()),
        )?;
        parameter_annotations(&mut pool, &mut method, &function.params)?;
        annotations::append_annotations(&mut pool, &mut method, &function.annotations)?;
        nullable_result(&mut pool, &mut method, function.physical_result())?;
        methods.push(method);
        if let Some(default) = defaults::function(
            &mut pool,
            &module.functions,
            function,
            owner,
            true,
            &module.lambdas,
        )? {
            methods.push(default);
        }
    }
    for bridge in bridges.iter().filter(|bridge| bridge.owner == owner) {
        methods.push(visibility_bridge(&mut pool, bridge)?);
    }
    let signatures = module
        .functions
        .iter()
        .map(|function| {
            (
                (function.jvm_name().into(), function.descriptor()),
                (
                    function.params.iter().map(|(_, ty)| ty.clone()).collect(),
                    function.physical_result().clone(),
                ),
            )
        })
        .collect();
    value_classes::bridges(&mut pool, owner, &mut methods, false, &signatures)?;
    let metadata = metadata_attribute(&mut pool, metadata)?;
    let mut fields = Vec::new();
    for constant in &module.constants {
        fields.extend(constant_field(&mut pool, constant)?);
    }
    for property in &module.properties {
        fields.extend(class_field(
            &mut pool,
            &property.name,
            &property.ty,
            0x0008
                | module
                    .exposed_fields
                    .get(&property.name)
                    .copied()
                    .unwrap_or(0x0002)
                | if property.mutable { 0 } else { 0x0010 },
        )?);
    }
    if !module.properties.is_empty() || !module.initializers.is_empty() {
        let mut code = Code {
            coroutine: false,
            suspension: None,
            inline_markers: false,
            pool: &mut pool,
            functions: &module.functions,
            owner,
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
            lambdas: &module.lambdas,
            inline_local_maps: Vec::new(),
            inline_returns: Vec::new(),
            in_lambda: false,
            max_stack: 2,
        };
        if module.initializers.is_empty() {
            for property in &module.properties {
                code.value(&property.value)?;
                code.field_reference(0xb3, owner, &property.name, &property.ty.descriptor())?;
            }
        } else {
            code.block(&module.initializers)?;
        }
        code.bytes.push(0xb1);
        let max_stack = code.max_stack as u16;
        let code = code.into_simple(module.locals, max_stack)?;
        methods.push(simple_method(
            &mut pool, 0x0008, "<clinit>", "()V", code, None, false,
        )?);
    }
    let mut out = Vec::new();
    u4(&mut out, 0xcafebabe);
    u2(&mut out, 0);
    frames::attach_missing_for_static_interfaces(&mut pool, &mut methods, owner)?;
    u2(&mut out, pool.class_version(49));
    defaults::unique_methods(&pool, &methods)?;
    pool.write(&mut out);
    u2(&mut out, 0x0031);
    u2(&mut out, class);
    u2(&mut out, parent);
    u2(&mut out, 0);
    u2(
        &mut out,
        (module.constants.len() + module.properties.len()) as u16,
    );
    out.extend(fields);
    u2(&mut out, methods.len() as u16);
    for method in methods {
        out.extend(method);
    }
    u2(&mut out, 2);
    u2(&mut out, source_name);
    u4(&mut out, 2);
    u2(&mut out, source_file);
    out.extend(metadata);
    Ok(out)
}

struct JumpCleanup {
    start: usize,
    end: usize,
    loop_entry: usize,
}

struct SimpleCode {
    jump_cleanups: Vec<JumpCleanup>,
    bytes: Vec<u8>,
    exceptions: Vec<ExceptionHandler>,
    max_stack: u16,
    locals: u16,
}

impl SimpleCode {
    fn new(max_stack: u16, locals: u16) -> Self {
        Self {
            jump_cleanups: Vec::new(),
            bytes: Vec::new(),
            exceptions: Vec::new(),
            max_stack,
            locals,
        }
    }

    fn reference(&mut self, opcode: u8, index: u16) {
        self.bytes.push(opcode);
        u2(&mut self.bytes, index);
    }

    fn integer(&mut self, value: usize) -> Result<()> {
        if value <= 5 {
            self.bytes.push(value as u8 + 3);
        } else if let Ok(value) = i8::try_from(value) {
            self.bytes.extend([0x10, value as u8]);
        } else {
            let value = i16::try_from(value)
                .map_err(|_| failure("Enum ordinal exceeds the supported range"))?;
            self.bytes.push(0x11);
            self.bytes.extend(value.to_be_bytes());
        }
        Ok(())
    }
}

fn simple_method(
    pool: &mut Pool,
    flags: u16,
    name: &str,
    descriptor: &str,
    mut code: SimpleCode,
    signature: Option<&str>,
    not_null: bool,
) -> Result<Vec<u8>> {
    if !code.jump_cleanups.is_empty() {
        frames::clean_jump_stacks(pool, &mut code, descriptor, flags & 8 != 0)?;
    }
    if code.bytes.len() > 65535 {
        return Err(failure("JVM method code size limit exceeded"));
    }
    if code.exceptions.len() > u16::MAX as usize {
        return Err(failure("JVM exception handler table limit exceeded"));
    }
    let mut method = Vec::new();
    u2(&mut method, flags);
    u2(&mut method, pool.utf8(name)?);
    u2(&mut method, pool.utf8(descriptor)?);
    u2(
        &mut method,
        1 + u16::from(signature.is_some()) + u16::from(not_null),
    );
    u2(&mut method, pool.utf8("Code")?);
    u4(
        &mut method,
        (12 + code.bytes.len() + 8 * code.exceptions.len()) as u32,
    );
    u2(&mut method, code.max_stack);
    u2(&mut method, code.locals);
    u4(&mut method, code.bytes.len() as u32);
    method.extend(code.bytes);
    u2(&mut method, code.exceptions.len() as u16);
    for entry in code.exceptions {
        u2(&mut method, entry.start as u16);
        u2(&mut method, entry.end as u16);
        u2(&mut method, entry.handler as u16);
        u2(&mut method, entry.catch_type);
    }
    u2(&mut method, 0);
    if let Some(signature) = signature {
        u2(&mut method, pool.utf8("Signature")?);
        u4(&mut method, 2);
        u2(&mut method, pool.utf8(signature)?);
    }
    if not_null {
        u2(&mut method, pool.utf8("RuntimeInvisibleAnnotations")?);
        u4(&mut method, 6);
        u2(&mut method, 1);
        u2(
            &mut method,
            pool.utf8("Lorg/jetbrains/annotations/NotNull;")?,
        );
        u2(&mut method, 0);
    }
    Ok(method)
}

fn checked_method(
    pool: &mut Pool,
    owner: &str,
    functions: &[crate::check::Function],
    function: &crate::check::Function,
    lambdas: &[crate::check::LambdaDecl],
    flags: u16,
) -> Result<Vec<u8>> {
    let flags = flags
        | if function
            .type_params
            .iter()
            .any(|parameter| parameter.reified)
        {
            0x1000
        } else {
            0
        };
    let is_static = flags & 8 != 0;
    let mut code = Code {
        coroutine: false,
        suspension: None,
        inline_markers: function.inline,
        pool,
        functions,
        owner,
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
        in_lambda: false,
        max_stack: 2,
    };
    if !function.private {
        for (slot, (name, ty)) in parameter_slots(&function.params, usize::from(!is_static))
            .into_iter()
            .zip(&function.params)
        {
            if nonnull(ty) {
                code.bytes.extend([0x19, slot as u8]);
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
    }
    code.block(&function.body)?;
    let max_stack = code.max_stack as u16;
    let code = code.into_simple(function.locals, max_stack)?;
    let mut method = simple_method(
        pool,
        flags,
        function.jvm_name(),
        &function.descriptor(),
        code,
        generic_function(function).as_deref(),
        nonnull(function.physical_result()),
    )?;
    parameter_annotations(pool, &mut method, &function.params)?;
    nullable_result(pool, &mut method, function.physical_result())?;
    frames::attach(
        pool,
        &mut method,
        owner,
        &function.params,
        function.locals,
        is_static,
    )?;
    Ok(method)
}

fn visibility_bridge(pool: &mut Pool, bridge: &crate::visibility::Bridge) -> Result<Vec<u8>> {
    use crate::visibility::BridgeTarget;
    let slots = bridge
        .params
        .iter()
        .map(|(_, ty)| ty.slots())
        .sum::<usize>();
    let mut code = SimpleCode::new((slots.max(bridge.result.slots()) + 1) as u16, slots as u16);
    for (slot, (_, ty)) in parameter_slots(&bridge.params, 0)
        .into_iter()
        .zip(&bridge.params)
    {
        code.bytes.extend([load_opcode(ty), slot as u8]);
    }
    match &bridge.target {
        BridgeTarget::Call {
            owner,
            name,
            descriptor,
        } => code.reference(0xb8, pool.method(owner, name, descriptor)?),
        BridgeTarget::FieldGet { owner, name, ty } => {
            code.reference(0xb2, pool.field(owner, name, &ty.descriptor())?)
        }
        BridgeTarget::FieldSet { owner, name, ty } => {
            code.reference(0xb3, pool.field(owner, name, &ty.descriptor())?)
        }
    }
    code.bytes.push(return_opcode(&bridge.result));
    simple_method(
        pool,
        0x1019,
        &bridge.name,
        &bridge.descriptor,
        code,
        None,
        false,
    )
}

fn private_method_bridge(
    pool: &mut Pool,
    owner: &str,
    function: &crate::check::Function,
    is_static: bool,
) -> Result<Vec<u8>> {
    let slots = usize::from(!is_static)
        + function
            .params
            .iter()
            .map(|(_, ty)| ty.slots())
            .sum::<usize>();
    let mut code = SimpleCode::new(slots.max(function.result.slots()) as u16, slots as u16);
    if !is_static {
        code.bytes.push(0x2a);
    }
    for (slot, (_, ty)) in parameter_slots(&function.params, usize::from(!is_static))
        .into_iter()
        .zip(&function.params)
    {
        code.bytes.extend([load_opcode(ty), slot as u8]);
    }
    code.reference(
        if is_static { 0xb8 } else { 0xb7 },
        pool.method(owner, function.jvm_name(), &function.descriptor())?,
    );
    code.bytes.push(return_opcode(&function.result));
    simple_method(
        pool,
        0x1008,
        &format!("access${}", function.jvm_name()),
        &if is_static {
            function.descriptor()
        } else {
            format!("(L{owner};{}", &function.descriptor()[1..])
        },
        code,
        None,
        false,
    )
}

fn classifier_signature(
    parameters: &[crate::syntax::TypeParameter],
    interface_bounds: &HashSet<String>,
    supertypes: &[Type],
    parent: &str,
    interfaces: &[String],
) -> Option<String> {
    if parameters.is_empty()
        && !supertypes
            .iter()
            .any(|t| matches!(t, Type::Parameterized { .. }))
    {
        return None;
    }
    let mut signature = String::new();
    if !parameters.is_empty() {
        signature.push('<');
        for parameter in parameters {
            signature.push_str(&parameter.name);
            signature.push(':');
            if interface_bounds.contains(&parameter.name) {
                signature.push(':');
            }
            signature.push_str(
                &parameter
                    .bounds
                    .first()
                    .map(generic_type)
                    .unwrap_or("Ljava/lang/Object;".into()),
            );
        }
        signature.push('>');
    }
    for owner in std::iter::once(parent).chain(interfaces.iter().map(String::as_str)) {
        signature.push_str(&supertypes.iter().find(|t| matches!(t.base(), Type::Java(name) | Type::Parameterized { name, .. } if name == owner)).map(generic_type).unwrap_or_else(|| format!("L{owner};")));
    }
    Some(signature)
}
fn signature_attribute(pool: &mut Pool, signature: &str) -> Result<Vec<u8>> {
    let mut attribute = Vec::new();
    u2(&mut attribute, pool.utf8("Signature")?);
    u4(&mut attribute, 2);
    u2(&mut attribute, pool.utf8(signature)?);
    Ok(attribute)
}
fn adapt_bridge_value(
    pool: &mut Pool,
    code: &mut SimpleCode,
    from: &Type,
    to: &Type,
) -> Result<()> {
    if from.descriptor() == to.descriptor() {
        return Ok(());
    }
    if from.is_reference() && to.is_reference() {
        code.reference(0xc0, pool.class(&reference_class(to)?)?);
    } else if from.is_reference() {
        let numeric = matches!(
            to,
            Type::Int | Type::Long | Type::Float | Type::Double | Type::Byte | Type::Short
        );
        let cast = if numeric {
            "java/lang/Number"
        } else {
            boxed_owner(to)
        };
        code.reference(0xc0, pool.class(cast)?);
        let name = match to {
            Type::Int => "intValue",
            Type::Long => "longValue",
            Type::Float => "floatValue",
            Type::Double => "doubleValue",
            Type::Byte => "byteValue",
            Type::Short => "shortValue",
            Type::Char => "charValue",
            Type::Boolean => "booleanValue",
            _ => return Err(failure("Unsupported generic bridge conversion")),
        };
        code.reference(
            0xb6,
            pool.method(cast, name, &format!("(){}", to.descriptor()))?,
        );
    } else if to.is_reference() {
        code.reference(
            0xb8,
            pool.method(
                boxed_owner(from),
                "valueOf",
                &format!("({}){}", from.descriptor(), boxed_descriptor(from)),
            )?,
        );
    } else {
        return Err(failure("Unsupported generic bridge primitive conversion"));
    }
    Ok(())
}

fn generic_override_bridge(
    pool: &mut Pool,
    owner: &str,
    bridge: &crate::check::GenericBridge,
) -> Result<Vec<u8>> {
    let (parameters, result) = invocation_types(&bridge.erased.descriptor)?;
    let slots = 1 + parameters.iter().map(Type::slots).sum::<usize>();
    let mut code = SimpleCode::new((slots + 8) as u16, slots as u16);
    code.bytes.push(0x2a);
    let mut slot = 1;
    for (from, to) in parameters.iter().zip(&bridge.target_params) {
        code.bytes.extend([load_opcode(from), slot as u8]);
        slot += from.slots();
        adapt_bridge_value(pool, &mut code, from, to)?;
    }
    let target = format!(
        "({}){}",
        bridge
            .target_params
            .iter()
            .map(Type::descriptor)
            .collect::<String>(),
        bridge.target_result.descriptor()
    );
    code.reference(0xb6, pool.method(owner, &bridge.erased.name, &target)?);
    adapt_bridge_value(pool, &mut code, &bridge.target_result, &result)?;
    code.bytes.push(return_opcode(&result));
    simple_method(
        pool,
        0x1041,
        &bridge.erased.name,
        &bridge.erased.descriptor,
        code,
        None,
        false,
    )
}

fn interface_default_function(
    pool: &mut Pool,
    owner: &str,
    function: &crate::check::Function,
    lambdas: &[crate::check::LambdaDecl],
) -> Result<Vec<u8>> {
    let mut code = Code {
        coroutine: false,
        suspension: None,
        inline_markers: false,
        pool,
        functions: &[],
        owner,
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
        in_lambda: false,
        max_stack: 2,
    };
    code.block(&function.body)?;
    let stack = code.max_stack as u16;
    let code = code.into_simple(function.locals, stack)?;
    let mut method = simple_method(
        pool,
        0x41 | if function.vararg { 0x80 } else { 0 },
        function.jvm_name(),
        &function.descriptor(),
        code,
        generic_function(function).as_deref(),
        nonnull(function.physical_result()),
    )?;
    parameter_annotations(pool, &mut method, &function.params)?;
    nullable_result(pool, &mut method, function.physical_result())?;
    frames::attach(
        pool,
        &mut method,
        owner,
        &function.params,
        function.locals,
        false,
    )?;
    Ok(method)
}

fn interface_bridge(pool: &mut Pool, bridge: &crate::classpath::JavaMethod) -> Result<Vec<u8>> {
    let (params, result) = invocation_types(&bridge.descriptor)?;
    let count = 1 + params.iter().map(Type::slots).sum::<usize>();
    let mut code = SimpleCode::new(count.max(result.slots()) as u16, count as u16);
    code.bytes.push(0x2a);
    let mut slot = 1;
    for ty in &params {
        code.bytes.extend([load_opcode(ty), slot as u8]);
        slot += ty.slots();
    }
    code.reference(
        0xb7,
        pool.interface_method(&bridge.owner, &bridge.name, &bridge.descriptor)?,
    );
    code.bytes.push(return_opcode(&result));
    let (mut params, mut result) = crate::check::class_method_types(bridge)?;
    if bridge
        .library
        .as_ref()
        .is_some_and(|library| library.suspend_)
    {
        params.push(Type::continuation(&result, crate::syntax::Variance::In));
        result = Type::Nullable(Box::new(Type::Java("java/lang/Object".into())));
    }
    let mut method = simple_method(
        pool,
        0x0041,
        &bridge.name,
        &bridge.descriptor,
        code,
        generic_method(
            &params
                .iter()
                .cloned()
                .map(|ty| (String::new(), ty))
                .collect::<Vec<_>>(),
            &result,
        )
        .as_deref(),
        nonnull(&result),
    )?;
    let params: Vec<_> = params.into_iter().map(|ty| (String::new(), ty)).collect();
    parameter_annotations(pool, &mut method, &params)?;
    nullable_result(pool, &mut method, &result)?;
    Ok(method)
}

fn protected_method_bridge(
    pool: &mut Pool,
    owner: &str,
    method: &crate::classpath::JavaMethod,
) -> Result<Vec<u8>> {
    let (params, result) = invocation_types(&method.descriptor)?;
    let is_static = method.access & 8 != 0;
    let mut slot = usize::from(!is_static);
    let slots = slot + params.iter().map(Type::slots).sum::<usize>();
    let mut code = SimpleCode::new(slots.max(result.slots()) as u16, slots as u16);
    if !is_static {
        code.bytes.push(0x2a);
    }
    for ty in params {
        code.bytes.extend([load_opcode(&ty), slot as u8]);
        slot += ty.slots();
    }
    code.reference(
        if is_static { 0xb8 } else { 0xb6 },
        pool.method(&method.owner, &method.name, &method.descriptor)?,
    );
    code.bytes.push(return_opcode(&result));
    simple_method(
        pool,
        0x1008,
        &format!("access$protected${}", method.name),
        &if is_static {
            method.descriptor.clone()
        } else {
            format!("(L{owner};{}", &method.descriptor[1..])
        },
        code,
        None,
        false,
    )
}

fn protected_lambda_calls(
    owner: &str,
    lambdas: &[crate::check::LambdaDecl],
) -> HashSet<(String, String, String)> {
    let mut calls = HashSet::new();
    for lambda in lambdas {
        if inline::contains_nonlocal(&lambda.function, lambdas, &lambda.owner) {
            continue;
        }
        let mut body = lambda.function.body.clone();
        crate::check::ir_walk::statements(
            &mut body,
            &lambda.owner,
            &mut |value: &mut Value, _: &str| {
                let method = match &value.kind {
                    ValueKind::JavaCall { method, .. } | ValueKind::MemberCall { method, .. } => {
                        method
                    }
                    _ => return,
                };
                if method.access & 4 != 0 && package_name(&method.owner) != package_name(owner) {
                    calls.insert((
                        method.owner.clone(),
                        method.name.clone(),
                        method.descriptor.clone(),
                    ));
                }
            },
        );
    }
    calls
}

fn field_bridges(
    pool: &mut Pool,
    owner: &str,
    name: &str,
    ty: &Type,
    is_static: bool,
    mutable: bool,
) -> Result<Vec<Vec<u8>>> {
    if crate::value_abi::physical(ty, &pool.value_classes).descriptor() != ty.descriptor() {
        return value_classes::storage_bridges(pool, owner, name, ty, is_static, mutable);
    }
    let mut methods = Vec::new();
    let receiver = if is_static {
        String::new()
    } else {
        format!("L{owner};")
    };
    let mut code = SimpleCode::new((ty.slots() + 1) as u16, u16::from(!is_static));
    if !is_static {
        code.bytes.push(0x2a);
    }
    code.reference(
        if is_static { 0xb2 } else { 0xb4 },
        pool.field(owner, name, &ty.descriptor())?,
    );
    code.bytes.push(return_opcode(ty));
    methods.push(simple_method(
        pool,
        0x1008,
        &format!("access$get${name}$p"),
        &format!("({receiver}){}", ty.descriptor()),
        code,
        None,
        false,
    )?);
    if mutable {
        let mut code = SimpleCode::new(
            (ty.slots() + 1) as u16,
            (usize::from(!is_static) + ty.slots()) as u16,
        );
        if !is_static {
            code.bytes.push(0x2a);
        }
        code.bytes.extend([load_opcode(ty), u8::from(!is_static)]);
        code.reference(
            if is_static { 0xb3 } else { 0xb5 },
            pool.field(owner, name, &ty.descriptor())?,
        );
        code.bytes.push(0xb1);
        methods.push(simple_method(
            pool,
            0x1008,
            &format!("access$set${name}$p"),
            &format!("({receiver}{})V", ty.descriptor()),
            code,
            None,
            false,
        )?);
    }
    Ok(methods)
}

pub fn emit_enum(decl: &EnumDecl, owner: &str, file: &str) -> Result<Vec<u8>> {
    if decl.entries.len() > 1024 {
        return Err(Diagnostic::new(
            decl.offset,
            "Enum exceeds the current 1024-entry limit",
        ));
    }
    let mut pool = Pool::default();
    let class = pool.class(owner)?;
    let parent = pool.class("java/lang/Enum")?;
    let descriptor = format!("L{owner};");
    let array_descriptor = format!("[{descriptor}");
    let values_descriptor = format!("(){array_descriptor}");
    let entries_descriptor = "Lkotlin/enums/EnumEntries;";
    let constructor_descriptor = "(Ljava/lang/String;I)V";
    let array_class = pool.class(&array_descriptor)?;
    let enum_array_class = pool.class("[Ljava/lang/Enum;")?;
    let constructor = pool.method(owner, "<init>", constructor_descriptor)?;
    let parent_constructor = pool.method("java/lang/Enum", "<init>", constructor_descriptor)?;
    let values_field = pool.field(owner, "$VALUES", &array_descriptor)?;
    let entries_field = pool.field(owner, "$ENTRIES", entries_descriptor)?;
    let values_method = pool.method(owner, "$values", &values_descriptor)?;
    let clone = pool.method("java/lang/Object", "clone", "()Ljava/lang/Object;")?;
    let value_of = pool.method(
        "java/lang/Enum",
        "valueOf",
        "(Ljava/lang/Class;Ljava/lang/String;)Ljava/lang/Enum;",
    )?;
    let enum_entries = pool.method(
        "kotlin/enums/EnumEntriesKt",
        "enumEntries",
        "([Ljava/lang/Enum;)Lkotlin/enums/EnumEntries;",
    )?;
    let mut fields = Vec::new();
    let mut entry_fields = Vec::new();
    for (entry, _) in &decl.entries {
        entry_fields.push(pool.field(owner, entry, &descriptor)?);
        u2(&mut fields, 0x4019);
        u2(&mut fields, pool.utf8(entry)?);
        u2(&mut fields, pool.utf8(&descriptor)?);
        u2(&mut fields, 0);
    }
    for (name, descriptor) in [
        ("$VALUES", array_descriptor.as_str()),
        ("$ENTRIES", entries_descriptor),
    ] {
        u2(&mut fields, 0x101a);
        u2(&mut fields, pool.utf8(name)?);
        u2(&mut fields, pool.utf8(descriptor)?);
        u2(&mut fields, 0);
    }
    let mut methods = Vec::new();
    let mut code = SimpleCode::new(3, 3);
    code.bytes.extend([0x2a, 0x2b, 0x1c]);
    code.reference(0xb7, parent_constructor);
    code.bytes.push(0xb1);
    methods.push(simple_method(
        &mut pool,
        0x0002,
        "<init>",
        constructor_descriptor,
        code,
        Some("()V"),
        false,
    )?);
    let mut code = SimpleCode::new(1, 0);
    code.reference(0xb2, values_field);
    code.reference(0xb6, clone);
    code.reference(0xc0, array_class);
    code.bytes.push(0xb0);
    methods.push(simple_method(
        &mut pool,
        0x0009,
        "values",
        &values_descriptor,
        code,
        None,
        false,
    )?);
    let mut code = SimpleCode::new(2, 1);
    code.reference(0x13, class);
    code.bytes.push(0x2a);
    code.reference(0xb8, value_of);
    code.reference(0xc0, class);
    code.bytes.push(0xb0);
    methods.push(simple_method(
        &mut pool,
        0x0009,
        "valueOf",
        &format!("(Ljava/lang/String;){descriptor}"),
        code,
        None,
        false,
    )?);
    let mut code = SimpleCode::new(1, 0);
    code.reference(0xb2, entries_field);
    code.bytes.push(0xb0);
    methods.push(simple_method(
        &mut pool,
        0x0009,
        "getEntries",
        &format!("(){entries_descriptor}"),
        code,
        Some(&format!("()Lkotlin/enums/EnumEntries<{descriptor}>;")),
        true,
    )?);
    let mut code = if decl.entries.is_empty() {
        SimpleCode::new(1, 0)
    } else {
        SimpleCode::new(3, 1)
    };
    code.integer(decl.entries.len())?;
    code.reference(0xbd, class);
    if !decl.entries.is_empty() {
        code.bytes.push(0x4b);
        for (ordinal, field) in entry_fields.iter().enumerate() {
            code.bytes.push(0x2a);
            code.integer(ordinal)?;
            code.reference(0xb2, *field);
            code.bytes.push(0x53);
        }
        code.bytes.push(0x2a);
    }
    code.bytes.push(0xb0);
    methods.push(simple_method(
        &mut pool,
        0x101a,
        "$values",
        &values_descriptor,
        code,
        None,
        false,
    )?);
    let mut code = SimpleCode::new(if decl.entries.is_empty() { 1 } else { 4 }, 0);
    for (ordinal, ((entry, _), field)) in decl.entries.iter().zip(&entry_fields).enumerate() {
        code.reference(0xbb, class);
        code.bytes.push(0x59);
        code.reference(0x13, pool.string(entry)?);
        code.integer(ordinal)?;
        code.reference(0xb7, constructor);
        code.reference(0xb3, *field);
    }
    code.reference(0xb8, values_method);
    code.reference(0xb3, values_field);
    code.reference(0xb2, values_field);
    code.reference(0xc0, enum_array_class);
    code.reference(0xb8, enum_entries);
    code.reference(0xb3, entries_field);
    code.bytes.push(0xb1);
    methods.push(simple_method(
        &mut pool, 0x0008, "<clinit>", "()V", code, None, false,
    )?);
    let signature_name = pool.utf8("Signature")?;
    let signature = pool.utf8(&format!("Ljava/lang/Enum<{descriptor}>;"))?;
    let source_name = pool.utf8("SourceFile")?;
    let source_file = pool.utf8(file)?;
    let mut out = Vec::new();
    u4(&mut out, 0xcafebabe);
    u2(&mut out, 0);
    u2(&mut out, 49);
    defaults::unique_methods(&pool, &methods)?;
    pool.write(&mut out);
    u2(&mut out, 0x4031);
    u2(&mut out, class);
    u2(&mut out, parent);
    u2(&mut out, 0);
    u2(&mut out, (decl.entries.len() + 2) as u16);
    out.extend(fields);
    u2(&mut out, methods.len() as u16);
    for method in methods {
        out.extend(method);
    }
    u2(&mut out, 2);
    u2(&mut out, signature_name);
    u4(&mut out, 2);
    u2(&mut out, signature);
    u2(&mut out, source_name);
    u4(&mut out, 2);
    u2(&mut out, source_file);
    Ok(out)
}

struct ObjectClass<'a> {
    decl: &'a ObjectDecl,
    lineage: Vec<(String, String)>,
}

fn collect_objects<'a>(
    decl: &'a ObjectDecl,
    owner: String,
    lineage: &mut Vec<(String, String)>,
    classes: &mut Vec<ObjectClass<'a>>,
) -> Result<()> {
    if lineage.len() >= 16 {
        return Err(Diagnostic::new(
            decl.offset,
            "Object nesting exceeds the current depth limit of 16",
        ));
    }
    if classes.len() >= 256 {
        return Err(Diagnostic::new(
            decl.offset,
            "Object tree exceeds the current 256-class limit",
        ));
    }
    if decl.constants.len() > 1024 {
        return Err(Diagnostic::new(
            decl.offset,
            "Object exceeds the current 1024-constant limit",
        ));
    }
    if decl
        .constants
        .iter()
        .any(|constant| constant.name == "INSTANCE")
        || decl.objects.iter().any(|object| object.name == "INSTANCE")
    {
        return Err(Diagnostic::new(
            decl.offset,
            "Object members named INSTANCE are not supported",
        ));
    }
    lineage.push((owner.clone(), decl.name.clone()));
    classes.push(ObjectClass {
        decl,
        lineage: lineage.clone(),
    });
    for child in &decl.objects {
        collect_objects(child, format!("{owner}${}", child.name), lineage, classes)?;
    }
    lineage.pop();
    Ok(())
}

fn object_field(
    pool: &mut Pool,
    name: &str,
    descriptor: &str,
    constant: Option<u16>,
    not_null: bool,
) -> Result<Vec<u8>> {
    let mut field = Vec::new();
    u2(&mut field, 0x0019);
    u2(&mut field, pool.utf8(name)?);
    u2(&mut field, pool.utf8(descriptor)?);
    u2(
        &mut field,
        u16::from(constant.is_some()) + u16::from(not_null),
    );
    if let Some(constant) = constant {
        u2(&mut field, pool.utf8("ConstantValue")?);
        u4(&mut field, 2);
        u2(&mut field, constant);
    }
    if not_null {
        u2(&mut field, pool.utf8("RuntimeInvisibleAnnotations")?);
        u4(&mut field, 6);
        u2(&mut field, 1);
        u2(
            &mut field,
            pool.utf8("Lorg/jetbrains/annotations/NotNull;")?,
        );
        u2(&mut field, 0);
    }
    Ok(field)
}

fn constant_field(pool: &mut Pool, constant: &crate::syntax::ConstDecl) -> Result<Vec<u8>> {
    let (descriptor, value, not_null) = match &constant.value {
        ConstValue::Int(value) => ("I", pool.add(Constant::Integer(*value))?, false),
        ConstValue::Long(value) => ("J", pool.add(Constant::Long(*value))?, false),
        ConstValue::Float(value) => ("F", pool.add(Constant::Float(*value))?, false),
        ConstValue::Double(value) => ("D", pool.add(Constant::Double(*value))?, false),
        ConstValue::Char(value) => ("C", pool.add(Constant::Integer(i32::from(*value)))?, false),
        ConstValue::Boolean(value) => ("Z", pool.add(Constant::Integer(i32::from(*value)))?, false),
        ConstValue::String(value) => ("Ljava/lang/String;", pool.string_units(value)?, true),
        ConstValue::Expression { expression, .. } => {
            return Err(crate::Diagnostic::new(
                expression.offset,
                "Unresolved constant initializer",
            )
            .with_kind(
                crate::DiagnosticKind::UnsupportedLanguage,
                "CONSTANT_EXPRESSION_UNRESOLVED",
            ));
        }
    };
    let mut field = object_field(pool, &constant.name, descriptor, Some(value), not_null)?;
    if constant.private {
        field[0..2].copy_from_slice(&0x001au16.to_be_bytes());
    }
    Ok(field)
}

fn emit_object(
    class: &ObjectClass<'_>,
    file: &str,
    metadata: &crate::metadata::Metadata,
) -> Result<crate::ClassFile> {
    let owner = &class.lineage.last().unwrap().0;
    let mut pool = Pool::default();
    let this = pool.class(owner)?;
    let parent = pool.class("java/lang/Object")?;
    let descriptor = format!("L{owner};");
    let instance = pool.field(owner, "INSTANCE", &descriptor)?;
    let parent_constructor = pool.method("java/lang/Object", "<init>", "()V")?;
    let mut fields = object_field(&mut pool, "INSTANCE", &descriptor, None, true)?;
    for constant in &class.decl.constants {
        fields.extend(constant_field(&mut pool, constant)?);
    }
    let mut constructor_code = SimpleCode::new(1, 1);
    constructor_code.bytes.push(0x2a);
    constructor_code.reference(0xb7, parent_constructor);
    constructor_code.bytes.push(0xb1);
    let constructor = simple_method(
        &mut pool,
        0x0002,
        "<init>",
        "()V",
        constructor_code,
        None,
        false,
    )?;
    let mut initializer_code = SimpleCode::new(2, 0);
    initializer_code.reference(0xbb, this);
    initializer_code.bytes.push(0x59);
    initializer_code.reference(0xb7, pool.method(owner, "<init>", "()V")?);
    initializer_code.reference(0xb3, instance);
    initializer_code.bytes.push(0xb1);
    let initializer = simple_method(
        &mut pool,
        0x0008,
        "<clinit>",
        "()V",
        initializer_code,
        None,
        false,
    )?;
    let mut inner_classes = Vec::new();
    for pair in class.lineage.windows(2) {
        inner_classes.push((pair[1].0.clone(), pair[0].0.clone(), pair[1].1.clone()));
    }
    for child in &class.decl.objects {
        inner_classes.push((
            format!("{owner}${}", child.name),
            owner.clone(),
            child.name.clone(),
        ));
    }
    inner_classes.sort_by(|a, b| a.0.cmp(&b.0));
    let mut attributes = Vec::new();
    if !inner_classes.is_empty() {
        u2(&mut attributes, pool.utf8("InnerClasses")?);
        u4(&mut attributes, (2 + 8 * inner_classes.len()) as u32);
        u2(&mut attributes, inner_classes.len() as u16);
        for (inner, outer, name) in &inner_classes {
            u2(&mut attributes, pool.class(inner)?);
            u2(&mut attributes, pool.class(outer)?);
            u2(&mut attributes, pool.utf8(name)?);
            u2(&mut attributes, 0x0019);
        }
    }
    u2(&mut attributes, pool.utf8("SourceFile")?);
    u4(&mut attributes, 2);
    u2(&mut attributes, pool.utf8(file)?);
    attributes.extend(metadata_attribute(&mut pool, metadata)?);
    let mut bytes = Vec::new();
    u4(&mut bytes, 0xcafebabe);
    u2(&mut bytes, 0);
    u2(&mut bytes, 49);
    pool.write(&mut bytes);
    u2(&mut bytes, 0x0031);
    u2(&mut bytes, this);
    u2(&mut bytes, parent);
    u2(&mut bytes, 0);
    u2(&mut bytes, (class.decl.constants.len() + 1) as u16);
    bytes.extend(fields);
    u2(&mut bytes, 2);
    bytes.extend(constructor);
    bytes.extend(initializer);
    u2(&mut bytes, 2 + u16::from(!inner_classes.is_empty()));
    bytes.extend(attributes);
    Ok(crate::ClassFile {
        internal_name: owner.clone(),
        bytes,
    })
}

pub fn emit_objects(
    decl: &ObjectDecl,
    owner: &str,
    file: &str,
    metadata: &std::collections::BTreeMap<String, crate::metadata::Metadata>,
) -> Result<Vec<crate::ClassFile>> {
    let mut classes = Vec::new();
    collect_objects(decl, owner.into(), &mut Vec::new(), &mut classes)?;
    classes
        .iter()
        .map(|class| {
            let owner = &class.lineage.last().unwrap().0;
            let metadata = metadata
                .get(owner)
                .ok_or_else(|| failure("Missing constant object metadata"))?;
            emit_object(class, file, metadata)
        })
        .collect()
}

fn metadata_attribute(pool: &mut Pool, metadata: &crate::metadata::Metadata) -> Result<Vec<u8>> {
    metadata_attribute_with_annotations(pool, metadata, &[])
}

fn metadata_attribute_with_annotations(
    pool: &mut Pool,
    metadata: &crate::metadata::Metadata,
    annotations: &[String],
) -> Result<Vec<u8>> {
    fn integer(pool: &mut Pool, out: &mut Vec<u8>, value: i32) -> Result<()> {
        out.push(b'I');
        u2(out, pool.add(Constant::Integer(value))?);
        Ok(())
    }
    let mut annotation = Vec::new();
    u2(&mut annotation, (annotations.len() + 1) as u16);
    for name in annotations {
        u2(&mut annotation, pool.utf8(name)?);
        u2(&mut annotation, 0);
    }
    u2(&mut annotation, pool.utf8("Lkotlin/Metadata;")?);
    u2(&mut annotation, if metadata.kind == 3 { 3 } else { 5 });
    u2(&mut annotation, pool.utf8("mv")?);
    annotation.push(b'[');
    u2(&mut annotation, 3);
    for value in [2, 3, 0] {
        integer(pool, &mut annotation, value)?;
    }
    u2(&mut annotation, pool.utf8("k")?);
    integer(pool, &mut annotation, metadata.kind)?;
    u2(&mut annotation, pool.utf8("xi")?);
    integer(pool, &mut annotation, 48)?;
    if metadata.kind != 3 {
        u2(&mut annotation, pool.utf8("d1")?);
        annotation.push(b'[');
        u2(
            &mut annotation,
            u16::try_from(metadata.data1.len())
                .map_err(|_| failure("Metadata array exceeds the JVM limit"))?,
        );
        for value in &metadata.data1 {
            annotation.push(b's');
            u2(&mut annotation, pool.utf16(value)?);
        }
        u2(&mut annotation, pool.utf8("d2")?);
        annotation.push(b'[');
        u2(
            &mut annotation,
            u16::try_from(metadata.data2.len())
                .map_err(|_| failure("Metadata array exceeds the JVM limit"))?,
        );
        for (index, value) in metadata.data2.iter().enumerate() {
            annotation.push(b's');
            u2(
                &mut annotation,
                match metadata.raw_data2.get(&(index as u32)) {
                    Some(units) => pool.utf16(units)?,
                    None => pool.utf8(value)?,
                },
            );
        }
    }
    let mut attribute = Vec::new();
    u2(&mut attribute, pool.utf8("RuntimeVisibleAnnotations")?);
    u4(&mut attribute, annotation.len() as u32);
    attribute.extend(annotation);
    Ok(attribute)
}

fn parameter_annotations(
    pool: &mut Pool,
    method: &mut Vec<u8>,
    params: &[(String, Type)],
) -> Result<()> {
    if !params
        .iter()
        .any(|(_, ty)| nullability_annotation(ty).is_some())
    {
        return Ok(());
    }
    let mut annotation = Vec::new();
    annotation
        .push(u8::try_from(params.len()).map_err(|_| failure("Too many annotated parameters"))?);
    for (_, ty) in params {
        let nullable = nullability_annotation(ty);
        u2(&mut annotation, u16::from(nullable.is_some()));
        if let Some(nullable) = nullable {
            u2(&mut annotation, pool.utf8(nullable)?);
            u2(&mut annotation, 0);
        }
    }
    let count = u16::from_be_bytes([method[6], method[7]]) + 1;
    method[6..8].copy_from_slice(&count.to_be_bytes());
    u2(method, pool.utf8("RuntimeInvisibleParameterAnnotations")?);
    u4(method, annotation.len() as u32);
    method.extend(annotation);
    Ok(())
}

pub fn emit_class_files(
    class: &crate::check::ClassDecl,
    owner: &str,
    file: &str,
    metadata: &crate::metadata::Metadata,
    companion_metadata: Option<&crate::metadata::Metadata>,
    lambdas: &[crate::check::LambdaDecl],
) -> Result<Vec<crate::ClassFile>> {
    let mut files = vec![crate::ClassFile {
        internal_name: owner.into(),
        bytes: emit_class_with(
            class,
            owner,
            file,
            metadata,
            0x0001,
            lambdas,
            None,
            false,
            |_| Ok(Vec::new()),
        )?,
    }];
    files.extend(suspend::emit_frames(&class.methods, owner, file, true)?);
    if let Some(companion) = &class.companion {
        files.push(class_companion::emit(
            companion,
            owner,
            file,
            companion_metadata.ok_or_else(|| failure("Missing class companion metadata"))?,
            lambdas,
        )?);
    }
    Ok(files)
}

fn class_field(pool: &mut Pool, name: &str, ty: &Type, flags: u16) -> Result<Vec<u8>> {
    class_field_with_signature(
        pool,
        name,
        ty,
        flags,
        generic_type(&erase_generic_variables(ty)),
    )
}
fn class_field_scoped(pool: &mut Pool, name: &str, ty: &Type, flags: u16) -> Result<Vec<u8>> {
    class_field_with_signature(pool, name, ty, flags, generic_type(ty))
}
fn class_field_with_signature(
    pool: &mut Pool,
    name: &str,
    ty: &Type,
    flags: u16,
    generic: String,
) -> Result<Vec<u8>> {
    let mut field = Vec::new();
    u2(&mut field, flags);
    u2(&mut field, pool.utf8(name)?);
    u2(&mut field, pool.utf8(&ty.descriptor())?);
    let has_signature = generic != ty.descriptor();
    let annotation = nullability_annotation(ty);
    u2(
        &mut field,
        u16::from(annotation.is_some()) + u16::from(has_signature),
    );
    if has_signature {
        u2(&mut field, pool.utf8("Signature")?);
        u4(&mut field, 2);
        u2(&mut field, pool.utf8(&generic)?);
    }
    if let Some(annotation) = annotation {
        u2(&mut field, pool.utf8("RuntimeInvisibleAnnotations")?);
        u4(&mut field, 6);
        u2(&mut field, 1);
        u2(&mut field, pool.utf8(annotation)?);
        u2(&mut field, 0);
    }
    Ok(field)
}

#[allow(clippy::too_many_arguments)]
fn emit_class_with(
    class: &crate::check::ClassDecl,
    owner: &str,
    file: &str,
    metadata: &crate::metadata::Metadata,
    constructor_flags: u16,
    lambdas: &[crate::check::LambdaDecl],
    enum_data: Option<&crate::check::enums::CheckedEnum>,
    enum_entry: bool,
    additional_attributes: impl FnOnce(&mut Pool) -> Result<Vec<Vec<u8>>>,
) -> Result<Vec<u8>> {
    let mut pool = Pool {
        value_classes: metadata.value_classes.clone(),
        ..Pool::default()
    };
    let this = pool.class(owner)?;
    let parent = pool.class(&class.super_class)?;
    let mut interfaces = Vec::new();
    for interface in &class.interfaces {
        interfaces.push(pool.class(interface)?);
    }
    let mut fields = Vec::new();
    for field in &class.fields {
        let physical = crate::value_abi::physical(&field.ty, &pool.value_classes);
        fields.extend(class_field_scoped(
            &mut pool,
            &field.name,
            &physical,
            if class.inner && field.name == "this$0" {
                0x1000
            } else {
                class
                    .exposed_fields
                    .get(&field.name)
                    .copied()
                    .unwrap_or(0x0002)
            } | if field.mutable { 0 } else { 0x0010 },
        )?);
    }
    for (name, value) in &class.delegated_properties {
        fields.extend(class_field(&mut pool, name, &value.ty, 0x101a)?);
    }
    for delegate in &class.interface_delegate_storage {
        fields.extend(class_field_scoped(
            &mut pool,
            &delegate.name,
            &delegate.ty,
            0x1012,
        )?);
    }
    let mut methods = Vec::new();
    if !lambdas.is_empty() || class.lexical_bridges {
        for function in class.methods.iter().filter(|function| function.private) {
            methods.push(private_method_bridge(&mut pool, owner, function, false)?);
        }
        for field in &class.fields {
            methods.extend(field_bridges(
                &mut pool,
                owner,
                &field.name,
                &field.ty,
                false,
                field.mutable,
            )?);
        }
        for (name, value) in &class.delegated_properties {
            methods.extend(field_bridges(
                &mut pool, owner, name, &value.ty, true, false,
            )?);
        }
    }
    if class.primary_constructor {
        let constructor_descriptor = format!(
            "({}{})V",
            class
                .params
                .iter()
                .map(|(_, ty)| ty.descriptor())
                .collect::<String>(),
            if class.value_ { "Z" } else { "" }
        );
        let constructor_slots = 1 + class.params.iter().map(|(_, ty)| ty.slots()).sum::<usize>();
        let constructor_locals = class
            .constructor_locals
            .max((constructor_slots + usize::from(class.value_)) as u16);
        let mut code = Code {
            coroutine: false,
            suspension: None,
            inline_markers: false,
            pool: &mut pool,
            functions: &class.methods,
            owner,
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
            in_lambda: false,
            max_stack: 3,
        };
        for (slot, (name, ty)) in parameter_slots(&class.params, 1)
            .into_iter()
            .zip(&class.params)
        {
            if !(class.sealed_
                || class.constructor_visibility == 2
                || class.inner && name == "this$0")
                && nonnull(ty)
            {
                code.bytes.extend([0x19, slot as u8]);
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
        if class.inner {
            code.bytes.extend([0x2a, 0x2b]);
            code.field_reference(0xb5, owner, "this$0", &class.params[0].1.descriptor())?;
        }
        code.bytes.push(0x2a);
        let super_descriptor = format!(
            "({})V",
            class
                .super_args
                .iter()
                .map(|arg| arg.ty.descriptor())
                .collect::<String>()
        );
        for arg in &class.super_args {
            code.value(arg)?;
        }
        code.max_stack = code.max_stack.max(
            1 + class
                .super_args
                .iter()
                .map(|arg| arg.ty.slots())
                .sum::<usize>(),
        );
        code.method_reference(0xb7, &class.super_class, "<init>", &super_descriptor)?;
        for delegate in &class.interface_delegate_storage {
            code.max_stack = code.max_stack.max(2);
            code.value(&delegate.initializer)?;
            code.bytes
                .extend([store_opcode(&delegate.ty), delegate.slot]);
            code.bytes.push(0x2a);
            code.bytes
                .extend([load_opcode(&delegate.ty), delegate.slot]);
            code.field_reference(0xb5, owner, &delegate.name, &delegate.ty.descriptor())?;
        }
        let slots = parameter_slots(&class.params, 1);
        for field in &class.fields {
            if class.inner && field.name == "this$0" {
                continue;
            }
            if field.param.is_none() && field.initializer.is_none() {
                continue;
            }
            code.bytes.push(0x2a);
            if let Some(index) = field.param {
                code.bytes
                    .extend([load_opcode(&field.ty), slots[index] as u8]);
                code.max_stack = code.max_stack.max(1 + field.ty.slots());
            } else if let Some(value) = &field.initializer {
                code.max_stack = code.max_stack.max(1 + value.stack());
                code.value(value)?;
            }
            code.storage_field(0xb5, owner, &field.name, &field.ty)?;
        }
        code.block(&class.constructor_body)?;
        code.bytes.push(0xb1);
        let max_stack = code.max_stack as u16;
        let code = code.into_simple(constructor_locals, max_stack)?;
        let flags = if class.value_ {
            0x1002
        } else if class.sealed_ {
            2
        } else if class
            .params
            .iter()
            .any(|(_, ty)| crate::value_abi::value_parameter(ty, &pool.value_classes))
        {
            if class.params.iter().any(|(_, ty)| {
                crate::value_abi::physical(ty, &pool.value_classes).descriptor() != ty.descriptor()
            }) {
                0x1002
            } else {
                2
            }
        } else if class.constructor_visibility == 2 {
            2
        } else {
            constructor_flags
        } | if class.constructor_vararg { 0x80 } else { 0 };
        let mut constructor = simple_method(
            &mut pool,
            flags,
            "<init>",
            &constructor_descriptor,
            code,
            enum_data
                .map(enums::constructor_signature)
                .or_else(|| {
                    let hidden = if enum_entry {
                        2
                    } else {
                        usize::from(class.inner)
                    };
                    if let Some(signature) = &class.constructor_signature {
                        Some(signature.clone())
                    } else if hidden != 0 {
                        Some(
                            generic_method(&class.params[hidden..], &Type::Unit).unwrap_or_else(
                                || {
                                    format!(
                                        "({})V",
                                        class.params[hidden..]
                                            .iter()
                                            .map(|(_, ty)| ty.descriptor())
                                            .collect::<String>()
                                    )
                                },
                            ),
                        )
                    } else {
                        generic_method(&class.params, &Type::Unit)
                    }
                })
                .as_deref(),
            false,
        )?;
        parameter_annotations(
            &mut pool,
            &mut constructor,
            if enum_data.is_some() {
                &class.params[2..]
            } else if class.inner {
                &class.params[1..]
            } else {
                &class.params
            },
        )?;
        frames::attach_constructor(
            &mut pool,
            &mut constructor,
            owner,
            &class.params,
            constructor_locals,
        )?;
        annotations::append_annotations(
            &mut pool,
            &mut constructor,
            &class.constructor_annotations,
        )?;
        methods.push(constructor);
        if class.sealed_
            || class.constructor_visibility == 2
                && (class.companion.is_some() || class.lexical_bridges || !lambdas.is_empty())
            || enum_data.is_some_and(|enumeration| {
                enumeration
                    .entry_classes
                    .iter()
                    .any(|entry| entry.class.super_args.len() == class.params.len() + 1)
            })
        {
            let slots = 1 + class.params.iter().map(|p| p.1.slots()).sum::<usize>();
            let mut marker = SimpleCode::new(slots as u16, (slots + 1) as u16);
            marker.bytes.push(0x2a);
            for (slot, (_, ty)) in parameter_slots(&class.params, 1)
                .into_iter()
                .zip(&class.params)
            {
                marker.bytes.extend([load_opcode(ty), slot as u8]);
            }
            marker.reference(0xb7, pool.method(owner, "<init>", &constructor_descriptor)?);
            marker.bytes.push(0xb1);
            let descriptor = format!(
                "{}Lkotlin/jvm/internal/DefaultConstructorMarker;)V",
                constructor_descriptor.trim_end_matches(")V")
            );
            methods.push(simple_method(
                &mut pool,
                0x1001,
                "<init>",
                &descriptor,
                marker,
                None,
                false,
            )?);
        }

        methods.extend(if enum_data.is_some() {
            defaults::constructors_with_offset(&mut pool, class, owner, lambdas, 2)?
        } else {
            defaults::constructors(&mut pool, class, owner, lambdas)?
        });
    }
    for secondary in &class.secondary_constructors {
        let mut code = Code {
            coroutine: false,
            suspension: None,
            inline_markers: false,
            pool: &mut pool,
            functions: &class.methods,
            owner,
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
            in_lambda: false,
            max_stack: 3,
        };
        if !secondary.function.private {
            for (slot, (name, ty)) in parameter_slots(&secondary.function.params, 1)
                .into_iter()
                .zip(&secondary.function.params)
            {
                if nonnull(ty) {
                    code.bytes.extend([0x19, slot as u8]);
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
        }
        code.bytes.push(0x2a);
        let (params, _) = invocation_types(&secondary.delegation_descriptor)?;
        code.call_arguments(&secondary.delegation_args, &params)?;
        code.max_stack += 1;
        code.method_reference(
            0xb7,
            &secondary.delegation_owner,
            "<init>",
            &secondary.delegation_descriptor,
        )?;
        if !secondary.initializers.is_empty() {
            let map = (0..=u8::MAX as u16)
                .map(|slot| {
                    if slot == 0 {
                        0
                    } else {
                        slot + secondary.initializer_local_base
                    }
                })
                .collect();
            code.inline_local_maps.push(map);
            code.block(&secondary.initializers)?;
            code.inline_local_maps.pop();
        }
        code.block(&secondary.function.body)?;
        code.bytes.push(0xb1);
        let max_stack = code.max_stack as u16;
        let code = code.into_simple(secondary.function.locals, max_stack)?;
        let descriptor = format!(
            "({})V",
            secondary
                .function
                .params
                .iter()
                .map(|(_, ty)| ty.descriptor())
                .collect::<String>()
        );
        let mut method = simple_method(
            &mut pool,
            if secondary.function.private {
                0x0002
            } else {
                0x0001
            },
            "<init>",
            &descriptor,
            code,
            generic_function(&secondary.function).as_deref(),
            false,
        )?;
        parameter_annotations(&mut pool, &mut method, &secondary.function.params)?;
        frames::attach_constructor(
            &mut pool,
            &mut method,
            owner,
            &secondary.function.params,
            secondary.function.locals,
        )?;
        methods.push(method);
    }
    if class.data || class.value_ {
        let generated = data::methods(&mut pool, class, owner)?;
        for method in generated {
            let name = value_classes::member_name(&pool, &method)?;
            if !class.value_
                || matches!(name.as_str(), "equals" | "hashCode" | "toString")
                    && !class.methods.iter().any(|method| method.name == name)
            {
                methods.push(method);
            }
        }
    }
    for function in &class.methods {
        if defaults::annotated(function, "JvmStatic") {
            return Err(
                Diagnostic::new(0, "JvmStatic requires an object or companion member").with_kind(
                    crate::DiagnosticKind::InvalidKotlin,
                    "JVM_STATIC_PLACEMENT_INVALID",
                ),
            );
        }
        let key = format!("{}{}", function.jvm_name(), function.descriptor());
        let access = if function.private {
            0x0002
        } else if class.protected_methods.contains(&key) {
            0x0004
        } else {
            0x0001
        };
        if class.abstract_methods.contains(&key) {
            if defaults::annotated(function, "JvmOverloads") {
                return Err(crate::Diagnostic::new(
                    0,
                    "JvmOverloads cannot annotate an abstract method",
                )
                .with_kind(
                    crate::DiagnosticKind::InvalidKotlin,
                    "JVM_OVERLOADS_ABSTRACT",
                ));
            }
            let mut method = Vec::new();
            u2(
                &mut method,
                access | 0x0400 | if function.vararg { 0x80 } else { 0 },
            );
            u2(&mut method, pool.utf8(function.jvm_name())?);
            u2(&mut method, pool.utf8(&function.descriptor())?);
            let signature = generic_function(function);
            u2(&mut method, u16::from(signature.is_some()));
            if let Some(signature) = signature {
                u2(&mut method, pool.utf8("Signature")?);
                u4(&mut method, 2);
                u2(&mut method, pool.utf8(&signature)?);
            }
            let mut params = function.params.clone();
            if function.suspend_ {
                params.push((
                    "$completion".into(),
                    Type::continuation(&function.result, crate::syntax::Variance::In),
                ));
            }
            parameter_annotations(&mut pool, &mut method, &params)?;
            annotations::append_annotations(&mut pool, &mut method, &function.annotations)?;
            nullable_result(&mut pool, &mut method, function.physical_result())?;
            methods.push(method);
            continue;
        }
        if function.suspend_ {
            let index = class
                .methods
                .iter()
                .position(|candidate| std::ptr::eq(candidate, function))
                .unwrap();
            let flags = access
                | if class.open_methods.contains(&key) || function.is_override {
                    0
                } else {
                    0x0010
                };
            methods.push(suspend::emit_method(
                &mut pool,
                &class.methods,
                lambdas,
                owner,
                function,
                index,
                Some(flags),
            )?);
            continue;
        }
        let mut code = Code {
            coroutine: false,
            suspension: None,
            inline_markers: false,
            pool: &mut pool,
            functions: &class.methods,
            owner,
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
            in_lambda: false,
            max_stack: 2,
        };
        if !function.private {
            for (slot, (name, ty)) in parameter_slots(&function.params, 1)
                .into_iter()
                .zip(&function.params)
            {
                if nonnull(ty) {
                    code.bytes.extend([0x19, slot as u8]);
                    let name = code.pool.string(name)?;
                    code.reference(0x13, name);
                    let check = code.pool.method(
                        "kotlin/jvm/internal/Intrinsics",
                        "checkNotNullParameter",
                        "(Ljava/lang/Object;Ljava/lang/String;)V",
                    )?;
                    code.reference(0xb8, check);
                }
            }
        }
        code.block(&function.body)?;
        let max_stack = u16::try_from(code.max_stack)
            .map_err(|_| failure("JVM operand stack limit exceeded"))?;
        let code = code.into_simple(function.locals, max_stack)?;
        methods.extend(defaults::overloads(
            &mut pool,
            function,
            owner,
            false,
            access | 0x0010,
        )?);
        let flags = access
            | if function.vararg { 0x80 } else { 0 }
            | if class.open_methods.contains(&key) || function.is_override {
                0
            } else {
                0x0010
            };
        let mut method = simple_method(
            &mut pool,
            flags,
            function.jvm_name(),
            &function.descriptor(),
            code,
            generic_function(function).as_deref(),
            nonnull(function.physical_result()),
        )?;
        parameter_annotations(&mut pool, &mut method, &function.params)?;
        annotations::append_annotations(&mut pool, &mut method, &function.annotations)?;
        nullable_result(&mut pool, &mut method, function.physical_result())?;
        frames::attach(
            &mut pool,
            &mut method,
            owner,
            &function.params,
            function.locals,
            false,
        )?;
        methods.push(method);
        if let Some(default) =
            defaults::function(&mut pool, &class.methods, function, owner, false, lambdas)?
        {
            methods.push(default);
        }
    }
    let required_protected = protected_lambda_calls(owner, lambdas);
    let mut protected_bridges = HashSet::new();
    for bridge in &class.bridges {
        if bridge.access & 4 != 0 {
            if required_protected.contains(&(
                bridge.owner.clone(),
                bridge.name.clone(),
                bridge.descriptor.clone(),
            )) && protected_bridges.insert((bridge.name.clone(), bridge.descriptor.clone()))
            {
                methods.push(protected_method_bridge(&mut pool, owner, bridge)?);
            }
            continue;
        }
        methods.push(interface_bridge(&mut pool, bridge)?);
    }
    for function in &class.default_functions {
        methods.push(interface_default_function(
            &mut pool, owner, function, lambdas,
        )?);
    }
    for bridge in &class.generic_bridges {
        methods.push(generic_override_bridge(&mut pool, owner, bridge)?);
    }
    let mut additional_attributes = additional_attributes(&mut pool)?;
    if enum_data.is_none() {
        if let Some(signature) = classifier_signature(
            &class.type_params,
            &class.interface_bound_parameters,
            &class.super_types,
            &class.super_class,
            &class.interfaces,
        ) {
            additional_attributes.push(signature_attribute(&mut pool, &signature)?);
        }
    }

    let mut extra_field_count = 0;
    if let Some(enumeration) = enum_data {
        let generated = enums::members(&mut pool, owner, enumeration)?;
        fields.extend(generated.fields);
        methods.extend(generated.methods);
        extra_field_count = generated.field_count;
        additional_attributes.push(generated.signature);
    }
    if let Some(companion) = &class.companion {
        class_companion::outer(
            &mut pool,
            companion,
            owner,
            &mut fields,
            &mut methods,
            lambdas,
            &class.delegated_properties,
            enum_data,
        )?;
        if enum_data.is_none_or(|enumeration| enumeration.entry_classes.is_empty()) {
            additional_attributes.push(class_companion::inner_attribute(
                &mut pool,
                owner,
                &companion.owner,
                companion.private,
            )?);
        }
    } else if !class.delegated_properties.is_empty() || enum_data.is_some() {
        let mut code = Code {
            coroutine: false,
            suspension: None,
            inline_markers: false,
            pool: &mut pool,
            functions: &class.methods,
            owner,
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
            in_lambda: false,
            max_stack: 2,
        };
        if let Some(enumeration) = enum_data {
            enums::initialize(&mut code, owner, enumeration)?;
        }
        for (name, value) in &class.delegated_properties {
            code.value(value)?;
            code.field_reference(0xb3, owner, name, &value.ty.descriptor())?;
        }
        code.bytes.push(0xb1);
        let stack = code.max_stack as u16;
        let locals = enum_data.map_or(0, |enumeration| enumeration.initializer_locals);
        let code = code.into_simple(locals, stack)?;
        let mut method = simple_method(&mut pool, 0x0008, "<clinit>", "()V", code, None, false)?;
        frames::attach(&mut pool, &mut method, owner, &[], locals, true)?;
        methods.push(method);
    }
    let source_name = pool.utf8("SourceFile")?;
    let source_file = pool.utf8(file)?;
    if !class.value_ {
        methods.extend(value_classes::consumer_constructor(
            &mut pool, owner, class,
        )?);
    }
    let mut signatures = class
        .methods
        .iter()
        .map(|function| {
            (
                (function.jvm_name().into(), function.descriptor()),
                (
                    function.params.iter().map(|(_, ty)| ty.clone()).collect(),
                    function.physical_result().clone(),
                ),
            )
        })
        .collect::<HashMap<_, _>>();
    if class.data {
        let parameters = class
            .params
            .iter()
            .map(|(_, ty)| ty.clone())
            .collect::<Vec<_>>();
        let result = Type::Java(owner.into());
        for (index, ty) in parameters.iter().enumerate() {
            signatures.insert(
                (
                    format!("component{}", index + 1),
                    format!("(){}", ty.descriptor()),
                ),
                (Vec::new(), ty.clone()),
            );
        }
        let desc = format!(
            "({})L{owner};",
            parameters.iter().map(Type::descriptor).collect::<String>()
        );
        signatures.insert(("copy".into(), desc), (parameters.clone(), result.clone()));
        let mut default_parameters = vec![result.clone()];
        default_parameters.extend(parameters);
        default_parameters.push(Type::Int);
        default_parameters.push(Type::Nullable(Box::new(Type::Java(
            "java/lang/Object".into(),
        ))));
        let desc = format!(
            "({})L{owner};",
            default_parameters
                .iter()
                .map(Type::descriptor)
                .collect::<String>()
        );
        signatures.insert(("copy$default".into(), desc), (default_parameters, result));
    }
    value_classes::bridges(&mut pool, owner, &mut methods, true, &signatures)?;
    if class.value_ {
        let info = pool
            .value_classes
            .get(owner)
            .cloned()
            .ok_or_else(|| failure("Missing value class representation"))?;
        methods.extend(value_classes::helpers(&mut pool, owner, &info)?);
    }

    let metadata = metadata_attribute(&mut pool, metadata)?;
    let mut out = Vec::new();
    u4(&mut out, 0xcafebabe);
    u2(&mut out, 0);
    frames::attach_missing_for_static_interfaces(&mut pool, &mut methods, owner)?;
    u2(&mut out, pool.class_version(52));
    defaults::unique_methods(&pool, &methods)?;
    pool.write(&mut out);
    u2(
        &mut out,
        if let Some(enumeration) = enum_data {
            if class.abstract_ {
                0x4421
            } else if enumeration.entry_classes.is_empty() {
                0x4031
            } else {
                0x4021
            }
        } else if enum_entry {
            0x0030
        } else if class.abstract_ {
            0x0421
        } else if class.open {
            0x0021
        } else {
            0x0031
        },
    );
    u2(&mut out, this);
    u2(&mut out, parent);
    u2(&mut out, interfaces.len() as u16);
    for interface in interfaces {
        u2(&mut out, interface);
    }
    u2(
        &mut out,
        (class.fields.len()
            + class.interface_delegate_storage.len()
            + extra_field_count
            + class.delegated_properties.len()
            + class.companion.as_ref().map_or(0, |companion| {
                companion.properties.len() + companion.constants.len() + 1
            })) as u16,
    );
    out.extend(fields);
    u2(&mut out, methods.len() as u16);
    for method in methods {
        out.extend(method);
    }
    u2(&mut out, (2 + additional_attributes.len()) as u16);
    for attribute in additional_attributes {
        out.extend(attribute);
    }
    u2(&mut out, source_name);
    u4(&mut out, 2);
    u2(&mut out, source_file);
    out.extend(metadata);
    Ok(out)
}

#[cfg(test)]
mod representation_tests {
    use super::*;
    use std::process::Command;

    fn run(command: &mut Command) {
        let output = command.output().unwrap();
        assert!(
            output.status.success(),
            "{command:?}\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn default_bridge_uses_descriptor_when_metadata_has_primitive_types() {
        let root = std::env::temp_dir().join(format!(
            "korrust-physical-bridge-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let contract = root.join("Contract.java");
        std::fs::write(
            &contract,
            "public interface Contract { default Long value(Long input, double delta) { return input + (long) delta; } }",
        )
        .unwrap();
        let value = root.join("Value.java");
        std::fs::write(&value, "public class Value implements Contract {}").unwrap();
        let caller = root.join("Caller.java");
        std::fs::write(
            &caller,
            "public class Caller { public static void main(String[] args) { Value value = new Value(); if (value.value(9000000001L, 3.5) != 9000000004L) throw new AssertionError(); if (((Contract) value).value(9000000001L, -1.5) != 9000000000L) throw new AssertionError(); } }",
        )
        .unwrap();
        run(Command::new("javac")
            .arg("-d")
            .arg(&root)
            .arg(&contract)
            .arg(&value)
            .arg(&caller));
        run(Command::new("java")
            .arg("-Xverify:all")
            .arg("-cp")
            .arg(&root)
            .arg("Caller"));
        let mut builder =
            interfaces::Builder::new("Value", 52, 0x0021, &["Contract".into()]).unwrap();
        let mut constructor = SimpleCode::new(1, 1);
        constructor.bytes.push(0x2a);
        constructor.reference(
            0xb7,
            builder
                .pool
                .method("java/lang/Object", "<init>", "()V")
                .unwrap(),
        );
        constructor.bytes.push(0xb1);
        builder.methods.push(
            simple_method(
                &mut builder.pool,
                1,
                "<init>",
                "()V",
                constructor,
                None,
                false,
            )
            .unwrap(),
        );
        let method = crate::classpath::JavaMethod {
            library: None,
            owner: "Contract".into(),
            name: "value".into(),
            descriptor: "(Ljava/lang/Long;D)Ljava/lang/Long;".into(),
            access: 1,
            unsupported: false,
            source_property: None,
            kotlin_params: Some(vec![
                ("input".into(), Type::Long, false),
                ("delta".into(), Type::Double, false),
            ]),
            kotlin_result: Some(Type::Long),
            kotlin_internal: false,
        };
        assert_eq!(
            crate::check::class_method_types(&method).unwrap().1,
            Type::Long
        );
        builder
            .methods
            .push(interface_bridge(&mut builder.pool, &method).unwrap());
        let class = builder
            .finish(
                "Value.kt",
                &crate::metadata::Metadata {
                    value_classes: Default::default(),
                    raw_data2: std::collections::BTreeMap::new(),
                    kind: 1,
                    data1: Vec::new(),
                    data2: Vec::new(),
                },
                &[],
            )
            .unwrap();
        std::fs::write(root.join("Value.class"), class.bytes).unwrap();
        run(Command::new("java")
            .arg("-Xverify:all")
            .arg("-cp")
            .arg(&root)
            .arg("Caller"));
        std::fs::remove_dir_all(root).unwrap();
    }
}
