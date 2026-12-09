// Copyright 2026 The Fuchsia Authors
//
// Licensed under a BSD-style license <LICENSE-BSD>, Apache License, Version 2.0
// <LICENSE-APACHE or https://www.apache.org/licenses/LICENSE-2.0>, or the MIT
// license <LICENSE-MIT or https://opensource.org/licenses/MIT>, at your option.
// This file may not be copied, modified, or distributed except according to
// those terms.

//! Tier-1 core WebAssembly runtime (`anneal_wasm_core.wasm`).
//!
//! Exposes unmodified Anneal pure-Rust verification engines (`anneal-mir-eval`,
//! `cargo_anneal::core::inspect`, `cargo_anneal::ndjson_comparator`)
//! over a zero-import linear-memory ABI (`imports: {}`).

#![deny(unsafe_code)]

use std::alloc::{Layout, alloc, dealloc};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use anneal_mir_eval::{
    CaptureInput, EvalConfig, ProbeConfig, Query, TargetEndian, eval_body_with_caller_mem,
    probe_body_with_policy, trace_location, validate_program_config,
};
use cargo_anneal::core::inspect::{
    InspectParseError, diff_receipts, parse_and_validate_receipt,
};
use cargo_anneal::ndjson_comparator::{
    CanonicalArena, StructuralCompareRequest, TargetConstOrigin, TargetOriginRole,
    parse_ndjson_reader, verify_ndjson_structure,
};
use serde::{Deserialize, Serialize};

thread_local! {
    static LAST: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

const MAX_ALLOC_BYTES: usize = 32 * 1024 * 1024;
const MAX_MIR_INPUT_BYTES: usize = 1024 * 1024;
const MAX_MIR_FUEL: usize = 100_000;
const MAX_PROBE_CASES: usize = 64;
const MAX_CALLER_MEM_BYTES: usize = 64 * 1024;

fn store_json<T: Serialize>(value: &T) {
    let encoded = serde_json::to_vec(value).unwrap_or_else(|_| {
        br#"{"ok":false,"stage":"serialize","error":"serialization failed"}"#.to_vec()
    });
    LAST.with(|slot| *slot.borrow_mut() = encoded);
}

fn store_err(stage: &str, msg: &str) {
    store_json(&serde_json::json!({ "ok": false, "stage": stage, "error": msg }));
}

#[allow(unsafe_code)]
fn read_input<'a>(ptr: *const u8, len: usize) -> &'a [u8] {
    if len == 0 || ptr.is_null() {
        &[]
    } else {
        // SAFETY: Caller allocates `ptr` via `wasm_alloc(len)` in
        // single-threaded WASM linear memory.
        unsafe { std::slice::from_raw_parts(ptr, len) }
    }
}

#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn wasm_alloc(len: usize) -> *mut u8 {
    if len == 0 || len > MAX_ALLOC_BYTES {
        return std::ptr::null_mut();
    }
    match Layout::from_size_align(len, 8) {
        // SAFETY: `len` is non-zero and bounded by `MAX_ALLOC_BYTES`;
        // alignment is power-of-two 8.
        Ok(layout) => unsafe { alloc(layout) },
        Err(_) => std::ptr::null_mut(),
    }
}

#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn wasm_dealloc(ptr: *mut u8, len: usize) {
    if len == 0 || len > MAX_ALLOC_BYTES || ptr.is_null() {
        return;
    }
    if let Ok(layout) = Layout::from_size_align(len, 8) {
        // SAFETY: `ptr` and `len` match an active allocation returned by
        // `wasm_alloc`.
        unsafe { dealloc(ptr, layout) };
    }
}

#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn wasm_last_ptr() -> *const u8 {
    LAST.with(|slot| slot.borrow().as_ptr())
}

#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn wasm_last_len() -> usize {
    LAST.with(|slot| slot.borrow().len())
}

#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn engine_info() -> i32 {
    store_json(&serde_json::json!({
        "ok": true,
        "crate_name": "anneal_wasm_core",
        "version": env!("CARGO_PKG_VERSION"),
        "capabilities": [
            "mir_eval_query",
            "mir_probe_all",
            "inspect_receipt",
            "diff_receipts_json",
            "audit_ndjson_stage1",
            "parse_ndjson_only"
        ],
        "limits": {
            "max_alloc_bytes": MAX_ALLOC_BYTES,
            "max_mir_input_bytes": MAX_MIR_INPUT_BYTES,
            "max_mir_fuel": MAX_MIR_FUEL,
            "max_probe_cases": MAX_PROBE_CASES,
            "max_caller_mem_bytes": MAX_CALLER_MEM_BYTES
        }
    }));
    0
}

// ---------------- MIR Evaluator ----------------

#[derive(Deserialize)]
struct EvalRequest {
    capture_json: String,
    body_id: Option<usize>,
    query: Query,
    #[serde(default = "default_fuel")]
    fuel: usize,
}

#[derive(Deserialize)]
struct ProbeRequest {
    capture_json: String,
    #[serde(default = "default_cases")]
    max_cases: usize,
    #[serde(default = "default_fuel")]
    fuel: usize,
    #[serde(default = "default_seed")]
    seed: u64,
    #[serde(default)]
    include_unsafe: bool,
}

fn default_fuel() -> usize {
    MAX_MIR_FUEL
}
fn default_cases() -> usize {
    32
}
fn default_seed() -> u64 {
    0x9e37_79b9_7f4a_7c15
}

fn load_program(capture_json: &str) -> Result<(anneal_mir_eval::Program, EvalConfig), String> {
    if capture_json.len() > MAX_MIR_INPUT_BYTES {
        return Err(format!("capture JSON exceeds {} byte limit", MAX_MIR_INPUT_BYTES));
    }
    let input = CaptureInput::from_json_str(capture_json)?;
    let endian = input
        .manifest()
        .and_then(|m| TargetEndian::from_manifest_str(&m.configuration.endian));
    let program = input.into_program();
    let config = EvalConfig::for_program(&program, endian).map_err(|f| f.reason)?;
    validate_program_config(&program, &config).map_err(|f| f.reason)?;
    Ok((program, config))
}

#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn mir_eval_query(ptr: *const u8, len: usize) -> i32 {
    if len > MAX_MIR_INPUT_BYTES {
        store_err("bounds", "request exceeds 1 MiB MIR limit");
        return 1;
    }
    let req: EvalRequest = match serde_json::from_slice(read_input(ptr, len)) {
        Ok(r) => r,
        Err(e) => {
            store_err("req", &e.to_string());
            return 1;
        }
    };
    let caller_bytes: usize = req
        .query
        .caller_mem
        .allocations
        .iter()
        .map(|a| a.bytes.len())
        .sum();
    if caller_bytes > MAX_CALLER_MEM_BYTES {
        store_err("bounds", "caller_mem exceeds 64 KiB limit");
        return 1;
    }
    let (program, config) = match load_program(&req.capture_json) {
        Ok(v) => v,
        Err(e) => {
            store_err("load", &e);
            return 1;
        }
    };
    let body_id = req.body_id.unwrap_or(program.entry_def_id as usize);
    let fuel = req.fuel.min(MAX_MIR_FUEL);
    let trace = eval_body_with_caller_mem(
        &program,
        body_id,
        &req.query.args,
        req.query.caller_mem,
        fuel,
        &config,
    );
    let loc = trace_location(&program, &trace);
    store_json(&serde_json::json!({
        "ok": true,
        "trace": trace,
        "fault_location": loc
    }));
    0
}

#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn mir_probe_all(ptr: *const u8, len: usize) -> i32 {
    if len > MAX_MIR_INPUT_BYTES {
        store_err("bounds", "request exceeds 1 MiB MIR limit");
        return 1;
    }
    let req: ProbeRequest = match serde_json::from_slice(read_input(ptr, len)) {
        Ok(r) => r,
        Err(e) => {
            store_err("req", &e.to_string());
            return 1;
        }
    };
    let (program, config) = match load_program(&req.capture_json) {
        Ok(v) => v,
        Err(e) => {
            store_err("load", &e);
            return 1;
        }
    };
    let pcfg = ProbeConfig {
        max_cases: req.max_cases.clamp(1, MAX_PROBE_CASES),
        fuel: req.fuel.min(MAX_MIR_FUEL),
        seed: req.seed,
    };
    let reports: Vec<_> = (0..program.bodies.len())
        .map(|id| probe_body_with_policy(&program, id, &pcfg, &config, !req.include_unsafe))
        .collect();
    store_json(&serde_json::json!({ "ok": true, "reports": reports }));
    0
}

// ---------------- Receipt Inspect & Diff ----------------

fn classify_inspect_err(e: &InspectParseError) -> (&'static str, String) {
    match e {
        InspectParseError::Operational(_) => ("operational", e.message().to_string()),
        InspectParseError::Policy(_) => ("policy", e.message().to_string()),
    }
}

#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn inspect_receipt(ptr: *const u8, len: usize) -> i32 {
    match parse_and_validate_receipt(read_input(ptr, len)) {
        Ok(envelope) => {
            store_json(&serde_json::json!({ "ok": true, "envelope": envelope }));
            0
        }
        Err(e) => {
            let (kind, msg) = classify_inspect_err(&e);
            store_json(&serde_json::json!({ "ok": false, "error_kind": kind, "error": msg }));
            1
        }
    }
}

#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn diff_receipts_json(p1: *const u8, l1: usize, p2: *const u8, l2: usize) -> i32 {
    let base = match parse_and_validate_receipt(read_input(p1, l1)) {
        Ok(e) => e,
        Err(e) => {
            let (kind, msg) = classify_inspect_err(&e);
            store_json(&serde_json::json!({
                "ok": false, "side": "base", "error_kind": kind, "error": msg
            }));
            return 1;
        }
    };
    let head = match parse_and_validate_receipt(read_input(p2, l2)) {
        Ok(e) => e,
        Err(e) => {
            let (kind, msg) = classify_inspect_err(&e);
            store_json(&serde_json::json!({
                "ok": false, "side": "head", "error_kind": kind, "error": msg
            }));
            return 1;
        }
    };
    let diff = diff_receipts(&base, &head, false);
    store_json(&serde_json::json!({ "ok": true, "diff": diff }));
    0
}

// ---------------- Stage-1 Five-File NDJSON Auditor ----------------

#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn parse_ndjson_only(ptr: *const u8, len: usize) -> i32 {
    let mut arena = CanonicalArena::new();
    match parse_ndjson_reader(std::io::Cursor::new(read_input(ptr, len)), &mut arena, "mem") {
        Ok(env) => {
            store_json(&serde_json::json!({
                "ok": true,
                "consts": env.const_order.len(),
                "stage1_structural": false
            }));
            0
        }
        Err(e) => {
            store_json(&serde_json::json!({
                "ok": false,
                "stage1_structural": false,
                "error": e.message
            }));
            1
        }
    }
}

#[derive(Deserialize)]
struct MetaBundle {
    theorem_name: String,
    expected_module: String,
    expected_declaration: String,
    canonical_root: String,
    subject_declaration: String,
    specification_declaration: String,
    forbidden_expected_roots: Vec<String>,
    forbidden_expected_modules: Vec<String>,
    sysroot_consts: BTreeMap<String, String>,
    target_origins: BTreeMap<String, SerOrigin>,
    target_compiler_overrides: Vec<String>,
}

#[derive(Deserialize)]
struct SerOrigin {
    module: String,
    role: String,
    paired_unsafe_rec: bool,
}

/// Five-part framing: 5 little-endian u32 byte lengths followed by
/// `[init_primitives_cone, sysroot_pins, expected_cone, proof_full, meta.json]`.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn audit_ndjson_stage1(ptr: *const u8, len: usize) -> i32 {
    let buf = read_input(ptr, len);
    if buf.len() < 20 {
        store_err("frame", "frame shorter than 20-byte length header");
        return 1;
    }
    let mut lens = [0usize; 5];
    for (i, slot) in lens.iter_mut().enumerate() {
        *slot = u32::from_le_bytes([buf[i * 4], buf[i * 4 + 1], buf[i * 4 + 2], buf[i * 4 + 3]])
            as usize;
    }
    let mut off = 20usize;
    let mut parts: Vec<&[u8]> = Vec::with_capacity(5);
    for l in lens {
        match off.checked_add(l) {
            Some(end) if end <= buf.len() => {
                parts.push(&buf[off..end]);
                off = end;
            }
            _ => {
                store_err("frame", "length header overruns input buffer");
                return 1;
            }
        }
    }
    let meta: MetaBundle = match serde_json::from_slice(parts[4]) {
        Ok(m) => m,
        Err(e) => {
            store_err("meta", &e.to_string());
            return 1;
        }
    };
    let mut arena = CanonicalArena::new();
    let mut envs = Vec::with_capacity(4);
    for (i, label) in [
        "init_primitives",
        "sysroot_pins",
        "expected_cone",
        "proof_full",
    ]
    .iter()
    .enumerate()
    {
        match parse_ndjson_reader(std::io::Cursor::new(parts[i]), &mut arena, label) {
            Ok(env) => envs.push(env),
            Err(e) => {
                store_json(&serde_json::json!({
                    "ok": false,
                    "stage": "parse",
                    "label": label,
                    "code": e.code,
                    "phase": e.phase,
                    "error": e.message
                }));
                return 1;
            }
        }
    }
    let origins: BTreeMap<String, TargetConstOrigin> = meta
        .target_origins
        .iter()
        .map(|(k, v)| {
            (
                k.clone(),
                TargetConstOrigin {
                    module: v.module.clone(),
                    role: match v.role.as_str() {
                        "model" => TargetOriginRole::Model,
                        "capture" => TargetOriginRole::Capture,
                        "specification" => TargetOriginRole::Specification,
                        _ => TargetOriginRole::Expected,
                    },
                    paired_unsafe_rec: v.paired_unsafe_rec,
                },
            )
        })
        .collect();
    let overrides: BTreeSet<String> = meta.target_compiler_overrides.iter().cloned().collect();
    let req = StructuralCompareRequest {
        theorem_name: &meta.theorem_name,
        expected_module: &meta.expected_module,
        expected_declaration: &meta.expected_declaration,
        canonical_root: &meta.canonical_root,
        subject_declaration: &meta.subject_declaration,
        specification_declaration: &meta.specification_declaration,
        allow_sorry_in_proof: false,
        forbidden_expected_roots: meta.forbidden_expected_roots.iter().cloned().collect(),
        forbidden_expected_modules: meta.forbidden_expected_modules.iter().cloned().collect(),
        sysroot_const_to_module: &meta.sysroot_consts,
        target_const_origins: &origins,
        target_compiler_overrides: &overrides,
    };
    match verify_ndjson_structure(&mut arena, &envs[0], &envs[1], &envs[2], &envs[3], &req) {
        Ok(summary) => {
            store_json(&serde_json::json!({
                "ok": true,
                "stage1_structural": true,
                "axioms": summary.axioms,
                "checked": summary.checked_declarations,
                "expected_cone": summary.expected_cone_declarations,
                "pinned": summary.sysroot_pinned_declarations
            }));
            0
        }
        Err(e) => {
            store_json(&serde_json::json!({
                "ok": false,
                "stage1_structural": true,
                "stage": "structure",
                "code": e.code,
                "phase": e.phase,
                "error": e.message
            }));
            1
        }
    }
}
