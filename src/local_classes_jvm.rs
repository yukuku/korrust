use crate::{ClassFile, Diagnostic, DiagnosticKind, Result};

pub(crate) struct Context {
    pub owner: String,
    pub short_name: String,
    pub enclosing_owner: String,
    pub method_name: String,
    pub method_descriptor: String,
}

pub(crate) fn apply(files: &mut [ClassFile], contexts: &[Context]) -> Result<()> {
    for context in contexts {
        if !files.iter().any(|file| file.internal_name == context.owner)
            || !files
                .iter()
                .any(|file| file.internal_name == context.enclosing_owner)
        {
            return Err(
                Diagnostic::new(0, "Local class requires an emitted enclosing callable").with_kind(
                    DiagnosticKind::UnsupportedLanguage,
                    "LOCAL_CLASS_ENCLOSING_CONTEXT_UNSUPPORTED",
                ),
            );
        }
    }
    for file in files {
        let entries = contexts
            .iter()
            .filter(|context| {
                context.owner == file.internal_name || context.enclosing_owner == file.internal_name
            })
            .map(|context| {
                (
                    context.owner.clone(),
                    String::new(),
                    context.short_name.clone(),
                    0x0019,
                )
            })
            .collect::<Vec<_>>();
        let enclosing = contexts
            .iter()
            .find(|context| context.owner == file.internal_name)
            .map(|context| {
                (
                    context.enclosing_owner.as_str(),
                    context.method_name.as_str(),
                    context.method_descriptor.as_str(),
                )
            });
        file.bytes = crate::classpath::nested::local_attributes(&file.bytes, &entries, enclosing)?;
    }
    Ok(())
}
