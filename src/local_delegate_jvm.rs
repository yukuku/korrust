use std::collections::HashMap;

use crate::{
    ClassFile, Diagnostic, DiagnosticKind, Result,
    classpath::{Classpath, LocalProperty},
};

fn invalid() -> Diagnostic {
    Diagnostic::new(0, "Invalid emitted local delegate container").with_kind(
        DiagnosticKind::UnsupportedLanguage,
        "LOCAL_DELEGATE_CONTAINER_UNSUPPORTED",
    )
}

struct Reader<'a> {
    bytes: &'a [u8],
    offset: usize,
}
impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8]> {
        let end = self.offset.checked_add(count).ok_or_else(invalid)?;
        let bytes = self.bytes.get(self.offset..end).ok_or_else(invalid)?;
        self.offset = end;
        Ok(bytes)
    }
    fn u1(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn u2(&mut self) -> Result<u16> {
        Ok(u16::from_be_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn u4(&mut self) -> Result<u32> {
        Ok(u32::from_be_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn member(&mut self) -> Result<Vec<u8>> {
        let start = self.offset;
        self.take(6)?;
        for _ in 0..self.u2()? {
            self.take(2)?;
            let length = self.u4()? as usize;
            self.take(length)?;
        }
        Ok(self.bytes[start..self.offset].to_vec())
    }
}

struct Pool {
    count: u16,
    added: Vec<u8>,
}
impl Pool {
    fn entry(&mut self, tag: u8, bytes: &[u8]) -> Result<u16> {
        let index = self.count;
        self.count = self.count.checked_add(1).ok_or_else(invalid)?;
        self.added.push(tag);
        self.added.extend(bytes);
        Ok(index)
    }
    fn text(&mut self, text: &str) -> Result<u16> {
        let mut bytes = Vec::new();
        for unit in text.encode_utf16() {
            match unit {
                1..=127 => bytes.push(unit as u8),
                0..=2047 => {
                    bytes.push(0xc0 | (unit >> 6) as u8);
                    bytes.push(0x80 | (unit & 63) as u8);
                }
                _ => {
                    bytes.push(0xe0 | (unit >> 12) as u8);
                    bytes.push(0x80 | ((unit >> 6) & 63) as u8);
                    bytes.push(0x80 | (unit & 63) as u8);
                }
            }
        }
        let mut data = u16::try_from(bytes.len())
            .map_err(|_| invalid())?
            .to_be_bytes()
            .to_vec();
        data.extend(bytes);
        self.entry(1, &data)
    }
    fn class(&mut self, text: &str) -> Result<u16> {
        let text = self.text(text)?;
        self.entry(7, &text.to_be_bytes())
    }
    fn string(&mut self, text: &str) -> Result<u16> {
        let text = self.text(text)?;
        self.entry(8, &text.to_be_bytes())
    }
    fn reference(&mut self, tag: u8, owner: &str, name: &str, descriptor: &str) -> Result<u16> {
        let owner = self.class(owner)?;
        let name = self.text(name)?;
        let descriptor = self.text(descriptor)?;
        let mut pair = name.to_be_bytes().to_vec();
        pair.extend(descriptor.to_be_bytes());
        let pair = self.entry(12, &pair)?;
        let mut data = owner.to_be_bytes().to_vec();
        data.extend(pair.to_be_bytes());
        self.entry(tag, &data)
    }
    fn method(
        &mut self,
        flags: u16,
        name: &str,
        descriptor: &str,
        stack: u16,
        code: &[u8],
    ) -> Result<Vec<u8>> {
        if code.len() > u16::MAX as usize {
            return Err(invalid());
        }
        let mut method = flags.to_be_bytes().to_vec();
        method.extend(self.text(name)?.to_be_bytes());
        method.extend(self.text(descriptor)?.to_be_bytes());
        method.extend(1u16.to_be_bytes());
        method.extend(self.text("Code")?.to_be_bytes());
        method.extend(
            u32::try_from(12 + code.len())
                .map_err(|_| invalid())?
                .to_be_bytes(),
        );
        method.extend(stack.to_be_bytes());
        method.extend(0u16.to_be_bytes());
        method.extend(
            u32::try_from(code.len())
                .map_err(|_| invalid())?
                .to_be_bytes(),
        );
        method.extend(code);
        method.extend([0, 0, 0, 0]);
        Ok(method)
    }
}

fn instruction(code: &mut Vec<u8>, opcode: u8, index: u16) {
    code.push(opcode);
    code.extend(index.to_be_bytes());
}
fn integer(code: &mut Vec<u8>, value: usize) -> Result<()> {
    match value {
        0..=5 => code.push(3 + value as u8),
        6..=127 => code.extend([0x10, value as u8]),
        128..=32767 => {
            code.push(0x11);
            code.extend((value as u16).to_be_bytes());
        }
        _ => return Err(invalid()),
    }
    Ok(())
}

fn augment(
    bytes: &[u8],
    owner: &str,
    facade: bool,
    properties: &[LocalProperty],
) -> Result<Vec<u8>> {
    let mut reader = Reader { bytes, offset: 8 };
    let count = reader.u2()?;
    let mut names = HashMap::new();
    let mut index = 1;
    while index < count {
        match reader.u1()? {
            1 => {
                let length = reader.u2()? as usize;
                names.insert(index, reader.take(length)?.to_vec());
            }
            3 | 4 | 9 | 10 | 11 | 12 | 17 | 18 => {
                reader.take(4)?;
            }
            5 | 6 => {
                reader.take(8)?;
                index += 1;
            }
            7 | 8 | 16 | 19 | 20 => {
                reader.take(2)?;
            }
            15 => {
                reader.take(3)?;
            }
            _ => return Err(invalid()),
        }
        index += 1;
    }
    if !names.values().any(|name| name == b"Lkotlin/Metadata;") {
        return Err(Diagnostic::new(
            properties[0].key,
            "Local delegate requires an emitted Kotlin metadata owner",
        )
        .with_kind(
            DiagnosticKind::UnsupportedLanguage,
            "LOCAL_DELEGATE_METADATA_OWNER_UNSUPPORTED",
        ));
    }
    let pool_end = reader.offset;
    let access = reader.u2()?;
    if access & 0x0200 != 0 {
        return Err(Diagnostic::new(
            properties[0].key,
            "Local delegate interface cache calls require an unsupported physical owner",
        )
        .with_kind(
            DiagnosticKind::UnsupportedLanguage,
            "LOCAL_DELEGATE_METADATA_OWNER_UNSUPPORTED",
        ));
    }
    reader.take(4)?;
    let interfaces = reader.u2()? as usize;
    reader.take(interfaces * 2)?;
    let fields_start = reader.offset;
    let field_count = reader.u2()?;
    for _ in 0..field_count {
        let member = reader.member()?;
        if names
            .get(&u16::from_be_bytes([member[2], member[3]]))
            .is_some_and(|name| name == b"$$delegatedProperties")
        {
            return Err(invalid());
        }
    }
    let fields_end = reader.offset;
    let method_count = reader.u2()?;
    let mut methods = Vec::new();
    let mut had_initializer = false;
    let mut pool = Pool {
        count,
        added: Vec::new(),
    };
    for _ in 0..method_count {
        let member = reader.member()?;
        let name = names
            .get(&u16::from_be_bytes([member[2], member[3]]))
            .ok_or_else(invalid)?;
        if name == b"<clinit>" {
            had_initializer = true;
        } else if name.starts_with(b"$$localProperty$") || name == b"$$localDelegateInitialize" {
            return Err(invalid());
        }
        methods.push(member);
    }
    let attrs_start = reader.offset;
    let cache = pool.reference(
        9,
        owner,
        "$$delegatedProperties",
        "[Lkotlin/reflect/KProperty;",
    )?;
    let mut initializer = Vec::new();
    integer(&mut initializer, properties.len())?;
    instruction(
        &mut initializer,
        0xbd,
        pool.class("kotlin/reflect/KProperty")?,
    );
    for (index, property) in properties.iter().enumerate() {
        initializer.push(0x59);
        integer(&mut initializer, index)?;
        let reference = if property.mutable {
            "kotlin/jvm/internal/MutablePropertyReference0Impl"
        } else {
            "kotlin/jvm/internal/PropertyReference0Impl"
        };
        instruction(&mut initializer, 0xbb, pool.class(reference)?);
        initializer.push(0x59);
        instruction(&mut initializer, 0x13, pool.class(owner)?);
        instruction(&mut initializer, 0x13, pool.string(&property.name)?);
        instruction(
            &mut initializer,
            0x13,
            pool.string(&format!("<v#{index}>"))?,
        );
        integer(&mut initializer, usize::from(facade))?;
        instruction(
            &mut initializer,
            0xb7,
            pool.reference(
                10,
                reference,
                "<init>",
                "(Ljava/lang/Class;Ljava/lang/String;Ljava/lang/String;I)V",
            )?,
        );
        initializer.push(0x53);
        let mut accessor = Vec::new();
        instruction(&mut accessor, 0xb2, cache);
        integer(&mut accessor, index)?;
        accessor.extend([0x32, 0xb0]);
        methods.push(pool.method(
            0x1009,
            &format!("$$localProperty${}", property.key),
            "()Lkotlin/reflect/KProperty;",
            2,
            &accessor,
        )?);
    }
    initializer.push(0xb0);
    methods.push(pool.method(
        0x100a,
        "$$localDelegateInitialize",
        "()[Lkotlin/reflect/KProperty;",
        9,
        &initializer,
    )?);
    let mut prefix = Vec::new();
    instruction(
        &mut prefix,
        0xb8,
        pool.reference(
            10,
            owner,
            "$$localDelegateInitialize",
            "()[Lkotlin/reflect/KProperty;",
        )?,
    );
    instruction(&mut prefix, 0xb3, cache);
    // Preserve the alignment of any switch instructions in the original initializer.
    prefix.extend([0, 0]);
    if had_initializer {
        for method in &mut methods {
            if names
                .get(&u16::from_be_bytes([method[2], method[3]]))
                .is_some_and(|name| name == b"<clinit>")
            {
                *method = prepend_initializer(method, &names, &prefix)?;
            }
        }
    } else {
        prefix.push(0xb1);
        methods.push(pool.method(8, "<clinit>", "()V", 1, &prefix)?);
    }
    let mut field = 0x1018u16.to_be_bytes().to_vec();
    field.extend(pool.text("$$delegatedProperties")?.to_be_bytes());
    field.extend(pool.text("[Lkotlin/reflect/KProperty;")?.to_be_bytes());
    field.extend(1u16.to_be_bytes());
    field.extend(pool.text("Signature")?.to_be_bytes());
    field.extend(2u32.to_be_bytes());
    field.extend(
        pool.text("[Lkotlin/reflect/KProperty<Ljava/lang/Object;>;")?
            .to_be_bytes(),
    );
    let mut out = bytes[..8].to_vec();
    out.extend(pool.count.to_be_bytes());
    out.extend(&bytes[10..pool_end]);
    out.extend(pool.added);
    out.extend(&bytes[pool_end..fields_start]);
    out.extend(
        field_count
            .checked_add(1)
            .ok_or_else(invalid)?
            .to_be_bytes(),
    );
    out.extend(&bytes[fields_start + 2..fields_end]);
    out.extend(field);
    out.extend(
        u16::try_from(methods.len())
            .map_err(|_| invalid())?
            .to_be_bytes(),
    );
    for method in methods {
        out.extend(method);
    }
    out.extend(&bytes[attrs_start..]);
    Ok(out)
}

fn shifted(value: u16, delta: u16) -> Result<u16> {
    value.checked_add(delta).ok_or_else(invalid)
}

fn verification(reader: &mut Reader<'_>, out: &mut Vec<u8>) -> Result<()> {
    let tag = reader.u1()?;
    out.push(tag);
    match tag {
        0..=6 => {}
        7 => out.extend(reader.u2()?.to_be_bytes()),
        8 => out.extend(shifted(reader.u2()?, 8)?.to_be_bytes()),
        _ => return Err(invalid()),
    }
    Ok(())
}

fn stack_maps(bytes: &[u8]) -> Result<Vec<u8>> {
    let mut reader = Reader { bytes, offset: 0 };
    let count = reader.u2()?;
    let mut out = count.to_be_bytes().to_vec();
    for index in 0..count {
        let tag = reader.u1()?;
        let delta = if index == 0 { 8 } else { 0 };
        match tag {
            0..=63 => {
                let offset = shifted(u16::from(tag), delta)?;
                if offset <= 63 {
                    out.push(offset as u8);
                } else {
                    out.push(251);
                    out.extend(offset.to_be_bytes());
                }
            }
            64..=127 => {
                let offset = shifted(u16::from(tag - 64), delta)?;
                if offset <= 63 {
                    out.push(64 + offset as u8);
                } else {
                    out.push(247);
                    out.extend(offset.to_be_bytes());
                }
                verification(&mut reader, &mut out)?;
            }
            247..=255 => {
                out.push(tag);
                out.extend(shifted(reader.u2()?, delta)?.to_be_bytes());
                match tag {
                    247 => verification(&mut reader, &mut out)?,
                    252..=254 => {
                        for _ in 0..tag - 251 {
                            verification(&mut reader, &mut out)?;
                        }
                    }
                    255 => {
                        for _ in 0..2 {
                            let count = reader.u2()?;
                            out.extend(count.to_be_bytes());
                            for _ in 0..count {
                                verification(&mut reader, &mut out)?;
                            }
                        }
                    }
                    _ => {}
                }
            }
            _ => return Err(invalid()),
        }
    }
    if reader.offset != bytes.len() {
        return Err(invalid());
    }
    Ok(out)
}

fn prepend_initializer(
    method: &[u8],
    names: &HashMap<u16, Vec<u8>>,
    prefix: &[u8],
) -> Result<Vec<u8>> {
    let mut reader = Reader {
        bytes: method,
        offset: 6,
    };
    let attrs = reader.u2()?;
    let mut out = method[..8].to_vec();
    for _ in 0..attrs {
        let name = reader.u2()?;
        let length = reader.u4()? as usize;
        let bytes = reader.take(length)?;
        if names.get(&name).is_none_or(|name| name != b"Code") {
            out.extend(name.to_be_bytes());
            out.extend((length as u32).to_be_bytes());
            out.extend(bytes);
            continue;
        }
        let mut code = Reader { bytes, offset: 0 };
        let stack = code.u2()?.max(1);
        let locals = code.u2()?;
        let length = code.u4()? as usize;
        if length + prefix.len() > u16::MAX as usize {
            return Err(invalid());
        }
        let mut data = stack.to_be_bytes().to_vec();
        data.extend(locals.to_be_bytes());
        data.extend(
            u32::try_from(length + prefix.len())
                .map_err(|_| invalid())?
                .to_be_bytes(),
        );
        data.extend(prefix);
        data.extend(code.take(length)?);
        let count = code.u2()?;
        data.extend(count.to_be_bytes());
        for _ in 0..count {
            for _ in 0..3 {
                data.extend(shifted(code.u2()?, 8)?.to_be_bytes());
            }
            data.extend(code.u2()?.to_be_bytes());
        }
        let attrs = code.u2()?;
        data.extend(attrs.to_be_bytes());
        for _ in 0..attrs {
            let name = code.u2()?;
            let length = code.u4()? as usize;
            let bytes = code.take(length)?;
            let adjusted = match names.get(&name).map(Vec::as_slice) {
                Some(b"StackMapTable") => stack_maps(bytes)?,
                Some(b"LineNumberTable") => {
                    let mut line = Reader { bytes, offset: 0 };
                    let count = line.u2()?;
                    let mut result = count.to_be_bytes().to_vec();
                    for _ in 0..count {
                        result.extend(shifted(line.u2()?, 8)?.to_be_bytes());
                        result.extend(line.u2()?.to_be_bytes());
                    }
                    result
                }
                Some(b"LocalVariableTable" | b"LocalVariableTypeTable") => {
                    let mut local = Reader { bytes, offset: 0 };
                    let count = local.u2()?;
                    let mut result = count.to_be_bytes().to_vec();
                    for _ in 0..count {
                        result.extend(shifted(local.u2()?, 8)?.to_be_bytes());
                        result.extend(local.take(8)?);
                    }
                    result
                }
                _ => return Err(invalid()),
            };
            data.extend(name.to_be_bytes());
            data.extend(
                u32::try_from(adjusted.len())
                    .map_err(|_| invalid())?
                    .to_be_bytes(),
            );
            data.extend(adjusted);
        }
        out.extend(name.to_be_bytes());
        out.extend(
            u32::try_from(data.len())
                .map_err(|_| invalid())?
                .to_be_bytes(),
        );
        out.extend(data);
    }
    Ok(out)
}

pub(crate) fn apply(files: &mut [ClassFile], classpath: &Classpath) -> Result<()> {
    for file in files {
        let properties = classpath.local_properties(&file.internal_name);
        if !properties.is_empty() {
            file.bytes = augment(
                &file.bytes,
                &file.internal_name,
                classpath.is_source_facade(&file.internal_name),
                &properties,
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_prefix_relocates_compact_and_uninitialized_frames() {
        assert_eq!(
            stack_maps(&[0, 2, 60, 64, 8, 0, 3]).unwrap(),
            [0, 2, 251, 0, 68, 64, 8, 0, 11]
        );
        assert_eq!(
            stack_maps(&[0, 1, 124, 7, 0, 9]).unwrap(),
            [0, 1, 247, 0, 68, 7, 0, 9]
        );
        assert_eq!(
            stack_maps(&[0, 1, 255, 0, 7, 0, 1, 8, 0, 2, 0, 1, 7, 0, 9]).unwrap(),
            [0, 1, 255, 0, 15, 0, 1, 8, 0, 10, 0, 1, 7, 0, 9]
        );
    }

    #[test]
    fn cache_prefix_rejects_frame_overflow_and_malformed_data() {
        assert!(stack_maps(&[0, 1, 251, 255, 255]).is_err());
        assert!(stack_maps(&[0, 1, 128]).is_err());
        assert!(stack_maps(&[0, 1, 64, 8, 255, 255]).is_err());
        assert!(stack_maps(&[0, 0, 1]).is_err());
    }
}
