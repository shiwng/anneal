// Copyright 2026 The Fuchsia Authors
//
// Licensed under a BSD-style license <LICENSE-BSD>, Apache License, Version 2.0
// <LICENSE-APACHE or https://www.apache.org/licenses/LICENSE-2.0>, or the MIT
// license <LICENSE-MIT or https://opensource.org/licenses/MIT>, at your option.
// This file may not be copied, modified, or distributed except according to
// those terms.

//! Isolated `nanoda_lib v0.4.33` WebAssembly CIC proof-checking kernel.
//!
//! Runs inside dedicated Worker B with zero host imports (`imports: {}`).
//! Registers a panic hook once per instance to record sanitized panic
//! diagnostics into `STATUS_SLOT` before `panic="abort"` traps linear memory.

#![deny(unsafe_code)]

use std::alloc::{Layout, alloc, dealloc};
use std::cell::RefCell;
use std::io::Cursor;
use std::sync::Once;

use nanoda_lib::parser::parse_export_file;
use nanoda_lib::util::Config;

thread_local! {
    static LAST: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    static STATUS_SLOT: RefCell<[u32; 2]> = const { RefCell::new([0, 0]) };
}

static HOOK_INIT: Once = Once::new();
const MAX_ALLOC_BYTES: usize = 32 * 1024 * 1024;

#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn wasm_alloc(len: u32) -> u32 {
    if len == 0 || (len as usize) > MAX_ALLOC_BYTES {
        return 0;
    }
    match Layout::from_size_align(len as usize, 8) {
        // SAFETY: `len` is non-zero and bounded by `MAX_ALLOC_BYTES`;
        // alignment is 8.
        Ok(layout) => unsafe { alloc(layout) as u32 },
        Err(_) => 0,
    }
}

#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn wasm_dealloc(ptr: u32, len: u32) {
    if ptr == 0 || len == 0 || (len as usize) > MAX_ALLOC_BYTES {
        return;
    }
    if let Ok(layout) = Layout::from_size_align(len as usize, 8) {
        // SAFETY: `ptr` and `len` match an active allocation returned by
        // `wasm_alloc`.
        unsafe { dealloc(ptr as *mut u8, layout) };
    }
}

#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn wasm_last_ptr() -> u32 {
    LAST.with(|slot| slot.borrow().as_ptr() as u32)
}

#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn wasm_last_len() -> u32 {
    LAST.with(|slot| slot.borrow().len() as u32)
}

#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn status_slot_ptr() -> u32 {
    STATUS_SLOT.with(|slot| slot.as_ptr() as u32)
}

#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn engine_info() -> u32 {
    let info = r#"{"ok":true,"crate_name":"anneal_kernel_nanoda","kernel":"nanoda_lib","version":"0.4.33","capabilities":["verify_ndjson"],"trusts_axioms_by_name_only":true,"permitted_axioms":["propext","Classical.choice","Quot.sound"],"limits":{"max_alloc_bytes":33554432}}"#;
    LAST.with(|slot| *slot.borrow_mut() = info.as_bytes().to_vec());
    0
}

#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn verify_ndjson(ptr: u32, len: u32) -> u32 {
    HOOK_INIT.call_once(|| {
        std::panic::set_hook(Box::new(|info| {
            let msg = format!(
                "{{\"ok\":false,\"trapped\":true,\"trusts_axioms_by_name_only\":true,\"error\":{:?}}}",
                info.to_string()
            )
            .into_bytes();
            LAST.with(|slot| {
                *slot.borrow_mut() = msg;
                let p = slot.borrow().as_ptr() as u32;
                let l = slot.borrow().len() as u32;
                STATUS_SLOT.with(|st| *st.borrow_mut() = [p, l]);
            });
        }));
    });
    STATUS_SLOT.with(|st| *st.borrow_mut() = [0, 0]);
    if ptr == 0 || len == 0 || (len as usize) > MAX_ALLOC_BYTES {
        LAST.with(|slot| {
            *slot.borrow_mut() =
                br#"{"ok":false,"trapped":false,"trusts_axioms_by_name_only":true,"error":"invalid or oversized NDJSON buffer"}"#.to_vec()
        });
        return 1;
    }
    // SAFETY: Caller allocated `[ptr, ptr + len)` via `wasm_alloc`.
    let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, len as usize) };
    let cfg: Config = serde_json::from_str(
        r#"{"permitted_axioms":["propext","Classical.choice","Quot.sound"],"unpermitted_axiom_hard_error":true,"num_threads":1,"nat_extension":true,"string_extension":true,"print_success_message":false}"#,
    )
    .expect("valid static nanoda config");
    let out = match parse_export_file(Cursor::new(bytes), cfg) {
        Ok((ef, _skipped)) => {
            let decls = ef.declars.len();
            ef.check_all_declars_serial();
            format!(
                "{{\"ok\":true,\"decls\":{decls},\"trapped\":false,\"trusts_axioms_by_name_only\":true}}"
            )
        }
        Err(e) => format!(
            "{{\"ok\":false,\"trapped\":false,\"trusts_axioms_by_name_only\":true,\"error\":{:?}}}",
            e.to_string()
        ),
    };
    LAST.with(|slot| *slot.borrow_mut() = out.into_bytes());
    0
}
