// Copyright 2026 The Fuchsia Authors
//
// Licensed under a BSD-style license <LICENSE-BSD>, Apache License, Version 2.0
// <LICENSE-APACHE or https://www.apache.org/licenses/LICENSE-2.0>, or the MIT
// license <LICENSE-MIT or https://opensource.org/licenses/MIT>, at your option.
// This file may not be copied, modified, or distributed except according to
// those terms.

//! Static non-escaping closures, outgoing `extern "C"` stubs, and
//! entry/fallback ABI boundaries.

use crate::common::*;

#[test]
fn intrinsic_fallback_bodies_are_refused_in_selected_and_crate_scope() {
    // On normal crates, `#![feature(intrinsics)]` is refused before macro
    // expansion by the closed positive feature allowlist.
    let source = b"#![feature(intrinsics)]\n\
        #![allow(internal_features)]\n\
        #[rustc_intrinsic]\n\
        pub unsafe fn unreachable() -> ! { loop {} }\n";
    for scope in ["--select=unreachable", "--scope=crate"] {
        let fixture = Capture::new(source);
        let output = fixture.command().arg(scope).output().unwrap();
        assert_eq!(output.status.code(), Some(1), "{scope}: {output:?}");
        let failure = status(&output);
        assert_eq!(failure["status"], "unsupported", "{scope}: {failure}");
        assert!(
            failure.to_string().contains("#![feature(intrinsics)] is unsupported"),
            "{scope}: {failure}"
        );
        fixture.assert_no_capture_artifacts();
    }

    // Under `--stdlib-crate=core` (where `intrinsics` is in the pinned
    // allowlist), `extract::body` still refuses `#[rustc_intrinsic]` fallback
    // bodies directly: rustc lowers calls to `Unreachable`, so capturing the
    // benign loop fallback body would verify code no caller executes.
    let core_intrinsic = b"#![feature(no_core, lang_items, intrinsics)]\n\
        #![allow(internal_features)]\n\
        #![no_core]\n\
        #[lang = \"pointee_sized\"] pub trait PointeeSized {}\n\
        #[lang = \"meta_sized\"] pub trait MetaSized: PointeeSized {}\n\
        #[lang = \"sized\"] pub trait Sized: MetaSized {}\n\
        #[rustc_intrinsic]\n\
        pub unsafe fn unreachable() -> ! { loop {} }\n";
    let fixture = Capture::new(core_intrinsic);
    let output = fixture
        .command_with("core", true)
        .args(["--stdlib-crate=core", "--select=unreachable"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let failure = status(&output);
    assert_eq!(failure["status"], "unsupported", "{failure}");
    assert!(failure.to_string().contains("intrinsic `unreachable` is unsupported"), "{failure}");
    fixture.assert_no_capture_artifacts();
}

#[test]
fn entry_conditions_outside_the_scalar_model_are_refused() {
    // Each selected body is otherwise admissible scalar MIR, so the refusal
    // must come from its entry condition (or the closed feature allowlist for
    // `c_variadic`, with `signature.c_variadic()` retained as defense in
    // depth).
    let refused_cases: &[(&str, &[u8], &str)] = &[
        (
            "generic",
            b"pub fn selected<T>(value: u64) -> u64 { value }\n",
            "generic functions require quantified instantiation obligations",
        ),
        (
            "extern_c",
            b"pub extern \"C\" fn selected(value: u64) -> u64 { value }\n",
            "only non-variadic Rust ABI functions are admitted",
        ),
        (
            "c_variadic",
            b"#![feature(c_variadic)]\n\
              pub unsafe extern \"C\" fn selected(value: i32, mut args: ...) -> i32 { value }\n",
            "#![feature(c_variadic)] is unsupported during capture",
        ),
        (
            "target_feature",
            b"#[target_feature(enable = \"avx2\")]\n\
              pub fn selected(value: u64) -> u64 { value }\n",
            "target-feature entry obligations are unsupported",
        ),
    ];
    for (name, source, expected) in refused_cases {
        let fixture = Capture::new(source);
        let output = fixture.selected_command().output().unwrap();
        assert_eq!(output.status.code(), Some(1), "{name}: {output:?}");
        let failure = status(&output);
        assert_eq!(failure["status"], "unsupported", "{name}: {failure}");
        assert!(
            failure.to_string().contains(expected),
            "{name}: expected {expected:?}, got {failure}"
        );
        fixture.assert_no_capture_artifacts();
    }
}

#[test]
fn profile_v2_admits_outgoing_extern_c_stubs_and_rejects_variadic_or_unwinding() {
    let ok_src = br#"#![no_std]
unsafe extern "C" {
    pub fn c_add_one(x: u32) -> u32;
}

unsafe extern "system" {
    pub fn sys_tag(x: u8) -> u8;
}

pub unsafe fn caller(x: u32, y: u8) -> u32 {
    let a = unsafe { c_add_one(x) };
    let b = unsafe { sys_tag(y) };
    a.wrapping_add(b as u32)
}
"#;
    let fixture = Capture::new(ok_src);
    let out = fixture
        .command()
        .arg("--scope=crate")
        .arg("--assume-stub=c_add_one")
        .arg("--assume-stub=sys_tag")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let json = fixture.manifest();
    let bodies = json["program"]["bodies"].as_array().unwrap();
    let c_stub =
        bodies.iter().find(|b| b["identity"].as_str().unwrap().contains("c_add_one")).unwrap();
    assert_eq!(c_stub["is_external"], true, "{c_stub}");
    assert_eq!(c_stub["abi"], serde_json::json!({"kind": "c", "unwind": false}), "{c_stub}");
    let lean_src = fixture.lean_source();
    assert!(lean_src.contains("Trusted.MirAst.AbiKind.c false"), "{lean_src}");

    // Negative: C-variadic and C-unwind extern fns stay refused even with
    // `--assume-stub`.
    for (name, src, flag, needle) in [
        (
            "variadic-extern-c",
            &b"#![no_std]\nunsafe extern \"C\" { pub fn v(x: u32, ...); }\npub fn p() {}\n"[..],
            "--assume-stub=v",
            "C-variadic",
        ),
        (
            "c-unwind-stub",
            &b"#![no_std]\nunsafe extern \"C-unwind\" { pub fn u(x: u32) -> u32; }\npub fn p() {}\n"[..],
            "--assume-stub=u",
            "only non-variadic Rust and non-unwinding",
        ),
    ] {
        let bad = Capture::new(src);
        let out = bad.command().arg("--scope=crate").arg(flag).output().unwrap();
        assert_eq!(out.status.code(), Some(1), "{name}: {out:?}");
        let fail = status(&out);
        assert_eq!(fail["status"], "unsupported", "{name}: {fail}");
        let reason = fail["unsupported"]
            .as_array()
            .and_then(|arr| arr.first())
            .and_then(|entry| entry["reason"].as_str())
            .unwrap_or("");
        assert!(
            reason.contains(needle),
            "{name}: expected unsupported[0].reason containing {needle:?}, got {fail}"
        );
    }
}

#[test]
fn static_non_escaping_closures_lower_to_upvar_structs_and_direct_calls() {
    // Each closure is built and called in the body that defines it, with a
    // statically resolved `Fn*` call: `Fn::call` (`&C` environment),
    // `FnMut::call_mut` (`&mut C`), and `FnOnce::call_once` (`C` by value),
    // with zero, one, and two untupled arguments, and with owned upvars.
    for (name, src) in [
        (
            "fn-one-arg",
            &b"pub fn selected(y: u32) -> u32 {\n\
                   let f = move |x: u32| x.wrapping_add(y);\n\
                   f(3)\n\
               }\n"[..],
        ),
        (
            "fn-two-args",
            &b"pub fn selected(y: u32) -> u32 {\n\
                   let f = move |x: u32, z: u8| x.wrapping_add(y).wrapping_add(z as u32);\n\
                   f(3, 4)\n\
               }\n"[..],
        ),
        (
            "fn-zero-args-no-captures",
            &b"pub fn selected() -> u32 {\n\
                   let f = || 7u32;\n\
                   f()\n\
               }\n"[..],
        ),
        (
            "fn-mut-owned-state",
            &b"pub fn selected(y: u32) -> u32 {\n\
                   let mut acc = y;\n\
                   let mut f = move |x: u32| { acc = acc.wrapping_add(x); acc };\n\
                   let a = f(1);\n\
                   a.wrapping_add(f(2))\n\
               }\n"[..],
        ),
        (
            "fn-once-moves-owned-upvar",
            &b"pub struct S(pub u32);\n\
               pub fn selected(y: u32) -> u32 {\n\
                   let s = S(y);\n\
                   let f = move || { let t = s; t.0 };\n\
                   f()\n\
               }\n"[..],
        ),
        (
            "nested-closure-called-in-closure",
            &b"pub fn selected(y: u32) -> u32 {\n\
                   let f = move |x: u32| { let g = move |z: u32| z.wrapping_mul(2); g(x).wrapping_add(y) };\n\
                   f(5)\n\
               }\n"[..],
        ),
    ] {
        let cap = Capture::new(src);
        let out = cap.selected_command().output().unwrap();
        assert!(out.status.success(), "{name}:\n{}\n{}", stdout(&out), stderr(&out));
        let manifest = cap.manifest();
        let bodies = manifest["program"]["bodies"].as_array().expect("bodies");
        let closure_bodies: Vec<_> = bodies
            .iter()
            .filter(|b| b["identity"].as_str().unwrap_or("").contains("{closure#"))
            .collect();
        assert!(!closure_bodies.is_empty(), "{name}: no closure body captured: {manifest}");
        // The closure body is captured as an ordinary callee, never a root.
        let selected = manifest["selected"].as_array().expect("selected");
        assert_eq!(selected.len(), 1, "{name}: {manifest}");
        // The call is lowered to a direct `call` terminator.
        let calls = bodies
            .iter()
            .flat_map(|b| b["blocks"].as_array().unwrap().iter())
            .filter(|blk| blk["terminator"]["kind"] == "call")
            .count();
        assert!(calls >= 1, "{name}: no direct call terminator: {manifest}");
        let lean = cap.lean_source();
        assert!(lean.contains("Trusted.MirAst.TerminatorKind.call"), "{name}: {lean}");
    }
}

#[test]
fn static_closures_admit_whole_crate_scope_when_their_function_is_captured() {
    let cap = Capture::new(
        b"pub fn selected(y: u32) -> u32 {\n\
              let f = move |x: u32| x.wrapping_add(y);\n\
              f(3)\n\
          }\n\
          pub fn unused_closure() -> u32 {\n\
              let _f = || 9u32;\n\
              1\n\
          }\n",
    );
    let out = cap.command().arg("--scope=crate").output().unwrap();
    assert!(out.status.success(), "{}\n{}", stdout(&out), stderr(&out));
    let manifest = cap.manifest();
    let census = manifest["census"].as_array().expect("census");
    let closures: Vec<_> = census.iter().filter(|item| item["kind"] == "Closure").collect();
    assert_eq!(closures.len(), 2, "{manifest}");
    for item in closures {
        assert_eq!(item["required"], true, "{item}");
    }
    // Every admitted closure body, called or not, is captured and audited.
    let bodies = manifest["program"]["bodies"].as_array().expect("bodies");
    for identity in ["selected::{closure#0}", "unused_closure::{closure#0}"] {
        assert!(
            bodies.iter().any(|b| b["identity"].as_str().unwrap_or("").ends_with(identity)),
            "missing captured closure body {identity}: {manifest}"
        );
    }

    // An uncalled closure body is still audited: inline assembly in it is
    // refused even though no captured body calls it.
    let asm = Capture::new(
        b"pub fn selected() -> u32 {\n\
              let _f = || unsafe { core::arch::asm!(\"nop\") };\n\
              1\n\
          }\n",
    );
    let out = asm.command().arg("--scope=crate").arg("--panic=abort").output().unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let fail = status(&out);
    assert_eq!(fail["status"], "unsupported", "{fail}");
    assert!(fail.to_string().to_lowercase().contains("asm"), "{fail}");
    assert!(
        fail["unsupported"]
            .as_array()
            .expect("unsupported obligations")
            .iter()
            .any(|item| item["path"] == "selected::{closure#0}"
                && item["reason"].as_str().unwrap_or("").to_lowercase().contains("asm")),
        "{fail}"
    );
    asm.assert_no_capture_artifacts();
}

#[test]
fn closures_inside_stubbed_functions_stay_uncaptured_in_whole_crate_scope() {
    // A stubbed function's closures are body-internal children of the stub:
    // neither the admitted static closure nor the by-reference one (which
    // would be refused if captured) enters `program.bodies`.
    let cap = Capture::new(
        b"pub fn stubbed(y: u32) -> u32 {\n\
              let f = move |x: u32| x.wrapping_add(y);\n\
              let g = |x: u32| x.wrapping_add(y);\n\
              f(1).wrapping_add(g(2))\n\
          }\n\
          pub fn selected() -> u32 {\n\
              1\n\
          }\n",
    );
    let out = cap.command().args(["--scope=crate", "--assume-stub=stubbed"]).output().unwrap();
    assert!(out.status.success(), "{}\n{}", stdout(&out), stderr(&out));
    let manifest = cap.manifest();
    let bodies = manifest["program"]["bodies"].as_array().expect("bodies");
    assert!(
        !bodies.iter().any(|b| b["identity"].as_str().unwrap_or("").contains("{closure#")),
        "closures of a stubbed function must not be captured: {manifest}"
    );
    let census = manifest["census"].as_array().expect("census");
    for item in census.iter().filter(|item| item["kind"] == "Closure") {
        assert_eq!(item["selected"], false, "{item}");
    }
}

#[test]
fn closure_argument_tuples_must_be_fresh_temporaries() {
    // A tuple passed through an explicit `Fn*` call must be a fresh
    // temporary built by a tuple aggregate in the call's block; a tuple local
    // (here one whose field address is taken) moved into the call's
    // temporary is refused.
    let bad = Capture::new(
        b"#![feature(fn_traits, unboxed_closures)]\n\
          pub struct S(pub u32);\n\
          pub fn selected() -> u32 {\n\
              let k = S(2);\n\
              let f = move |x: S| { let k = k; x.0.wrapping_add(k.0) };\n\
              let mut t = (S(1),);\n\
              let p = &raw mut t.0;\n\
              let _ = p;\n\
              core::ops::FnOnce::call_once(f, t)\n\
          }\n",
    );
    let out = bad
        .selected_command()
        .arg("--panic=abort")
        .arg("--allow-unstable-feature=fn_traits")
        .arg("--allow-unstable-feature=unboxed_closures")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let fail = status(&out);
    assert_eq!(fail["status"], "unsupported", "{fail}");
    assert!(fail.to_string().contains("is not built in the call's block"), "{fail}");
    bad.assert_no_capture_artifacts();
}

#[test]
fn closures_that_escape_or_leave_the_admitted_fragment_fail_closed() {
    for (name, src, needle) in [
        (
            "by-reference-capture",
            &b"pub fn selected(y: u32) -> u32 {\n\
                   let f = |x: u32| x.wrapping_add(y);\n\
                   f(3)\n\
               }\n"[..],
            "by-reference captures are unsupported",
        ),
        (
            "escapes-into-external-call",
            &b"pub fn selected(y: u32) -> Option<u32> {\n\
                   Some(3u32).map(move |x| x.wrapping_add(y))\n\
               }\n"[..],
            "closure value escapes into a call",
        ),
        (
            "returned-closure",
            &b"pub fn selected(y: u32) -> impl Fn(u32) -> u32 {\n\
                   move |x| x.wrapping_add(y)\n\
               }\n"[..],
            "returning a closure",
        ),
        (
            "fn-pointer-coercion",
            &b"pub fn selected() -> u32 {\n\
                   let f: fn(u32) -> u32 = |x| x.wrapping_add(1);\n\
                   f(3)\n\
               }\n"[..],
            "closure value escapes through",
        ),
        (
            "dyn-fn-coercion",
            &b"pub fn selected() -> u32 {\n\
                   let c = |x: u32| x.wrapping_add(1);\n\
                   let f: &dyn Fn(u32) -> u32 = &c;\n\
                   f(3)\n\
               }\n"[..],
            "closure value escapes through",
        ),
        (
            "stored-in-tuple",
            &b"pub fn selected(y: u32) -> u32 {\n\
                   let p = (move || y, 1u8);\n\
                   (p.0)()\n\
               }\n"[..],
            "holds a closure inside another type",
        ),
        (
            "passed-to-generic-local-fn",
            &b"fn apply<F: Fn() -> u32>(f: F) -> u32 { f() }\n\
               pub fn selected(y: u32) -> u32 {\n\
                   apply(move || y)\n\
               }\n"[..],
            "closure value escapes into a call",
        ),
        (
            "closure-captures-closure",
            &b"pub fn selected(y: u32) -> u32 {\n\
                   let g = move || y;\n\
                   let h = move || g();\n\
                   h()\n\
               }\n"[..],
            "closures capturing closures are unsupported",
        ),
        (
            "closure-with-drop-glue",
            &b"extern crate alloc;\n\
               pub fn selected() -> usize {\n\
                   let v = alloc::vec::Vec::<u8>::new();\n\
                   let f = move || v.len();\n\
                   f()\n\
               }\n"[..],
            "closures with drop glue are unsupported",
        ),
        (
            "closure-in-generic-function",
            &b"fn helper<T: Copy>(_t: T) -> u32 { let f = || 1u32; f() }\n\
               pub fn selected() -> u32 { helper(0u8) }\n"[..],
            "closures in generic functions",
        ),
    ] {
        let bad = Capture::new(src);
        // Under `-Cpanic=abort` a captured `Vec` adds no cleanup block, so
        // the closure type itself is what is refused.
        let bad_out = bad.selected_command().arg("--panic=abort").output().unwrap();
        assert_eq!(bad_out.status.code(), Some(1), "{name}: {bad_out:?}");
        let fail = status(&bad_out);
        assert_eq!(fail["status"], "unsupported", "{name}: {fail}");
        assert!(fail.to_string().contains(needle), "{name}: expected {needle:?} in {fail}");
        bad.assert_no_capture_artifacts();
    }
}

/// Profile v2 captures concrete `FnDef` values (1-aligned ZSTs) and non-null
/// 64-bit `FnPtr` values: parameters, returns, struct/array/tuple fields,
/// `Option<fn(...)>` null-niche payloads (including `fn(&u8)` / `fn(*const u8)`
/// signatures), 64-bit bit-reinterpreting transmutes, and equal-typed
/// comparisons (`==`, `!=`, `<`, `<=`, `>`, `>=`). Indirect calls, function
/// pointer coercions (`ReifyFnPointer`, `FnPtrToPtr`), and unsupported casts
/// stay refused fail-closed.
#[test]
fn profile_v2_captures_fndef_and_fnptr() {
    let source = b"
use core::num::NonZero;

fn target() {}

pub struct Holder {
    pub f: fn(),
    pub opt: Option<fn(&u8) -> *const u8>,
}

pub fn selected(
    f: fn(),
    g: fn(),
    opt: Option<fn(&u8) -> *const u8>,
    bits: usize,
) -> (bool, Holder) {
    let z = target;
    let _z2 = z;
    let _sz = core::mem::size_of_val(&z);
    let h = Holder { f, opt };
    let eq = f == g && f <= g && !(f != g && f > g);
    let nz: NonZero<usize> = unsafe { core::mem::transmute(f) };
    let f2: fn() = unsafe { core::mem::transmute(nz) };
    let _f3: fn(u32) -> u32 = unsafe { core::mem::transmute(f2) };
    let _opt2: Option<fn()> = unsafe { core::mem::transmute(bits) };
    (eq, h)
}
";
    let fixture = Capture::new(source);
    let out = fixture.selected_command().output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(status(&out)["status"], "captured");
    let lean = fixture.lean_source();
    assert!(lean.contains("Trusted.MirAst.MirTy.fnDef"), "{lean}");
    assert!(lean.contains("Trusted.MirAst.MirTy.fnPtr"), "{lean}");
    assert!(lean.contains("Trusted.MirAst.CastKind.transmute"), "{lean}");

    for (name, bad_src, needle) in [
        (
            "indirect_fn_ptr_call",
            "pub fn selected(f: fn()) { f() }\n",
            "indirect",
        ),
        (
            "reify_fn_pointer",
            "fn target() {}\npub fn selected() -> fn() { target as fn() }\n",
            "ReifyFnPointer",
        ),
        (
            "fn_ptr_to_raw_ptr",
            "pub fn selected(f: fn()) -> *const () { f as *const () }\n",
            "FnPtrToPtr",
        ),
        (
            "transmute_raw_ptr_to_fnptr",
            "pub fn selected(p: *const u8) -> fn() { unsafe { core::mem::transmute(p) } }\n",
            "unsupported cast Transmute",
        ),
        (
            "transmute_fnptr_to_raw_ptr",
            "pub fn selected(f: fn()) -> *const u8 { unsafe { core::mem::transmute(f) } }\n",
            "unsupported cast Transmute",
        ),
        (
            "fnptr_const_reify_ptr",
            "fn target() {}\npub const F: fn() = target;\npub fn selected() -> fn() { F }\n",
            "only integer and indirect scalar constants are modeled",
        ),
    ] {
        let bad = Capture::new(bad_src.as_bytes());
        let bad_out = bad.selected_command().output().unwrap();
        assert_eq!(bad_out.status.code(), Some(1), "{name}: {bad_out:?}");
        let fail = status(&bad_out);
        assert_eq!(fail["status"], "unsupported", "{name}: {fail}");
        assert!(
            fail.to_string().to_lowercase().contains(&needle.to_lowercase()),
            "{name}: expected {needle:?} in {fail}"
        );
        bad.assert_no_capture_artifacts();
    }
}
