use super::*;

#[derive(Clone)]
pub(super) struct Binding {
    pub plan: Rc<delegates::LocalDelegatePlan>,
    delegate: String,
    metadata: Value,
    get_captures: Vec<String>,
    set_captures: Vec<String>,
}
impl Binding {
    fn storage_names(&self) -> impl Iterator<Item = &String> {
        std::iter::once(&self.delegate)
            .chain(self.get_captures.iter())
            .chain(self.set_captures.iter())
    }
}
impl Checker<'_> {
    pub(super) fn reject_local_delegate_reference(&self, expr: &Expr) -> Result<()> {
        if let ExprKind::CallableReference {
            receiver: None,
            name,
        } = &expr.kind
        {
            if self.local_delegate_binding(name).is_some() {
                return Err(Diagnostic::new(
                    expr.offset,
                    "References to local delegated properties are unsupported",
                )
                .with_kind(
                    crate::DiagnosticKind::UnsupportedLanguage,
                    "LOCAL_DELEGATED_REFERENCE_UNSUPPORTED",
                ));
            }
        }
        Ok(())
    }

    pub(super) fn local_delegate_binding(&self, name: &str) -> Option<Binding> {
        self.local(name)
            .and_then(|local| self.local_delegates.get(&local.slot).cloned())
    }
    fn store_delegate_value(
        &mut self,
        value: Value,
        offset: usize,
        body: &mut Vec<Statement>,
    ) -> Result<String> {
        let name = format!("<local-delegate-{offset}-{}>", self.next);
        let slot = self.declare(&name, value.ty.clone(), false, offset)?;
        body.push(Statement::Store(slot, value));
        Ok(name)
    }
    fn local_property_type_parameters(
        &self,
        ty: &Type,
        offset: usize,
    ) -> Result<Vec<(u32, syntax::TypeParameter)>> {
        let mut names = Vec::new();
        collect_property_parameters(ty, self.classpath, offset, &mut names)?;
        if names.is_empty() {
            return Ok(Vec::new());
        }
        let class_parameters = if self.classpath.is_source_facade(&self.lambda_owner) {
            Vec::new()
        } else {
            self.classpath
                .load(&self.lambda_owner)?
                .library
                .map(|class| class.type_parameters)
                .unwrap_or_default()
        };
        let mut next_id = class_parameters.len() as u32;
        let mut result = Vec::new();
        for name in names {
            let (id, declaration) =
                if let Some(parameter) = self.reified_parameters.iter().find(|p| p.name == name) {
                    let id = next_id;
                    next_id += 1;
                    (id, parameter)
                } else if let Some((index, parameter)) = class_parameters
                    .iter()
                    .enumerate()
                    .find(|(_, p)| p.name == name)
                {
                    (index as u32, parameter)
                } else {
                    return Err(unsupported_property_type(
                        offset,
                        "unavailable lexical type-parameter declarations",
                    ));
                };
            let mut parameter = declaration.clone();
            for bound in &mut parameter.bounds {
                *bound = self.resolve(bound, offset)?;
                let mut bound_parameters = Vec::new();
                collect_property_parameters(bound, self.classpath, offset, &mut bound_parameters)?;
                if !bound_parameters.is_empty() {
                    return Err(unsupported_property_type(
                        offset,
                        "dependent type-parameter bounds",
                    ));
                }
            }
            result.push((id, parameter));
        }
        Ok(result)
    }
    pub(super) fn declare_local_delegate(
        &mut self,
        name: &str,
        mutable: bool,
        annotation: Option<&Type>,
        expression: &Expr,
        offset: usize,
    ) -> Result<Vec<Statement>> {
        if self.scopes.last().unwrap().contains_key(name) {
            return Err(
                Diagnostic::new(offset, format!("Conflicting local declaration: {name}"))
                    .with_kind(
                        crate::DiagnosticKind::InvalidKotlin,
                        "LOCAL_DELEGATED_REDECLARATION",
                    ),
            );
        }
        let metadata =
            self.classpath
                .local_property_reference(&self.lambda_owner, offset, name, mutable)?;
        let declared = annotation.map(|ty| self.resolve(ty, offset)).transpose()?;
        let plan =
            self.bind_local_delegate(expression, declared, mutable, metadata.clone(), offset)?;
        let type_parameters = self.local_property_type_parameters(&plan.property_type, offset)?;
        let mut body = Vec::new();
        let delegate = self.store_delegate_value(plan.initializer.clone(), offset, &mut body)?;
        let mut get_captures = Vec::new();
        for value in &plan.get.captures {
            get_captures.push(self.store_delegate_value(value.clone(), offset, &mut body)?);
        }
        let mut set_captures = Vec::new();
        if let Some(operator) = &plan.set {
            for value in &operator.captures {
                set_captures.push(self.store_delegate_value(value.clone(), offset, &mut body)?);
            }
        }
        let slot = self.declare(name, plan.property_type.clone(), mutable, offset)?;
        self.classpath
            .register_local_property(crate::classpath::LocalProperty {
                metadata_owner: self.lambda_owner.clone(),
                key: offset,
                name: name.into(),
                mutable,
                ty: plan.property_type.clone(),
                type_parameters,
            })?;
        self.local_delegates.insert(
            slot,
            Binding {
                plan: Rc::new(plan),
                delegate,
                metadata,
                get_captures,
                set_captures,
            },
        );
        Ok(body)
    }
    pub(super) fn read_local_delegate_binding(
        &mut self,
        binding: &Binding,
        offset: usize,
    ) -> Result<Value> {
        let delegate = self.value(&Expr {
            offset,
            kind: ExprKind::Name(binding.delegate.clone()),
        })?;
        let mut operator = binding.plan.get.clone();
        operator.captures = binding
            .get_captures
            .iter()
            .map(|name| {
                self.value(&Expr {
                    offset,
                    kind: ExprKind::Name(name.clone()),
                })
            })
            .collect::<Result<Vec<_>>>()?;
        self.local_delegate_read(&operator, delegate, binding.metadata.clone(), offset)
    }
    pub(super) fn write_local_delegate_binding(
        &mut self,
        binding: &Binding,
        value: Value,
        offset: usize,
    ) -> Result<Value> {
        let mut operator = binding.plan.set.clone().ok_or_else(|| {
            Diagnostic::new(offset, "Cannot reassign delegated val")
                .with_kind(crate::DiagnosticKind::InvalidKotlin, "VAL_REASSIGNMENT")
        })?;
        let delegate = self.value(&Expr {
            offset,
            kind: ExprKind::Name(binding.delegate.clone()),
        })?;
        operator.captures = binding
            .set_captures
            .iter()
            .map(|name| {
                self.value(&Expr {
                    offset,
                    kind: ExprKind::Name(name.clone()),
                })
            })
            .collect::<Result<Vec<_>>>()?;
        self.local_delegate_write(&operator, delegate, binding.metadata.clone(), value, offset)
    }
    pub(super) fn expand_local_delegate_captures(
        &self,
        names: &mut Vec<String>,
    ) -> Vec<(String, Binding)> {
        let mut bindings = Vec::new();
        let mut storage = Vec::new();
        names.retain(|name| {
            if let Some(binding) = self.local_delegate_binding(name) {
                storage.extend(binding.storage_names().cloned());
                bindings.push((name.clone(), binding));
                false
            } else {
                true
            }
        });
        names.extend(storage);
        names.sort();
        names.dedup();
        bindings
    }
    pub(super) fn install_local_delegate_captures(
        &mut self,
        bindings: Vec<(String, Binding)>,
        offset: usize,
    ) -> Result<()> {
        for (name, binding) in bindings {
            let slot = self.declare(
                &name,
                binding.plan.property_type.clone(),
                binding.plan.set.is_some(),
                offset,
            )?;
            self.local_delegates.insert(slot, binding);
        }
        Ok(())
    }
}

fn unsupported_property_type(offset: usize, detail: &str) -> Diagnostic {
    Diagnostic::new(
        offset,
        format!("Unsupported local delegated property metadata for {detail}"),
    )
    .with_kind(
        crate::DiagnosticKind::UnsupportedLanguage,
        "LOCAL_DELEGATED_TYPE_UNSUPPORTED",
    )
}

fn collect_property_parameters(
    ty: &Type,
    classpath: &Classpath,
    offset: usize,
    names: &mut Vec<String>,
) -> Result<()> {
    if library::type_owner(ty).is_some_and(|owner| classpath.is_local_class(owner)) {
        return Err(unsupported_property_type(offset, "local classifiers"));
    }
    match ty {
        Type::Parameter { name, .. } => {
            if !names.contains(name) {
                names.push(name.clone());
            }
        }
        Type::Parameterized { arguments, .. } => {
            for argument in arguments.iter().filter_map(|arg| arg.ty.as_ref()) {
                collect_property_parameters(argument, classpath, offset, names)?;
            }
        }
        Type::Nullable(ty)
        | Type::Platform(ty)
        | Type::List(ty)
        | Type::MutableList(ty)
        | Type::FlexibleList(ty)
        | Type::Array(ty)
        | Type::OutArray(ty)
        | Type::ThreadLocal(ty) => collect_property_parameters(ty, classpath, offset, names)?,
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
            collect_property_parameters(receiver, classpath, offset, names)?;
            for ty in params {
                collect_property_parameters(ty, classpath, offset, names)?;
            }
            collect_property_parameters(result, classpath, offset, names)?;
        }
        Type::Function { params, result } | Type::SuspendFunction { params, result } => {
            for ty in params {
                collect_property_parameters(ty, classpath, offset, names)?;
            }
            collect_property_parameters(result, classpath, offset, names)?;
        }
        _ => {}
    }
    Ok(())
}
