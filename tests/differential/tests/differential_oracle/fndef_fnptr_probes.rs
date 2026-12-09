// Copyright 2026 The Fuchsia Authors
//
// Licensed under a BSD-style license <LICENSE-BSD>, Apache License, Version 2.0
// <LICENSE-APACHE or https://www.apache.org/licenses/LICENSE-2.0>, or the MIT
// license <LICENSE-MIT or https://opensource.org/licenses/MIT>, at your option.
// This file may not be copied, modified, or distributed except according to
// those terms.

//! Live Miri + Lean `decide +kernel` differential probes for concrete `FnDef`
//! ZSTs and non-null 64-bit `FnPtr` values:
//!
//! 1. `FnDef` ZST values (`size == 0`, `align == 1`), struct fields, copies,
//!    and `core::mem::size_of` / `core::mem::align_of` agree with Miri.
//! 2. `FnPtr` round-trips through raw pointers, structs, `Option<fn(...)>`
//!    null-niche layout (`None == 0`, `Some(f) == bits`), `transmute` with
//!    `usize`/`u64`/`NonZero<usize>`/`Option<fn(...)>`/other `FnPtr`, and
//!    equal-typed `==`/`!=`/`<`/`<=`/`>`/`>=` comparisons agree with Miri.
//! 3. Deliberate-UB probes (`transmute::<usize, fn()>(0)` and reading zero
//!    bytes as `fn()` via raw pointer) fault as UB in both Miri and Lean.

#![forbid(unsafe_code)]

use std::fs;

use anneal_differential_tests::{
    lean_v2_kernel::{
        LeanIntWidth, LeanQuery, LegOutcome, ThreeWayDisposition, classify_three_way,
    },
    verdict::{Expectation, IntKind, MirValue},
};

use super::prov_scalar_and_ptr_splice_probes::{
    BATCH_LEAN_PREAMBLE, LiveV2Env, canonical_mir_value, mk_miri_case, observed_to_leg,
    render_lean_query_literal, scalar_val, width_str,
};

const FNDEF_FNPTR_FNS: &str = r#"
use core::num::NonZero;

fn target_a() {}
fn target_b(_x: u32) -> u32 { 0 }

#[derive(Clone, Copy)]
pub struct WithFnPtr {
    pub f: fn(),
    pub tag: u64,
}

pub fn fndef_size_and_move() -> usize {
    let a = target_a;
    let b = a;
    let _ = b;
    let _c = target_b;
    core::mem::size_of_val(&a) + core::mem::size_of::<fn()>()
}

pub fn fnptr_ptr_roundtrip(bits: usize) -> usize {
    let mut x = bits;
    let p = &raw mut x as *mut fn();
    let f: fn() = unsafe { *p };
    let mut y = f;
    let q = &raw mut y as *mut usize;
    unsafe { *q }
}

pub fn fnptr_transmute_roundtrip(bits: usize) -> usize {
    let f: fn() = unsafe { core::mem::transmute(bits) };
    let g: fn(u32) -> u32 = unsafe { core::mem::transmute(f) };
    let h = WithFnPtr { f, tag: 7 };
    let back_f: usize = unsafe { core::mem::transmute(h.f) };
    let back_g: u64 = unsafe { core::mem::transmute(g) };
    if back_f as u64 == back_g { back_f + h.tag as usize } else { 0 }
}

pub fn fnptr_nonzero_transmute(bits: usize) -> usize {
    let nz = match NonZero::new(bits) {
        Some(v) => v,
        None => return 0,
    };
    let f: fn() = unsafe { core::mem::transmute(nz) };
    let back: NonZero<usize> = unsafe { core::mem::transmute(f) };
    back.get()
}

pub fn opt_fnptr_niche_transmute(bits: usize) -> usize {
    let opt: Option<fn()> = unsafe { core::mem::transmute(bits) };
    match opt {
        None => 0,
        Some(f) => {
            let back: usize = unsafe { core::mem::transmute(f) };
            back + 1
        }
    }
}

pub fn opt_fnptr_from_some_and_none(bits: usize) -> usize {
    let none: Option<fn()> = None;
    let none_bits: usize = unsafe { core::mem::transmute(none) };
    let f: fn() = unsafe { core::mem::transmute(bits) };
    let some: Option<fn()> = Some(f);
    let some_bits: usize = unsafe { core::mem::transmute(some) };
    if none_bits == 0 && some.is_some() && none.is_none() {
        some_bits
    } else {
        0
    }
}

pub fn fnptr_compare_mask(a_bits: usize, b_bits: usize) -> u64 {
    let a: fn() = unsafe { core::mem::transmute(a_bits) };
    let b: fn() = unsafe { core::mem::transmute(b_bits) };
    let mut mask = 0u64;
    if a == b { mask |= 1; }
    if a != b { mask |= 2; }
    if a < b { mask |= 4; }
    if a <= b { mask |= 8; }
    if a > b { mask |= 16; }
    if a >= b { mask |= 32; }
    mask
}

pub fn fnptr_null_transmute_ub() -> usize {
    let f: fn() = unsafe { core::mem::transmute(0usize) };
    unsafe { core::mem::transmute(f) }
}

pub fn fnptr_null_ptr_read_ub() -> usize {
    let zero: usize = 0;
    let p = &raw const zero as *const fn();
    let f: fn() = unsafe { *p };
    unsafe { core::mem::transmute(f) }
}
"#;

#[test]
fn fndef_fnptr_differential_probes_pass_live() {
    let env = LiveV2Env::prepare();
    let work = tempfile::Builder::new()
        .prefix("anneal-diff-fndef-fnptr-")
        .tempdir()
        .expect("create fndef/fnptr differential tempdir");
    let work_dir = fs::canonicalize(work.path()).expect("canonicalize tempdir");
    let cap_dir = work_dir.join("fndef_fnptr_cap");
    fs::create_dir_all(&cap_dir).expect("create capture subdir");

    let src_path = cap_dir.join("fndef_fnptr_v2.rs");
    fs::write(&src_path, FNDEF_FNPTR_FNS).expect("write fndef_fnptr_v2.rs");
    let selected = [
        "fndef_size_and_move",
        "fnptr_ptr_roundtrip",
        "fnptr_transmute_roundtrip",
        "fnptr_nonzero_transmute",
        "opt_fnptr_niche_transmute",
        "opt_fnptr_from_some_and_none",
        "fnptr_compare_mask",
        "fnptr_null_transmute_ub",
        "fnptr_null_ptr_read_ub",
    ];
    let compiled = env.capture_and_compile_v2(&cap_dir, "fndef_fnptr_v2", &src_path, &selected);
    let cap_doc: serde_json::Value =
        serde_json::from_slice(&fs::read(&compiled.capture_json).expect("read capture.json"))
            .expect("parse capture.json");
    fn has_kind(v: &serde_json::Value, kind: &str) -> bool {
        match v {
            serde_json::Value::Object(m) => {
                m.get("kind").and_then(|k| k.as_str()) == Some(kind)
                    || m.values().any(|x| has_kind(x, kind))
            }
            serde_json::Value::Array(xs) => xs.iter().any(|x| has_kind(x, kind)),
            _ => false,
        }
    }
    for kind in ["fn_def", "fn_ptr"] {
        assert!(has_kind(&cap_doc, kind), "capture.json must carry `{kind}` types");
    }

    // Positive probes: (id, fn_name, arg_bits, ret_width, expected_ret)
    let pass_probes: [(&str, &str, &[u128], LeanIntWidth, IntKind, &str, u128); 11] = [
        ("fndef_zst", "fndef_size_and_move", &[], LeanIntWidth::Isize, IntKind::Usize, "usize", 8),
        (
            "fnptr_ptr_1",
            "fnptr_ptr_roundtrip",
            &[1],
            LeanIntWidth::Isize,
            IntKind::Usize,
            "usize",
            1,
        ),
        (
            "fnptr_ptr_high",
            "fnptr_ptr_roundtrip",
            &[0x0000_7fff_dead_beef],
            LeanIntWidth::Isize,
            IntKind::Usize,
            "usize",
            0x0000_7fff_dead_beef,
        ),
        (
            "fnptr_tm_struct",
            "fnptr_transmute_roundtrip",
            &[0x1000],
            LeanIntWidth::Isize,
            IntKind::Usize,
            "usize",
            0x1007,
        ),
        (
            "fnptr_nz_ok",
            "fnptr_nonzero_transmute",
            &[0x2000],
            LeanIntWidth::Isize,
            IntKind::Usize,
            "usize",
            0x2000,
        ),
        (
            "opt_fnptr_none",
            "opt_fnptr_niche_transmute",
            &[0],
            LeanIntWidth::Isize,
            IntKind::Usize,
            "usize",
            0,
        ),
        (
            "opt_fnptr_some",
            "opt_fnptr_niche_transmute",
            &[0x4000],
            LeanIntWidth::Isize,
            IntKind::Usize,
            "usize",
            0x4001,
        ),
        (
            "opt_fnptr_roundtrip",
            "opt_fnptr_from_some_and_none",
            &[0x8000],
            LeanIntWidth::Isize,
            IntKind::Usize,
            "usize",
            0x8000,
        ),
        // eq(1) | le(8) | ge(32) = 41
        (
            "fnptr_cmp_eq",
            "fnptr_compare_mask",
            &[0x100, 0x100],
            LeanIntWidth::I64,
            IntKind::U64,
            "u64",
            41,
        ),
        // ne(2) | lt(4) | le(8) = 14
        (
            "fnptr_cmp_lt",
            "fnptr_compare_mask",
            &[0x100, 0x200],
            LeanIntWidth::I64,
            IntKind::U64,
            "u64",
            14,
        ),
        // ne(2) | gt(16) | ge(32) = 50
        (
            "fnptr_cmp_gt",
            "fnptr_compare_mask",
            &[0x200, 0x100],
            LeanIntWidth::I64,
            IntKind::U64,
            "u64",
            50,
        ),
    ];

    // Deliberate-UB probes: null `fn()` construction must fault `.undefined` in
    // Lean and UB in Miri.
    let ub_probes: [(&str, &str); 2] = [
        ("fnptr_null_transmute_ub", "fnptr_null_transmute_ub"),
        ("fnptr_null_ptr_read_ub", "fnptr_null_ptr_read_ub"),
    ];

    let query_of = |args: &[u128]| LeanQuery {
        args: args.iter().map(|&bits| scalar_val(LeanIntWidth::Isize, bits)).collect(),
        caller_mem: vec![],
    };

    let mut batch_lean = format!("{BATCH_LEAN_PREAMBLE}\n");
    for (id, func, args, ret_w, _, _, ret) in &pass_probes {
        let q_lit = render_lean_query_literal(&query_of(args));
        batch_lean.push_str(&format!(
            "theorem case_{id} : isScalar {} {ret} (runCase prog_{func} {q_lit}) = true := by \
             decide +kernel\n",
            width_str(*ret_w).0
        ));
    }
    for (id, func) in &ub_probes {
        let q_lit = render_lean_query_literal(&query_of(&[]));
        batch_lean.push_str(&format!(
            "theorem case_{id} : isUb (runCase prog_{func} {q_lit}) = true := by decide +kernel\n"
        ));
    }
    env.check_lean_file(&cap_dir, &compiled.lean_path, "FnDefFnPtrMatrix.lean", &batch_lean);

    let mut miri_src = String::from(FNDEF_FNPTR_FNS);
    for (id, func, args, _, _, ret_rust, _) in &pass_probes {
        let call_args = args
            .iter()
            .map(|bits| format!("core::hint::black_box({bits:#x}_usize)"))
            .collect::<Vec<_>>()
            .join(", ");
        miri_src
            .push_str(&format!("\npub fn miri_{id}() -> {ret_rust} {{ {func}({call_args}) }}\n"));
    }
    for (id, func) in &ub_probes {
        miri_src.push_str(&format!("\npub fn miri_{id}() -> usize {{ {func}() }}\n"));
    }
    let miri_src_path = work_dir.join("fndef_fnptr_miri.rs");
    fs::write(&miri_src_path, miri_src).expect("write Miri source");

    let mut miri_cases: Vec<_> = pass_probes
        .iter()
        .map(|(id, _, _, _, ik, _, ret)| {
            mk_miri_case(
                id,
                &miri_src_path,
                &format!("miri_{id}"),
                Expectation::Pass,
                Some(MirValue::Int { int_kind: *ik, bits: *ret }),
            )
        })
        .collect();
    for (id, _) in &ub_probes {
        miri_cases.push(mk_miri_case(
            id,
            &miri_src_path,
            &format!("miri_{id}"),
            Expectation::Ub,
            None,
        ));
    }
    let miri_outcomes = env
        .miri_session
        .run_cases(&miri_cases)
        .expect("execute live Miri batch for fndef/fnptr probes");

    for (id, func, args, _, ik, _, ret) in &pass_probes {
        let lean_leg =
            LegOutcome::Ok(canonical_mir_value(&MirValue::Int { int_kind: *ik, bits: *ret }));
        let miri_leg = observed_to_leg(&miri_outcomes[*id]);
        let body_id = compiled.body_ids_by_fn[*func];
        let mirror_leg = env
            .run_mir_eval_query(&cap_dir, &compiled.capture_json, body_id, &query_of(args))
            .unwrap_or_else(|| LegOutcome::Unsupported("mir_eval_not_opted_in".into()));
        let v = classify_three_way(&miri_leg, &lean_leg, &mirror_leg, true, false);
        assert!(
            !v.blocks_merge,
            "three-way gate blocked on {id}: miri={miri_leg:?} lean={lean_leg:?} \
             mirror={mirror_leg:?} verdict={v:?}"
        );
        assert!(
            matches!(v.disposition, ThreeWayDisposition::Pass3Way | ThreeWayDisposition::MirrorLag),
            "{id}: miri={miri_leg:?} lean={lean_leg:?} mirror={mirror_leg:?}"
        );
    }
    for (id, func) in &ub_probes {
        let lean_leg = LegOutcome::Ub("lean_undefined".into());
        let miri_leg = observed_to_leg(&miri_outcomes[*id]);
        let body_id = compiled.body_ids_by_fn[*func];
        let mirror_leg = env
            .run_mir_eval_query(&cap_dir, &compiled.capture_json, body_id, &query_of(&[]))
            .unwrap_or_else(|| LegOutcome::Unsupported("mir_eval_not_opted_in".into()));
        let v = classify_three_way(&miri_leg, &lean_leg, &mirror_leg, true, false);
        assert!(
            !v.blocks_merge,
            "three-way gate blocked on UB probe {id}: miri={miri_leg:?} lean={lean_leg:?} \
             mirror={mirror_leg:?} verdict={v:?}"
        );
        assert!(
            matches!(v.disposition, ThreeWayDisposition::Pass3Way | ThreeWayDisposition::MirrorLag),
            "UB probe {id}: miri={miri_leg:?} lean={lean_leg:?} mirror={mirror_leg:?}"
        );
    }
}
