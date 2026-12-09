// Copyright 2026 The Fuchsia Authors
//
// Licensed under a BSD-style license <LICENSE-BSD>, Apache License, Version 2.0
// <LICENSE-APACHE or https://www.apache.org/licenses/LICENSE-2.0>, or the MIT
// license <LICENSE-MIT or https://opensource.org/licenses/MIT>, at your option.
// This file may not be copied, modified, or distributed except according to
// those terms.

//! Capture-side `#[anneal::assume_stub]` and `--assume-stub` isolation and
//! Schema v5 stub emission.

use serde_json::Value;

use crate::common::*;

pub(crate) fn run_assume_stub_cli_and_attr_isolate_asm_target_feature_and_foreign_mod() {
    // 1. Positive CLI `--assume-stub` on a stable crate (no `register_tool`):
    //    stubs an `InlineAsm` fn, a `#[target_feature]` fn (with an internal
    //    `AnonConst` array repeat), an `AssocFn` with `InlineAsm`, and a
    //    `ForeignMod` `extern "Rust"` fn, allowing whole-crate capture of
    //    surrounding portable functions and callers of stubbed items.
    let cli_source = br#"#![no_std]

pub struct Arch;

impl Arch {
    pub fn assoc_asm(x: u32) -> u32 {
        let out: u32;
        unsafe {
            core::arch::asm!("mov {0:e}, {1:e}", out(reg) out, in(reg) x, options(pure, nomem, nostack));
        }
        out
    }
}

pub fn asm_leaf(x: u32) -> u32 {
    let out: u32;
    unsafe {
        core::arch::asm!("mov {0:e}, {1:e}", out(reg) out, in(reg) x, options(pure, nomem, nostack));
    }
    out
}

#[target_feature(enable = "sse2")]
pub unsafe fn sse2_leaf(x: u32) -> u32 {
    let buf: [u32; 4] = [x; 4];
    buf[0]
}

unsafe extern "Rust" {
    pub fn ext_helper(x: u32) -> u32;
}

pub fn portable_add(x: u32) -> u32 {
    x.wrapping_add(1)
}

pub unsafe fn call_stubs(x: u32) -> u32 {
    let a = asm_leaf(x);
    let b = unsafe { ext_helper(a) };
    portable_add(b)
}
"#;
    let cli_fix = Capture::new(cli_source);
    let cli_out = cli_fix
        .command()
        .args([
            "--scope=crate",
            "--assume-stub=asm_leaf",
            "--assume-stub=sse2_leaf",
            "--assume-stub=Arch::assoc_asm",
            "--assume-stub=ext_helper",
            "--assume-stub=asm_leaf",
        ])
        .output()
        .expect("run --assume-stub crate capture");
    assert!(
        cli_out.status.success(),
        "expected --assume-stub crate capture to succeed:\n{}\n{}",
        stdout(&cli_out),
        stderr(&cli_out)
    );
    let manifest = cli_fix.manifest();
    assert_eq!(manifest["program"]["mir_profile_version"], 2);
    assert_eq!(
        manifest["configuration"]["assumed_stubs"],
        serde_json::json!(["Arch::assoc_asm", "asm_leaf", "ext_helper", "sse2_leaf"])
    );
    let selected_paths: Vec<&str> = manifest["selected"]
        .as_array()
        .expect("selected array")
        .iter()
        .map(|s| s["path"].as_str().unwrap())
        .collect();
    assert_eq!(selected_paths.len(), 2, "stubs must not appear in selected: {selected_paths:?}");
    assert!(
        selected_paths.contains(&"portable_add") && selected_paths.contains(&"call_stubs"),
        "{selected_paths:?}"
    );
    // Stubbed items and their skipped body-internal children must record
    // `selected: false` in `manifest.census` so receipt coverage accounting
    // classifies the crate as `[SCOPED]` rather than `[OK]`.
    let cli_census = manifest["census"].as_array().expect("census array");
    for stub_path in ["asm_leaf", "sse2_leaf", "Arch::assoc_asm", "ext_helper"] {
        let entry = cli_census
            .iter()
            .find(|c| c["path"].as_str() == Some(stub_path))
            .unwrap_or_else(|| panic!("missing census entry for {stub_path}: {cli_census:?}"));
        assert_eq!(
            entry["selected"].as_bool(),
            Some(false),
            "stubbed item {stub_path} must have census selected=false: {entry}"
        );
        assert_eq!(
            entry["required"].as_bool(),
            Some(true),
            "stubbed item {stub_path} must remain required=true: {entry}"
        );
    }
    let stub_anon_consts: Vec<&Value> = cli_census
        .iter()
        .filter(|c| {
            c["kind"].as_str() == Some("AnonConst")
                && c["path"].as_str().is_some_and(|p| p.starts_with("sse2_leaf::"))
        })
        .collect();
    assert!(!stub_anon_consts.is_empty(), "expected sse2_leaf body AnonConst in census");
    for ac in stub_anon_consts {
        assert_eq!(
            ac["selected"].as_bool(),
            Some(false),
            "skipped body-internal child of stub must have census selected=false: {ac}"
        );
    }
    for ok_path in ["portable_add", "call_stubs"] {
        let entry = cli_census
            .iter()
            .find(|c| c["path"].as_str() == Some(ok_path))
            .unwrap_or_else(|| panic!("missing census entry for {ok_path}"));
        assert_eq!(entry["selected"].as_bool(), Some(true), "{entry}");
    }
    let bodies = manifest["program"]["bodies"].as_array().expect("bodies array");
    assert_eq!(bodies.len(), 6, "expected 4 stubs + 2 portable bodies");
    let external_ids: Vec<&str> = bodies
        .iter()
        .filter(|b| b.get("is_external").and_then(Value::as_bool) == Some(true))
        .map(|b| {
            assert_eq!(b["blocks"].as_array().unwrap().len(), 0);
            b["identity"].as_str().unwrap()
        })
        .collect();
    assert_eq!(external_ids.len(), 4, "{external_ids:?}");
    let lean = cli_fix.lean_source();
    assert_eq!(lean.matches("isExternal := true").count(), 4, "{lean}");
    assert_eq!(lean.matches("isExternal := false").count(), 2, "{lean}");
    assert_eq!(lean.matches("basicBlocks := [],").count(), 4, "{lean}");
    compile_captured_lean_if_trusted_sources_present(&cli_fix.output.join("Captured.lean"));

    // 2. Positive HIR tool attribute `#[anneal::assume_stub(reason = "...")]`
    //    with `#![feature(register_tool)] #![register_tool(anneal)]`.
    let attr_source = br#"#![no_std]
#![feature(register_tool)]
#![register_tool(anneal)]

#[anneal::assume_stub(reason = "inline x86_64 assembly")]
pub fn asm_leaf(x: u32) -> u32 {
    let out: u32;
    unsafe {
        core::arch::asm!("mov {0:e}, {1:e}", out(reg) out, in(reg) x, options(pure, nomem, nostack));
    }
    out
}

#[anneal::assume_stub(reason = "avx2 target_feature leaf")]
#[target_feature(enable = "avx2")]
pub unsafe fn avx2_leaf(x: u32) -> u32 {
    x.wrapping_add(2)
}

unsafe extern "Rust" {
    #[anneal::assume_stub(reason = "external Rust helper")]
    pub fn rust_ext(x: u32) -> u32;
}

pub fn portable(x: u32) -> u32 {
    x.wrapping_add(3)
}
"#;
    let attr_fix = Capture::new(attr_source);
    let attr_out = attr_fix
        .command()
        .args(["--scope=crate", "--allow-unstable-feature=register_tool"])
        .output()
        .expect("run #[anneal::assume_stub] crate capture");
    assert!(
        attr_out.status.success(),
        "expected #[anneal::assume_stub] crate capture to succeed:\n{}\n{}",
        stdout(&attr_out),
        stderr(&attr_out)
    );
    let attr_manifest = attr_fix.manifest();
    assert_eq!(attr_manifest["program"]["mir_profile_version"], 2);
    assert_eq!(
        attr_manifest["configuration"]["assumed_stubs"],
        serde_json::json!(["asm_leaf", "avx2_leaf", "rust_ext"])
    );
    let attr_selected: Vec<&str> = attr_manifest["selected"]
        .as_array()
        .expect("selected array")
        .iter()
        .map(|s| s["path"].as_str().unwrap())
        .collect();
    assert_eq!(attr_selected, vec!["portable"]);
    let census = attr_manifest["census"].as_array().expect("census array");
    let stub_reasons: Vec<(&str, &str)> = census
        .iter()
        .filter_map(|item| {
            Some((item["path"].as_str()?, item.get("assumed_stub_reason")?.as_str()?))
        })
        .collect();
    assert!(
        stub_reasons.contains(&("asm_leaf", "inline x86_64 assembly"))
            && stub_reasons.contains(&("avx2_leaf", "avx2 target_feature leaf"))
            && stub_reasons.contains(&("rust_ext", "external Rust helper")),
        "{stub_reasons:?}"
    );
    let attr_lean = attr_fix.lean_source();
    assert_eq!(attr_lean.matches("isExternal := true").count(), 3, "{attr_lean}");
    assert_eq!(attr_lean.matches("isExternal := false").count(), 1, "{attr_lean}");
    compile_captured_lean_if_trusted_sources_present(&attr_fix.output.join("Captured.lean"));

    // 3. Negative fail-closed cases.
    let negative_cases: &[(&str, &[u8], &[&str], &[&str])] = &[
        (
            "unstubbed_inline_asm",
            br#"#![no_std]
pub fn asm_leaf(x: u32) -> u32 {
    let out: u32;
    unsafe { core::arch::asm!("mov {0:e}, {1:e}", out(reg) out, in(reg) x); }
    out
}
pub fn portable(x: u32) -> u32 { x }
"#,
            &["--scope=crate"],
            &["InlineAsm", "unsupported terminator"],
        ),
        (
            "unstubbed_target_feature",
            br#"#![no_std]
#[target_feature(enable = "sse2")]
pub unsafe fn sse2_leaf(x: u32) -> u32 { x }
pub fn portable(x: u32) -> u32 { x }
"#,
            &["--scope=crate"],
            &["target-feature"],
        ),
        (
            "unstubbed_foreign_mod",
            br#"#![no_std]
unsafe extern "C" {
    pub fn c_helper(x: u32) -> u32;
}
pub fn portable(x: u32) -> u32 { x }
"#,
            &["--scope=crate"],
            &["ForeignMod"],
        ),
        (
            "partially_stubbed_foreign_mod",
            br#"#![no_std]
unsafe extern "C" {
    pub fn c_one(x: u32) -> u32;
    pub fn c_two(x: u32) -> u32;
}
pub fn portable(x: u32) -> u32 { x }
"#,
            &["--scope=crate", "--assume-stub=c_one"],
            &["unstubbed ForeignMod"],
        ),
        (
            "foreign_mod_with_link_attr_stays_refused",
            br#"#![no_std]
#[link(name = "c")]
unsafe extern "C" {
    pub fn c_helper(x: u32) -> u32;
}
pub fn portable(x: u32) -> u32 { x }
"#,
            &["--scope=crate", "--assume-stub=c_helper"],
            &["ForeignMod", "link", "native"],
        ),
        (
            "empty_reason_in_attr",
            br#"#![no_std]
#![feature(register_tool)]
#![register_tool(anneal)]
#[anneal::assume_stub(reason = "   ")]
pub fn leaf(x: u32) -> u32 { x }
"#,
            &["--scope=crate", "--allow-unstable-feature=register_tool"],
            &["non-empty `reason"],
        ),
        (
            "missing_reason_in_attr",
            br#"#![no_std]
#![feature(register_tool)]
#![register_tool(anneal)]
#[anneal::assume_stub]
pub fn leaf(x: u32) -> u32 { x }
"#,
            &["--scope=crate", "--allow-unstable-feature=register_tool"],
            &["requires a non-empty `reason"],
        ),
        (
            "unmatched_cli_assume_stub",
            br#"#![no_std]
pub fn portable(x: u32) -> u32 { x }
"#,
            &["--scope=crate", "--assume-stub=does_not_exist"],
            &["matched zero stubbable items"],
        ),
        (
            "cli_assume_stub_on_struct_refused",
            br#"#![no_std]
pub struct NotCallable(pub u32);
pub fn portable(x: u32) -> u32 { x }
"#,
            &["--scope=crate", "--assume-stub=NotCallable"],
            &["only on `Fn`, `AssocFn`"],
        ),
        (
            "stub_with_unsupported_signature_type",
            br#"#![no_std]
pub fn bad_sig(x: &'static dyn Send) -> &'static dyn Send { x }
pub fn portable(x: u32) -> u32 { x }
"#,
            &["--scope=crate", "--assume-stub=bad_sig"],
            &["unsupported", "dyn ["],
        ),
        (
            "stub_generic_fn_refused",
            br#"#![no_std]
pub fn gen_stub<T>(x: T) -> T { x }
pub fn portable(x: u32) -> u32 { x }
"#,
            &["--scope=crate", "--assume-stub=gen_stub"],
            &["generic functions"],
        ),
        (
            "stub_unmodeled_no_mangle_attr_refused",
            br#"#![no_std]
#[unsafe(no_mangle)]
pub fn exported_stub(x: u32) -> u32 { x }
pub fn portable(x: u32) -> u32 { x }
"#,
            &["--scope=crate", "--assume-stub=exported_stub"],
            &["unmodeled", "NO_MANGLE", "NoMangle"],
        ),
        (
            "global_asm_stays_refused",
            br#"#![no_std]
core::arch::global_asm!("nop");
pub fn portable(x: u32) -> u32 { x }
"#,
            &["--scope=crate"],
            &["GlobalAsm"],
        ),
        (
            "unwinding_extern_c_stub_rejected",
            br#"#![no_std]
unsafe extern "C-unwind" {
    pub fn c_helper(x: u32) -> u32;
}
pub fn portable(x: u32) -> u32 { x }
"#,
            &["--scope=crate", "--assume-stub=c_helper"],
            &["unsupported", "ABI"],
        ),
        (
            "unsafe_signature_anon_const_on_stub_rejected",
            br#"#![no_std]
pub fn stub_with_unsafe_sig(a: [u8; { unsafe { 1 } }]) -> u8 { a[0] }
pub fn portable(x: u32) -> u32 { x }
"#,
            &["--scope=crate", "--assume-stub=stub_with_unsafe_sig"],
            &["unsafe", "AnonConst"],
        ),
        (
            "selected_unit_stub_root_rejected",
            br#"#![no_std]
pub fn asm_leaf(x: u32) -> u32 { x }
"#,
            &["--select=asm_leaf", "--assume-stub=asm_leaf"],
            &["stubbed items cannot be selected"],
        ),
        (
            "selected_unit_instantiate_stubbed_trait_impl_rejected",
            br#"#![no_std]
pub trait Op {
    fn run(x: u32) -> u32;
}
pub struct S;
impl Op for S {
    fn run(x: u32) -> u32 { x }
}
"#,
            &["--instantiate", r#"{"path":"Op::run","args":["S"]}"#, "--assume-stub=<S as Op>::run"],
            &["stubbed items cannot be instantiated"],
        ),
        (
            "selected_unit_instantiate_stubbed_lifetime_fn_rejected",
            br#"#![no_std]
pub fn id_ref<'a>(x: &'a u32) -> &'a u32 { x }
"#,
            &["--instantiate", r#"{"path":"id_ref","args":[]}"#, "--assume-stub=id_ref"],
            &["stubbed items cannot be instantiated"],
        ),
        (
            "attr_assume_stub_control_or_bidi_char_rejected",
            b"#![no_std]\n#![feature(register_tool)]\n#![register_tool(anneal)]\n#[anneal::assume_stub(reason = \"bad\\u{202e}reason\")]\npub fn bad_reason(x: u32) -> u32 { x }\n",
            &["--scope=crate", "--allow-unstable-feature=register_tool"],
            &["control or formatting characters"],
        ),
    ];
    for &(label, src, flags, needles) in negative_cases {
        let fix = Capture::new(src);
        let out = fix.command().args(flags).output().unwrap();
        assert_eq!(
            out.status.code(),
            Some(1),
            "expected {label} to fail closed:\n{}\n{}",
            stdout(&out),
            stderr(&out)
        );
        let body = status(&out);
        assert_eq!(body["status"], "unsupported", "{label}: {body}");
        let body_str = body.to_string();
        assert!(
            needles.iter().any(|n| body_str.contains(n)),
            "{label}: expected one of {needles:?} in {body}"
        );
        fix.assert_no_capture_artifacts();
    }
}

pub(crate) fn run_assume_stub_scan_skips_synthetic_opaque_lifetime_def_ids_without_hir_id() {
    // RPIT returning an opaque type capturing a lifetime synthesizes a
    // `DefKind::LifetimeParam` (`{opaque#0}::'a`) that has no `HirId`.
    // `build_stub_index` iterates `tcx.iter_local_def_id()` and must not ICE
    // when scanning crates that contain such synthetic `DefId`s (e.g.,
    // `zerocopy` and `core`).
    let fix = Capture::new(
        br#"#![no_std]
pub trait Marker {}
impl Marker for &u32 {}

pub fn opaque_with_lifetime<'a>(x: &'a u32) -> impl Marker + 'a {
    x
}

pub fn selected_portable(x: u32) -> u32 {
    x.wrapping_add(1)
}
"#,
    );
    let out = fix.command().arg("--select=selected_portable").output().unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "capture panicked or failed on crate with RPIT opaque lifetime:\n{}\n{}",
        stdout(&out),
        stderr(&out)
    );
    assert_eq!(status(&out)["status"], "captured");
}

pub(crate) fn run_assume_stub_late_bound_regions_in_vec_and_option_box_do_not_ice() {
    // Late-bound lifetime parameters inside `Option<&'a u32>`, `Vec<&'a u32>`,
    // and `Option<Box<&'a u32>>` trigger `tcx.layout_of` during `extract::ty`;
    // `extract_stub_body` must instantiate bound regions with `ReErased` so
    // admitted signatures (`Option<&'a u32>`) capture cleanly and unmodeled
    // nested-ref signatures (`Vec<&'a u32>`, `Option<Box<&'a u32>>`) fail
    // closed with `status == "unsupported"` rather than ICEing with escaping
    // bound vars.
    let ok_fix = Capture::new(
        br#"#![no_std]

pub fn stub_opt_ref<'a>(x: Option<&'a u32>) -> bool {
    x.is_some()
}

pub fn portable(x: u32) -> u32 {
    x.wrapping_add(1)
}
"#,
    );
    let ok_out =
        ok_fix.command().args(["--scope=crate", "--assume-stub=stub_opt_ref"]).output().unwrap();
    assert_eq!(
        ok_out.status.code(),
        Some(0),
        "stubbing late-bound Option<&'a u32> failed:\n{}\n{}",
        stdout(&ok_out),
        stderr(&ok_out)
    );
    let ok_manifest = ok_fix.manifest();
    assert_eq!(ok_manifest["configuration"]["assumed_stubs"], serde_json::json!(["stub_opt_ref"]));
    compile_captured_lean_if_trusted_sources_present(&ok_fix.output.join("Captured.lean"));

    let neg_fix = Capture::new(
        br#"#![no_std]
extern crate alloc;

pub fn stub_vec_ref<'a>(v: alloc::vec::Vec<&'a u32>) -> usize {
    v.len()
}

pub fn stub_opt_box_ref<'a>(x: Option<alloc::boxed::Box<&'a u32>>) -> bool {
    x.is_some()
}

pub fn portable(x: u32) -> u32 {
    x.wrapping_add(1)
}
"#,
    );
    let neg_out = neg_fix
        .command()
        .args(["--scope=crate", "--assume-stub=stub_vec_ref", "--assume-stub=stub_opt_box_ref"])
        .output()
        .unwrap();
    assert_eq!(
        neg_out.status.code(),
        Some(1),
        "expected fail-closed unsupported (exit 1, zero ICE) on Vec<&'a u32> / Option<Box<&'a u32>>:\n{}\n{}",
        stdout(&neg_out),
        stderr(&neg_out)
    );
    let body = status(&neg_out);
    assert_eq!(body["status"], "unsupported", "{body}");
    let body_str = body.to_string();
    assert!(
        body_str.contains("stub_vec_ref")
            && body_str.contains("stub_opt_box_ref")
            && body_str.contains("outside the Profile v2 type fragment"),
        "{body}"
    );
    neg_fix.assert_no_capture_artifacts();
}

pub(crate) fn run_assume_stub_cli_resolves_fn_despite_same_path_type_or_mod_siblings() {
    // Rust separates type/module and value namespaces, so `struct Foo {}`,
    // `mod bar {}`, and `enum Baz {}` share the exact `tcx.def_path_str` with
    // sibling functions `fn Foo`, `fn bar`, and `fn Baz`. `--assume-stub` must
    // resolve to the stubbable value-namespace function rather than failing on
    // the type/module sibling, while still failing closed on a path that names
    // only a non-callable item (`OnlyStruct`).
    let ok_fix = Capture::new(
        br#"#![no_std]
#![allow(non_snake_case)]

pub struct Foo {
    pub v: u32,
}
pub fn Foo(x: u32) -> u32 {
    unsafe { core::arch::asm!("nop"); }
    x
}

pub mod bar {}
pub fn bar(x: u32) -> u32 {
    unsafe { core::arch::asm!("nop"); }
    x
}

pub enum Baz {
    A,
}
pub fn Baz(x: u32) -> u32 {
    unsafe { core::arch::asm!("nop"); }
    x
}

pub struct OnlyStruct {
    pub x: u32,
}

pub fn portable(x: u32) -> u32 {
    Foo(x).wrapping_add(bar(x)).wrapping_add(Baz(x))
}
"#,
    );
    let ok_out = ok_fix
        .command()
        .args(["--scope=crate", "--assume-stub=Foo", "--assume-stub=bar", "--assume-stub=Baz"])
        .output()
        .unwrap();
    assert_eq!(
        ok_out.status.code(),
        Some(0),
        "expected namespace-colliding --assume-stub paths to resolve to functions:\n{}\n{}",
        stdout(&ok_out),
        stderr(&ok_out)
    );
    let manifest = ok_fix.manifest();
    assert_eq!(
        manifest["configuration"]["assumed_stubs"],
        serde_json::json!(["Baz", "Foo", "bar"])
    );
    let census = manifest["census"].as_array().unwrap();
    for stub_name in ["Foo", "bar", "Baz"] {
        let fn_entry = census
            .iter()
            .find(|c| c["path"] == stub_name && c["kind"] == "Fn")
            .unwrap_or_else(|| panic!("missing Fn census entry for {stub_name}: {census:?}"));
        assert_eq!(fn_entry["selected"], false, "{fn_entry}");
        assert_eq!(fn_entry["assumed_stub_reason"], "--assume-stub", "{fn_entry}");
    }

    let neg_fix = Capture::new(
        br#"#![no_std]
pub struct OnlyStruct {
    pub x: u32,
}
pub fn portable(x: u32) -> u32 {
    x
}
"#,
    );
    let neg_out =
        neg_fix.command().args(["--scope=crate", "--assume-stub=OnlyStruct"]).output().unwrap();
    assert_eq!(neg_out.status.code(), Some(1), "expected --assume-stub=OnlyStruct to fail closed");
    let neg_body = status(&neg_out);
    assert_eq!(neg_body["status"], "unsupported", "{neg_body}");
    assert!(neg_body.to_string().contains("not Struct"), "{neg_body}");
    neg_fix.assert_no_capture_artifacts();
}

pub(crate) fn run_assume_stub_emits_schema_v5_external_stub_body() {
    let fix = Capture::new(
        br#"#![no_std]
pub unsafe fn ext_leaf(x: u32) -> u32 {
    let out: u32;
    unsafe {
        core::arch::asm!("mov {0:e}, {1:e}", out(reg) out, in(reg) x, options(pure, nomem, nostack));
    }
    out
}
pub fn portable_id(x: u32) -> u32 {
    x
}
"#,
    );
    let out = fix
        .command()
        .args(["--scope=crate", "--assume-stub=ext_leaf"])
        .output()
        .expect("run assume_stub schema v5 capture");
    assert!(
        out.status.success(),
        "expected assume_stub schema v5 capture to succeed:\n{}\n{}",
        stdout(&out),
        stderr(&out),
    );
    let manifest = fix.manifest();
    assert_eq!(manifest["schema_version"], 5);
    let bodies = manifest["program"]["bodies"].as_array().expect("program.bodies array");

    let expected_stub = serde_json::json!({
        "arg_count": 1,
        "is_unsafe": true,
        "local_tys": [
            {"kind": "int", "width": "i32", "signed": false},
            {"kind": "int", "width": "i32", "signed": false}
        ],
        "blocks": [],
        "identity": "rust-path-v1::ext_leaf",
        "is_external": true
    });
    let emitted_stub = bodies
        .iter()
        .find(|b| b["identity"] == "rust-path-v1::ext_leaf")
        .unwrap_or_else(|| panic!("missing stub body in capture.json: {bodies:?}"));
    assert_eq!(emitted_stub, &expected_stub, "unexpected external stub body JSON");

    let emitted_non_stub = bodies
        .iter()
        .find(|b| b["identity"] == "rust-path-v1::portable_id")
        .unwrap_or_else(|| panic!("missing portable_id body in capture.json: {bodies:?}"));
    assert!(
        emitted_non_stub.get("is_external").is_none(),
        "non-stub body must omit `is_external`: {emitted_non_stub}",
    );
    assert!(
        !emitted_non_stub["blocks"].as_array().unwrap().is_empty(),
        "non-stub body must have non-empty blocks: {emitted_non_stub}",
    );
}

#[test]
fn selected_call_to_generic_assume_stub_is_refused() {
    let attr_src = br#"#![feature(register_tool)]
#![register_tool(anneal)]
#[anneal::assume_stub(reason = "generic stub")]
fn stub_id<T: Copy>(x: T) -> T {
    x
}
pub fn caller(x: u32) -> u32 {
    stub_id(x)
}
"#;
    let attr_fix = Capture::new(attr_src);
    let attr_out = attr_fix
        .command()
        .args(["--select=caller", "--allow-unstable-feature=register_tool"])
        .output()
        .expect("refuse call to generic #[anneal::assume_stub]");
    assert_ne!(
        attr_out.status.code(),
        Some(0),
        "expected call to generic #[anneal::assume_stub] to fail closed:\n{}\n{}",
        stdout(&attr_out),
        stderr(&attr_out),
    );
    let attr_env = status(&attr_out);
    assert_eq!(attr_env["status"], "unsupported", "{attr_env}");
    assert!(
        attr_env
            .to_string()
            .contains("calls to generic or instantiated stubbed items are unsupported"),
        "expected generic stub refusal diagnostic: {attr_env}",
    );
    attr_fix.assert_no_capture_artifacts();

    let cli_src = br#"
fn stub_id<T: Copy>(x: T) -> T {
    x
}
pub fn caller(x: u32) -> u32 {
    stub_id(x)
}
"#;
    let cli_fix = Capture::new(cli_src);
    let cli_out = cli_fix
        .command()
        .args(["--select=caller", "--assume-stub=stub_id"])
        .output()
        .expect("refuse call to generic --assume-stub");
    assert_ne!(
        cli_out.status.code(),
        Some(0),
        "expected call to generic --assume-stub to fail closed:\n{}\n{}",
        stdout(&cli_out),
        stderr(&cli_out),
    );
    let cli_env = status(&cli_out);
    assert_eq!(cli_env["status"], "unsupported", "{cli_env}");
    assert!(
        cli_env
            .to_string()
            .contains("calls to generic or instantiated stubbed items are unsupported"),
        "expected generic stub refusal diagnostic: {cli_env}",
    );
    cli_fix.assert_no_capture_artifacts();
}
