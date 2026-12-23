use std::alloc::{Layout, alloc, alloc_zeroed, dealloc, realloc as resize};
use std::ptr::null_mut;

const ALIGN: usize = 16;
const HEADER: usize = 16;

fn layout(payload: usize) -> Option<Layout> {
    Layout::from_size_align(payload.checked_add(HEADER)?, ALIGN).ok()
}

unsafe fn tagged(base: *mut u8, total: usize) -> *mut u8 {
    if base.is_null() {
        return base;
    }
    unsafe {
        base.cast::<usize>().write(total);
        base.add(HEADER)
    }
}

unsafe fn held(ptr: *mut u8) -> (*mut u8, Layout) {
    unsafe {
        let base = ptr.sub(HEADER);
        let total = base.cast::<usize>().read();
        (base, Layout::from_size_align_unchecked(total, ALIGN))
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn malloc(size: usize) -> *mut u8 {
    let Some(layout) = layout(size) else {
        return null_mut();
    };
    unsafe { tagged(alloc(layout), layout.size()) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn calloc(count: usize, size: usize) -> *mut u8 {
    let Some(layout) = count.checked_mul(size).and_then(layout) else {
        return null_mut();
    };
    unsafe { tagged(alloc_zeroed(layout), layout.size()) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn realloc(ptr: *mut u8, size: usize) -> *mut u8 {
    if ptr.is_null() {
        return unsafe { malloc(size) };
    }
    let Some(wanted) = layout(size) else {
        return null_mut();
    };
    unsafe {
        let (base, current) = held(ptr);
        tagged(resize(base, current, wanted.size()), wanted.size())
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn free(ptr: *mut u8) {
    if ptr.is_null() {
        return;
    }
    unsafe {
        let (base, current) = held(ptr);
        dealloc(base, current);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn abort() -> ! {
    core::arch::wasm32::unreachable()
}
