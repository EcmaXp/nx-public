use std::alloc::{Layout, alloc, dealloc};
use std::cell::RefCell;
use std::ptr::null_mut;

use serde_json::{Value, json};

use crate::env::{self, Facts};
use crate::policy::Policy;
use crate::policy::load::{Snapshot, assemble};
use crate::{hook, replay};

mod shim;

thread_local! {
    static LOADED: RefCell<Option<Policy>> = const { RefCell::new(None) };
}

type Render = fn(&[u8], &Policy) -> std::io::Result<String>;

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
        Some("load") => load(body),
        Some("hook") => with_policy(|policy| respond(body, policy)),
        Some("replay") => with_policy(|policy| rendered(body, policy, replay::replay_text)),
        Some("segments") => with_policy(|policy| rendered(body, policy, replay::segments_text)),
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

fn load(body: &[u8]) -> Value {
    let Some((snapshot, facts)) = parsed_snapshot(body) else {
        env::inject(Facts::default());
        LOADED.with(|slot| slot.borrow_mut().take());
        return native();
    };
    env::inject(facts);
    let (policy, report) = assemble(&snapshot);
    LOADED.with(|slot| *slot.borrow_mut() = Some(policy));
    json!({ "rules": report.rules })
}

fn parsed_snapshot(body: &[u8]) -> Option<(Snapshot, Facts)> {
    let document: Value = serde_json::from_slice(body).ok()?;
    let snapshot = Snapshot::from_json(&document)?;
    let facts = Facts::from_json(document.get("facts")?)?;
    Some((snapshot, facts))
}

fn with_policy(decide: impl FnOnce(&Policy) -> Value) -> Value {
    LOADED.with(|slot| match slot.borrow().as_ref() {
        Some(policy) => decide(policy),
        None => native(),
    })
}

fn respond(body: &[u8], policy: &Policy) -> Value {
    let stdout = core::str::from_utf8(body)
        .ok()
        .and_then(|raw| hook::respond(raw, policy))
        .unwrap_or_default();
    json!({ "stdout": stdout })
}

fn rendered(body: &[u8], policy: &Policy, render: Render) -> Value {
    match render(body, policy) {
        Ok(text) => json!({ "stdout": text.strip_suffix('\n').unwrap_or(&text) }),
        Err(_) => native(),
    }
}

fn native() -> Value {
    json!({ "native": true })
}
