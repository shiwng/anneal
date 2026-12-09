// Copyright 2026 The Fuchsia Authors
//
// Licensed under a BSD-style license <LICENSE-BSD>, Apache License, Version 2.0
// <LICENSE-APACHE or https://www.apache.org/licenses/LICENSE-2.0>, or the MIT
// license <LICENSE-MIT or https://opensource.org/licenses/MIT>, at your option.
// This file may not be copied, modified, or distributed except according to
// those terms.

//! Zero-import WebAssembly wrapper around `anneal-spec-lower`
//! (`anneal_wasm_spec_lower.wasm`).
//!
//! Runs as lazy `modKey: "spec_lower"` inside `worker-core.js` with zero
//! `wasm-bindgen` glue and zero host imports (`imports: {}`).

#![deny(unsafe_code)]

use std::alloc::{Layout, alloc, dealloc};
use std::cell::RefCell;

use anneal_spec_lower::closure::parse_capture_json;
use anneal_spec_lower::hint_sites::HintSiteTable;
use anneal_spec_lower::{
    Format, LowerError, Options, PanicStrategy, SafetyDocsPolicy, Scope, Source, SourceMap,
    list_targets as lower_list_targets, lower_with,
};
use serde::{Deserialize, Serialize};

thread_local! {
    static LAST: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

const MAX_ALLOC_BYTES: usize = 8 * 1024 * 1024;
const MAX_INPUT_BYTES: usize = 4 * 1024 * 1024;

fn store_json<T: Serialize>(value: &T) {
    let encoded = serde_json::to_vec(value).unwrap_or_else(|_| {
        br#"{"ok":false,"stage":"serialize","error":"serialization failed"}"#.to_vec()
    });
    LAST.with(|slot| *slot.borrow_mut() = encoded);
}

fn store_err(stage: &str, msg: &str) {
    store_json(&serde_json::json!({
        "ok": false,
        "schema": "spec-lower-res/1",
        "stage": stage,
        "error": msg,
        "diagnostics": []
    }));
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
        // alignment is 8.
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
        "crate_name": "anneal_wasm_spec_lower",
        "version": env!("CARGO_PKG_VERSION"),
        "capabilities": ["lower_spec", "list_targets"],
        "limits": {
            "max_alloc_bytes": MAX_ALLOC_BYTES,
            "max_input_bytes": MAX_INPUT_BYTES
        }
    }));
    0
}

#[derive(Deserialize)]
struct SourceInput {
    label: String,
    text: String,
    #[serde(default)]
    module: Vec<String>,
}

#[derive(Deserialize)]
struct LowerRequest {
    sources: Vec<SourceInput>,
    #[serde(default = "default_format")]
    format: String,
    #[serde(default = "default_panic")]
    panic: String,
    #[serde(default = "default_scope")]
    scope: String,
    #[serde(default = "default_safety_docs")]
    safety_docs: String,
    #[serde(default)]
    targets: Vec<String>,
    #[serde(default)]
    claim_kind: Option<String>,
    #[serde(default)]
    capture_json: Option<String>,
    #[serde(default)]
    hint_span_map_json: Option<String>,
    #[serde(default = "default_true")]
    emit_expected_lean: bool,
    #[serde(default = "default_true")]
    expected_is_module: bool,
}

fn default_format() -> String {
    "v2-specs".to_owned()
}
fn default_panic() -> String {
    "abort".to_owned()
}
fn default_scope() -> String {
    "unit".to_owned()
}
fn default_safety_docs() -> String {
    "error".to_owned()
}
fn default_true() -> bool {
    true
}

#[derive(Serialize)]
struct WireDiagnostic {
    file: usize,
    file_label: String,
    code: String,
    severity: &'static str,
    message: String,
    help: Option<String>,
    rendered: String,
    start_byte: usize,
    end_byte: usize,
    lo_line: usize,
    lo_col: usize,
    hi_line: usize,
    hi_col: usize,
}

fn map_error(err: &LowerError, sources: &[Source], severity: &'static str) -> WireDiagnostic {
    let src = &sources[err.file];
    let sm = SourceMap::new(&src.text);
    let sp = sm.span(err.diag.span);
    let rendered = if severity == "warning" {
        err.render_warning(sources)
    } else {
        err.render(sources)
    };
    WireDiagnostic {
        file: err.file,
        file_label: src.label.clone(),
        code: err.diag.code.to_owned(),
        severity,
        message: err.diag.message.clone(),
        help: err.diag.help.clone(),
        rendered,
        start_byte: sp.start_byte,
        end_byte: sp.end_byte,
        lo_line: sp.lo_line,
        lo_col: sp.lo_col,
        hi_line: sp.hi_line,
        hi_col: sp.hi_col,
    }
}

fn synthesize_expected_lean(
    claim_kind: &str,
    expected_is_module: bool,
) -> Result<String, String> {
    let header = "-- Synthesized Expected.lean (locked review boundary)\n";
    let (is_envelope, root_name, crate_ctor_ty) = match claim_kind {
        "unit_v2" => (false, "UnitTheoremV2", "CrateV2"),
        "crate_v2" => (false, "CrateTheoremV2", "CrateV2"),
        "unit_v1" => (false, "UnitTheorem", "Crate"),
        "crate_v1" => (false, "CrateTheorem", "Crate"),
        "unit_envelope" => (true, "UnitMirEnvelopeTheorem", "MirEnvelope"),
        "crate_envelope" => (true, "CrateMirEnvelopeTheorem", "MirEnvelope"),
        other => return Err(format!("unsupported claim_kind `{other}`")),
    };
    let spec_decl = "Spec.specs";
    let expected = if is_envelope {
        if expected_is_module {
            format!(
                "{header}module\nprelude\npublic import Trusted.MirSemantics\npublic import Trusted.Framework.Bridge\npublic import Captured\npublic import Spec\n\n@[expose] public section\n\nnamespace Expected\ndef claim : Prop := _root_.Trusted.Framework.{root_name} (_root_.Trusted.Framework.{crate_ctor_ty}.mk _root_.Captured.program _root_.{spec_decl})\nend Expected\n\nend\n"
            )
        } else {
            format!(
                "{header}prelude\nimport Trusted.MirSemantics\nimport Trusted.Framework.Bridge\nimport Captured\nimport Spec\n\nnamespace Expected\ndef claim : Prop := _root_.Trusted.Framework.{root_name} (_root_.Trusted.Framework.{crate_ctor_ty}.mk _root_.Captured.program _root_.{spec_decl})\nend Expected\n"
            )
        }
    } else if expected_is_module {
        format!(
            "{header}module\nprelude\npublic import Trusted.MirSemantics\npublic import Captured\npublic import Spec\n\n@[expose] public section\n\nnamespace Expected\ndef claim : Prop := _root_.Trusted.MirSemantics.{root_name} (_root_.Trusted.MirSemantics.{crate_ctor_ty}.mk _root_.Captured.program _root_.{spec_decl})\nend Expected\n\nend\n"
        )
    } else {
        format!(
            "{header}prelude\nimport Trusted.MirSemantics\nimport Captured\nimport Spec\n\nnamespace Expected\ndef claim : Prop := _root_.Trusted.MirSemantics.{root_name} (_root_.Trusted.MirSemantics.{crate_ctor_ty}.mk _root_.Captured.program _root_.{spec_decl})\nend Expected\n"
        )
    };
    Ok(expected)
}

#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn list_targets(ptr: *const u8, len: usize) -> i32 {
    if len > MAX_INPUT_BYTES {
        store_err("bounds", "request exceeds 4 MiB limit");
        return 1;
    }
    let req: LowerRequest = match serde_json::from_slice(read_input(ptr, len)) {
        Ok(r) => r,
        Err(e) => {
            store_err("req", &e.to_string());
            return 1;
        }
    };
    let sources: Vec<Source> = req
        .sources
        .into_iter()
        .map(|s| Source { label: s.label, text: s.text, module: s.module })
        .collect();
    match lower_list_targets(&sources) {
        Ok(targets) => {
            let items: Vec<_> = targets
                .into_iter()
                .map(|t| {
                    serde_json::json!({
                        "target": t.target,
                        "claim": t.claim,
                        "file": t.file,
                        "external": t.external,
                    })
                })
                .collect();
            store_json(&serde_json::json!({
                "ok": true,
                "schema": "spec-lower-res/1",
                "targets": items
            }));
            0
        }
        Err(errs) => {
            let diags: Vec<_> = errs.iter().map(|e| map_error(e, &sources, "error")).collect();
            store_json(&serde_json::json!({
                "ok": false,
                "schema": "spec-lower-res/1",
                "stage": "list_targets",
                "diagnostics": diags
            }));
            1
        }
    }
}

#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn lower_spec(ptr: *const u8, len: usize) -> i32 {
    if len > MAX_INPUT_BYTES {
        store_err("bounds", "request exceeds 4 MiB limit");
        return 1;
    }
    let req: LowerRequest = match serde_json::from_slice(read_input(ptr, len)) {
        Ok(r) => r,
        Err(e) => {
            store_err("req", &e.to_string());
            return 1;
        }
    };
    let sources: Vec<Source> = req
        .sources
        .into_iter()
        .map(|s| Source { label: s.label, text: s.text, module: s.module })
        .collect();

    let format = match req.format.as_str() {
        "v2-specs" => Format::V2Specs,
        "v1" => Format::V1,
        other => {
            store_err("options", &format!("unsupported format `{other}` (use `v2-specs` or `v1`)"));
            return 1;
        }
    };
    let panic = match req.panic.as_str() {
        "abort" => PanicStrategy::Abort,
        "unwind" => PanicStrategy::Unwind,
        other => {
            store_err("options", &format!("unsupported panic strategy `{other}`"));
            return 1;
        }
    };
    let scope = match req.scope.as_str() {
        "unit" => Scope::Unit,
        "crate" => Scope::Crate,
        other => {
            store_err("options", &format!("unsupported scope `{other}`"));
            return 1;
        }
    };
    let safety_docs = match req.safety_docs.as_str() {
        "error" => SafetyDocsPolicy::Error,
        "warn" => SafetyDocsPolicy::Warn,
        "allow" => SafetyDocsPolicy::Allow,
        other => {
            store_err("options", &format!("unsupported safety_docs policy `{other}`"));
            return 1;
        }
    };

    let capture = match &req.capture_json {
        Some(raw) => match parse_capture_json(raw) {
            Ok(c) => Some(c),
            Err(e) => {
                store_err("capture_json", &e);
                return 1;
            }
        },
        None => None,
    };
    let hint_span_map = match &req.hint_span_map_json {
        Some(raw) => match HintSiteTable::from_json_str(raw) {
            Ok(t) => Some(t),
            Err(e) => {
                store_err("hint_span_map", &e.to_string());
                return 1;
            }
        },
        None => None,
    };

    let opts = Options {
        targets: req.targets,
        format,
        panic,
        scope,
        capture,
        safety_docs,
        capture_raw_json: req.capture_json,
        hint_span_map,
        ..Options::default()
    };

    match lower_with(&sources, &opts) {
        Ok(lowered) => {
            let diagnostics: Vec<_> = lowered
                .warnings
                .iter()
                .map(|w| map_error(w, &sources, "warning"))
                .collect();
            let expected_lean = if req.emit_expected_lean {
                let kind = req.claim_kind.as_deref().unwrap_or(match (format, scope) {
                    (Format::V2Specs, Scope::Unit) => "unit_v2",
                    (Format::V2Specs, Scope::Crate) => "crate_v2",
                    (_, Scope::Unit) => "unit_envelope",
                    (_, Scope::Crate) => "crate_envelope",
                });
                let spec_is_module = lowered
                    .spec_lean
                    .lines()
                    .find(|l| {
                        let t = l.trim();
                        !t.is_empty() && !t.starts_with("--")
                    })
                    .is_some_and(|l| l.trim() == "module");
                match synthesize_expected_lean(kind, req.expected_is_module && spec_is_module) {
                    Ok(s) => Some(s),
                    Err(e) => {
                        store_err("expected_lean", &e);
                        return 1;
                    }
                }
            } else {
                None
            };
            store_json(&serde_json::json!({
                "ok": true,
                "schema": "spec-lower-res/1",
                "spec_lean": lowered.spec_lean,
                "expected_lean": expected_lean,
                "span_map_json": lowered.span_map,
                "spec_closure_json": lowered.spec_closure,
                "hints_lean": lowered.hints_lean,
                "diagnostics": diagnostics
            }));
            0
        }
        Err(errs) => {
            let diagnostics: Vec<_> =
                errs.iter().map(|e| map_error(e, &sources, "error")).collect();
            store_json(&serde_json::json!({
                "ok": false,
                "schema": "spec-lower-res/1",
                "stage": "lower",
                "diagnostics": diagnostics
            }));
            1
        }
    }
}
