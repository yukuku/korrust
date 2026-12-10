use super::*;

#[derive(Clone)]
pub(super) struct LocalDelegatePlan {
    pub initializer: Value,
    pub property_type: Type,
    pub get: BoundOperator,
    pub set: Option<BoundOperator>,
}

#[derive(Clone)]
pub(super) struct BoundOperator {
    pub captures: Vec<Value>,
    capture_slots: Vec<u8>,
    template: Box<Value>,
    base: u16,
    locals: u16,
    delegate_input: u8,
    metadata_input: u8,
    value_input: Option<u8>,
    input_types: Vec<Type>,
}

impl Checker<'_> {
    pub(super) fn bind_local_delegate(
        &mut self,
        delegate: &Expr,
        declared: Option<Type>,
        mutable: bool,
        metadata: Value,
        offset: usize,
    ) -> Result<LocalDelegatePlan> {
        let original = self.value(delegate)?;
        if matches!(original.ty, Type::Unit | Type::Null) {
            return Err(Diagnostic::new(
                offset,
                "A property delegate requires a supported value type",
            ));
        }
        let initializer = optional_operator(
            self,
            original.clone(),
            "provideDelegate",
            vec![local_this_reference(), metadata.clone()],
            offset,
        )?
        .unwrap_or(original);
        if matches!(initializer.ty, Type::Unit | Type::Null) {
            return Err(Diagnostic::new(
                offset,
                "provideDelegate must return a supported delegate value",
            ));
        }
        let mut get =
            self.bind_delegate_operator(&initializer.ty, &metadata.ty, "getValue", None, offset)?;
        let inferred = declared.is_none();
        let property_type = declared.unwrap_or_else(|| get.template.ty.clone());
        if matches!(property_type, Type::Unit | Type::Null) {
            return Err(Diagnostic::new(
                offset,
                "Delegated properties require a supported property type",
            ));
        }
        if inferred && has_platform(&property_type) {
            return Err(Diagnostic::new(
                offset,
                "Inferred delegated platform property types require an explicit supported type annotation",
            ));
        }
        get.template = Box::new(self.coerce(*get.template, property_type.clone(), offset)?);
        let set = if mutable {
            let mut set = self.bind_delegate_operator(
                &initializer.ty,
                &metadata.ty,
                "setValue",
                Some(&property_type),
                offset,
            )?;
            set.template = Box::new(Value {
                ty: Type::Unit,
                kind: ValueKind::Block(
                    vec![Statement::Expression(*set.template)],
                    Box::new(Value {
                        ty: Type::Unit,
                        kind: ValueKind::Unit,
                    }),
                ),
            });
            Some(set)
        } else {
            None
        };
        Ok(LocalDelegatePlan {
            initializer,
            property_type,
            get,
            set,
        })
    }

    fn bind_delegate_operator(
        &mut self,
        delegate: &Type,
        metadata: &Type,
        name: &str,
        value: Option<&Type>,
        offset: usize,
    ) -> Result<BoundOperator> {
        let start = self.next;
        let initialized = self.initialized.clone();
        let refinements = self.refinements.clone();
        let contract_facts = self.contract_facts.clone();
        let contract_registration = self.contract_registration;
        let checked = (|| {
            let delegate_input = self.allocate_typed_slot(delegate, offset)?;
            let metadata_input = self.allocate_typed_slot(metadata, offset)?;
            let value_input = value
                .map(|ty| self.allocate_typed_slot(ty, offset))
                .transpose()?;
            let base = self.next;
            let mut arguments = vec![
                local_this_reference(),
                Value {
                    ty: metadata.clone(),
                    kind: ValueKind::Local(metadata_input),
                },
            ];
            if let (Some(ty), Some(slot)) = (value, value_input) {
                arguments.push(Value {
                    ty: ty.clone(),
                    kind: ValueKind::Local(slot),
                });
            }
            let mut template = invoke_operator(
                self,
                Value {
                    ty: delegate.clone(),
                    kind: ValueKind::Local(delegate_input),
                },
                name,
                arguments,
                offset,
            )?;
            let mut captures = std::collections::BTreeMap::new();
            ir_walk::value(
                &mut template,
                &self.lambda_owner,
                &mut |value: &mut Value, _: &str| {
                    if let ValueKind::Local(slot) = value.kind
                        && u16::from(slot) < start
                    {
                        captures.entry(slot).or_insert_with(|| value.clone());
                    }
                },
            );
            let (capture_slots, captures) = captures.into_iter().unzip();
            Ok(BoundOperator {
                captures,
                capture_slots,
                template: Box::new(template),
                base,
                locals: self.next - base,
                delegate_input,
                metadata_input,
                value_input,
                input_types: std::iter::once(delegate.clone())
                    .chain(std::iter::once(metadata.clone()))
                    .chain(value.cloned())
                    .collect(),
            })
        })();
        self.next = start;
        self.initialized = initialized;
        self.refinements = refinements;
        self.contract_facts = contract_facts;
        self.contract_registration = contract_registration;
        checked
    }

    pub(super) fn local_delegate_read(
        &mut self,
        operator: &BoundOperator,
        delegate: Value,
        metadata: Value,
        offset: usize,
    ) -> Result<Value> {
        self.instantiate_delegate_operator(operator, delegate, metadata, None, offset)
    }

    pub(super) fn local_delegate_write(
        &mut self,
        operator: &BoundOperator,
        delegate: Value,
        metadata: Value,
        value: Value,
        offset: usize,
    ) -> Result<Value> {
        self.instantiate_delegate_operator(operator, delegate, metadata, Some(value), offset)
    }

    fn instantiate_delegate_operator(
        &mut self,
        operator: &BoundOperator,
        delegate: Value,
        metadata: Value,
        value: Option<Value>,
        offset: usize,
    ) -> Result<Value> {
        if self.next + operator.locals > 256 {
            return Err(Diagnostic::new(
                offset,
                "More than 256 local slots are not supported",
            ));
        }
        if operator.captures.len() != operator.capture_slots.len()
            || value.is_some() != operator.value_input.is_some()
        {
            return Err(Diagnostic::new(
                offset,
                "Invalid bound local delegate operator layout",
            ));
        }
        let mut inputs = operator
            .capture_slots
            .iter()
            .copied()
            .zip(operator.captures.iter().cloned())
            .collect::<HashMap<_, _>>();
        inputs.insert(
            operator.delegate_input,
            self.coerce(delegate, operator.input_types[0].clone(), offset)?,
        );
        inputs.insert(
            operator.metadata_input,
            self.coerce(metadata, operator.input_types[1].clone(), offset)?,
        );
        if let (Some(slot), Some(value)) = (operator.value_input, value) {
            inputs.insert(
                slot,
                self.coerce(value, operator.input_types[2].clone(), offset)?,
            );
        }
        let mut template = operator.template.as_ref().clone();
        let mut rebase = DelegateSlots {
            base: operator.base,
            target: self.next,
            inputs,
        };
        ir_walk::value(&mut template, &self.lambda_owner, &mut rebase);
        self.next += operator.locals;
        Ok(template)
    }
}

fn local_this_reference() -> Value {
    Value {
        ty: Type::Null,
        kind: ValueKind::Null,
    }
}

struct DelegateSlots {
    base: u16,
    target: u16,
    inputs: HashMap<u8, Value>,
}

impl DelegateSlots {
    fn slot(&self, slot: &mut u8) {
        if u16::from(*slot) >= self.base {
            *slot = (self.target + u16::from(*slot) - self.base) as u8;
        }
    }

    fn wide_slot(&self, slot: &mut u16) {
        if *slot >= self.base {
            *slot = self.target + *slot - self.base;
        }
    }
}

impl ir_walk::Visitor for DelegateSlots {
    fn value(&mut self, value: &mut Value, _: &str) {
        match &mut value.kind {
            ValueKind::Local(slot) => {
                if let Some(input) = self.inputs.get(slot) {
                    *value = input.clone();
                } else {
                    self.slot(slot);
                }
            }
            ValueKind::Increment { slot, .. }
            | ValueKind::Decrement { slot, .. }
            | ValueKind::Let { slot, .. } => self.slot(slot),
            ValueKind::ArrayInitialize {
                array_slot,
                index_slot,
                initializer_slot,
                ..
            } => {
                self.slot(array_slot);
                self.slot(index_slot);
                self.slot(initializer_slot);
            }
            ValueKind::Try {
                exception_slot,
                result_slot,
                catches,
                ..
            } => {
                self.slot(exception_slot);
                if let Some(slot) = result_slot {
                    self.slot(slot);
                }
                for catch in catches {
                    self.slot(&mut catch.slot);
                }
            }
            ValueKind::CompiledInline {
                local_base,
                lambda_bases,
                reified_temp,
                ..
            } => {
                self.wide_slot(local_base);
                for (_, base) in lambda_bases.iter_mut().flatten() {
                    self.wide_slot(base);
                }
                if let Some(slot) = reified_temp {
                    self.wide_slot(slot);
                }
            }
            _ => {}
        }
    }

    fn statement(&mut self, statement: &mut Statement, _: &str) {
        match statement {
            Statement::Store(slot, _) => self.slot(slot),
            Statement::ForIterator {
                iterator_slot,
                slot,
                ..
            } => {
                self.slot(iterator_slot);
                self.slot(slot);
            }
            Statement::ForEach {
                slot,
                iterable_slot,
                index_slot,
                ..
            } => {
                self.slot(slot);
                self.slot(iterable_slot);
                self.slot(index_slot);
            }
            Statement::ForUntil { slot, end_slot, .. } => {
                self.slot(slot);
                self.slot(end_slot);
            }
            _ => {}
        }
    }
}

pub(super) struct DelegatedProperty {
    pub field: ClassField,
    pub methods: Vec<Function>,
    pub metadata_name: String,
    pub metadata: Value,
    pub property_type: Type,
    pub locals: u16,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn check_property(
    source: &syntax::PropertyDecl,
    context: &declarations::DeclarationContext<'_>,
    owner: &str,
    storage_owner: &str,
    static_: bool,
    receiver: bool,
    constructor_params: &[(String, Type)],
    initial_locals: u16,
) -> Result<DelegatedProperty> {
    if source.initializer.is_some()
        || !source.body.is_empty()
        || source.setter.is_some()
        || source.lateinit
    {
        return Err(Diagnostic::new(
            source.offset,
            "Delegated properties cannot have initializers, custom accessors, or lateinit",
        ));
    }
    let delegate = source
        .delegate
        .as_ref()
        .ok_or_else(|| Diagnostic::new(source.offset, "Expected a delegated property"))?;
    let metadata_name = format!("{}$metadata", source.name);
    let metadata_type = Type::Parameterized {
        name: "kotlin/reflect/KProperty".into(),
        arguments: vec![syntax::TypeArgument {
            variance: syntax::Variance::Invariant,
            ty: None,
        }],
    };
    let metadata_initializer_read =
        static_read(storage_owner, &metadata_name, &metadata_type, false);
    let metadata_read = static_read(
        storage_owner,
        &metadata_name,
        &metadata_type,
        owner != storage_owner,
    );
    let mut initializer_checker = context.checker(
        receiver && !static_,
        u16::from(receiver && !static_),
        Type::Unit,
    );
    for (name, ty) in constructor_params {
        initializer_checker.declare(name, ty.clone(), false, source.offset)?;
    }
    initializer_checker.next = initializer_checker.next.max(initial_locals);
    initializer_checker.allow_return = false;
    let original = initializer_checker.value(delegate)?;
    if original.ty == Type::Unit || original.ty == Type::Null {
        return Err(Diagnostic::new(
            source.offset,
            "A property delegate requires a supported value type",
        ));
    }
    let original_next = initializer_checker.next;
    let provisioned = optional_operator(
        &mut initializer_checker,
        original.clone(),
        "provideDelegate",
        vec![
            this_reference(owner, receiver, static_),
            metadata_initializer_read,
        ],
        source.offset,
    )?;
    let initializer = provisioned.unwrap_or_else(|| {
        initializer_checker.next = original_next;
        original
    });
    if initializer.ty == Type::Unit || initializer.ty == Type::Null {
        return Err(Diagnostic::new(
            source.offset,
            "provideDelegate must return a supported delegate value",
        ));
    }
    let initializer_locals = initializer_checker.next;
    let declared_type = if source.inferred {
        None
    } else {
        Some(initializer_checker.resolve(&source.ty, source.offset)?)
    };
    let field_name = format!("{}$delegate", source.name);
    let delegate_type = initializer.ty.clone();
    let field_read = Value {
        ty: delegate_type.clone(),
        kind: if static_ {
            static_read(
                storage_owner,
                &field_name,
                &delegate_type,
                owner != storage_owner,
            )
            .kind
        } else {
            ValueKind::Field(
                field_name.clone(),
                Box::new(this_reference(owner, true, false)),
            )
        },
    };
    let mut getter_checker = context.checker(receiver, u16::from(receiver), Type::Unit);
    let result = invoke_operator(
        &mut getter_checker,
        field_read.clone(),
        "getValue",
        vec![
            this_reference(owner, receiver, false),
            metadata_read.clone(),
        ],
        source.offset,
    )?;
    let property_type = declared_type.unwrap_or_else(|| result.ty.clone());
    if matches!(property_type, Type::Unit | Type::Null) {
        return Err(Diagnostic::new(
            source.offset,
            "Delegated properties require a supported property type",
        ));
    }
    if source.inferred && has_platform(&property_type) {
        return Err(Diagnostic::new(
            source.offset,
            "Inferred delegated platform property types require an explicit supported type annotation",
        ));
    }
    let result = getter_checker.coerce(result, property_type.clone(), source.offset)?;
    let getter = Function {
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
        name: getter_name(&source.name),
        private: source.private,
        is_override: source.is_override,
        params: Vec::new(),
        result: property_type.clone(),
        locals: getter_checker.next,
        body: vec![Statement::Return(result)],
    };
    let mut methods = vec![getter];
    if source.mutable {
        let mut setter_checker = context.checker(receiver, u16::from(receiver), Type::Unit);
        let value_slot =
            setter_checker.declare("value", property_type.clone(), false, source.offset)?;
        let result = invoke_operator(
            &mut setter_checker,
            field_read,
            "setValue",
            vec![
                this_reference(owner, receiver, false),
                metadata_read,
                Value {
                    ty: property_type.clone(),
                    kind: ValueKind::Local(value_slot),
                },
            ],
            source.offset,
        )?;
        methods.push(Function {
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
            defaults: vec![None],
            name: setter_name(&source.name),
            private: source.private,
            is_override: source.is_override,
            params: vec![("value".into(), property_type.clone())],
            result: Type::Unit,
            locals: setter_checker.next,
            body: vec![
                Statement::Expression(result),
                Statement::Return(Value {
                    ty: Type::Unit,
                    kind: ValueKind::Unit,
                }),
            ],
        });
    }
    let reference_owner = format!(
        "kotlin/jvm/internal/{}PropertyReference{}Impl",
        if source.mutable { "Mutable" } else { "" },
        usize::from(receiver),
    );
    context.classpath.load(&reference_owner).map_err(|_| {
        Diagnostic::new(
            source.offset,
            "Delegated property metadata requires the Kotlin standard library",
        )
    })?;
    let metadata = Value {
        ty: metadata_type,
        kind: ValueKind::New {
            owner: reference_owner,
            descriptor: "(Ljava/lang/Class;Ljava/lang/String;Ljava/lang/String;I)V".into(),
            args: vec![
                Value {
                    ty: Type::Java("java/lang/Class".into()),
                    kind: ValueKind::ClassLiteral(Type::Java(owner.into())),
                },
                Value {
                    ty: Type::String,
                    kind: ValueKind::String(source.name.encode_utf16().collect()),
                },
                Value {
                    ty: Type::String,
                    kind: ValueKind::String(
                        format!(
                            "{}(){}",
                            getter_name(&source.name),
                            property_type.descriptor()
                        )
                        .encode_utf16()
                        .collect(),
                    ),
                },
                Value {
                    ty: Type::Int,
                    kind: ValueKind::Int(i32::from(!receiver)),
                },
            ],
        },
    };
    Ok(DelegatedProperty {
        field: ClassField {
            jvm_field: false,
            name: field_name,
            ty: delegate_type,
            private: true,
            mutable: false,
            param: None,
            initializer: Some(initializer),
        },
        methods,
        metadata_name,
        metadata,
        property_type,
        locals: initializer_locals,
    })
}

fn static_read(owner: &str, name: &str, ty: &Type, bridge: bool) -> Value {
    Value {
        ty: ty.clone(),
        kind: if bridge {
            ValueKind::StaticCall {
                owner: owner.into(),
                name: format!("access${}$cp", getter_name(name)),
                descriptor: format!("(){}", ty.descriptor()),
                args: Vec::new(),
            }
        } else {
            ValueKind::StaticField {
                owner: owner.into(),
                name: name.into(),
            }
        },
    }
}

fn this_reference(owner: &str, receiver: bool, static_initializer: bool) -> Value {
    if !receiver {
        return Value {
            ty: Type::Null,
            kind: ValueKind::Null,
        };
    }
    Value {
        ty: Type::Java(owner.into()),
        kind: if static_initializer {
            if let Some(outer) = owner.strip_suffix("$Companion") {
                ValueKind::StaticField {
                    owner: outer.into(),
                    name: "Companion".into(),
                }
            } else {
                ValueKind::ObjectInstance(owner.into())
            }
        } else {
            ValueKind::Local(0)
        },
    }
}

fn invoke_operator(
    checker: &mut Checker<'_>,
    receiver: Value,
    name: &str,
    arguments: Vec<Value>,
    offset: usize,
) -> Result<Value> {
    let receiver_slot = checker.allocate_typed_slot(&receiver.ty, offset)?;
    let receiver_type = receiver.ty.clone();
    let mut lets = vec![(receiver_slot, receiver)];
    let mut bindings = HashMap::new();
    let mut expressions = Vec::new();
    for argument in arguments {
        let slot = checker.allocate_typed_slot(&argument.ty, offset)?;
        let binding = format!("<delegate{slot}>");
        bindings.insert(
            binding.clone(),
            Local {
                slot,
                ty: argument.ty.clone(),
                mutable: false,
            },
        );
        checker.initialized.insert(slot);
        lets.push((slot, argument));
        expressions.push(Expr {
            offset,
            kind: ExprKind::Name(binding),
        });
    }
    checker.scopes.push(bindings);
    let result = checker.operator_call(
        Value {
            ty: receiver_type,
            kind: ValueKind::Local(receiver_slot),
        },
        name,
        &expressions,
        offset,
    );
    checker.scopes.pop();
    result.map(|value| Checker::wrap_lets(value, lets))
}

fn optional_operator(
    checker: &mut Checker<'_>,
    receiver: Value,
    name: &str,
    arguments: Vec<Value>,
    offset: usize,
) -> Result<Option<Value>> {
    let next = checker.next;
    let initialized = checker.initialized.clone();
    let refinements = checker.refinements.clone();
    let lambda_count = checker.lambdas.borrow().len();
    match invoke_operator(checker, receiver, name, arguments, offset) {
        Ok(value) => Ok(Some(value)),
        Err(error)
            if matches!(
                error.code,
                "NO_APPLICABLE_EXTENSION"
                    | "NO_APPLICABLE_OVERLOAD"
                    | "ARGUMENT_MAPPING_MISMATCH"
                    | "TYPE_MISMATCH"
                    | "OPERATOR_MODIFIER_REQUIRED"
                    | "AMBIGUOUS_OVERLOAD"
            ) || error.message.starts_with("Unresolved renamed declaration") =>
        {
            checker.next = next;
            checker.initialized = initialized;
            checker.refinements = refinements;
            checker.lambdas.borrow_mut().truncate(lambda_count);
            Ok(None)
        }
        Err(error) => Err(error),
    }
}
