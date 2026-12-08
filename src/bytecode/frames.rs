use super::*;
use std::collections::{BTreeMap, VecDeque};

#[derive(Clone, Debug, PartialEq, Eq)]
enum Verification {
    Top,
    Int,
    Float,
    Double,
    Long,
    Null,
    Object(String),
    New(usize, String),
    UninitializedThis(String),
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct Frame {
    locals: Vec<Verification>,
    stack: Vec<Verification>,
}
fn utf8(pool: &Pool, index: u16) -> Result<String> {
    let Some(Constant::Utf8(bytes)) = pool.entries.get(index as usize - 1) else {
        return Err(failure("Invalid frame constant"));
    };
    String::from_utf8(bytes.clone()).map_err(|_| failure("Unsupported frame constant encoding"))
}
fn class_name(pool: &Pool, index: u16) -> Result<String> {
    let Some(Constant::Class(name)) = pool.entries.get(index as usize - 1) else {
        return Err(failure("Invalid frame class constant"));
    };
    utf8(pool, *name)
}
fn member(pool: &Pool, index: u16) -> Result<(String, String, String)> {
    let (owner, pair) = match pool.entries.get(index as usize - 1) {
        Some(
            Constant::Field(owner, pair)
            | Constant::Method(owner, pair)
            | Constant::InterfaceMethod(owner, pair),
        ) => (*owner, *pair),
        _ => return Err(failure("Invalid frame member constant")),
    };
    let Some(Constant::NameType(name, desc)) = pool.entries.get(pair as usize - 1) else {
        return Err(failure("Invalid frame member descriptor"));
    };
    Ok((
        class_name(pool, owner)?,
        utf8(pool, *name)?,
        utf8(pool, *desc)?,
    ))
}
fn descriptor_type(bytes: &[u8], cursor: &mut usize) -> Result<Option<Verification>> {
    let start = *cursor;
    let tag = *bytes
        .get(*cursor)
        .ok_or_else(|| failure("Invalid frame descriptor"))?;
    *cursor += 1;
    Ok(Some(match tag {
        b'V' => return Ok(None),
        b'J' => Verification::Long,
        b'F' => Verification::Float,
        b'D' => Verification::Double,
        b'B' | b'C' | b'I' | b'S' | b'Z' => Verification::Int,
        b'L' => {
            let end = bytes[*cursor..]
                .iter()
                .position(|b| *b == b';')
                .ok_or_else(|| failure("Invalid frame descriptor"))?
                + *cursor;
            let name = String::from_utf8(bytes[*cursor..end].to_vec())
                .map_err(|_| failure("Invalid frame descriptor"))?;
            *cursor = end + 1;
            Verification::Object(name)
        }
        b'[' => {
            descriptor_type(bytes, cursor)?;
            Verification::Object(
                String::from_utf8(bytes[start..*cursor].to_vec())
                    .map_err(|_| failure("Invalid frame descriptor"))?,
            )
        }
        _ => return Err(failure("Unsupported frame descriptor")),
    }))
}
fn pop(frame: &mut Frame) -> Result<Verification> {
    let value = frame
        .stack
        .pop()
        .ok_or_else(|| failure("Operand stack underflow during frame generation"))?;
    if value == Verification::Top {
        return Err(failure(
            "Incompatible operand types during frame generation",
        ));
    }
    Ok(value)
}
fn merge_type(a: &Verification, b: &Verification) -> Verification {
    if a == b {
        return a.clone();
    }
    match (a, b) {
        (Verification::Null, Verification::Object(_)) => b.clone(),
        (Verification::Object(_), Verification::Null) => a.clone(),
        (Verification::Object(_), Verification::Object(_)) => {
            Verification::Object("java/lang/Object".into())
        }
        _ => Verification::Top,
    }
}
fn merge(
    states: &mut BTreeMap<usize, Frame>,
    offset: usize,
    frame: Frame,
    queue: &mut VecDeque<usize>,
) -> Result<()> {
    if let Some(existing) = states.get_mut(&offset) {
        if existing.stack.len() != frame.stack.len() {
            return Err(failure(
                "Incompatible stack heights during frame generation",
            ));
        }
        let old = existing.clone();
        for (a, b) in existing.locals.iter_mut().zip(&frame.locals) {
            *a = merge_type(a, b);
        }
        for (a, b) in existing.stack.iter_mut().zip(&frame.stack) {
            *a = merge_type(a, b);
            if *a == Verification::Top {
                return Err(failure(
                    "Incompatible operand types during frame generation",
                ));
            }
        }
        if *existing != old {
            queue.push_back(offset);
        }
    } else {
        states.insert(offset, frame);
        queue.push_back(offset);
    }
    Ok(())
}
fn instruction_len(op: u8) -> Result<usize> {
    Ok(match op {
        0x10 | 0x15..=0x19 | 0x36..=0x3a | 0xbc => 2,
        0x11
        | 0x13
        | 0x14
        | 0x84
        | 0x99..=0xa7
        | 0xb2..=0xb8
        | 0xbb
        | 0xbd
        | 0xc0
        | 0xc1
        | 0xc6
        | 0xc7 => 3,
        0xb9 => 5,
        0x00..=0x0f
        | 0x1a..=0x35
        | 0x3b..=0x83
        | 0x85..=0x98
        | 0xac..=0xb1
        | 0xbe
        | 0xbf
        | 0xc2
        | 0xc3 => 1,
        _ => return Err(failure("Unsupported instruction during frame generation")),
    })
}
fn transfer(
    pool: &Pool,
    bytes: &[u8],
    offset: usize,
    mut frame: Frame,
) -> Result<(Frame, Vec<usize>)> {
    let op = bytes[offset];
    let len = instruction_len(op)?;
    let next = offset + len;
    let mut successors = vec![next];
    let index = || u16::from_be_bytes([bytes[offset + 1], bytes[offset + 2]]);
    match op {
        0x00 => {}
        0x01 => frame.stack.push(Verification::Null),
        0x02..=0x08 | 0x10 | 0x11 => frame.stack.push(Verification::Int),
        0x09..=0x0a => frame.stack.push(Verification::Long),
        0x0b..=0x0d => frame.stack.push(Verification::Float),
        0x0e..=0x0f => frame.stack.push(Verification::Double),
        0x13 | 0x14 => frame
            .stack
            .push(match pool.entries.get(index() as usize - 1) {
                Some(Constant::Long(_)) => Verification::Long,
                Some(Constant::Integer(_)) => Verification::Int,
                Some(Constant::Float(_)) => Verification::Float,
                Some(Constant::Double(_)) => Verification::Double,
                Some(Constant::String(_)) => Verification::Object("java/lang/String".into()),
                Some(Constant::Class(_)) => Verification::Object("java/lang/Class".into()),
                _ => return Err(failure("Unsupported constant during frame generation")),
            }),
        0x15..=0x19 => frame
            .stack
            .push(frame.locals[bytes[offset + 1] as usize].clone()),
        0x1a..=0x2d => {
            let slot = ((op - 0x1a) % 4) as usize;
            frame.stack.push(frame.locals[slot].clone());
        }
        0x2e..=0x35 => {
            pop(&mut frame)?;
            let array = pop(&mut frame)?;
            frame.stack.push(match op {
                0x2f => Verification::Long,
                0x30 => Verification::Float,
                0x31 => Verification::Double,
                0x32 => match array {
                    Verification::Object(name) if name.starts_with("[L") => {
                        Verification::Object(name[2..name.len() - 1].into())
                    }
                    Verification::Object(name) if name.starts_with("[[") => {
                        Verification::Object(name[1..].into())
                    }
                    _ => Verification::Object("java/lang/Object".into()),
                },
                _ => Verification::Int,
            });
        }
        0x36..=0x4e => {
            let slot = if op <= 0x3a {
                bytes[offset + 1] as usize
            } else {
                ((op - 0x3b) % 4) as usize
            };
            let value = pop(&mut frame)?;
            let wide = matches!(value, Verification::Long | Verification::Double);
            frame.locals[slot] = value;
            if wide {
                frame.locals[slot + 1] = Verification::Top;
            }
        }
        0x4f..=0x56 => {
            pop(&mut frame)?;
            pop(&mut frame)?;
            pop(&mut frame)?;
        }
        0x57 => {
            pop(&mut frame)?;
        }
        0x58 => {
            if !matches!(pop(&mut frame)?, Verification::Long | Verification::Double) {
                pop(&mut frame)?;
            }
        }
        0x59 => {
            let value = pop(&mut frame)?;
            frame.stack.extend([value.clone(), value]);
        }
        0x5a => {
            let top = pop(&mut frame)?;
            let below = pop(&mut frame)?;
            if matches!(top, Verification::Long | Verification::Double)
                || matches!(below, Verification::Long | Verification::Double)
            {
                return Err(failure("Invalid category-2 operand for dup_x1"));
            }
            frame.stack.extend([top.clone(), below, top]);
        }
        0x60..=0x73 | 0x78..=0x83 => {
            pop(&mut frame)?;
            let value = pop(&mut frame)?;
            frame.stack.push(value);
        }
        0x74..=0x77 | 0x84 | 0x91..=0x93 => {}
        0x85 => {
            pop(&mut frame)?;
            frame.stack.push(Verification::Long);
        }
        0x86 | 0x89 | 0x90 => {
            pop(&mut frame)?;
            frame.stack.push(Verification::Float);
        }
        0x88 | 0x8b | 0x8e => {
            pop(&mut frame)?;
            frame.stack.push(Verification::Int);
        }
        0x8c | 0x8f => {
            pop(&mut frame)?;
            frame.stack.push(Verification::Long);
        }
        0x87 | 0x8a | 0x8d => {
            pop(&mut frame)?;
            frame.stack.push(Verification::Double);
        }
        0x94..=0x98 => {
            pop(&mut frame)?;
            pop(&mut frame)?;
            frame.stack.push(Verification::Int);
        }
        0x99..=0xa7 | 0xc6 | 0xc7 => {
            if op != 0xa7 {
                pop(&mut frame)?;
            }
            if (0x9f..=0xa6).contains(&op) {
                pop(&mut frame)?;
            }
            let target = (offset as isize
                + i16::from_be_bytes([bytes[offset + 1], bytes[offset + 2]]) as isize)
                as usize;
            if op == 0xa7 {
                successors.clear();
            }
            successors.push(target);
        }
        0xac..=0xb1 | 0xbf => {
            if op != 0xb1 {
                pop(&mut frame)?;
            }
            successors.clear();
        }
        0xb2..=0xb5 => {
            let (_, _, desc) = member(pool, index())?;
            let ty = descriptor_type(desc.as_bytes(), &mut 0)?
                .ok_or_else(|| failure("Invalid field type"))?;
            if op == 0xb3 || op == 0xb5 {
                pop(&mut frame)?;
            }
            if op == 0xb4 || op == 0xb5 {
                pop(&mut frame)?;
            }
            if op == 0xb2 || op == 0xb4 {
                frame.stack.push(ty);
            }
        }
        0xb6..=0xb9 => {
            let (owner, name, desc) = member(pool, index())?;
            let bytes = desc.as_bytes();
            let mut cursor = 1;
            while bytes.get(cursor) != Some(&b')') {
                descriptor_type(bytes, &mut cursor)?;
                pop(&mut frame)?;
            }
            if op != 0xb8 {
                let receiver = pop(&mut frame)?;
                if name == "<init>" {
                    let initialized = Verification::Object(match &receiver {
                        Verification::UninitializedThis(current) => current.clone(),
                        _ => owner,
                    });
                    for value in frame.locals.iter_mut().chain(frame.stack.iter_mut()) {
                        if *value == receiver {
                            *value = initialized.clone();
                        }
                    }
                }
            }
            cursor += 1;
            if let Some(result) = descriptor_type(bytes, &mut cursor)? {
                frame.stack.push(result);
            }
        }
        0xbb => frame
            .stack
            .push(Verification::New(offset, class_name(pool, index())?)),
        0xbc => {
            pop(&mut frame)?;
            frame.stack.push(Verification::Object(
                match bytes[offset + 1] {
                    4 => "[Z",
                    5 => "[C",
                    6 => "[F",
                    7 => "[D",
                    8 => "[B",
                    10 => "[I",
                    11 => "[J",
                    _ => return Err(failure("Unsupported frame array type")),
                }
                .into(),
            ));
        }
        0xbd => {
            pop(&mut frame)?;
            let component = class_name(pool, index())?;
            frame
                .stack
                .push(Verification::Object(if component.starts_with('[') {
                    format!("[{component}")
                } else {
                    format!("[L{component};")
                }));
        }
        0xbe | 0xc1 => {
            pop(&mut frame)?;
            frame.stack.push(Verification::Int);
        }
        0xc2 | 0xc3 => {
            pop(&mut frame)?;
        }
        0xc0 => {
            pop(&mut frame)?;
            frame
                .stack
                .push(Verification::Object(class_name(pool, index())?));
        }
        _ => return Err(failure("Unsupported instruction during frame generation")),
    }
    Ok((frame, successors))
}
fn write_type(pool: &mut Pool, bytes: &mut Vec<u8>, ty: &Verification) -> Result<()> {
    match ty {
        Verification::Top => bytes.push(0),
        Verification::Int => bytes.push(1),
        Verification::Float => bytes.push(2),
        Verification::Double => bytes.push(3),
        Verification::Long => bytes.push(4),
        Verification::Null => bytes.push(5),
        Verification::UninitializedThis(_) => bytes.push(6),
        Verification::Object(name) => {
            bytes.push(7);
            u2(bytes, pool.class(name)?);
        }
        Verification::New(offset, _) => {
            bytes.push(8);
            u2(bytes, *offset as u16);
        }
    }
    Ok(())
}
// A loop jump in an expression can abandon earlier call arguments or arithmetic
// operands. Preserve the stack present on entry to the destination loop.
pub(super) fn clean_jump_stacks(
    pool: &Pool,
    code: &mut SimpleCode,
    descriptor: &str,
    is_static: bool,
) -> Result<()> {
    let mut initial = Frame {
        locals: vec![Verification::Top; usize::from(code.locals)],
        stack: Vec::new(),
    };
    let mut slot = 0;
    if !is_static {
        initial.locals[0] = Verification::Object("java/lang/Object".into());
        slot = 1;
    }
    let mut cursor = 1;
    while descriptor.as_bytes().get(cursor) != Some(&b')') {
        let ty = descriptor_type(descriptor.as_bytes(), &mut cursor)?
            .ok_or_else(|| failure("Invalid method parameter"))?;
        let wide = matches!(ty, Verification::Double | Verification::Long);
        initial.locals[slot] = ty;
        slot += if wide { 2 } else { 1 };
    }
    let mut states = BTreeMap::new();
    let mut queue = VecDeque::new();
    merge(&mut states, 0, initial, &mut queue)?;
    while let Some(offset) = queue.pop_front() {
        let state = states[&offset].clone();
        if let Some(cleanup) = code
            .jump_cleanups
            .iter()
            .find(|cleanup| cleanup.start == offset)
        {
            let depth = states
                .get(&cleanup.loop_entry)
                .ok_or_else(|| failure("Missing loop entry stack"))?
                .stack
                .len();
            let mut frame = state;
            let discarded = frame
                .stack
                .get(depth..)
                .ok_or_else(|| failure("Incompatible loop jump stack"))?;
            if discarded.len() > cleanup.end - cleanup.start {
                return Err(failure("Loop jump exceeds reserved operand stack space"));
            }
            for (index, ty) in discarded.iter().rev().enumerate() {
                code.bytes[offset + index] =
                    if matches!(ty, Verification::Long | Verification::Double) {
                        0x58
                    } else {
                        0x57
                    };
            }
            frame.stack.truncate(depth);
            merge(&mut states, cleanup.end, frame, &mut queue)?;
            continue;
        }
        for handler in &code.exceptions {
            if (handler.start..handler.end).contains(&offset) {
                let mut exceptional = state.clone();
                exceptional.stack = vec![Verification::Object("java/lang/Throwable".into())];
                merge(&mut states, handler.handler, exceptional, &mut queue)?;
            }
        }
        let (frame, successors) = transfer(pool, &code.bytes, offset, state)?;
        for next in successors {
            merge(&mut states, next, frame.clone(), &mut queue)?;
        }
    }
    Ok(())
}

pub(super) fn attach(
    pool: &mut Pool,
    method: &mut Vec<u8>,
    owner: &str,
    params: &[(String, Type)],
    locals: u16,
    is_static: bool,
) -> Result<()> {
    attach_with_constructor(pool, method, owner, params, locals, is_static, false)
}

pub(super) fn attach_missing_for_static_interfaces(
    pool: &mut Pool,
    methods: &mut [Vec<u8>],
    owner: &str,
) -> Result<()> {
    if !pool.static_interface_calls {
        return Ok(());
    }
    for method in methods {
        let read = |at: usize| u16::from_be_bytes([method[at], method[at + 1]]);
        let flags = read(0);
        if flags & 0x0500 != 0 {
            continue;
        }
        if read(6) == 0 || utf8(pool, read(8))? != "Code" {
            return Err(failure(
                "Unsupported method layout for JVM 8 frame generation",
            ));
        }
        let length = u32::from_be_bytes(method[18..22].try_into().unwrap()) as usize;
        let exceptions = read(22 + length) as usize;
        let nested = 24 + length + exceptions * 8;
        let count = read(nested);
        let mut cursor = nested + 2;
        let code_end = 14 + u32::from_be_bytes(method[10..14].try_into().unwrap()) as usize;
        let mut has_frames = false;
        for _ in 0..count {
            if cursor + 6 > code_end || code_end > method.len() {
                return Err(failure(
                    "Invalid nested code attributes during frame generation",
                ));
            }
            has_frames |= utf8(pool, read(cursor))? == "StackMapTable";
            cursor +=
                6 + u32::from_be_bytes(method[cursor + 2..cursor + 6].try_into().unwrap()) as usize;
        }
        if cursor != code_end {
            return Err(failure(
                "Invalid code attribute length during frame generation",
            ));
        }
        if has_frames {
            continue;
        }
        let constructor = utf8(pool, read(2))? == "<init>";
        let descriptor = utf8(pool, read(4))?;
        let params = invocation_types(&descriptor)?
            .0
            .into_iter()
            .enumerate()
            .map(|(index, ty)| (index.to_string(), ty))
            .collect::<Vec<_>>();
        let locals = read(16);
        attach_with_constructor(
            pool,
            method,
            owner,
            &params,
            locals,
            flags & 8 != 0,
            constructor,
        )?;
    }
    Ok(())
}

pub(super) fn attach_constructor(
    pool: &mut Pool,
    method: &mut Vec<u8>,
    owner: &str,
    params: &[(String, Type)],
    locals: u16,
) -> Result<()> {
    attach_with_constructor(pool, method, owner, params, locals, false, true)
}
fn attach_with_constructor(
    pool: &mut Pool,
    method: &mut Vec<u8>,
    owner: &str,
    params: &[(String, Type)],
    locals: u16,
    is_static: bool,
    constructor: bool,
) -> Result<()> {
    let length = u32::from_be_bytes(method[18..22].try_into().unwrap()) as usize;
    let locals = locals.max(u16::from_be_bytes(method[16..18].try_into().unwrap()));
    let mut bytes = method[22..22 + length].to_vec();
    let count_offset = 22 + length;
    let exception_count =
        u16::from_be_bytes(method[count_offset..count_offset + 2].try_into().unwrap()) as usize;
    let mut handlers = Vec::new();
    for index in 0..exception_count {
        let offset = count_offset + 2 + index * 8;
        let read = |at| u16::from_be_bytes([method[at], method[at + 1]]) as usize;
        let catch = read(offset + 6);
        handlers.push((
            read(offset),
            read(offset + 2),
            read(offset + 4),
            if catch == 0 {
                "java/lang/Throwable".into()
            } else {
                class_name(pool, catch as u16)?
            },
        ));
    }
    let mut initial = Frame {
        locals: vec![Verification::Top; locals as usize],
        stack: Vec::new(),
    };
    if !is_static {
        initial.locals[0] = if constructor {
            Verification::UninitializedThis(owner.into())
        } else {
            Verification::Object(owner.into())
        };
    }
    for (slot, (_, ty)) in parameter_slots(params, usize::from(!is_static))
        .into_iter()
        .zip(params)
    {
        initial.locals[slot] = descriptor_type(ty.descriptor().as_bytes(), &mut 0)?.unwrap();
    }
    let mut offsets = Vec::new();
    let mut offset = 0;
    while offset < length {
        offsets.push(offset);
        offset += instruction_len(bytes[offset])?;
    }
    if offset != length {
        return Err(failure(
            "Invalid instruction boundary during frame generation",
        ));
    }
    let mut states = BTreeMap::new();
    let mut queue = VecDeque::new();
    merge(&mut states, 0, initial.clone(), &mut queue)?;
    let mut entry_is_target = false;
    loop {
        while let Some(offset) = queue.pop_front() {
            let state = states[&offset].clone();
            for (start, end, handler, catch) in &handlers {
                if (*start..*end).contains(&offset) {
                    let mut exceptional = state.clone();
                    exceptional.stack = vec![Verification::Object(catch.clone())];
                    merge(&mut states, *handler, exceptional, &mut queue)?;
                }
            }
            let (frame, successors) = transfer(pool, &bytes, offset, states[&offset].clone())?;
            for next in successors {
                entry_is_target |= next == 0;
                if next >= length || offsets.binary_search(&next).is_err() {
                    return Err(failure(
                        "Invalid control-flow target during frame generation",
                    ));
                }
                merge(&mut states, next, frame.clone(), &mut queue)?;
            }
        }
        let Some(dead) = offsets
            .iter()
            .find(|offset| !states.contains_key(offset))
            .copied()
        else {
            break;
        };
        let end = offsets
            .iter()
            .copied()
            .find(|offset| *offset > dead && states.contains_key(offset))
            .unwrap_or(length);
        bytes[dead..end].fill(0);
        bytes[end - 1] = 0xbf;
        offsets.clear();
        let mut cursor = 0;
        while cursor < length {
            offsets.push(cursor);
            cursor += instruction_len(bytes[cursor])?;
        }
        let mut frame = states
            .range(..dead)
            .next_back()
            .map(|(_, frame)| frame.clone())
            .unwrap_or_else(|| initial.clone());
        frame.stack = vec![Verification::Object("java/lang/Throwable".into())];
        merge(&mut states, dead, frame, &mut queue)?;
    }
    method[22..22 + length].copy_from_slice(&bytes);
    let mut table = Vec::new();
    let frames = states.iter().skip(usize::from(!entry_is_target));
    u2(&mut table, frames.len() as u16);
    let mut previous: isize = -1;
    for (offset, frame) in frames {
        table.push(255);
        u2(&mut table, (*offset as isize - previous - 1) as u16);
        previous = *offset as isize;
        let mut locals = frame.locals.clone();
        while locals.last() == Some(&Verification::Top) {
            locals.pop();
        }
        let mut values = Vec::new();
        let mut slot = 0;
        while slot < locals.len() {
            values.push(locals[slot].clone());
            slot += if matches!(locals[slot], Verification::Long | Verification::Double) {
                2
            } else {
                1
            };
        }
        u2(&mut table, values.len() as u16);
        for ty in &values {
            write_type(pool, &mut table, ty)?;
        }
        u2(&mut table, frame.stack.len() as u16);
        for ty in &frame.stack {
            write_type(pool, &mut table, ty)?;
        }
    }
    let mut attribute = Vec::new();
    u2(&mut attribute, pool.utf8("StackMapTable")?);
    u4(&mut attribute, table.len() as u32);
    attribute.extend(table);
    let nested = 24 + length + exception_count * 8;
    let attributes = u16::from_be_bytes(method[nested..nested + 2].try_into().unwrap())
        .checked_add(1)
        .ok_or_else(|| failure("Too many nested code attributes during frame generation"))?;
    method[nested..nested + 2].copy_from_slice(&attributes.to_be_bytes());
    let old_length = u32::from_be_bytes(method[10..14].try_into().unwrap());
    method[10..14].copy_from_slice(&(old_length + attribute.len() as u32).to_be_bytes());
    method.splice(nested + 2..nested + 2, attribute);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interface_static_promotion_preserves_debug_attributes_and_existing_frames() {
        let mut pool = Pool {
            static_interface_calls: true,
            ..Pool::default()
        };
        let mut code = SimpleCode::new(1, 0);
        code.bytes.extend([0x03, 0xac]);
        let mut method = simple_method(&mut pool, 9, "value", "()I", code, None, false).unwrap();
        let mut debug = Vec::new();
        u2(&mut debug, pool.utf8("LineNumberTable").unwrap());
        u4(&mut debug, 6);
        u2(&mut debug, 1);
        u2(&mut debug, 0);
        u2(&mut debug, 7);
        let code_length = u32::from_be_bytes(method[10..14].try_into().unwrap());
        method[10..14].copy_from_slice(&(code_length + debug.len() as u32).to_be_bytes());
        method[26..28].copy_from_slice(&1u16.to_be_bytes());
        method.extend(&debug);
        let mut methods = vec![method];
        attach_missing_for_static_interfaces(&mut pool, &mut methods, "Example").unwrap();
        assert_eq!(
            u16::from_be_bytes(methods[0][26..28].try_into().unwrap()),
            2
        );
        assert!(methods[0].ends_with(&debug));
        let framed = methods.clone();
        attach_missing_for_static_interfaces(&mut pool, &mut methods, "Example").unwrap();
        assert_eq!(methods, framed);
    }
}
