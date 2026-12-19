//! Standalone WASI (`wasm32-wasip1`) QuickJS worker module for CyberAPI's
//! browser build.
//!
//! Runs inside a dedicated browser Web Worker (`cyberapi-web/script_worker.js`)
//! so QuickJS C compilation stays isolated from the main `wasm32-unknown-unknown`
//! UI bundle and slow/looping scripts can be terminated via `worker.terminate()`.

#![allow(unused_attributes)]
#![no_main]

use cyberapi_core::script::{ScriptError, ScriptErrorKind, ScriptPhaseInput, ScriptPhaseOutput, ScriptScope};
use std::alloc::{Layout, alloc, dealloc};
use std::ptr::NonNull;

/// Allocates `len` bytes inside linear memory for host-to-Wasm JSON transfers.
///
/// Zero-length allocations return a dangling non-null pointer; callers must pair
/// every allocation with [`cyberapi_dealloc`] using the same `len`.
#[unsafe(no_mangle)]
pub extern "C" fn cyberapi_alloc(len: usize) -> *mut u8 {
    if len == 0 {
        return NonNull::dangling().as_ptr();
    }
    let Ok(layout) = Layout::from_size_align(len, 1) else {
        return std::ptr::null_mut();
    };
    // SAFETY: `len > 0` and alignment `1` is a valid non-zero layout.
    unsafe { alloc(layout) }
}

/// Frees a byte buffer previously allocated by [`cyberapi_alloc`] or returned
/// by [`cyberapi_run_phase`].
///
/// # Safety
///
/// When `ptr` is non-null and `len > 0`, `ptr` must have been allocated via
/// [`cyberapi_alloc`] with the exact same `len` and must not have been freed yet.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyberapi_dealloc(ptr: *mut u8, len: usize) {
    if ptr.is_null() || len == 0 {
        return;
    }
    let Ok(layout) = Layout::from_size_align(len, 1) else {
        return;
    };
    // SAFETY: `ptr` was allocated with `Layout::from_size_align(len, 1)` via `cyberapi_alloc`.
    unsafe { dealloc(ptr, layout) };
}

/// Executes one [`ScriptPhaseInput`] JSON payload and returns a packed `(out_ptr << 32) | out_len`.
///
/// Returns `0` only if writing the serialized output buffer into Wasm linear memory fails.
/// The host must free the returned buffer with [`cyberapi_dealloc`].
///
/// # Safety
///
/// When `len > 0`, `ptr` must point to `len` readable initialized bytes in Wasm
/// linear memory for the duration of this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyberapi_run_phase(ptr: *const u8, len: usize) -> u64 {
    let output = if ptr.is_null() && len > 0 {
        error_output("script worker received null input pointer")
    } else {
        // SAFETY: host allocated `ptr` via `cyberapi_alloc(len)` and wrote `len` initialized bytes.
        let input_bytes = if len == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(ptr, len) }
        };
        match serde_json::from_slice::<ScriptPhaseInput>(input_bytes) {
            Ok(input) => cyberapi_script::run_phase_in_process(input),
            Err(err) => error_output(&format!("invalid script worker input: {err}")),
        }
    };

    let bytes = serde_json::to_vec(&output)
        .unwrap_or_else(|err| fallback_error_json(&format!("failed to serialize script output: {err}")));

    let out_len = bytes.len();
    let out_ptr = cyberapi_alloc(out_len);
    if out_ptr.is_null() {
        return 0;
    }
    if out_len > 0 {
        // SAFETY: `out_ptr` has `out_len` writable bytes and does not overlap `bytes`.
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), out_ptr, out_len);
        }
    }
    ((out_ptr as u32 as u64) << 32) | (out_len as u32 as u64)
}

fn error_output(message: &str) -> ScriptPhaseOutput {
    ScriptPhaseOutput {
        error: Some(ScriptError {
            kind: ScriptErrorKind::RuntimeLimit,
            scope: ScriptScope::Project,
            message: message.to_string(),
            line: None,
            column: None,
            stack: None,
        }),
        ..Default::default()
    }
}

fn fallback_error_json(message: &str) -> Vec<u8> {
    serde_json::to_vec(&error_output(message))
        .unwrap_or_else(|_| br#"{"error":{"kind":"runtimeLimit","scope":{"kind":"project"},"message":"script worker serialization failed"}}"#.to_vec())
}
