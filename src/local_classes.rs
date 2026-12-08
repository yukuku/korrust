use crate::{
    Diagnostic, DiagnosticKind, Result,
    syntax::{self, Expr, ExprKind, Statement, StatementKind, Type},
};
use std::collections::{HashMap, HashSet};

pub(crate) struct Context {
    pub owner: String,
    pub short_name: String,
    pub enclosing_owner: String,
    pub function: syntax::Function,
}
pub(crate) struct Extracted {
    pub class: syntax::ClassDecl,
    pub context: Context,
}
#[derive(Clone, Default)]
struct Scope {
    classes: HashMap<String, (String, String)>,
    values: HashSet<String>,
}
struct Lowering {
    owner: String,
    function: syntax::Function,
    parameters: HashSet<String>,
    aliases: Vec<(String, String, usize)>,
    extracted: Vec<Extracted>,
    used_owners: HashSet<String>,
}
fn unsupported(offset: usize, code: &'static str, message: &str) -> Diagnostic {
    Diagnostic::new(offset, message).with_kind(DiagnosticKind::UnsupportedLanguage, code)
}
fn rewrite_type(
    ty: &mut Type,
    scope: &Scope,
    parameters: &HashSet<String>,
    offset: usize,
    holder: bool,
) -> Result<()> {
    if holder {
        let name = match ty {
            Type::Java(name) | Type::Parameterized { name, .. } => Some(name),
            _ => None,
        };
        if name.is_some_and(|name| scope.classes.contains_key(name)) {
            return Err(unsupported(
                offset,
                "LOCAL_CLASS_SHAPE_UNSUPPORTED",
                "Local class constructor types referring to local classifiers require unsupported metadata",
            ));
        }
    }
    match ty {
        Type::Java(name) | Type::Parameterized { name, .. } | Type::Parameter { name, .. }
            if holder && parameters.contains(name) =>
        {
            return Err(unsupported(
                offset,
                "LOCAL_CLASS_CAPTURE_UNSUPPORTED",
                "Local class captures an enclosing type parameter",
            ));
        }
        _ => {}
    }
    match ty {
        Type::Java(name) => {
            if let Some((_, alias)) = scope.classes.get(name) {
                *name = alias.clone();
            }
        }
        Type::Parameterized { name, arguments } => {
            if let Some((_, alias)) = scope.classes.get(name) {
                *name = alias.clone();
            }
            for argument in arguments {
                if let Some(ty) = &mut argument.ty {
                    rewrite_type(ty, scope, parameters, offset, holder)?;
                }
            }
        }
        Type::Nullable(ty)
        | Type::Platform(ty)
        | Type::List(ty)
        | Type::MutableList(ty)
        | Type::FlexibleList(ty)
        | Type::Array(ty)
        | Type::OutArray(ty)
        | Type::ThreadLocal(ty) => rewrite_type(ty, scope, parameters, offset, holder)?,
        Type::Function { params, result } | Type::SuspendFunction { params, result } => {
            for ty in params {
                rewrite_type(ty, scope, parameters, offset, holder)?;
            }
            rewrite_type(result, scope, parameters, offset, holder)?;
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
            rewrite_type(receiver, scope, parameters, offset, holder)?;
            for ty in params {
                rewrite_type(ty, scope, parameters, offset, holder)?;
            }
            rewrite_type(result, scope, parameters, offset, holder)?;
        }
        _ => {}
    }
    Ok(())
}
impl Lowering {
    fn ty(&self, ty: &mut Type, scope: &Scope, offset: usize) -> Result<()> {
        rewrite_type(ty, scope, &self.parameters, offset, false)
    }
    fn block(&mut self, body: &mut Vec<Statement>, inherited: &Scope, allowed: bool) -> Result<()> {
        self.block_scope(body, inherited, allowed).map(|_| ())
    }
    fn block_scope(
        &mut self,
        body: &mut Vec<Statement>,
        inherited: &Scope,
        allowed: bool,
    ) -> Result<Scope> {
        let mut scope = inherited.clone();
        let mut declared = HashSet::new();
        let mut result = Vec::new();
        for mut statement in std::mem::take(body) {
            let offset = statement.offset;
            match &mut statement.kind {
                StatementKind::LocalClass(class) => {
                    if !allowed {
                        return Err(unsupported(
                            offset,
                            "LOCAL_CLASS_CONTEXT_UNSUPPORTED",
                            "Local class declaration in this callable context is unsupported",
                        ));
                    }
                    if scope.values.contains(&class.name) {
                        return Err(unsupported(
                            offset,
                            "LOCAL_CLASS_BINDING_COLLISION_UNSUPPORTED",
                            "Local class name conflicts with an enclosing value or callable binding",
                        ));
                    }
                    if !declared.insert(class.name.clone()) {
                        return Err(Diagnostic::new(
                            offset,
                            "Conflicting local class declarations",
                        )
                        .with_kind(DiagnosticKind::InvalidKotlin, "LOCAL_CLASS_REDECLARATION"));
                    }
                    if class.private
                        || class.internal
                        || class.inner
                        || class.value_
                        || class.data
                        || class.open
                        || class.abstract_
                        || class.sealed_
                        || !class.type_params.is_empty()
                        || !class.super_types.is_empty()
                        || class.super_class.is_some()
                        || !class.interfaces.is_empty()
                        || !class.interface_delegates.is_empty()
                        || !class.annotations.is_empty()
                        || class.param_annotations.iter().any(|a| !a.is_empty())
                        || !class.constructor_annotations.is_empty()
                        || class.constructor_visibility != 1
                        || class.defaults.iter().any(Option::is_some)
                        || !class.properties.is_empty()
                        || !class.methods.is_empty()
                        || !class.initializers.is_empty()
                        || !class.nested.is_empty()
                        || class.companion.is_some()
                        || !class.secondary_constructors.is_empty()
                    {
                        return Err(unsupported(
                            offset,
                            "LOCAL_CLASS_SHAPE_UNSUPPORTED",
                            "Local classes require an ordinary final primary constructor holder without captures, defaults or body declarations",
                        ));
                    }
                    let owner = format!("{}${}${}", self.owner, self.function.name, class.name);
                    if !self.used_owners.insert(owner.clone()) {
                        return Err(unsupported(
                            offset,
                            "LOCAL_CLASS_NAME_COLLISION_UNSUPPORTED",
                            "Local class declarations produce the same JVM binary name",
                        ));
                    }
                    let alias = format!("<local-class-{offset}>");
                    scope
                        .classes
                        .insert(class.name.clone(), (owner.clone(), alias.clone()));
                    self.aliases.push((alias, owner.clone(), offset));
                    for (_, ty) in &mut class.params {
                        rewrite_type(ty, &scope, &self.parameters, offset, true)?;
                    }
                    self.extracted.push(Extracted {
                        class: (**class).clone(),
                        context: Context {
                            owner,
                            short_name: class.name.clone(),
                            enclosing_owner: self.owner.clone(),
                            function: self.function.clone(),
                        },
                    });
                    continue;
                }
                StatementKind::LocalFunction(function) => {
                    for (_, ty) in &mut function.params {
                        self.ty(ty, &scope, offset)?;
                    }
                    self.ty(&mut function.result, &scope, offset)?;
                    let mut nested = scope.clone();
                    nested
                        .values
                        .extend(function.params.iter().map(|(n, _)| n.clone()));
                    nested.values.insert(function.name.clone());
                    self.block(&mut function.body, &nested, false)?;
                    scope.values.insert(function.name.clone());
                }
                StatementKind::Block(body) => self.block(body, &scope, allowed)?,
                StatementKind::Labeled(_, statement) => {
                    let mut body = vec![(**statement).clone()];
                    self.block(&mut body, &scope, allowed)?;
                    if let Some(value) = body.pop() {
                        **statement = value;
                    }
                }
                StatementKind::Let(name, _, ty, value)
                | StatementKind::DelegatedLocal(name, _, ty, value) => {
                    if let Some(ty) = ty {
                        self.ty(ty, &scope, offset)?;
                    }
                    self.expr(value, &scope, allowed)?;
                    scope.values.insert(name.clone());
                }
                StatementKind::Declare(name, _, ty) => {
                    self.ty(ty, &scope, offset)?;
                    scope.values.insert(name.clone());
                }
                StatementKind::Destructure(entries, _, value) => {
                    self.expr(value, &scope, allowed)?;
                    for entry in entries {
                        if let Some(ty) = &mut entry.ty {
                            self.ty(ty, &scope, offset)?;
                        }
                        if let Some(name) = &entry.name {
                            scope.values.insert(name.clone());
                        }
                    }
                }
                StatementKind::ForUntil(name, from, to, body) => {
                    self.expr(from, &scope, allowed)?;
                    self.expr(to, &scope, allowed)?;
                    let mut nested = scope.clone();
                    nested.values.insert(name.clone());
                    self.block(body, &nested, allowed)?;
                }
                StatementKind::ForEach(name, value, body) => {
                    self.expr(value, &scope, allowed)?;
                    let mut nested = scope.clone();
                    nested.values.insert(name.clone());
                    self.block(body, &nested, allowed)?;
                }
                StatementKind::If(value, yes, no) => {
                    self.expr(value, &scope, allowed)?;
                    self.block(yes, &scope, allowed)?;
                    self.block(no, &scope, allowed)?;
                }
                StatementKind::While(value, body) => {
                    self.expr(value, &scope, allowed)?;
                    self.block(body, &scope, allowed)?;
                }
                StatementKind::DoWhile(value, body) => {
                    let nested = self.block_scope(body, &scope, allowed)?;
                    self.expr(value, &nested, allowed)?;
                }
                StatementKind::When(value, _, _) | StatementKind::WhenBinding(_, value, _, _) => {
                    self.expr(value, &scope, allowed)?;
                    let mut nested = scope.clone();
                    if let StatementKind::WhenBinding(name, ..) = &statement.kind {
                        nested.values.insert(name.clone());
                    }
                    let (branches, otherwise) = match &mut statement.kind {
                        StatementKind::When(_, b, o) | StatementKind::WhenBinding(_, _, b, o) => {
                            (b, o)
                        }
                        _ => unreachable!(),
                    };
                    for (conditions, body) in branches {
                        for condition in conditions {
                            self.expr(condition, &nested, allowed)?;
                        }
                        self.block(body, &nested, allowed)?;
                    }
                    if let Some(body) = otherwise {
                        self.block(body, &nested, allowed)?;
                    }
                }
                StatementKind::IndexAssign(a, b, c) => {
                    self.expr(a, &scope, allowed)?;
                    self.expr(b, &scope, allowed)?;
                    self.expr(c, &scope, allowed)?;
                }
                StatementKind::IndicesAssign(a, indices, c) => {
                    self.expr(a, &scope, allowed)?;
                    for b in indices {
                        self.expr(b, &scope, allowed)?;
                    }
                    self.expr(c, &scope, allowed)?;
                }
                StatementKind::PropertyAssign(a, _, b)
                | StatementKind::SafePropertyAssign(a, _, b)
                | StatementKind::LvalueCompoundAssign(a, _, b) => {
                    self.expr(a, &scope, allowed)?;
                    self.expr(b, &scope, allowed)?;
                }
                StatementKind::Assign(_, value)
                | StatementKind::AddAssign(_, value)
                | StatementKind::CompoundAssign(_, _, value)
                | StatementKind::Throw(value)
                | StatementKind::Expression(value) => self.expr(value, &scope, allowed)?,
                StatementKind::Return(Some(value)) => self.expr(value, &scope, allowed)?,
                _ => {}
            }
            result.push(statement);
        }
        *body = result;
        Ok(scope)
    }
    fn expr(&mut self, expr: &mut Expr, scope: &Scope, allowed: bool) -> Result<()> {
        let offset = expr.offset;
        match &mut expr.kind {
            ExprKind::Name(name) => {
                if !scope.values.contains(name) {
                    if let Some((_, alias)) = scope.classes.get(name) {
                        *name = alias.clone();
                    }
                }
            }
            ExprKind::Block(body) => self.block(body, scope, allowed)?,
            ExprKind::Lambda(value) => {
                let mut nested = scope.clone();
                nested.values.insert("it".into());
                self.expr(value, &nested, false)?;
            }
            ExprKind::LambdaWithParams { params, body } => {
                let mut nested = scope.clone();
                if params.is_none() {
                    nested.values.insert("it".into());
                }
                if let Some(params) = params {
                    for param in params {
                        if let Some(ty) = &mut param.ty {
                            self.ty(ty, scope, offset)?;
                        }
                        nested.values.insert(param.name.clone());
                    }
                }
                self.block(body, &nested, false)?;
            }
            ExprKind::Try {
                body,
                catches,
                finally,
            } => {
                self.block(body, scope, allowed)?;
                for catch in catches {
                    self.ty(&mut catch.ty, scope, offset)?;
                    let mut nested = scope.clone();
                    if let Some(name) = &catch.name {
                        nested.values.insert(name.clone());
                    }
                    self.block(&mut catch.body, &nested, allowed)?;
                }
                self.block(finally, scope, allowed)?;
            }
            ExprKind::Generic(value, types) => {
                for ty in types {
                    self.ty(ty, scope, offset)?;
                }
                self.expr(value, scope, allowed)?;
            }
            ExprKind::TypeOperation(_, value, ty) => {
                self.ty(ty, scope, offset)?;
                self.expr(value, scope, allowed)?;
            }
            ExprKind::ClassLiteral {
                receiver,
                classifier,
            } => {
                if let Some(ty) = classifier {
                    self.ty(ty, scope, offset)?;
                }
                self.expr(receiver, scope, allowed)?;
            }
            ExprKind::CallableReference { receiver, name } => {
                if let Some(value) = receiver {
                    self.expr(value, scope, allowed)?;
                } else if !scope.values.contains(name) {
                    if let Some((_, alias)) = scope.classes.get(name) {
                        *name = alias.clone();
                    }
                }
            }
            ExprKind::WhenBinding(name, subject, branches, otherwise) => {
                self.expr(subject, scope, allowed)?;
                let mut nested = scope.clone();
                nested.values.insert(name.clone());
                for (conditions, value) in branches {
                    for condition in conditions {
                        self.expr(condition, &nested, allowed)?;
                    }
                    self.expr(value, &nested, allowed)?;
                }
                self.expr(otherwise, &nested, allowed)?;
            }
            ExprKind::When(subject, branches, otherwise) => {
                self.expr(subject, scope, allowed)?;
                for (conditions, value) in branches {
                    for condition in conditions {
                        self.expr(condition, scope, allowed)?;
                    }
                    self.expr(value, scope, allowed)?;
                }
                self.expr(otherwise, scope, allowed)?;
            }
            ExprKind::If(a, b, c) => {
                self.expr(a, scope, allowed)?;
                self.expr(b, scope, allowed)?;
                self.expr(c, scope, allowed)?;
            }
            ExprKind::Call(value, args) | ExprKind::Indices(value, args) => {
                self.expr(value, scope, allowed)?;
                for arg in args {
                    self.expr(arg, scope, allowed)?;
                }
            }
            ExprKind::Binary(_, a, b) | ExprKind::Index(a, b) => {
                self.expr(a, scope, allowed)?;
                self.expr(b, scope, allowed)?;
            }
            ExprKind::Return(Some(value))
            | ExprKind::LabeledReturn(_, Some(value))
            | ExprKind::Throw(value)
            | ExprKind::NamedArgument(_, value)
            | ExprKind::TrailingLambda(value)
            | ExprKind::Unary(_, value)
            | ExprKind::Property(value, _)
            | ExprKind::SafeProperty(value, _)
            | ExprKind::NonNull(value)
            | ExprKind::Labeled(_, value)
            | ExprKind::Increment { value, .. }
            | ExprKind::Decrement { value, .. }
            | ExprKind::AnnotationConstant { value, .. } => self.expr(value, scope, allowed)?,
            ExprKind::Template(values) | ExprKind::AnnotationArray(values) => {
                for value in values {
                    self.expr(value, scope, allowed)?;
                }
            }
            ExprKind::VarargArray { array, elements } => {
                self.ty(array, scope, offset)?;
                for value in elements {
                    self.expr(value, scope, allowed)?;
                }
            }
            ExprKind::AnonymousObject {
                supertypes,
                methods,
                own_methods,
                properties,
            } => {
                for (ty, args) in supertypes {
                    self.ty(ty, scope, offset)?;
                    if let Some(args) = args {
                        for value in args {
                            self.expr(value, scope, allowed)?;
                        }
                    }
                }
                for method in methods.iter_mut().chain(own_methods) {
                    self.block(&mut method.body, scope, false)?;
                }
                for property in properties {
                    if let Some(value) = &mut property.initializer {
                        self.expr(value, scope, false)?;
                    }
                    self.block(&mut property.body, scope, false)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}
pub(crate) fn lower(unit: &mut syntax::Module, owner: &str) -> Result<Vec<Extracted>> {
    let mut extracted = Vec::new();
    let mut used_owners = HashSet::new();
    let class_parameters = unit
        .class_decl
        .as_ref()
        .map(|c| {
            c.type_params
                .iter()
                .map(|p| p.name.clone())
                .collect::<HashSet<_>>()
        })
        .unwrap_or_default();
    let mut functions = Vec::new();
    functions.extend(unit.functions.iter_mut());
    if let Some(class) = &mut unit.class_decl {
        functions.extend(class.methods.iter_mut().map(|m| &mut m.function));
    }
    if let Some(object) = &mut unit.object_decl {
        functions.extend(object.methods.iter_mut().map(|m| &mut m.function));
    }
    for function in functions {
        let mut parameters = class_parameters.clone();
        parameters.extend(function.type_params.iter().map(|p| p.name.clone()));
        let mut lowering = Lowering {
            owner: owner.into(),
            function: function.clone(),
            parameters,
            aliases: Vec::new(),
            extracted: Vec::new(),
            used_owners: used_owners.clone(),
        };
        let mut scope = Scope::default();
        scope
            .values
            .extend(function.params.iter().map(|(n, _)| n.clone()));
        lowering.block(
            &mut function.body,
            &scope,
            !function.suspend_ && !function.inline,
        )?;
        unit.imports.extend(lowering.aliases);
        used_owners = lowering.used_owners;
        extracted.extend(lowering.extracted);
    }
    Ok(extracted)
}
