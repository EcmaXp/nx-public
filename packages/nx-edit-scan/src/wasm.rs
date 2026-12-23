use std::alloc::{Layout, alloc, dealloc};
use std::ptr::null_mut;

use serde_json::{Value, json};

mod shim;

fn block(len: usize) -> Option<Layout> {
    Layout::from_size_align(len.max(1), 1).ok()
}

#[unsafe(no_mangle)]
pub extern "C" fn nx_alloc(len: usize) -> *mut u8 {
    match block(len) {
        Some(layout) => unsafe { alloc(layout) },
        None => null_mut(),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nx_free(ptr: *mut u8, len: usize) {
    if ptr.is_null() {
        return;
    }
    if let Some(layout) = block(len) {
        unsafe { dealloc(ptr, layout) }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nx_call(ptr: *const u8, len: usize) -> u64 {
    let request: &[u8] = if ptr.is_null() {
        &[]
    } else {
        unsafe { core::slice::from_raw_parts(ptr, len) }
    };
    hand_over(answer(request).to_string().into_bytes())
}

fn hand_over(response: Vec<u8>) -> u64 {
    let block = Box::into_raw(response.into_boxed_slice());
    let len = block.len() as u64;
    let ptr = block.cast::<u8>() as usize as u64;
    (ptr << 32) | len
}

fn answer(request: &[u8]) -> Value {
    let Some((header, body)) = split(request) else {
        return native();
    };
    match header.get("op").and_then(Value::as_str) {
        Some("hook") => hook(body),
        _ => native(),
    }
}

fn split(request: &[u8]) -> Option<(Value, &[u8])> {
    let newline = request.iter().position(|byte| *byte == b'\n')?;
    let header: Value = serde_json::from_slice(&request[..newline]).ok()?;
    header
        .is_object()
        .then(|| (header, &request[newline + 1..]))
}

fn hook(body: &[u8]) -> Value {
    let stdout = core::str::from_utf8(body)
        .ok()
        .and_then(crate::respond)
        .unwrap_or_default();
    json!({ "stdout": stdout })
}

fn native() -> Value {
    json!({ "native": true })
}
