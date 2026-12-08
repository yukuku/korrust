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
        fn unsupported_type(ty: &Type, classpath: &Classpath) -> bool {
            if library::type_owner(ty).is_some_and(|owner| classpath.is_local_class(owner)) {
                return true;
            }
            match ty {
                Type::Parameterized { arguments, .. } => arguments
                    .iter()
                    .filter_map(|argument| argument.ty.as_ref())
                    .any(|ty| unsupported_type(ty, classpath)),
                Type::Nullable(ty)
                | Type::Platform(ty)
                | Type::List(ty)
                | Type::MutableList(ty)
                | Type::FlexibleList(ty)
                | Type::Array(ty)
                | Type::OutArray(ty)
                | Type::ThreadLocal(ty) => unsupported_type(ty, classpath),
                Type::Function { params, result } | Type::SuspendFunction { params, result } => {
                    params.iter().any(|ty| unsupported_type(ty, classpath))
                        || unsupported_type(result, classpath)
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
                    unsupported_type(receiver, classpath)
                        || params.iter().any(|ty| unsupported_type(ty, classpath))
                        || unsupported_type(result, classpath)
                }
                _ => false,
            }
        }
        if unsupported_type(&plan.property_type, self.classpath) {
            return Err(Diagnostic::new(offset, "Local delegated property types referring to local classifiers require unsupported metadata").with_kind(crate::DiagnosticKind::UnsupportedLanguage, "LOCAL_DELEGATED_TYPE_UNSUPPORTED"));
        }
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
