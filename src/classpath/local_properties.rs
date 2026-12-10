use super::Classpath;
use crate::{
    Result,
    check::{Value, ValueKind},
    syntax::Type,
};

#[derive(Clone)]
pub(crate) struct LocalProperty {
    pub metadata_owner: String,
    pub key: usize,
    pub name: String,
    pub mutable: bool,
    pub ty: Type,
    pub type_parameters: Vec<(u32, crate::syntax::TypeParameter)>,
}

pub(crate) type Snapshot = std::collections::BTreeMap<(String, usize), LocalProperty>;

impl Classpath {
    pub(crate) fn register_local_property(&self, property: LocalProperty) -> Result<()> {
        self.local_properties
            .borrow_mut()
            .insert((property.metadata_owner.clone(), property.key), property);
        Ok(())
    }

    pub(crate) fn local_properties(&self, owner: &str) -> Vec<LocalProperty> {
        self.local_properties
            .borrow()
            .values()
            .filter(|property| property.metadata_owner == owner)
            .cloned()
            .collect()
    }

    pub(crate) fn local_property_snapshot(&self) -> Snapshot {
        self.local_properties.borrow().clone()
    }

    pub(crate) fn restore_local_properties(&self, snapshot: Snapshot) {
        *self.local_properties.borrow_mut() = snapshot;
    }

    pub(crate) fn local_property_reference(
        &self,
        owner: &str,
        key: usize,
        _name: &str,
        _mutable: bool,
    ) -> Result<Value> {
        Ok(Value {
            ty: Type::Parameterized {
                name: "kotlin/reflect/KProperty".into(),
                arguments: vec![crate::syntax::TypeArgument {
                    variance: crate::syntax::Variance::Invariant,
                    ty: None,
                }],
            },
            kind: ValueKind::StaticCall {
                owner: owner.into(),
                name: format!("$$localProperty${key}"),
                descriptor: "()Lkotlin/reflect/KProperty;".into(),
                args: Vec::new(),
            },
        })
    }
}
