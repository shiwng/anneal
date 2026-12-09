// Copyright 2026 The Fuchsia Authors
//
// Licensed under a BSD-style license <LICENSE-BSD>, Apache License, Version 2.0
// <LICENSE-APACHE or https://www.apache.org/licenses/LICENSE-2.0>, or the MIT
// license <LICENSE-MIT or https://opensource.org/licenses/MIT>, at your option.
// This file may not be copied, modified, or distributed except according to
// those terms.

//! Isolated `con-ron-core` (v2 arena, `--no-pins`) WebAssembly CIC kernel.
//!
//! Runs inside dedicated Worker C with zero host imports (`imports: {}`) and
//! zero crates.io dependencies. Never traps on invalid or declined proofs.

#![deny(unsafe_code)]

use std::alloc::{Layout, alloc, dealloc};
use std::cell::RefCell;

use con_ron_core::arena::{checker, monad::AState, pins, store::PersTier};
use con_ron_core::frontend::{export_c, prelude, prepare};
use con_ron_core::kernel::core_types::CheckError;
use con_ron_core::kernel::env::CheckMode;

thread_local! {
    static LAST: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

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
pub extern "C" fn engine_info() -> u32 {
    let info = r#"{"ok":true,"crate_name":"anneal_kernel_conron","kernel":"con-ron-core","commit":"dd8d8218892c","mode":"no-pins","capabilities":["check_ndjson"],"limits":{"max_alloc_bytes":33554432}}"#;
    LAST.with(|slot| *slot.borrow_mut() = info.as_bytes().to_vec());
    0
}

struct SliceSource<'a>(&'a [u8], bool);
impl<'a> export_c::ChunkSource for SliceSource<'a> {
    fn next_chunk(&mut self) -> Vec<u8> {
        if self.1 {
            Vec::new()
        } else {
            self.1 = true;
            self.0.to_vec()
        }
    }
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn classify_err(e: &CheckError) -> (&'static str, String) {
    let (verdict, cps): (&str, &[u32]) = match e {
        CheckError::NotImplemented(v) => ("declined", v),
        CheckError::Native(v) => ("declined", v),
        CheckError::Invalid(v) => ("rejected", v),
        CheckError::Internal(v) => ("internal", v),
    };
    let msg: String = cps.iter().filter_map(|&c| char::from_u32(c)).collect();
    (verdict, format!("{verdict}: {msg}"))
}

#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn check_ndjson(ptr: u32, len: u32) -> u32 {
    if ptr == 0 || len == 0 || (len as usize) > MAX_ALLOC_BYTES {
        LAST.with(|slot| {
            *slot.borrow_mut() =
                br#"{"ok":false,"stage":"bounds","verdict":"rejected","error":"invalid or oversized NDJSON buffer"}"#.to_vec()
        });
        return 1;
    }
    // SAFETY: Caller allocated `[ptr, ptr + len)` via `wasm_alloc`.
    let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, len as usize) };
    let out = run_check(bytes);
    LAST.with(|slot| *slot.borrow_mut() = out.into_bytes());
    0
}

fn run_check(bytes: &[u8]) -> String {
    let mut st = AState::empty();
    let pers = PersTier::empty();
    if let Err(e) = pins::intern_reserved_pins(&pers, &mut st) {
        let (verdict, msg) = classify_err(&e);
        return format!(
            "{{\"ok\":false,\"stage\":\"pins\",\"verdict\":{},\"error\":{}}}",
            json_escape(verdict),
            json_escape(&msg)
        );
    }
    let prelude_ix = match prelude::builtin_prelude_e(&pers, &mut st) {
        Ok(p) => p,
        Err((e, line)) => {
            let (verdict, msg) = classify_err(&e);
            return format!(
                "{{\"ok\":false,\"stage\":\"prelude\",\"line\":{line},\"verdict\":{},\"error\":{}}}",
                json_escape(verdict),
                json_escape(&msg)
            );
        }
    };
    let mut src = SliceSource(bytes, false);
    let parsed = match export_c::parse_source(&pers, &mut st, &mut src) {
        Ok(r) => r,
        Err((e, line)) => {
            let (verdict, msg) = classify_err(&e);
            return format!(
                "{{\"ok\":false,\"stage\":\"parse\",\"line\":{line},\"verdict\":{},\"error\":{}}}",
                json_escape(verdict),
                json_escape(&msg)
            );
        }
    };
    let file_records = parsed.decls.len();
    let prepared = match prepare::prepare_d(&pers, &mut st, prelude_ix, parsed.decls) {
        Ok(p) => p,
        Err(e) => {
            let (verdict, msg) = classify_err(&e);
            return format!(
                "{{\"ok\":false,\"stage\":\"prepare\",\"records\":{file_records},\"verdict\":{},\"error\":{}}}",
                json_escape(verdict),
                json_escape(&msg)
            );
        }
    };
    let empty_pins = Vec::new();
    let ipins = match checker::intern_all_pins(&pers, &mut st, &empty_pins) {
        Ok(p) => p,
        Err(e) => {
            let (verdict, msg) = classify_err(&e);
            return format!(
                "{{\"ok\":false,\"stage\":\"intern_pins\",\"records\":{file_records},\"verdict\":{},\"error\":{}}}",
                json_escape(verdict),
                json_escape(&msg)
            );
        }
    };
    struct NoHook;
    impl checker::InstallHook for NoHook {
        fn install_before(
            &self,
            _: &PersTier,
            _: &con_ron_core::arena::store::EStore,
            _: u64,
            _: usize,
            _: &con_ron_core::arena::env::IDeclaration,
        ) {
        }
    }
    let (_, fe, pend) = match checker::annot_fold_hooked(
        &pers,
        &mut st,
        &CheckMode::Verified,
        &ipins,
        checker::fold_start(),
        &prepared.decls,
        0,
        &NoHook,
    ) {
        Ok(p) => p,
        Err((e, pos)) => {
            let (verdict, msg) = classify_err(&e);
            return format!(
                "{{\"ok\":false,\"stage\":\"install\",\"pos\":{pos},\"records\":{file_records},\"verdict\":{},\"error\":{}}}",
                json_escape(verdict),
                json_escape(&msg)
            );
        }
    };
    let tier = checker::freeze_tier(&mut st.store);
    let mut wst = checker::worker_state(&st.pins);
    for (k, pc) in pend.iter().enumerate() {
        if let Err(e) = checker::check_pending(&tier, &mut wst, &CheckMode::Verified, &fe, pc) {
            let (verdict, msg) = classify_err(&e);
            return format!(
                "{{\"ok\":false,\"stage\":\"check\",\"idx\":{k},\"pos\":{},\"records\":{file_records},\"pending\":{},\"verdict\":{},\"error\":{}}}",
                pc.pos,
                pend.len(),
                json_escape(verdict),
                json_escape(&msg)
            );
        }
    }
    format!(
        "{{\"ok\":true,\"stage\":\"verified\",\"records\":{file_records},\"pending\":{},\"verdict\":\"verified\"}}",
        pend.len()
    )
}
