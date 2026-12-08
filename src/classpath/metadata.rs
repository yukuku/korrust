use super::*;
use crate::syntax::{TypeArgument, TypeParameter, Variance};
use std::collections::BTreeMap;

fn strings(annotation: &Annotation, key: &str) -> Result<Vec<String>> {
    match annotation
        .values
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v)
    {
        Some(AnnotationValue::Array(values)) => values
            .iter()
            .map(|v| match v {
                AnnotationValue::String(s) => Ok(s.clone()),
                _ => Err(invalid()),
            })
            .collect(),
        None => Ok(Vec::new()),
        _ => Err(invalid()),
    }
}
fn integer(annotation: &Annotation, key: &str) -> Result<Option<u32>> {
    match annotation
        .values
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v)
    {
        Some(AnnotationValue::Integer(n)) => Ok(Some(*n)),
        None => Ok(None),
        _ => Err(invalid()),
    }
}
fn text(annotation: &Annotation, key: &str) -> Result<Option<String>> {
    match annotation
        .values
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v)
    {
        Some(AnnotationValue::String(s)) => Ok(Some(s.clone())),
        None => Ok(None),
        _ => Err(invalid()),
    }
}

fn supported_metadata_version(annotation: &Annotation) -> Result<bool> {
    let Some(AnnotationValue::Array(version)) = annotation
        .values
        .iter()
        .find(|(key, _)| key == "mv")
        .map(|(_, value)| value)
    else {
        return Err(invalid());
    };
    let version = version
        .iter()
        .map(|value| match value {
            AnnotationValue::Integer(value) => Ok(*value),
            _ => Err(invalid()),
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(matches!(
        version.as_slice(),
        [1, 4..=9, ..] | [2, 0..=3, ..]
    ))
}

fn decode(values: &[String]) -> Result<Vec<u8>> {
    let value = values.concat();
    let mut chars = value.chars();
    let marker = chars.next().ok_or_else(invalid)?;
    if marker == '\0' {
        return chars
            .map(|c| u8::try_from(u32::from(c)).map_err(|_| invalid()))
            .collect();
    }
    let encoded = if marker == '\u{ffff}' {
        chars.collect::<String>()
    } else {
        value
    };
    let chunks = encoded
        .chars()
        .map(|c| {
            u8::try_from(u32::from(c))
                .map(|v| v.wrapping_sub(1) & 127)
                .map_err(|_| invalid())
        })
        .collect::<Result<Vec<_>>>()?;
    let mut result = Vec::with_capacity(chunks.len() * 7 / 8);
    let mut acc = 0u32;
    let mut bits = 0;
    for byte in chunks {
        acc |= u32::from(byte) << bits;
        bits += 7;
        if bits >= 8 {
            result.push(acc as u8);
            acc >>= 8;
            bits -= 8;
        }
    }
    Ok(result)
}

#[derive(Clone)]
struct Context<'a> {
    strings: &'a [String],
    qualified_names: Option<&'a [String]>,
    table: Vec<&'a [u8]>,
    first_nullable: Option<usize>,
    parameters: BTreeMap<u64, Type>,
}
impl<'a> Context<'a> {
    fn new(strings: &'a [String], proto: &Proto<'a>) -> Result<Self> {
        let mut result = Self {
            strings,
            qualified_names: None,
            table: Vec::new(),
            first_nullable: None,
            parameters: BTreeMap::new(),
        };
        result.set_table(proto)?;
        Ok(result)
    }
    fn set_table(&mut self, proto: &Proto<'a>) -> Result<()> {
        if let Some(bytes) = proto.bytes(30)? {
            let table = Proto::parse(bytes)?;
            self.table = table.messages(1)?;
            self.first_nullable = table
                .integer(2)?
                .map(usize::try_from)
                .transpose()
                .map_err(|_| invalid())?;
        }
        Ok(())
    }
    fn field(&self, proto: &Proto<'a>, inline: u32, index: u32) -> Result<Type> {
        self.field_at(proto, inline, index, 0)
    }
    fn field_at(&self, proto: &Proto<'a>, inline: u32, index: u32, depth: usize) -> Result<Type> {
        if let Some(bytes) = proto.bytes(inline)? {
            if proto.integer(index)?.is_some() {
                return Err(invalid());
            }
            self.ty(bytes, depth)
        } else {
            let i = usize::try_from(proto.integer(index)?.ok_or_else(invalid)?)
                .map_err(|_| invalid())?;
            let mut ty = self.ty(self.table.get(i).ok_or_else(invalid)?, depth)?;
            if self.first_nullable.is_some_and(|first| i >= first) && !ty.is_nullable() {
                ty = Type::Nullable(Box::new(ty));
            }
            Ok(ty)
        }
    }
    fn ty(&self, bytes: &'a [u8], depth: usize) -> Result<Type> {
        if depth > 64 {
            return Err(invalid());
        }
        let p = Proto::parse(bytes)?;
        p.allowed(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 14, 100])?;
        let suspend_function = p.integer(1)?.unwrap_or(0) == 1;
        if p.integer(1)?.unwrap_or(0) > 1 || p.bytes(10)?.is_some() || p.integer(11)?.is_some() {
            return Err(invalid());
        }
        let mut ty = if let Some(id) = p.integer(7)? {
            self.parameters.get(&id).cloned().ok_or_else(invalid)?
        } else if let Some(name) = p.integer(9)? {
            let name = metadata_name(self.strings, Some(name))?;
            self.parameters
                .values()
                .find(|ty| matches!(ty,Type::Parameter{name:n,..}if n==name))
                .cloned()
                .ok_or_else(invalid)?
        } else {
            let name = metadata_name(self.qualified_names.unwrap_or(self.strings), p.integer(6)?)?;
            let mut arguments = Vec::new();
            for bytes in p.messages(2)? {
                let a = Proto::parse(bytes)?;
                a.allowed(&[1, 2, 3])?;
                let projection = a.integer(1)?.unwrap_or(2);
                let variance = match projection {
                    0 => Variance::In,
                    1 => Variance::Out,
                    2 | 3 => Variance::Invariant,
                    _ => return Err(invalid()),
                };
                let inner = if projection == 3 {
                    None
                } else if let Some(bytes) = a.bytes(2)? {
                    Some(self.ty(bytes, depth + 1)?)
                } else {
                    Some(self.field_at(&a, 2, 3, depth + 1)?)
                };
                arguments.push(TypeArgument {
                    variance,
                    ty: inner,
                });
            }
            if !arguments.is_empty()
                && matches!(
                    name,
                    "kotlin/Int"
                        | "kotlin/Long"
                        | "kotlin/Byte"
                        | "kotlin/Char"
                        | "kotlin/Boolean"
                        | "kotlin/Float"
                        | "kotlin/Double"
                        | "kotlin/String"
                        | "kotlin/Unit"
                        | "kotlin/IntArray"
                        | "kotlin/ByteArray"
                        | "kotlin/ShortArray"
                        | "kotlin/CharArray"
                )
            {
                return Err(invalid());
            }
            match name {
                "kotlin/Int" => Type::Int,
                "kotlin/Long" => Type::Long,
                "kotlin/Byte" => Type::Byte,
                "kotlin/Short" => Type::Short,
                "kotlin/Char" => Type::Char,
                "kotlin/Boolean" => Type::Boolean,
                "kotlin/Float" => Type::Float,
                "kotlin/Double" => Type::Double,
                "kotlin/String" => Type::String,
                "kotlin/Unit" => Type::Unit,
                "kotlin/IntArray" => Type::IntArray,
                "kotlin/ByteArray" => Type::ByteArray,
                "kotlin/ShortArray" => Type::ShortArray,
                "kotlin/CharArray" => Type::CharArray,
                "kotlin/LongArray" => Type::LongArray,
                "kotlin/BooleanArray" => Type::BooleanArray,
                "kotlin/FloatArray" => Type::FloatArray,
                "kotlin/DoubleArray" => Type::DoubleArray,

                "kotlin/Array" if arguments.len() == 1 && arguments[0].ty.is_some() => {
                    let argument = arguments.remove(0);
                    let inner = argument.ty.ok_or_else(invalid)?;
                    if argument.variance == Variance::Out {
                        Type::OutArray(Box::new(inner))
                    } else if inner == Type::String {
                        Type::StringArray
                    } else {
                        Type::Array(Box::new(inner))
                    }
                }
                "kotlin/collections/List" | "kotlin/collections/MutableList"
                    if arguments.len() == 1
                        && arguments[0].ty.is_some()
                        && (arguments[0].variance == Variance::Invariant
                            || name == "kotlin/collections/List"
                                && arguments[0].variance == Variance::Out) =>
                {
                    let inner = Box::new(arguments.remove(0).ty.unwrap());
                    if name.ends_with("/MutableList") {
                        Type::MutableList(inner)
                    } else {
                        Type::List(inner)
                    }
                }
                _ if name.starts_with("kotlin/Function") && !arguments.is_empty() => {
                    let mut types = arguments
                        .into_iter()
                        .map(|a| a.ty.ok_or_else(invalid))
                        .collect::<Result<Vec<_>>>()?;
                    let result = Box::new(types.pop().ok_or_else(invalid)?);
                    let mut extension = false;
                    let mut composable = false;
                    for bytes in p.messages(100)?.into_iter().chain(p.messages(14)?) {
                        let annotation = Proto::parse(bytes)?;
                        let name = metadata_name(
                            self.qualified_names.unwrap_or(self.strings),
                            annotation.integer(1)?,
                        )?;
                        if name == "kotlin/ExtensionFunctionType" {
                            extension = true;
                        }
                        if name == "androidx/compose/runtime/Composable" {
                            annotation.allowed(&[1])?;
                            composable = true;
                        }
                        if matches!(
                            name,
                            "androidx/compose/runtime/ComposableTarget"
                                | "androidx/compose/runtime/ComposableOpenTarget"
                                | "androidx/compose/runtime/ComposableInferredTarget"
                        ) {
                            return Err(Diagnostic::new(
                                0,
                                "Composable callback target schemes are unsupported",
                            )
                            .with_kind(
                                crate::DiagnosticKind::UnsupportedLanguage,
                                "COMPOSE_TARGET_TYPE_UNSUPPORTED",
                            ));
                        }
                    }
                    if composable {
                        if name != "kotlin/Function0"
                            || extension
                            || !types.is_empty()
                            || result.as_ref() != &Type::Unit
                            || suspend_function
                        {
                            return Err(Diagnostic::new(
                                0,
                                "Only zero-argument Unit Compose callbacks are supported",
                            )
                            .with_kind(
                                crate::DiagnosticKind::UnsupportedLanguage,
                                "COMPOSE_CALLBACK_SHAPE_UNSUPPORTED",
                            ));
                        }
                        Type::ComposableUnitFunction
                    } else if extension && !types.is_empty() {
                        Type::ReceiverFunction {
                            receiver: Box::new(types.remove(0)),
                            params: types,
                            result,
                        }
                    } else {
                        Type::Function {
                            params: types,
                            result,
                        }
                    }
                }
                _ => {
                    let name =
                        match name {
                            "kotlin/Any" => "java/lang/Object",
                            "kotlin/Number" => "java/lang/Number",
                            "kotlin/CharSequence" => "java/lang/CharSequence",
                            "kotlin/Throwable" => "java/lang/Throwable",
                            "kotlin/Annotation" => "java/lang/annotation/Annotation",
                            "kotlin/Enum" => "java/lang/Enum",
                            "kotlin/Comparable" => "java/lang/Comparable",
                            "kotlin/Cloneable" => "java/lang/Cloneable",
                            "kotlin/collections/Iterable"
                            | "kotlin/collections/MutableIterable" => "java/lang/Iterable",
                            "kotlin/collections/List" | "kotlin/collections/MutableList" => {
                                "java/util/List"
                            }
                            "kotlin/collections/Iterator"
                            | "kotlin/collections/MutableIterator" => "java/util/Iterator",
                            "kotlin/collections/ListIterator"
                            | "kotlin/collections/MutableListIterator" => "java/util/ListIterator",
                            "kotlin/collections/Map.Entry"
                            | "kotlin/collections/MutableMap.MutableEntry" => "java/util/Map$Entry",
                            "kotlin/collections/Collection"
                            | "kotlin/collections/MutableCollection" => "java/util/Collection",
                            "kotlin/collections/Set" | "kotlin/collections/MutableSet" => {
                                "java/util/Set"
                            }
                            "kotlin/collections/Map" | "kotlin/collections/MutableMap" => {
                                "java/util/Map"
                            }
                            other => other,
                        }
                        .replace('.', "$");
                    if !valid_name(&name) {
                        return Err(invalid());
                    }
                    if arguments.is_empty() {
                        Type::Java(name)
                    } else {
                        Type::Parameterized { name, arguments }
                    }
                }
            }
        };
        if suspend_function {
            let (mut params, result, receiver) = match ty {
                Type::Function { params, result } => (params, result, None),
                Type::ReceiverFunction {
                    receiver,
                    params,
                    result,
                } => (params, result, Some(receiver)),
                _ => return Err(invalid()),
            };
            if *result != Type::Nullable(Box::new(Type::Java("java/lang/Object".into()))) {
                return Err(invalid());
            }
            let Some(Type::Parameterized { name, arguments }) = params.pop() else {
                return Err(invalid());
            };
            if name != "kotlin/coroutines/Continuation" || arguments.len() != 1 {
                return Err(invalid());
            }
            let result = arguments
                .into_iter()
                .next()
                .and_then(|argument| argument.ty)
                .ok_or_else(invalid)?;
            ty = if let Some(receiver) = receiver {
                Type::SuspendReceiverFunction {
                    receiver,
                    params,
                    result: Box::new(result),
                }
            } else {
                Type::SuspendFunction {
                    params,
                    result: Box::new(result),
                }
            };
        }
        if p.integer(3)?.unwrap_or(0) > 1 {
            return Err(invalid());
        }
        if p.integer(3)? == Some(1) {
            ty = Type::Nullable(Box::new(ty));
        }
        if p.integer(4)?.is_some() {
            if p.bytes(5)?.is_none() && p.integer(8)?.is_none() {
                return Err(invalid());
            }
            fn list_bound(ty: &Type) -> Option<(&Type, bool, bool)> {
                match ty {
                    Type::Nullable(inner) => {
                        list_bound(inner).map(|(element, mutable, _)| (element, mutable, true))
                    }
                    Type::List(element) => Some((element, false, false)),
                    Type::MutableList(element) => Some((element, true, false)),
                    _ => None,
                }
            }
            let upper = if matches!(list_bound(&ty), Some((_, true, _))) {
                Some(self.field_at(&p, 5, 8, depth + 1)?)
            } else {
                None
            };
            ty = match (list_bound(&ty), upper.as_ref().and_then(list_bound)) {
                (Some((lower, true, lower_nullable)), Some((upper, false, upper_nullable)))
                    if lower == upper =>
                {
                    let list = Type::FlexibleList(Box::new(lower.clone()));
                    match (lower_nullable, upper_nullable) {
                        (false, false) => list,
                        (false, true) => Type::Platform(Box::new(list)),
                        (true, true) => Type::Nullable(Box::new(list)),
                        (true, false) => return Err(invalid()),
                    }
                }
                _ => Type::Platform(Box::new(ty)),
            };
        }
        Ok(ty)
    }
    fn type_parameters(&mut self, proto: &Proto<'a>, field: u32) -> Result<Vec<TypeParameter>> {
        self.type_parameters_with_reified(proto, field, false)
    }
    fn type_parameters_with_reified(
        &mut self,
        proto: &Proto<'a>,
        field: u32,
        allow_reified: bool,
    ) -> Result<Vec<TypeParameter>> {
        let values = proto.messages(field)?;
        let mut result = Vec::new();
        for bytes in &values {
            let p = Proto::parse(bytes)?;
            let name = metadata_name(self.strings, p.integer(2)?)?.to_owned();
            self.parameters.insert(
                p.integer(1)?.ok_or_else(invalid)?,
                Type::Parameter {
                    name,
                    upper_bound: Box::new(Type::Java("java/lang/Object".into())),
                },
            );
        }
        for bytes in values {
            let p = Proto::parse(bytes)?;
            p.allowed(&[1, 2, 3, 4, 5, 6, 100])?;
            let mut only_input_types = false;
            for annotation in p.messages(100)? {
                let annotation = Proto::parse(annotation)?;
                annotation.allowed(&[1])?;
                if metadata_name(self.strings, annotation.integer(1)?)?
                    != "kotlin/internal/OnlyInputTypes"
                {
                    return Err(invalid());
                }
                only_input_types = true;
            }
            let reified = p.integer(3)?.unwrap_or(0);
            if reified > 1 || (reified != 0 && !allow_reified) {
                return Err(invalid());
            }
            let name = metadata_name(self.strings, p.integer(2)?)?.to_owned();
            let variance = match p.integer(4)?.unwrap_or(2) {
                0 => Variance::In,
                1 => Variance::Out,
                2 => Variance::Invariant,
                _ => return Err(invalid()),
            };
            let mut bounds = p
                .messages(5)?
                .into_iter()
                .map(|b| self.ty(b, 0))
                .collect::<Result<Vec<_>>>()?;
            for i in numbers(&p, 6)? {
                bounds.push(self.ty(self.table.get(i as usize).ok_or_else(invalid)?, 0)?);
            }
            if bounds.is_empty() {
                bounds.push(Type::Nullable(Box::new(Type::Java(
                    "java/lang/Object".into(),
                ))));
            }
            self.parameters.insert(
                p.integer(1)?.ok_or_else(invalid)?,
                Type::Parameter {
                    name: name.clone(),
                    upper_bound: Box::new(bounds[0].clone()),
                },
            );
            result.push(TypeParameter {
                only_input_types,
                reified: reified != 0,
                name,
                variance,
                bounds,
            });
        }
        Ok(result)
    }
    fn parameter(&self, bytes: &'a [u8]) -> Result<(String, Type, bool)> {
        let p = Proto::parse(bytes)?;
        p.allowed(&[1, 2, 3, 4, 5, 6])?;
        let flags = p.integer(1)?.unwrap_or(0);
        if flags & !15 != 0 || flags & 12 == 12 {
            return Err(invalid());
        }
        Ok((
            metadata_name(self.strings, p.integer(2)?)?.into(),
            self.field(&p, 3, 5)?,
            flags & 2 != 0,
        ))
    }
}

pub(super) fn numbers(proto: &Proto<'_>, field: u32) -> Result<Vec<u64>> {
    let mut values = Vec::new();
    for (number, value) in &proto.0 {
        if *number != field {
            continue;
        }
        match value {
            ProtoValue::Integer(i) => values.push(*i),
            ProtoValue::Bytes(bytes) => {
                let mut r = Reader { bytes, offset: 0 };
                while r.offset < bytes.len() {
                    values.push(varint(&mut r)?);
                }
            }
        }
    }
    Ok(values)
}

fn builtin_qualified_names(strings: &[String], bytes: &[u8]) -> Result<Vec<String>> {
    let table = Proto::parse(bytes)?;
    table.allowed(&[1])?;
    let entries = table.messages(1)?;
    fn resolve(
        index: usize,
        entries: &[&[u8]],
        strings: &[String],
        depth: usize,
    ) -> Result<(String, u64)> {
        if depth > 64 {
            return Err(invalid());
        }
        let entry = Proto::parse(entries.get(index).ok_or_else(invalid)?)?;
        entry.allowed(&[1, 2, 3])?;
        let short = metadata_name(strings, entry.integer(2)?)?;
        if short.is_empty() || short.contains(['/', '.', '\0']) {
            return Err(invalid());
        }
        let kind = entry.integer(3)?.unwrap_or(1);
        if kind > 1 {
            return Err(invalid());
        }
        let name = match entry.integer(1)? {
            None | Some(u64::MAX) | Some(0xffff_ffff) => short.into(),
            Some(parent) => {
                let parent = usize::try_from(parent).map_err(|_| invalid())?;
                let (parent, parent_kind) = resolve(parent, entries, strings, depth + 1)?;
                if kind == 1 && parent_kind == 0 {
                    return Err(invalid());
                }
                format!(
                    "{parent}{}{short}",
                    if parent_kind == 0 { "." } else { "/" }
                )
            }
        };
        Ok((name, kind))
    }
    (0..entries.len())
        .map(|index| resolve(index, &entries, strings, 0).map(|(name, _)| name))
        .collect()
}

pub(super) fn builtin_array_factories(bytes: &[u8]) -> Result<Vec<JavaMethod>> {
    parse_builtin_array_factories(bytes).map_err(|error| {
        if error.message.contains("Kotlin builtins") {
            error
        } else {
            Diagnostic::new(
                error.offset,
                "Malformed or unsupported Kotlin builtins metadata resource",
            )
        }
    })
}

fn builtin_fragment(bytes: &[u8]) -> Result<(Vec<String>, Vec<String>, Proto<'_>)> {
    let mut reader = Reader { bytes, offset: 0 };
    let count = reader.u4()?;
    if count != 3 {
        return Err(Diagnostic::new(
            0,
            "Malformed or unsupported Kotlin builtins version header",
        ));
    }
    let version = [reader.u4()?, reader.u4()?, reader.u4()?];
    if version != [1, 0, 7] {
        return Err(Diagnostic::new(
            0,
            "Unsupported Kotlin builtins metadata version",
        ));
    }
    let fragment = Proto::parse(reader.take(bytes.len() - reader.offset)?)?;
    fragment.allowed(&[1, 2, 3, 4])?;
    let string_table = Proto::parse(fragment.bytes(1)?.ok_or_else(invalid)?)?;
    string_table.allowed(&[1])?;
    let strings = string_table
        .messages(1)?
        .into_iter()
        .map(|bytes| {
            std::str::from_utf8(bytes)
                .map(str::to_owned)
                .map_err(|_| invalid())
        })
        .collect::<Result<Vec<_>>>()?;
    let qualified_names =
        builtin_qualified_names(&strings, fragment.bytes(2)?.ok_or_else(invalid)?)?;
    Ok((strings, qualified_names, fragment))
}

pub(super) fn builtin_nullable_to_string(bytes: &[u8]) -> Result<Option<JavaMethod>> {
    let (strings, qualified_names, fragment) = builtin_fragment(bytes)?;
    let package = Proto::parse(fragment.bytes(3)?.ok_or_else(invalid)?)?;
    let mut context = Context::new(&strings, &package)?;
    context.qualified_names = Some(&qualified_names);
    let mut found = None;
    for bytes in package.messages(3)? {
        let function = Proto::parse(bytes)?;
        let name = metadata_name(&strings, function.integer(2)?)?;
        if name != "toString" {
            continue;
        }
        let mut context = context.clone();
        context.set_table(&function)?;
        let flags = function.integer(9)?.unwrap_or(6);
        if flags & !65536 != 6
            || !function.messages(4)?.is_empty()
            || !function.messages(6)?.is_empty()
            || !function.messages(10)?.is_empty()
            || !numbers(&function, 11)?.is_empty()
            || !function.messages(13)?.is_empty()
            || context.field(&function, 5, 8)?
                != Type::Nullable(Box::new(Type::Java("java/lang/Object".into())))
            || context.field(&function, 3, 7)? != Type::String
            || found.is_some()
        {
            return Err(
                Diagnostic::new(0, "Unsupported nullable toString builtin declaration").with_kind(
                    crate::DiagnosticKind::UnsupportedLanguage,
                    "BUILTIN_DECLARATION_UNSUPPORTED",
                ),
            );
        }
        found = Some(JavaMethod {
            owner: "kotlin/<builtins>".into(),
            name: name.into(),
            descriptor: "(Ljava/lang/Object;)Ljava/lang/String;".into(),
            access: 0x09,
            unsupported: false,
            source_property: None,
            kotlin_params: Some(Vec::new()),
            kotlin_result: Some(Type::String),
            kotlin_internal: false,
            library: Some(LibraryMethod {
                java_array_paths: None,
                kotlin_declared: true,
                kotlin_public: true,
                source_name: name.into(),
                receiver: Some(Type::Nullable(Box::new(Type::Java(
                    "java/lang/Object".into(),
                )))),
                ..LibraryMethod::default()
            }),
        });
    }
    Ok(found)
}

fn parse_builtin_array_factories(bytes: &[u8]) -> Result<Vec<JavaMethod>> {
    let (strings, qualified_names, fragment) = builtin_fragment(bytes)?;
    let package = Proto::parse(fragment.bytes(3)?.ok_or_else(invalid)?)?;
    let mut context = Context::new(&strings, &package)?;
    context.qualified_names = Some(&qualified_names);
    let mut result = Vec::new();
    for bytes in package.messages(3)? {
        let function = Proto::parse(bytes)?;
        if function.bytes(5)?.is_some()
            || function.integer(8)?.is_some()
            || !function.messages(10)?.is_empty()
            || !numbers(&function, 11)?.is_empty()
            || !function.messages(13)?.is_empty()
        {
            continue;
        }
        let parameters = function.messages(6)?;
        let [parameter] = parameters.as_slice() else {
            continue;
        };
        let parameter = Proto::parse(parameter)?;
        let vararg = parameter.bytes(4)?.is_some() || parameter.integer(6)?.is_some();
        let name = metadata_name(&strings, function.integer(2)?)?.to_owned();
        if !vararg && name != "arrayOfNulls" {
            continue;
        }
        let flags = function.integer(9)?.unwrap_or(6);
        if flags & 14 != 6
            || flags & !(65536 | 1024 | 6) != 0
            || parameter.integer(1)?.unwrap_or(0) != 0
        {
            continue;
        }
        let mut context = context.clone();
        context.set_table(&function)?;
        let type_parameters = context.type_parameters_with_reified(&function, 4, true)?;
        let array = context.field(&parameter, 3, 5)?;
        let returned = context.field(&function, 3, 7)?;
        if vararg {
            let element = context.field(&parameter, 4, 6)?;
            if array.array_element().as_ref() != Some(&element)
                || returned.array_element().as_ref() != Some(&element)
                || returned.descriptor() != array.descriptor()
            {
                continue;
            }
        } else {
            let [parameter] = type_parameters.as_slice() else {
                continue;
            };
            if !parameter.reified
                || array != Type::Int
                || !matches!(&returned,
                Type::Array(element) if matches!(element.as_ref(), Type::Nullable(t) if matches!(t.as_ref(), Type::Parameter {name, ..} if name == &parameter.name)))
            {
                continue;
            }
        }
        let parameter_name = metadata_name(&strings, parameter.integer(2)?)?.to_owned();
        let descriptor = format!("({}){}", array.descriptor(), returned.descriptor());
        result.push(JavaMethod {
            owner: "kotlin/<builtins>".into(),
            name: name.clone(),
            descriptor,
            access: if vararg { 0x89 } else { 0x09 },
            unsupported: false,
            source_property: None,
            kotlin_params: Some(vec![(parameter_name, array.clone(), false)]),
            kotlin_result: Some(returned),
            kotlin_internal: false,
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
                builtin_array: true,
                abstract_: false,
                kotlin_public: true,
                source_name: name,
                type_parameters,
                receiver: None,
                infix: false,
                operator: false,
                inline: flags & 1024 != 0,
                code: None,
            }),
        });
    }
    Ok(result)
}

pub(super) fn builtin_class_declarations(
    bytes: &[u8],
    classifier: &str,
) -> Result<Vec<JavaMethod>> {
    builtin_declarations(bytes, classifier, None)
}

pub(super) fn builtin_member_declarations(
    bytes: &[u8],
    classifier: &str,
    name: &str,
) -> Result<Vec<JavaMethod>> {
    builtin_declarations(bytes, classifier, Some(name))
}

pub(super) fn builtin_property_type(bytes: &[u8], classifier: &str, name: &str) -> Result<Type> {
    let (strings, qualified_names, class) = builtin_classifier(bytes, classifier)?;
    let mut context = Context::new(&strings, &class)?;
    context.qualified_names = Some(&qualified_names);
    context.type_parameters(&class, 5)?;
    let mut result = None;
    for bytes in class.messages(10)? {
        let property = Proto::parse(bytes)?;
        if metadata_name(&strings, property.integer(2)?)? != name {
            continue;
        }
        let flags = property.integer(11)?.unwrap_or(518);
        if flags & 14 != 6
            || flags & 512 == 0
            || !property.messages(4)?.is_empty()
            || property.bytes(5)?.is_some()
            || property.integer(10)?.is_some()
            || !property.messages(12)?.is_empty()
            || !numbers(&property, 13)?.is_empty()
            || !property.messages(17)?.is_empty()
        {
            return Err(invalid());
        }
        if result.replace(context.field(&property, 3, 9)?).is_some() {
            return Err(invalid());
        }
    }
    result.ok_or_else(invalid)
}

fn builtin_classifier<'a>(
    bytes: &'a [u8],
    classifier: &str,
) -> Result<(Vec<String>, Vec<String>, Proto<'a>)> {
    let (strings, qualified_names, fragment) = builtin_fragment(bytes)?;
    let mut selected = None;
    for bytes in fragment.messages(4)? {
        let class = Proto::parse(bytes)?;
        let index =
            usize::try_from(class.integer(3)?.ok_or_else(invalid)?).map_err(|_| invalid())?;
        if qualified_names.get(index).ok_or_else(invalid)? != classifier {
            continue;
        }
        if selected.replace(class).is_some() {
            return Err(invalid());
        }
    }
    let class = selected.ok_or_else(|| {
        Diagnostic::new(0, format!("Builtin classifier not found: {classifier}")).with_kind(
            crate::DiagnosticKind::MissingDependency,
            "BUILTIN_CLASSIFIER_NOT_FOUND",
        )
    })?;
    Ok((strings, qualified_names, class))
}

pub(super) fn builtin_constructors(bytes: &[u8], classifier: &str) -> Result<Vec<JavaMethod>> {
    let (strings, qualified_names, class) = builtin_classifier(bytes, classifier)?;
    let mut context = Context::new(&strings, &class)?;
    context.qualified_names = Some(&qualified_names);
    context.type_parameters(&class, 5)?;
    let mut methods = Vec::new();
    for bytes in class.messages(8)? {
        let constructor = Proto::parse(bytes)?;
        if constructor.integer(1)?.unwrap_or(6) & 14 != 6 {
            continue;
        }
        let mut params = Vec::new();
        for bytes in constructor.messages(2)? {
            let parameter = Proto::parse(bytes)?;
            if parameter.integer(1)?.unwrap_or(0) != 0
                || parameter.bytes(4)?.is_some()
                || parameter.integer(6)?.is_some()
            {
                return Err(Diagnostic::new(
                    0,
                    "Defaulted and vararg builtin constructors are unsupported",
                )
                .with_kind(
                    crate::DiagnosticKind::UnsupportedLanguage,
                    "BUILTIN_CONSTRUCTOR_SIGNATURE_UNSUPPORTED",
                ));
            }
            params.push((
                metadata_name(&strings, parameter.integer(2)?)?.to_owned(),
                context.field(&parameter, 3, 5)?,
                false,
            ));
        }
        methods.push(JavaMethod {
            library: None,
            owner: classifier.into(),
            name: "<init>".into(),
            descriptor: format!(
                "({})V",
                params
                    .iter()
                    .map(|(_, ty, _)| ty.descriptor())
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
    Ok(methods)
}

fn builtin_declarations(
    bytes: &[u8],
    classifier: &str,
    requested_name: Option<&str>,
) -> Result<Vec<JavaMethod>> {
    let (strings, qualified_names, class) = builtin_classifier(bytes, classifier)?;
    if requested_name.is_none() && !class.messages(5)?.is_empty() {
        return Err(Diagnostic::new(
            0,
            "Generic builtin class member inventories are unsupported",
        )
        .with_kind(
            crate::DiagnosticKind::UnsupportedLanguage,
            "BUILTIN_GENERIC_MEMBERS_UNSUPPORTED",
        ));
    }
    let mut context = Context::new(&strings, &class)?;
    context.qualified_names = Some(&qualified_names);
    context.type_parameters(&class, 5)?;
    let mut result = Vec::new();
    for bytes in class.messages(9)? {
        let function = Proto::parse(bytes)?;
        let name = metadata_name(&strings, function.integer(2)?)?;
        if requested_name.is_some_and(|requested| requested != name) {
            continue;
        }
        let flags = function.integer(9)?.unwrap_or(6);
        if flags & 14 != 6 {
            continue;
        }
        if !function.messages(4)?.is_empty()
            || function.bytes(5)?.is_some()
            || function.integer(8)?.is_some()
            || !function.messages(10)?.is_empty()
            || !numbers(&function, 11)?.is_empty()
            || !function.messages(13)?.is_empty()
        {
            return Err(Diagnostic::new(
                0,
                "Generic, extension, or context builtin member inventories are unsupported",
            )
            .with_kind(
                crate::DiagnosticKind::UnsupportedLanguage,
                "BUILTIN_MEMBER_SIGNATURE_UNSUPPORTED",
            ));
        }
        let mut context = context.clone();
        context.set_table(&function)?;
        let mut descriptor = String::from("(");
        let mut parameters = Vec::new();
        for parameter in function.messages(6)? {
            let parameter = Proto::parse(parameter)?;
            let ty = context.field(&parameter, 3, 5)?;
            if ty == Type::Unit {
                return Err(invalid());
            }
            descriptor.push_str(&ty.descriptor());
            parameters.push((
                metadata_name(&strings, parameter.integer(2)?)?.to_owned(),
                ty,
                parameter.integer(1)?.unwrap_or(0) & 2 != 0,
            ));
        }
        descriptor.push(')');
        let returned = context.field(&function, 3, 7)?;
        descriptor.push_str(&returned.descriptor());
        result.push(JavaMethod {
            owner: classifier.into(),
            name: name.to_owned(),
            descriptor,
            access: 1,
            unsupported: false,
            source_property: None,
            kotlin_params: Some(parameters),
            kotlin_result: Some(returned),
            kotlin_internal: false,
            library: requested_name.map(|_| LibraryMethod {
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
                kotlin_declared: false,
                has_annotations: false,
                abstract_: true,
                builtin_array: false,
                kotlin_public: true,
                source_name: name.to_owned(),
                type_parameters: Vec::new(),
                receiver: None,
                infix: flags & 512 != 0,
                operator: flags & 256 != 0,
                inline: false,
                code: None,
            }),
        });
    }
    result.sort_by(|a, b| (&a.name, &a.descriptor).cmp(&(&b.name, &b.descriptor)));
    if result
        .windows(2)
        .any(|pair| pair[0].name == pair[1].name && pair[0].descriptor == pair[1].descriptor)
    {
        return Err(invalid());
    }
    Ok(result)
}

pub(super) fn value_abi_dependencies(
    annotation: &Annotation,
    class: &JavaClass,
) -> Result<Vec<String>> {
    let kind = integer(annotation, "k")?.unwrap_or(1);
    if !matches!(kind, 1 | 2 | 5) {
        return Ok(Vec::new());
    }
    let bytes = decode(&strings(annotation, "d1")?)?;
    let mut reader = Reader {
        bytes: &bytes,
        offset: 0,
    };
    let length = usize::try_from(varint(&mut reader)?).map_err(|_| invalid())?;
    let names = metadata_strings(reader.take(length)?, &strings(annotation, "d2")?)?;
    let root = Proto::parse(reader.take(bytes.len() - reader.offset)?)?;
    let mut context = Context::new(&names, &root)?;
    if kind == 1 {
        let _ = context.type_parameters(&root, 5)?;
    }
    let mut dependencies = std::collections::BTreeSet::new();
    let mut remember = |logical: &Type, physical: &Type, marker_constructor: bool| {
        let base = match logical.base() {
            Type::Nullable(inner) => inner.base(),
            base => base,
        };
        if marker_constructor || logical.descriptor() != physical.descriptor() {
            if let Type::Java(owner) = base {
                if owner != &class.name {
                    dependencies.insert(owner.clone());
                }
            }
        }
    };
    for (field, constructor) in [(if kind == 1 { 9 } else { 3 }, false), (8, true)] {
        if constructor && kind != 1 {
            continue;
        }
        for bytes in root.messages(field)? {
            let parsed = (|| -> Result<()> {
                let member = Proto::parse(bytes)?;
                let Some(signature) = member.bytes(100)? else {
                    return Ok(());
                };
                let signature = Proto::parse(signature)?;
                let Some(descriptor) = signature.integer(2)?.and_then(|id| names.get(id as usize))
                else {
                    return Ok(());
                };
                let (physical, result) = crate::jvm_descriptor::method_types(descriptor)?;
                let mut scope = context.clone();
                scope.set_table(&member)?;
                if !constructor {
                    let _ = scope.type_parameters(&member, 4)?;
                }
                let mut logical = Vec::new();
                if !constructor && (member.bytes(5)?.is_some() || member.integer(8)?.is_some()) {
                    logical.push(scope.field(&member, 5, 8)?);
                }
                for bytes in member.messages(if constructor { 2 } else { 6 })? {
                    logical.push(scope.parameter(bytes)?.1);
                }
                let skip = usize::from(
                    physical.len() == logical.len() + 1
                        && class
                            .library
                            .as_ref()
                            .is_some_and(|library| library.value_class.is_some()),
                );
                let marker_constructor = constructor
                    && physical.len() == logical.len() + 1
                    && physical.last()
                        == Some(&Type::Java(
                            "kotlin/jvm/internal/DefaultConstructorMarker".into(),
                        ));
                if physical.len() == logical.len() + skip || marker_constructor {
                    for (logical, physical) in logical.iter().zip(&physical[skip..]) {
                        remember(logical, physical, marker_constructor);
                    }
                }
                if !constructor {
                    remember(&scope.field(&member, 3, 7)?, &result, false);
                }
                Ok(())
            })();
            let _ = parsed;
        }
    }
    for bytes in root.messages(if kind == 1 { 10 } else { 4 })? {
        let parsed = (|| -> Result<()> {
            let property = Proto::parse(bytes)?;
            let logical = context.field(&property, 3, 9)?;
            if let Some(signature) = property.bytes(100)? {
                let signature = Proto::parse(signature)?;
                if let Some(getter) = signature.bytes(3)? {
                    let getter = Proto::parse(getter)?;
                    if let Some(descriptor) =
                        getter.integer(2)?.and_then(|id| names.get(id as usize))
                    {
                        let (_, result) = crate::jvm_descriptor::method_types(descriptor)?;
                        remember(&logical, &result, false);
                    }
                }
            }
            Ok(())
        })();
        let _ = parsed;
    }
    Ok(dependencies.into_iter().collect())
}

#[cfg(test)]
pub(super) fn builtin_class_members(
    bytes: &[u8],
    classifier: &str,
) -> Result<Vec<(String, String)>> {
    Ok(builtin_class_declarations(bytes, classifier)?
        .into_iter()
        .map(|method| (method.name, method.descriptor))
        .collect())
}

pub(super) fn module_parts(bytes: &[u8], package: &str) -> Result<Vec<String>> {
    let mut r = Reader { bytes, offset: 0 };
    let count = r.u4()?;
    if !(1..=16).contains(&count) {
        return Err(invalid());
    }
    let mut version = Vec::new();
    for _ in 0..count {
        version.push(r.u4()?);
    }
    if version[0] > 2 {
        return Err(invalid());
    }
    if version[0] > 1 || version.get(1).copied().unwrap_or(0) >= 4 {
        r.u4()?;
    }
    let module = Proto::parse(r.take(bytes.len() - r.offset)?)?;
    let mut result = Vec::new();
    for bytes in module.messages(1)? {
        let p = Proto::parse(bytes)?;
        let name = std::str::from_utf8(p.bytes(1)?.ok_or_else(invalid)?)
            .map_err(|_| invalid())?
            .replace('.', "/");
        if name != package {
            continue;
        }
        for bytes in p.messages(2)? {
            let short = std::str::from_utf8(bytes).map_err(|_| invalid())?;
            let name = if package.is_empty() {
                short.into()
            } else {
                format!("{package}/{short}")
            };
            if !valid_name(&name) {
                return Err(invalid());
            }
            result.push(name);
        }
        let jvm_packages = module.messages(3)?;
        let package_ids = numbers(&p, 6)?;
        for (index, bytes) in p.messages(5)?.into_iter().enumerate() {
            let package_id = package_ids
                .get(index)
                .or_else(|| package_ids.last())
                .ok_or_else(invalid)?;
            let jvm_package =
                std::str::from_utf8(jvm_packages.get(*package_id as usize).ok_or_else(invalid)?)
                    .map_err(|_| invalid())?
                    .replace('.', "/");
            let short = std::str::from_utf8(bytes).map_err(|_| invalid())?;
            let name = if jvm_package.is_empty() {
                short.into()
            } else {
                format!("{jvm_package}/{short}")
            };
            if !valid_name(&name) {
                return Err(invalid());
            }
            result.push(name);
        }
    }
    Ok(result)
}

type ContractRequirements = Vec<(usize, Option<Type>)>;

fn contract_requirements(
    context: &Context<'_>,
    expression: &Proto<'_>,
    depth: usize,
) -> Result<Option<ContractRequirements>> {
    expression.allowed(&[1, 2, 3, 4, 5, 6, 7])?;
    if depth > 32 || !expression.messages(7)?.is_empty() || expression.integer(3)?.is_some() {
        return Ok(None);
    }
    let flags = expression.integer(1)?.unwrap_or(0);
    let mut requirements = Vec::new();
    if let Some(parameter) = expression.integer(2)? {
        let parameter = usize::try_from(parameter).map_err(|_| invalid())?;
        if flags == 3 && expression.bytes(4)?.is_none() && expression.integer(5)?.is_none() {
            requirements.push((parameter, None));
        } else if flags == 0 && (expression.bytes(4)?.is_some() || expression.integer(5)?.is_some())
        {
            let target = context.field(expression, 4, 5)?;
            if !matches!(
                target.base(),
                Type::String
                    | Type::Java(_)
                    | Type::Int
                    | Type::Long
                    | Type::Byte
                    | Type::Short
                    | Type::Char
                    | Type::Boolean
                    | Type::Float
                    | Type::Double
                    | Type::IntArray
                    | Type::LongArray
                    | Type::ByteArray
                    | Type::ShortArray
                    | Type::CharArray
                    | Type::BooleanArray
                    | Type::FloatArray
                    | Type::DoubleArray
                    | Type::StringArray
            ) {
                return Ok(None);
            }
            requirements.push((parameter, Some(target)));
        } else {
            return Ok(None);
        }
    } else if flags != 0 || expression.integer(3)?.is_some() {
        return Ok(None);
    }
    for argument in expression.messages(6)? {
        let expression = Proto::parse(argument)?;
        let Some(nested) = contract_requirements(context, &expression, depth + 1)? else {
            return Ok(None);
        };
        requirements.extend(nested);
    }
    Ok(Some(requirements))
}

fn contracts(
    context: &Context<'_>,
    member: &Proto<'_>,
    parameters: usize,
    receiver: bool,
) -> Result<Vec<ContractEffect>> {
    let Some(bytes) = member.bytes(32)? else {
        return Ok(Vec::new());
    };
    let contract = Proto::parse(bytes)?;
    contract.allowed(&[1])?;
    let mut effects = Vec::new();
    for bytes in contract.messages(1)? {
        let effect = Proto::parse(bytes)?;
        effect.allowed(&[1, 2, 3, 4, 5])?;
        if effect.integer(1)? != Some(0) || effect.integer(5)?.unwrap_or(0) != 0 {
            continue;
        }
        let arguments = effect.messages(2)?;
        let [argument] = arguments.as_slice() else {
            continue;
        };
        let argument = Proto::parse(argument)?;
        argument.allowed(&[1, 3])?;
        if argument.integer(1)?.unwrap_or(0) != 0 {
            continue;
        }
        let returned = match argument.integer(3)? {
            Some(0) => ContractReturn::Boolean(true),
            Some(1) => ContractReturn::Boolean(false),
            Some(2) => ContractReturn::Null,
            _ => continue,
        };
        let Some(conclusion) = effect.bytes(3)? else {
            continue;
        };
        let conclusion = Proto::parse(conclusion)?;
        let Some(requirements) = contract_requirements(context, &conclusion, 0)? else {
            continue;
        };
        if requirements
            .iter()
            .any(|(parameter, _)| *parameter > parameters || *parameter == 0 && !receiver)
        {
            return Err(invalid());
        }
        effects.push(ContractEffect {
            returned,
            requirements,
        });
    }
    Ok(effects)
}

struct MemberTypes<'a> {
    value_classes: &'a crate::value_abi::Registry,
    vararg_index: Option<usize>,
    parameter_modes: Vec<crate::syntax::InlineParameterMode>,
    contracts: Vec<ContractEffect>,
    params: Vec<(String, Type, bool)>,
    result: Type,
    receiver: Option<Type>,
    type_parameters: Vec<TypeParameter>,
    flags: u64,
}

fn retain_unsupported_extension(
    method: &mut JavaMethod,
    receiver: &Option<Type>,
    params: &[(String, Type, bool)],
    result: &Type,
    type_parameters: &[TypeParameter],
    flags: u64,
) {
    if !method.unsupported
        || !matches!(
            receiver.as_ref().map(Type::base),
            Some(Type::Parameterized { .. })
        )
    {
        return;
    }
    method.kotlin_params = Some(params.to_vec());
    method.kotlin_result = Some(result.clone());
    if let Some(library) = &mut method.library {
        library.receiver = receiver.clone();
        library.type_parameters = type_parameters.to_vec();
        library.inline = flags & 1024 != 0;
        library.infix = flags & 512 != 0;
        library.operator = flags & 256 != 0;
    }
}

fn attach_member(
    class: &mut JavaClass,
    attributes: &[Attributes],
    name: &str,
    types: MemberTypes<'_>,
    signature: Option<&[u8]>,
    strings: &[String],
    property: Option<String>,
) -> Result<()> {
    let MemberTypes {
        value_classes: values,
        vararg_index,
        mut parameter_modes,
        contracts,
        params,
        result,
        receiver,
        type_parameters,
        flags,
    } = types;
    let mut all = Vec::new();
    if let Some(ty) = &receiver {
        all.push(ty.descriptor());
    }
    all.extend(params.iter().map(|(_, ty, _)| ty.descriptor()));
    if name == "<init>" {
        if let Some(outer) = class.enclosing_instance() {
            all.insert(0, format!("L{outer};"));
        }
    }
    let suspend_ = flags & (1 << 13) != 0;
    let descriptor = if suspend_ {
        format!(
            "({}Lkotlin/coroutines/Continuation;)Ljava/lang/Object;",
            all.concat()
        )
    } else {
        format!("({}){}", all.concat(), result.descriptor())
    };
    let (jvm_name, jvm_descriptor, explicit_descriptor) = if let Some(bytes) = signature {
        let p = Proto::parse(bytes)?;
        p.allowed(&[1, 2])?;
        (
            p.integer(1)?
                .map(|i| metadata_name(strings, Some(i)))
                .transpose()?
                .unwrap_or(name),
            p.integer(2)?
                .map(|i| metadata_name(strings, Some(i)))
                .transpose()?
                .unwrap_or(&descriptor),
            p.integer(2)?.is_some(),
        )
    } else {
        (name, descriptor.as_str(), false)
    };
    let matching = class
        .methods
        .iter()
        .enumerate()
        .filter(|(_, m)| m.name == jvm_name && m.descriptor == jvm_descriptor)
        .map(|(i, _)| i)
        .collect::<Vec<_>>();
    let [index] = matching.as_slice() else {
        if !explicit_descriptor {
            let named = class
                .methods
                .iter()
                .enumerate()
                .filter(|(_, method)| method.name == jvm_name)
                .map(|(index, _)| index)
                .collect::<Vec<_>>();
            if let [index] = named.as_slice() {
                retain_unsupported_extension(
                    &mut class.methods[*index],
                    &receiver,
                    &params,
                    &result,
                    &type_parameters,
                    flags,
                );
            }
        }
        return Err(invalid());
    };
    if name == "<init>"
        && attributes[*index].annotations.iter().any(|annotation| {
            annotation.name == "Lkotlin/Deprecated;"
                && annotation.values.iter().any(|(name, value)| {
                    name == "level"
                        && matches!(value, AnnotationValue::Enum { descriptor, name }
                            if descriptor == "Lkotlin/DeprecationLevel;" && name == "HIDDEN")
                })
        })
    {
        return Err(invalid());
    }
    super::compose_abi::validate_member(
        &params,
        &result,
        receiver.as_ref(),
        flags,
        &type_parameters,
        attributes[*index].signature.as_deref(),
        class
            .library
            .as_ref()
            .map_or(&[][..], |library| library.type_parameters.as_slice()),
    )?;
    let own = class
        .library
        .as_ref()
        .and_then(|library| library.value_class.as_ref());
    let mut registry = values.clone();
    if let Some(info) = own {
        registry.insert(class.name.clone(), info.clone());
    }
    let mut logical = receiver
        .iter()
        .cloned()
        .chain(params.iter().map(|(_, ty, _)| ty.clone()))
        .collect::<Vec<_>>();
    let value_dispatch = own.is_some() && name != "<init>" && class.methods[*index].access & 8 != 0;
    if value_dispatch {
        logical.insert(0, Type::Java(class.name.clone()));
    }
    let physical_result = match (name, own) {
        ("<init>", Some(info)) => info.carrier.clone(),
        _ => crate::value_abi::physical(&result, &registry),
    };
    let physical = format!(
        "({}){}",
        logical
            .iter()
            .map(|ty| crate::value_abi::physical(ty, &registry).descriptor())
            .collect::<String>(),
        physical_result.descriptor()
    );
    let constructor_marker = name == "<init>"
        && own.is_none()
        && class.enclosing_instance().is_none()
        && explicit_descriptor
        && params
            .iter()
            .any(|(_, ty, _)| crate::value_abi::value_parameter(ty, &registry))
        && jvm_descriptor
            == physical.replace(")V", "Lkotlin/jvm/internal/DefaultConstructorMarker;)V")
        && class.methods[*index].access & 0x1000 != 0
        && class.methods.iter().any(|method| {
            method.name == "<init>" && method.descriptor == physical && method.access & 2 != 0
        });
    let compose = super::compose_abi::callable(
        &attributes[*index],
        &class.methods[*index],
        &logical,
        &result,
        flags,
        receiver.is_some()
            || value_dispatch
            || !type_parameters.is_empty()
            || own.is_some()
            || class
                .library
                .as_ref()
                .is_none_or(|library| library.package.is_none())
            || vararg_index.is_some(),
        params.iter().any(|(_, _, default)| *default),
    );
    let compose = match compose {
        Ok(compose) => compose,
        Err(error) => {
            let method = &mut class.methods[*index];
            method.kotlin_params = Some(params.clone());
            method.kotlin_result = Some(result.clone());
            method.source_property = property.clone();
            if let Some(library) = &mut method.library {
                library.receiver = receiver.clone();
                library.type_parameters = type_parameters.clone();
            }
            return Err(error);
        }
    };
    if compose.is_none()
        && jvm_descriptor != descriptor
        && jvm_descriptor != physical
        && !constructor_marker
    {
        let (logical_parameters, _) = descriptor.split_once(')').ok_or_else(invalid)?;
        let (physical_parameters, physical_result) =
            jvm_descriptor.split_once(')').ok_or_else(invalid)?;
        if !explicit_descriptor
            || logical_parameters != physical_parameters
            || result.is_reference()
            || result == Type::Unit
            || physical_result != Type::Nullable(Box::new(result.clone())).descriptor()
        {
            retain_unsupported_extension(
                &mut class.methods[*index],
                &receiver,
                &params,
                &result,
                &type_parameters,
                flags,
            );
            return Err(invalid());
        }
    }
    if let Some(signature) = &attributes[*index].signature {
        let class_parameters = class
            .library
            .as_ref()
            .map_or(&[][..], |c| c.type_parameters.as_slice());
        let mut signature_parameters = class_parameters.to_vec();
        signature_parameters.extend(type_parameters.iter().cloned());
        let (signature_parameters, signature_params, signature_result) =
            signature::method(signature, &signature_parameters)?;
        if signature_parameters.len() != type_parameters.len()
            || signature_parameters
                .iter()
                .zip(&type_parameters)
                .any(|(physical, logical)| {
                    physical.name != logical.name
                        || physical.bounds.first().map(Type::descriptor)
                            != logical.bounds.first().map(Type::descriptor)
                })
        {
            return Err(invalid());
        }
        let erased = format!(
            "({}){}",
            signature_params
                .iter()
                .map(Type::descriptor)
                .collect::<String>(),
            signature_result.descriptor()
        );
        let inner_signature = name == "<init>"
            && class
                .enclosing_instance()
                .is_some_and(|outer| jvm_descriptor == format!("(L{outer};{}", &erased[1..]));
        let marker_signature = constructor_marker
            && jvm_descriptor
                == erased.replace(")V", "Lkotlin/jvm/internal/DefaultConstructorMarker;)V");
        if erased != jvm_descriptor && !inner_signature && !marker_signature {
            return Err(invalid());
        }
    }
    let mut default_code = None;
    if compose.is_none() && params.iter().any(|(_, _, default)| *default) {
        if params.len() > 64 {
            return Err(invalid());
        }
        let original = &class.methods[*index];
        let default_descriptor = if name == "<init>" {
            physical.as_str()
        } else {
            jvm_descriptor
        };
        let closing = default_descriptor.find(')').ok_or_else(invalid)?;
        let (storage, _) = crate::jvm_descriptor::method_types(default_descriptor)?;
        let storage =
            crate::value_abi::default_storage(&params, &storage, usize::from(suspend_), &registry)
                .ok_or_else(invalid)?;
        let parameters = storage.iter().map(Type::descriptor).collect::<String>();
        let (bridge_name, bridge_descriptor) = if name == "<init>" {
            (
                "<init>".into(),
                format!(
                    "({parameters}{}Lkotlin/jvm/internal/DefaultConstructorMarker;)V",
                    "I".repeat(params.len().div_ceil(32))
                ),
            )
        } else {
            let dispatch = if original.access & 8 == 0 {
                format!("L{};", class.name)
            } else {
                String::new()
            };
            (
                format!("{jvm_name}$default"),
                format!(
                    "({dispatch}{parameters}{}Ljava/lang/Object;){}",
                    "I".repeat(params.len().div_ceil(32)),
                    &default_descriptor[closing + 1..]
                ),
            )
        };
        let bridge = class.methods.iter().position(|method| {
            method.name == bridge_name
                && method.descriptor == bridge_descriptor
                && method.access & 0x1000 != 0
        });
        if let Some(bridge) = bridge {
            default_code = attributes[bridge].code.clone();
        } else if !class.kotlin_interface {
            return Err(invalid());
        }
    }
    let observed = &attributes[*index].only_input_type_parameters;
    if observed
        .iter()
        .any(|i| !type_parameters.get(*i).is_some_and(|p| p.only_input_types))
    {
        return Err(invalid());
    }
    let method = &mut class.methods[*index];
    if flags & (1 << 14 | 1 << 12) != 0
        || flags & 14 == 2 && name != "<init>"
        || attributes[*index].unsupported
    {
        return Err(invalid());
    }
    method.kotlin_params = Some(params);
    method.kotlin_result = Some(result);
    method.kotlin_internal = flags & 14 == 0;
    method.source_property = property;
    method.unsupported = false;
    if receiver.is_some() {
        parameter_modes.insert(0, crate::syntax::InlineParameterMode::Ordinary);
    }
    method.library = Some(LibraryMethod {
        java_array_paths: None,
        compose,
        stable_result: attributes[*index]
            .annotations
            .iter()
            .any(|annotation| annotation.name == "Landroidx/compose/runtime/Stable;"),
        default_code,
        vararg_index,
        contracts,
        value_dispatch,
        suspend_,
        kotlin_declared: true,
        has_annotations: flags & 1 != 0,
        parameter_modes,
        reified_arguments: Vec::new(),
        builtin_array: false,
        abstract_: flags & 0x30 == 32,
        kotlin_public: flags & 14 == 6,
        source_name: name.into(),
        type_parameters,
        receiver,
        infix: flags & 512 != 0,
        operator: flags & 256 != 0,
        inline: flags & 1024 != 0,
        code: attributes[*index].code.clone(),
    });
    Ok(())
}

fn remember_callable(
    class: &mut JavaClass,
    name: &str,
    member: &Proto<'_>,
    strings: &[String],
) -> Result<()> {
    let signature = member.bytes(100)?.map(Proto::parse).transpose()?;
    let jvm_name = signature
        .as_ref()
        .map(|s| s.integer(1))
        .transpose()?
        .flatten()
        .map(|i| metadata_name(strings, Some(i)))
        .transpose()?
        .unwrap_or(name);
    let descriptor = signature
        .as_ref()
        .map(|s| s.integer(2))
        .transpose()?
        .flatten()
        .map(|i| metadata_name(strings, Some(i)))
        .transpose()?;
    for method in &mut class.methods {
        if method.name == jvm_name
            && descriptor.is_none_or(|d| method.descriptor == d)
            && method.library.is_none()
        {
            method.library = Some(LibraryMethod {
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
                builtin_array: false,
                abstract_: member
                    .integer(if name == "<init>" { 1 } else { 9 })?
                    .unwrap_or(6)
                    & 0x30
                    == 32,
                kotlin_public: member
                    .integer(if name == "<init>" { 1 } else { 9 })?
                    .unwrap_or(6)
                    & 14
                    == 6,
                source_name: name.into(),
                type_parameters: Vec::new(),
                receiver: None,
                infix: false,
                operator: false,
                inline: false,
                code: None,
            });
        }
    }
    Ok(())
}

pub(super) fn class_is_singleton(annotation: &Annotation) -> Result<bool> {
    if integer(annotation, "k")?.unwrap_or(1) != 1 {
        return Ok(false);
    }
    let bytes = decode(&strings(annotation, "d1")?)?;
    let mut reader = Reader {
        bytes: &bytes,
        offset: 0,
    };
    let length = usize::try_from(varint(&mut reader)?).map_err(|_| invalid())?;
    reader.take(length)?;
    let proto = Proto::parse(reader.take(bytes.len() - reader.offset)?)?;
    Ok(matches!((proto.integer(1)?.unwrap_or(6) >> 6) & 7, 5 | 6))
}

pub(super) fn companion_has_fields(annotation: &Annotation) -> Result<bool> {
    if integer(annotation, "k")?.unwrap_or(1) != 1 {
        return Ok(false);
    }
    let bytes = decode(&strings(annotation, "d1")?)?;
    let mut reader = Reader {
        bytes: &bytes,
        offset: 0,
    };
    let length = usize::try_from(varint(&mut reader)?).map_err(|_| invalid())?;
    reader.take(length)?;
    let proto = Proto::parse(reader.take(bytes.len() - reader.offset)?)?;
    if (proto.integer(1)?.unwrap_or(6) >> 6) & 7 != 6 {
        return Ok(false);
    }
    for property in proto.messages(10)? {
        let property = Proto::parse(property)?;
        if let Some(signature) = property.bytes(100)?
            && Proto::parse(signature)?.bytes(1)?.is_some()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn attach(
    annotation: &Annotation,
    class: &mut JavaClass,
    attributes: &[Attributes],
    field_attributes: &[Attributes],
) -> Result<()> {
    attach_with_values(
        annotation,
        class,
        attributes,
        field_attributes,
        &Default::default(),
    )
}
pub(super) fn attach_with_values(
    annotation: &Annotation,
    class: &mut JavaClass,
    attributes: &[Attributes],
    field_attributes: &[Attributes],
    values: &crate::value_abi::Registry,
) -> Result<()> {
    let kind = integer(annotation, "k")?.unwrap_or(1);
    if !matches!(kind, 1 | 2 | 5) {
        return Err(invalid());
    }
    if !supported_metadata_version(annotation)? {
        return Err(invalid());
    }
    let bytes = decode(&strings(annotation, "d1")?)?;
    let mut r = Reader {
        bytes: &bytes,
        offset: 0,
    };
    let length = usize::try_from(varint(&mut r)?).map_err(|_| invalid())?;
    let strings = metadata_strings(r.take(length)?, &strings(annotation, "d2")?)?;
    let proto = Proto::parse(r.take(bytes.len() - r.offset)?)?;
    let mut ctx = Context::new(&strings, &proto)?;
    if kind == 1 && metadata_name(&strings, proto.integer(3)?)?.replace('.', "$") != class.name {
        return Err(invalid());
    }
    let parameters = if kind == 1 {
        ctx.type_parameters(&proto, 5)?
    } else {
        Vec::new()
    };
    let mut supertypes = if kind == 1 {
        proto
            .messages(6)?
            .into_iter()
            .map(|b| ctx.ty(b, 0))
            .collect::<Result<Vec<_>>>()?
    } else {
        Vec::new()
    };
    if kind == 1 {
        for i in numbers(&proto, 2)? {
            supertypes.push(ctx.ty(ctx.table.get(i as usize).ok_or_else(invalid)?, 0)?);
        }
    }
    if kind == 1 {
        let declared = supertypes
            .iter()
            .map(Type::descriptor)
            .filter(|d| d != "Ljava/lang/Object;")
            .collect::<Vec<_>>();
        let actual = class
            .super_name
            .iter()
            .chain(class.interfaces.iter())
            .filter(|n| n.as_str() != "java/lang/Object")
            .map(|n| format!("L{n};"))
            .filter(|descriptor| {
                declared.contains(descriptor)
                    || !matches!(
                        descriptor.as_str(),
                        "Lkotlin/jvm/internal/markers/KMappedMarker;"
                            | "Lkotlin/jvm/internal/markers/KMutableIterable;"
                            | "Lkotlin/jvm/internal/markers/KMutableCollection;"
                            | "Lkotlin/jvm/internal/markers/KMutableList;"
                            | "Lkotlin/jvm/internal/markers/KMutableIterator;"
                            | "Lkotlin/jvm/internal/markers/KMutableListIterator;"
                            | "Lkotlin/jvm/internal/markers/KMutableMap;"
                            | "Lkotlin/jvm/internal/markers/KMutableMap$Entry;"
                            | "Lkotlin/jvm/internal/markers/KMutableSet;"
                    )
            })
            .collect::<Vec<_>>();
        if declared != actual {
            return Err(invalid());
        }
    }
    let package = if kind == 1 {
        None
    } else {
        Some(
            text(annotation, "pn")?
                .unwrap_or_else(|| {
                    class
                        .name
                        .rsplit_once('/')
                        .map_or("", |(p, _)| p)
                        .replace('/', ".")
                })
                .replace('.', "/"),
        )
    };
    let facade = if kind == 5 {
        text(annotation, "xs")?
    } else {
        None
    };
    let mut type_aliases = Vec::new();
    if kind != 1 {
        for bytes in proto.messages(5)? {
            let alias = Proto::parse(bytes)?;
            let flags = alias.integer(1)?.unwrap_or(6);
            if flags & 14 != 6 {
                continue;
            }
            let mut context = ctx.clone();
            let parameters = context.type_parameters(&alias, 3)?;
            if let Ok(expanded) = context.field(&alias, 6, 7) {
                type_aliases.push(LibraryTypeAlias {
                    name: metadata_name(&strings, alias.integer(2)?)?.into(),
                    type_parameters: parameters,
                    expanded,
                });
            }
        }
    }
    let class_flags = proto.integer(1)?.unwrap_or(6);
    class.library = Some(LibraryClass {
        compose_stability: if kind == 1 && class.access & 0x200 != 0 && class_flags & 1 == 0 {
            super::compose_abi::Stability::UnmarkedInterface
        } else {
            super::compose_abi::Stability::Unknown
        },
        value_class: if kind == 1 && class_flags & 8192 != 0 {
            let mut info = crate::value_abi::ValueClassInfo {
                property: metadata_name(&strings, proto.integer(17)?)?.into(),
                carrier: if proto.bytes(18)?.is_some() || proto.integer(19)?.is_some() {
                    ctx.field(&proto, 18, 19)?
                } else {
                    let property_name = metadata_name(&strings, proto.integer(17)?)?;
                    let property = proto
                        .messages(10)?
                        .into_iter()
                        .find_map(|bytes| {
                            let property = Proto::parse(bytes).ok()?;
                            (metadata_name(&strings, property.integer(2).ok()?).ok()?
                                == property_name)
                                .then_some(property)
                        })
                        .ok_or_else(invalid)?;
                    ctx.field(&property, 3, 9)?
                },
            };
            if let Type::Java(inner) = &info.carrier
                && let Some(nested) = values.get(inner)
            {
                let descriptor = nested.carrier.descriptor();
                if class.methods.iter().any(|m| {
                    m.name == "unbox-impl"
                        && m.access & 9 == 1
                        && m.descriptor == format!("(){descriptor}")
                }) && class.methods.iter().any(|m| {
                    m.name == "box-impl"
                        && m.access & 9 == 9
                        && m.descriptor == format!("({descriptor})L{};", class.name)
                }) {
                    info.carrier = nested.carrier.clone();
                }
            }
            Some(info)
        } else {
            None
        },
        companion_name: if kind == 1 {
            proto
                .integer(4)?
                .map(|name| metadata_name(&strings, Some(name)).map(str::to_owned))
                .transpose()?
        } else {
            None
        },
        kotlin_visibility: (kind == 1).then_some(((class_flags >> 1) & 7) as u8),
        type_aliases,
        type_parameters: parameters,
        supertypes,
        package,
        multifile_facade: facade.clone(),
    });
    class.kotlin_class = true;
    class.kotlin_interface = class.access & 0x200 != 0;
    class.sealed_ = kind == 1 && class_flags & 48 == 48;
    class.sealed_subclasses = if class.sealed_ {
        numbers(&proto, 16)?
            .into_iter()
            .map(|id| {
                let name = metadata_name(&strings, Some(id))?.replace('.', "$");
                if !valid_name(&name) {
                    return Err(invalid());
                }
                Ok(name)
            })
            .collect::<Result<Vec<_>>>()?
    } else {
        Vec::new()
    };
    if class.sealed_subclasses.len() > 256 {
        return Err(invalid());
    }
    class.sealed_subclasses.sort();
    class.sealed_subclasses.dedup();

    class.kotlin_fun_interface = kind == 1 && class.kotlin_interface && class_flags & 16384 != 0;
    class.unsupported = kind == 1
        && (class_flags & (2048 | 4096) != 0
            || class.library.as_ref().is_some_and(|library| {
                library.value_class.as_ref().is_some_and(|info| {
                    !library.type_parameters.is_empty()
                        || !matches!(
                            info.carrier,
                            Type::Int
                                | Type::Long
                                | Type::Byte
                                | Type::Short
                                | Type::String
                                | Type::Nullable(_)
                        )
                })
            })
            || !matches!((class_flags >> 6) & 7, 0 | 1 | 2 | 5 | 6)
            || (class_flags >> 6) & 7 == 2
                && (class.access & 0x4000 == 0
                    || class.super_name.as_deref() != Some("java/lang/Enum")));
    for method in &mut class.methods {
        method.unsupported = true;
    }
    for (field, constructor) in [(if kind == 1 { 9 } else { 3 }, false), (8, true)] {
        if constructor && kind != 1 {
            continue;
        }
        for bytes in proto.messages(field)? {
            let member = Proto::parse(bytes)?;
            let mut context = ctx.clone();
            let source_name = if constructor {
                "<init>"
            } else {
                metadata_name(&strings, member.integer(2)?)?
            };
            remember_callable(class, source_name, &member, &strings)?;
            let parsed = (|| -> Result<()> {
                context.set_table(&member)?;
                let flags = member
                    .integer(if constructor { 1 } else { 9 })?
                    .unwrap_or(6);
                let tps = if constructor {
                    Vec::new()
                } else {
                    context.type_parameters_with_reified(&member, 4, flags & 1024 != 0)?
                };
                let parameter_modes = member
                    .messages(if constructor { 2 } else { 6 })?
                    .into_iter()
                    .map(|bytes| {
                        let flags = Proto::parse(bytes)?.integer(1)?.unwrap_or(0);
                        match flags & 12 {
                            0 => Ok(crate::syntax::InlineParameterMode::Ordinary),
                            4 => Ok(crate::syntax::InlineParameterMode::Crossinline),
                            8 => Ok(crate::syntax::InlineParameterMode::Noinline),
                            _ => Err(invalid()),
                        }
                    })
                    .collect::<Result<Vec<_>>>()?;
                if flags & 1024 == 0
                    && parameter_modes
                        .iter()
                        .any(|mode| *mode != crate::syntax::InlineParameterMode::Ordinary)
                {
                    return Err(invalid());
                }
                if !member.messages(10)?.is_empty() || !member.messages(13)?.is_empty() {
                    return Err(invalid());
                }
                let name = if constructor {
                    "<init>"
                } else {
                    metadata_name(&strings, member.integer(2)?)?
                };
                let mut flags = member
                    .integer(if constructor { 1 } else { 9 })?
                    .unwrap_or(6);
                for parameter in member.messages(if constructor { 2 } else { 6 })? {
                    if Proto::parse(parameter)?.integer(1)?.unwrap_or(0) & 1 != 0 {
                        flags |= 1;
                    }
                }
                let params = member
                    .messages(if constructor { 2 } else { 6 })?
                    .into_iter()
                    .map(|p| context.parameter(p))
                    .collect::<Result<Vec<_>>>()?;
                let mut vararg_index = None;
                for (index, bytes) in member
                    .messages(if constructor { 2 } else { 6 })?
                    .into_iter()
                    .enumerate()
                {
                    let parameter = Proto::parse(bytes)?;
                    if parameter.bytes(4)?.is_some() || parameter.integer(6)?.is_some() {
                        if vararg_index.replace(index).is_some() {
                            return Err(invalid());
                        }
                        let element = context.field(&parameter, 4, 6)?;
                        if params[index].2
                            || params[index].1.array_element().as_ref() != Some(&element)
                        {
                            return Err(invalid());
                        }
                    }
                }
                let result = if constructor {
                    Type::Unit
                } else {
                    context.field(&member, 3, 7)?
                };
                let receiver = if !constructor
                    && (member.bytes(5)?.is_some() || member.integer(8)?.is_some())
                {
                    Some(context.field(&member, 5, 8)?)
                } else {
                    None
                };
                attach_member(
                    class,
                    attributes,
                    name,
                    MemberTypes {
                        value_classes: values,
                        vararg_index,
                        contracts: if constructor {
                            Vec::new()
                        } else {
                            contracts(&context, &member, params.len(), receiver.is_some())?
                        },
                        parameter_modes,
                        params,
                        result,
                        receiver,
                        type_parameters: tps,
                        flags,
                    },
                    member.bytes(100)?,
                    &strings,
                    None,
                )
            })();
            let _ = parsed;
        }
    }
    for bytes in proto.messages(if kind == 1 { 10 } else { 4 })? {
        let property = Proto::parse(bytes)?;
        let mut context = ctx.clone();
        let parsed = (|| -> Result<()> {
            let type_parameters = context.type_parameters(&property, 4)?;
            let unsupported_parameter_shadowing = kind == 1
                && type_parameters.iter().any(|parameter| {
                    ctx.parameters.values().any(
                        |ty| matches!(ty, Type::Parameter { name, .. } if name == &parameter.name),
                    )
                });
            if unsupported_parameter_shadowing {
                return Err(invalid());
            }
            let flags = property.integer(11)?.unwrap_or(518);
            if flags & (1 << 16) != 0 {
                return Err(invalid());
            }
            let name = metadata_name(&strings, property.integer(2)?)?;
            if name.is_empty() || !name.is_ascii() {
                return Err(invalid());
            }
            let ty = context.field(&property, 3, 9)?;
            let receiver = if property.bytes(5)?.is_some() || property.integer(10)?.is_some() {
                Some(context.field(&property, 5, 10)?)
            } else {
                None
            };
            let sig = Proto::parse(property.bytes(100)?.ok_or_else(invalid)?)?;
            if receiver.is_none() && type_parameters.is_empty() {
                if let Some(bytes) = sig.bytes(1)? {
                    let field_signature = Proto::parse(bytes)?;
                    let field_name = field_signature
                        .integer(1)?
                        .map(|index| metadata_name(&strings, Some(index)))
                        .transpose()?
                        .unwrap_or(name);
                    let descriptor = field_signature
                        .integer(2)?
                        .map(|index| metadata_name(&strings, Some(index)))
                        .transpose()?
                        .map(str::to_owned)
                        .unwrap_or_else(|| ty.descriptor());
                    if descriptor == ty.descriptor() {
                        if let Some((index, field)) =
                            class.fields.iter_mut().enumerate().find(|(_, field)| {
                                field.name == field_name && field.descriptor == descriptor
                            })
                        {
                            let attributes = field_attributes.get(index).ok_or_else(invalid)?;
                            let nullable = matches!(ty, Type::Nullable(_));
                            let annotations_supported =
                                attributes.annotations.iter().all(|annotation| {
                                    annotation.values.is_empty()
                                        && match annotation.name.as_str() {
                                            "Lkotlin/jvm/JvmField;" => true,
                                            "Lorg/jetbrains/annotations/NotNull;" => {
                                                ty.is_reference() && !nullable
                                            }
                                            "Lorg/jetbrains/annotations/Nullable;" => nullable,
                                            _ => false,
                                        }
                                });
                            if !attributes.unsupported
                                && attributes.signature.is_none()
                                && attributes.type_annotation_targets.is_empty()
                                && annotations_supported
                                && field.access & 0x1000 == 0
                            {
                                field.unsupported = false;
                            }
                            field.kotlin = Some(KotlinField {
                                stable: flags & (48 | 256 | 4096 | 32768) == 0
                                    && property.integer(7)?.unwrap_or(flags & 63) & 64 == 0
                                    && field.access & 0x18 == 0x10,
                                name: name.into(),
                                ty: ty.clone(),
                                visibility: ((flags >> 1) & 7) as u8,
                                constant: flags & (2048 | 8192 | 256 | 1024) == 2048 | 8192
                                    && field.access & 0x18 == 0x18,
                            });
                        }
                    }
                }
            }
            let accessor_flags = |field| -> Result<u64> {
                let accessor = property.integer(field)?.unwrap_or(flags & 63);
                if accessor & !(63 | 64 | 256) != 0 {
                    return Err(invalid());
                }
                Ok(accessor & 63 | if accessor & 256 != 0 { 1024 } else { 0 })
            };
            if flags & 512 != 0 {
                attach_member(
                    class,
                    attributes,
                    &crate::check::getter_name(name),
                    MemberTypes {
                        value_classes: values,
                        vararg_index: None,
                        parameter_modes: Vec::new(),
                        contracts: Vec::new(),
                        params: Vec::new(),
                        result: ty.clone(),
                        receiver: receiver.clone(),
                        type_parameters: type_parameters.clone(),
                        flags: accessor_flags(7)?,
                    },
                    sig.bytes(3)?,
                    &strings,
                    Some(name.into()),
                )?;
            }
            if flags & 1024 != 0 {
                attach_member(
                    class,
                    attributes,
                    &crate::check::setter_name(name),
                    MemberTypes {
                        value_classes: values,
                        vararg_index: None,
                        parameter_modes: Vec::new(),
                        contracts: Vec::new(),
                        params: vec![("value".into(), ty, false)],
                        result: Type::Unit,
                        receiver,
                        type_parameters,
                        flags: accessor_flags(8)?,
                    },
                    sig.bytes(4)?,
                    &strings,
                    Some(name.into()),
                )?;
            }
            Ok(())
        })();
        let _ = parsed;
    }
    if let Some(info) = class
        .library
        .as_ref()
        .and_then(|library| library.value_class.clone())
    {
        if let Some(constructor) = class
            .methods
            .iter()
            .find(|method| method.name == "constructor-impl" && !method.unsupported)
            .cloned()
        {
            let mut constructor = constructor;
            constructor.name = "<init>".into();
            constructor.descriptor = format!("({})V", info.carrier.descriptor());
            constructor.access &= 7;
            constructor.kotlin_result = Some(Type::Unit);
            if let Some(existing) = class.methods.iter_mut().find(|existing| {
                existing.name == constructor.name && existing.descriptor == constructor.descriptor
            }) {
                *existing = constructor;
            } else {
                class.methods.push(constructor);
            }
        }
    } else {
        let constructors = class
            .methods
            .iter()
            .filter(|method| {
                method.name == "<init>" && !method.unsupported && method.access & 2 != 0
            })
            .cloned()
            .collect::<Vec<_>>();
        for constructor in constructors {
            let descriptor = constructor
                .descriptor
                .replace(")V", "Lkotlin/jvm/internal/DefaultConstructorMarker;)V");
            if let Some(marker) = class.methods.iter_mut().find(|method| {
                method.name == "<init>" && method.descriptor == descriptor && method.access & 1 != 0
            }) {
                marker.kotlin_params = constructor.kotlin_params;
                marker.kotlin_result = constructor.kotlin_result;
                marker.kotlin_internal = constructor.kotlin_internal;
                marker.library = constructor.library;
                marker.unsupported = false;
            }
        }
    }
    if let Some(owner) = class
        .library
        .as_ref()
        .and_then(|library| library.multifile_facade.clone())
    {
        for method in &mut class.methods {
            if method.access & 2 == 0 {
                method.owner = owner.clone();
            }
        }
    }
    Ok(())
}

pub(super) fn annotation_parameters(
    annotation: &Annotation,
    expected: &str,
) -> Result<(Vec<String>, Vec<Type>, Option<String>)> {
    if integer(annotation, "k")?.unwrap_or(1) != 1 {
        return Err(invalid());
    }
    if !supported_metadata_version(annotation)? {
        return Err(invalid());
    }
    let bytes = decode(&strings(annotation, "d1")?)?;
    let mut reader = Reader {
        bytes: &bytes,
        offset: 0,
    };
    let length = usize::try_from(varint(&mut reader)?).map_err(|_| invalid())?;
    let names = metadata_strings(reader.take(length)?, &strings(annotation, "d2")?)?;
    let proto = Proto::parse(reader.take(bytes.len() - reader.offset)?)?;
    if (proto.integer(1)?.unwrap_or(6) >> 6) & 7 != 4
        || metadata_name(&names, proto.integer(3)?)?.replace('.', "$") != expected
    {
        return Err(invalid());
    }
    if !proto.messages(5)?.is_empty() {
        return Err(
            Diagnostic::new(0, "Generic annotation metadata is unsupported").with_kind(
                crate::DiagnosticKind::UnsupportedLanguage,
                "GENERIC_ANNOTATION_UNSUPPORTED",
            ),
        );
    }
    let context = Context::new(&names, &proto)?;
    let constructors = proto.messages(8)?;
    let [constructor] = constructors.as_slice() else {
        return Err(invalid());
    };
    let constructor = Proto::parse(constructor)?;
    let mut parameters = Vec::new();
    let mut types = Vec::new();
    let mut vararg = None;
    for value in constructor.messages(2)? {
        let value = Proto::parse(value)?;
        let name = metadata_name(&names, value.integer(2)?)?.to_owned();
        if parameters.contains(&name) {
            return Err(invalid());
        }
        if value.bytes(4)?.is_some() || value.integer(6)?.is_some() {
            if vararg.is_some() {
                return Err(invalid());
            }
            vararg = Some(name.clone());
        }
        let ty = context.field(&value, 3, 5)?;
        types.push(match ty {
            Type::OutArray(inner) if inner.as_ref() == &Type::String => Type::StringArray,
            Type::OutArray(inner) => Type::Array(inner),
            ty => ty,
        });
        parameters.push(name);
    }
    Ok((parameters, types, vararg))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn var(mut value: u64) -> Vec<u8> {
        let mut bytes = Vec::new();
        while value >= 128 {
            bytes.push(value as u8 | 128);
            value >>= 7;
        }
        bytes.push(value as u8);
        bytes
    }
    fn int(number: u32, value: u64) -> Vec<u8> {
        [var(u64::from(number) << 3), var(value)].concat()
    }
    fn blob(number: u32, value: &[u8]) -> Vec<u8> {
        [
            var((u64::from(number) << 3) | 2),
            var(value.len() as u64),
            value.to_vec(),
        ]
        .concat()
    }
    fn builtin_fixture(name: &str, vararg: bool, matching_result: bool, receiver: bool) -> Vec<u8> {
        let strings = ["kotlin", "Int", "IntArray", name, "elements"]
            .into_iter()
            .flat_map(|text| blob(1, text.as_bytes()))
            .collect::<Vec<_>>();
        let package_name = int(2, 0);
        let int_name = [int(1, 0), int(2, 1), int(3, 0)].concat();
        let array_name = [int(1, 0), int(2, 2), int(3, 0)].concat();
        let names = [
            blob(1, &package_name),
            blob(1, &int_name),
            blob(1, &array_name),
        ]
        .concat();
        let element = int(6, 1);
        let array = int(6, 2);
        let mut parameter = [int(2, 4), blob(3, &array)].concat();
        if vararg {
            parameter.extend(blob(4, &element));
        }
        let mut function = [
            int(2, 3),
            blob(3, if matching_result { &array } else { &element }),
            blob(6, &parameter),
        ]
        .concat();
        if receiver {
            function.extend(blob(5, &element));
        }
        let fragment = [
            blob(1, &strings),
            blob(2, &names),
            blob(3, &blob(3, &function)),
        ]
        .concat();
        [
            [3u32, 1, 0, 7]
                .into_iter()
                .flat_map(u32::to_be_bytes)
                .collect::<Vec<_>>(),
            fragment,
        ]
        .concat()
    }

    #[test]
    fn builtin_class_inventory_uses_declared_names_and_signatures() {
        let strings = [
            "kotlin",
            "Probe",
            "Int",
            "Boolean",
            "argument",
            "arbitraryMember",
        ]
        .into_iter()
        .flat_map(|value| blob(1, value.as_bytes()))
        .collect::<Vec<_>>();
        let names = [
            blob(1, &int(2, 0)),
            blob(1, &[int(1, 0), int(2, 1), int(3, 0)].concat()),
            blob(1, &[int(1, 0), int(2, 2), int(3, 0)].concat()),
            blob(1, &[int(1, 0), int(2, 3), int(3, 0)].concat()),
        ]
        .concat();
        let function = [
            int(2, 5),
            blob(3, &int(6, 3)),
            blob(6, &[int(2, 4), blob(3, &int(6, 2))].concat()),
        ]
        .concat();
        let class = [int(3, 1), blob(9, &function)].concat();
        let header = [3u32, 1, 0, 7]
            .into_iter()
            .flat_map(u32::to_be_bytes)
            .collect::<Vec<_>>();
        let fixture = [
            header.clone(),
            blob(1, &strings),
            blob(2, &names),
            blob(4, &class),
        ]
        .concat();
        assert_eq!(
            builtin_class_members(&fixture, "kotlin/Probe").unwrap(),
            [("arbitraryMember".into(), "(I)Z".into())]
        );
        assert_eq!(
            builtin_class_members(&fixture, "kotlin/Missing")
                .unwrap_err()
                .code,
            "BUILTIN_CLASSIFIER_NOT_FOUND"
        );
        let generic = [
            header,
            blob(1, &strings),
            blob(2, &names),
            blob(4, &[class, blob(5, &[])].concat()),
        ]
        .concat();
        assert_eq!(
            builtin_class_members(&generic, "kotlin/Probe")
                .unwrap_err()
                .code,
            "BUILTIN_GENERIC_MEMBERS_UNSUPPORTED"
        );
        assert!(builtin_class_members(&fixture[..8], "kotlin/Probe").is_err());
    }

    #[test]
    fn pinned_any_member_inventory_matches_its_jvm_contract() {
        let standard = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("references/kotlinc/lib/kotlin-stdlib.jar");
        let bytes = archive::read(&standard, "kotlin/kotlin.kotlin_builtins")
            .unwrap()
            .unwrap();
        assert_eq!(
            builtin_class_members(&bytes, "kotlin/Any").unwrap(),
            [
                ("equals".into(), "(Ljava/lang/Object;)Z".into()),
                ("hashCode".into(), "()I".into()),
                ("toString".into(), "()Ljava/lang/String;".into()),
            ]
        );
        let declarations = builtin_class_declarations(&bytes, "kotlin/Any").unwrap();
        let equality = declarations
            .iter()
            .find(|method| method.name == "equals")
            .unwrap();
        assert_eq!(
            equality.kotlin_params.as_ref().unwrap(),
            &[(
                "other".into(),
                Type::Nullable(Box::new(Type::Java("java/lang/Object".into()))),
                false
            )]
        );
        assert_eq!(
            declarations
                .iter()
                .find(|method| method.name == "toString")
                .unwrap()
                .kotlin_result,
            Some(Type::String)
        );
    }

    #[test]
    fn pinned_builtin_resource_exposes_supported_array_declarations() {
        let standard = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("references/kotlinc/lib/kotlin-stdlib.jar");
        let bytes = archive::read(&standard, "kotlin/kotlin.kotlin_builtins")
            .unwrap()
            .unwrap();
        let methods = builtin_array_factories(&bytes).unwrap();
        assert_eq!(
            methods
                .iter()
                .map(|method| method.name.as_str())
                .collect::<Vec<_>>(),
            [
                "arrayOf",
                "arrayOfNulls",
                "booleanArrayOf",
                "byteArrayOf",
                "charArrayOf",
                "doubleArrayOf",
                "floatArrayOf",
                "intArrayOf",
                "longArrayOf",
                "shortArrayOf"
            ]
        );
        for method in &methods {
            assert_eq!(method.owner, "kotlin/<builtins>");
            if method.name == "arrayOfNulls" {
                assert_eq!(method.access, 0x09);
                assert_eq!(method.descriptor, "(I)[Ljava/lang/Object;");
                assert!(method.library.as_ref().unwrap().type_parameters[0].reified);
                continue;
            }
            assert_eq!(method.access, 0x89);
            assert!(method.library.as_ref().unwrap().builtin_array);
            assert_eq!(method.kotlin_params.as_ref().unwrap()[0].0, "elements");
            let parameter = &method.kotlin_params.as_ref().unwrap()[0].1;
            let result = method.kotlin_result.as_ref().unwrap();
            assert_eq!(parameter.array_element(), result.array_element());
            assert_eq!(parameter.descriptor(), result.descriptor());
        }
        assert_eq!(
            methods[0].library.as_ref().unwrap().type_parameters[0].name,
            "T"
        );
        assert!(
            matches!(&methods[0].kotlin_params.as_ref().unwrap()[0].1, Type::OutArray(element)
            if matches!(element.as_ref(), Type::Parameter { name, .. } if name == "T"))
        );
        assert!(
            matches!(methods[0].kotlin_result.as_ref().unwrap(), Type::Array(element)
            if matches!(element.as_ref(), Type::Parameter { name, .. } if name == "T"))
        );
        for (name, descriptor) in [("intArrayOf", "([I)[I"), ("shortArrayOf", "([S)[S")] {
            assert_eq!(
                methods
                    .iter()
                    .find(|method| method.name == name)
                    .unwrap()
                    .descriptor,
                descriptor
            );
        }
    }

    #[test]
    fn builtin_array_declarations_are_selected_by_shape_and_not_name() {
        let methods =
            builtin_array_factories(&builtin_fixture("renamedCollector", true, true, false))
                .unwrap();
        assert_eq!(methods.len(), 1);
        assert_eq!(methods[0].name, "renamedCollector");
        assert_eq!(methods[0].descriptor, "([I)[I");
        for (vararg, matching_result, receiver) in [
            (false, true, false),
            (true, false, false),
            (true, true, true),
        ] {
            assert!(
                builtin_array_factories(&builtin_fixture(
                    "arrayOf",
                    vararg,
                    matching_result,
                    receiver
                ))
                .unwrap()
                .is_empty()
            );
        }
    }

    #[test]
    fn builtin_metadata_headers_and_resources_are_checked() {
        let valid = builtin_fixture("renamed", true, true, false);
        for end in 0..valid.len() {
            if let Err(error) = builtin_array_factories(&valid[..end]) {
                assert!(error.message.contains("Kotlin builtins"));
            }
        }
        let mut wrong_version = valid.clone();
        wrong_version[15] = 8;
        assert!(builtin_array_factories(&wrong_version).is_err());
        let mut wrong_count = valid.clone();
        wrong_count[3] = 17;
        assert!(builtin_array_factories(&wrong_count).is_err());
        let mut wrong_wire = valid;
        wrong_wire[16] = 15;
        assert!(builtin_array_factories(&wrong_wire).is_err());
    }

    #[test]
    fn qualified_builtin_names_distinguish_packages_classes_and_cycles() {
        let strings = vec!["kotlin".into(), "Outer".into(), "Inner".into()];
        let table = [
            blob(1, &int(2, 0)),
            blob(1, &[int(1, 0), int(2, 1), int(3, 0)].concat()),
            blob(1, &[int(1, 1), int(2, 2), int(3, 0)].concat()),
        ]
        .concat();
        assert_eq!(
            builtin_qualified_names(&strings, &table).unwrap(),
            ["kotlin", "kotlin/Outer", "kotlin/Outer.Inner"]
        );
        let cycle = blob(1, &[int(1, 0), int(2, 0)].concat());
        assert!(builtin_qualified_names(&strings, &cycle).is_err());
        let missing = blob(1, &[int(1, 10), int(2, 0)].concat());
        assert!(builtin_qualified_names(&strings, &missing).is_err());
    }

    #[test]
    fn ordinary_metadata_still_rejects_reified_type_parameters() {
        let strings = vec!["T".into()];
        let bytes = blob(4, &[int(1, 0), int(2, 0), int(3, 1)].concat());
        let proto = Proto::parse(&bytes).unwrap();
        let mut context = Context::new(&strings, &proto).unwrap();
        assert!(context.type_parameters(&proto, 4).is_err());
    }

    fn metadata_annotation(kind: u32, strings: &[&str], proto: &[u8]) -> Annotation {
        let table = blob(1, &int(1, strings.len() as u64));
        let bytes = [var(table.len() as u64), table, proto.to_vec()].concat();
        let encoded = std::iter::once('\0')
            .chain(bytes.into_iter().map(char::from))
            .collect::<String>();
        Annotation {
            name: "Lkotlin/Metadata;".into(),
            values: vec![
                ("k".into(), AnnotationValue::Integer(kind)),
                (
                    "mv".into(),
                    AnnotationValue::Array(vec![
                        AnnotationValue::Integer(2),
                        AnnotationValue::Integer(3),
                        AnnotationValue::Integer(0),
                    ]),
                ),
                (
                    "d1".into(),
                    AnnotationValue::Array(vec![AnnotationValue::String(encoded)]),
                ),
                (
                    "d2".into(),
                    AnnotationValue::Array(
                        strings
                            .iter()
                            .map(|text| AnnotationValue::String((*text).into()))
                            .collect(),
                    ),
                ),
            ],
        }
    }

    fn bare_metadata_class(name: &str, access: u16) -> JavaClass {
        JavaClass {
            sealed_: false,
            sealed_subclasses: Vec::new(),
            annotation_definition: None,
            library: None,
            name: name.into(),
            access,
            super_name: Some("java/lang/Object".into()),
            interfaces: Vec::new(),
            methods: Vec::new(),
            fields: Vec::new(),
            kotlin_class: false,
            unsupported: false,
            kotlin_interface: false,
            kotlin_fun_interface: false,
        }
    }

    #[test]
    fn metadata_versions_bound_package_and_annotation_decoding() {
        for (version, accepted) in [
            (vec![1, 3, 0], false),
            (vec![1, 4, 0], true),
            (vec![1, 7, 0], true),
            (vec![1, 9, 0], true),
            (vec![1, 10, 0], false),
            (vec![2, 0, 0], true),
            (vec![2, 3, 0], true),
            (vec![2, 4, 0], false),
            (vec![3, 0, 0], false),
            (vec![2], false),
            (vec![], false),
        ] {
            let mut annotation = metadata_annotation(2, &["sample"], &[]);
            annotation.values[1].1 = AnnotationValue::Array(
                version
                    .iter()
                    .copied()
                    .map(AnnotationValue::Integer)
                    .collect(),
            );
            assert_eq!(supported_metadata_version(&annotation).unwrap(), accepted);
            let mut class = bare_metadata_class("sample/LegacyKt", 1);
            assert_eq!(
                attach(&annotation, &mut class, &[], &[]).is_ok(),
                accepted,
                "{version:?}"
            );
            if accepted {
                assert_eq!(class.library.unwrap().package.as_deref(), Some("sample"));
            }
        }
    }

    #[test]
    fn boxed_metadata_results_require_explicit_descriptors_and_matching_parameters() {
        for (physical, explicit, parameter, accepted) in [
            ("()Ljava/lang/Integer;", true, false, true),
            ("()Ljava/lang/Integer;", false, false, false),
            ("()Ljava/lang/Long;", true, false, false),
            ("(Ljava/lang/String;)Ljava/lang/Integer;", true, true, false),
        ] {
            let mut signature = int(1, 1);
            if explicit {
                signature.extend(int(2, 3));
            }
            let mut function = [
                int(2, 1),
                blob(3, &int(6, 2)),
                int(9, 150),
                blob(100, &signature),
            ]
            .concat();
            if parameter {
                function.extend(blob(6, &[int(2, 4), blob(3, &int(6, 2))].concat()));
            }
            let proto = [int(1, 6), int(3, 0), blob(9, &function)].concat();
            let annotation = metadata_annotation(
                1,
                &[
                    "sample/BoxReturn",
                    "read",
                    "kotlin/Int",
                    physical,
                    "argument",
                ],
                &proto,
            );
            let mut class = bare_metadata_class("sample/BoxReturn", 0x31);
            class.methods.push(JavaMethod {
                library: None,
                owner: class.name.clone(),
                name: "read".into(),
                descriptor: physical.into(),
                access: 1,
                unsupported: false,
                source_property: None,
                kotlin_params: None,
                kotlin_result: None,
                kotlin_internal: false,
            });
            attach(&annotation, &mut class, &[Attributes::default()], &[]).unwrap();
            assert_eq!(
                !class.methods[0].unsupported, accepted,
                "{physical}, explicit={explicit}"
            );
            if accepted {
                assert_eq!(class.methods[0].kotlin_result, Some(Type::Int));
            }
        }
    }

    #[test]
    fn metadata_decodes_functional_interface_identity_and_abstract_member_modality() {
        for (fun, abstract_) in [(false, true), (true, true), (true, false)] {
            let function = [
                int(2, 2),
                blob(3, &int(6, 3)),
                int(9, 6 | if abstract_ { 32 } else { 16 }),
            ]
            .concat();
            let proto = [
                int(1, 102 | if fun { 16384 } else { 0 }),
                int(3, 0),
                blob(6, &int(6, 1)),
                blob(9, &function),
            ]
            .concat();
            let annotation = metadata_annotation(
                1,
                &["sample/Action", "kotlin/Any", "run", "kotlin/Unit"],
                &proto,
            );
            let mut class = bare_metadata_class("sample/Action", 0x601);
            class.methods.push(JavaMethod {
                library: None,
                owner: class.name.clone(),
                name: "run".into(),
                descriptor: "()V".into(),
                access: 0x401,
                unsupported: false,
                source_property: None,
                kotlin_params: None,
                kotlin_result: None,
                kotlin_internal: false,
            });
            attach(&annotation, &mut class, &[Attributes::default()], &[]).unwrap();
            assert_eq!(class.kotlin_fun_interface, fun);
            assert_eq!(
                class.methods[0].library.as_ref().unwrap().abstract_,
                abstract_
            );
        }
    }

    #[test]
    fn metadata_exposes_public_aliases_and_keeps_private_aliases_out_of_library_index() {
        let visible = [
            int(1, 6),
            int(2, 0),
            blob(4, &int(6, 2)),
            blob(6, &int(6, 2)),
        ]
        .concat();
        let hidden = [
            int(1, 2),
            int(2, 1),
            blob(4, &int(6, 2)),
            blob(6, &int(6, 2)),
        ]
        .concat();
        let proto = [blob(5, &visible), blob(5, &hidden)].concat();
        let annotation = metadata_annotation(2, &["Visible", "Hidden", "kotlin/String"], &proto);
        let mut class = bare_metadata_class("sample/AliasesKt", 0x31);
        attach(&annotation, &mut class, &[], &[]).unwrap();
        let aliases = &class.library.as_ref().unwrap().type_aliases;
        assert_eq!(aliases.len(), 1);
        assert_eq!(aliases[0].name, "Visible");
        assert_eq!(aliases[0].expanded, Type::String);
    }

    #[test]
    fn module_package_remapping_preserves_source_and_jvm_packages() {
        let parts = [
            blob(1, b"p"),
            blob(2, b"PlainKt"),
            blob(5, b"HiddenKt"),
            blob(6, &[0]),
        ]
        .concat();
        let module = [blob(1, &parts), blob(3, b"impl")].concat();
        let mut bytes = [3u32, 2, 3, 0, 0]
            .into_iter()
            .flat_map(u32::to_be_bytes)
            .collect::<Vec<_>>();
        bytes.extend(module);
        assert_eq!(
            module_parts(&bytes, "p").unwrap(),
            ["p/PlainKt", "impl/HiddenKt"]
        );
        assert!(module_parts(&bytes, "other").unwrap().is_empty());
    }
    #[test]
    fn cyclic_type_tables_are_bounded() {
        let argument = blob(2, &blob(2, &int(6, 0)));
        let direct = [int(6, 0), argument].concat();
        let strings = vec!["sample/Box".into()];
        let parameter = blob(2, &int(3, 0));
        let recursive = [int(6, 0), parameter].concat();
        let context = Context {
            strings: &strings,
            qualified_names: None,
            table: vec![&recursive],
            first_nullable: None,
            parameters: BTreeMap::new(),
        };
        assert!(context.ty(&direct, 0).is_ok());
        let reference = int(7, 0);
        assert!(
            context
                .field(&Proto::parse(&reference).unwrap(), 3, 7)
                .is_err()
        );
    }
    #[test]
    fn only_input_type_metadata_is_narrowly_decoded() {
        for (annotation_name, accepted) in [
            ("kotlin/internal/OnlyInputTypes", true),
            ("sample/Unknown", false),
        ] {
            let strings = vec!["T".into(), annotation_name.into()];
            let mut context = Context {
                strings: &strings,
                qualified_names: None,
                table: Vec::new(),
                first_nullable: None,
                parameters: BTreeMap::new(),
            };
            let parameter = [int(1, 0), int(2, 0), blob(100, &int(1, 1))].concat();
            let bytes = blob(4, &parameter);
            let proto = Proto::parse(&bytes).unwrap();
            let result = context.type_parameters(&proto, 4);
            assert_eq!(result.is_ok(), accepted);
            if let Ok(parameters) = result {
                assert!(parameters[0].only_input_types);
            }
        }
    }
}
