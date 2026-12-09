// Copyright 2026 The Fuchsia Authors
//
// Licensed under a BSD-style license <LICENSE-BSD>, Apache License, Version 2.0
// <LICENSE-APACHE or https://www.apache.org/licenses/LICENSE-2.0>, or the MIT
// license <LICENSE-MIT or https://opensource.org/licenses/MIT>, at your option.
// This file may not be copied, modified, or distributed except according to
// those terms.

//! Live Miri + Lean `decide +kernel` differential probes for Profile v2
//! pointer-free crate-local unions (`MirTy.union_`, `Rvalue.aggregateUnion`)
//! and raw-pointer aggregates (`Rvalue.aggregateRawPtr`).

#![forbid(unsafe_code)]

use std::fs;

use anneal_differential_tests::{
    lean_v2_kernel::{
        LeanIntWidth, LeanQuery, LeanVal, LegOutcome, ThreeWayDisposition, classify_three_way,
    },
    verdict::{Expectation, IntKind, MirValue},
};

use super::prov_scalar_and_ptr_splice_probes::{
    BATCH_LEAN_PREAMBLE, LiveV2Env, canonical_mir_value, mk_miri_case, observed_to_leg,
    render_lean_query_literal, scalar_val, width_str,
};

const UNION_PROBES_FNS: &str = r#"
#[repr(C)]
#[derive(Clone, Copy)]
pub union WordBytes {
    pub small: u32,
    pub wide: u64,
    pub bytes: [u8; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub union ByteOrBool {
    pub byte: u8,
    pub flag: bool,
}

pub fn union_u32_to_byte(x: u32, idx: usize) -> u8 {
    let u = WordBytes { small: x };
    unsafe { u.bytes[idx] }
}

pub fn union_overwrite_preserves_tail(wide_in: u64, low: u32) -> u64 {
    let mut u = WordBytes { wide: wide_in };
    u.small = low;
    unsafe { u.wide }
}

pub fn union_ref_roundtrip(x: u32) -> u32 {
    let mut u = WordBytes { small: 0 };
    let r: &mut WordBytes = &mut u;
    r.small = x;
    unsafe { (*r).small }
}

pub fn union_uninit_tail_read_ub(x: u32) -> u64 {
    let u = WordBytes { small: x };
    unsafe { u.wide }
}

pub fn union_invalid_bool_ub(b: u8) -> u8 {
    let u = ByteOrBool { byte: b };
    if unsafe { u.flag } { 1 } else { 0 }
}
"#;

#[test]
fn union_and_rawptr_differential_probes_pass_live() {
    let env = LiveV2Env::prepare();
    let work = tempfile::Builder::new()
        .prefix("anneal-diff-union-rawptr-")
        .tempdir()
        .expect("create union/rawptr differential tempdir");
    let work_dir = fs::canonicalize(work.path()).expect("canonicalize tempdir");
    let cap_dir = work_dir.join("union_cap");
    fs::create_dir_all(&cap_dir).expect("create capture subdir");

    let src_path = cap_dir.join("union_v2.rs");
    fs::write(&src_path, UNION_PROBES_FNS).expect("write union_v2.rs");
    let selected = [
        "union_u32_to_byte",
        "union_overwrite_preserves_tail",
        "union_ref_roundtrip",
        "union_uninit_tail_read_ub",
        "union_invalid_bool_ub",
    ];
    let compiled = env.capture_and_compile_v2(&cap_dir, "union_v2", &src_path, &selected);

    struct Probe {
        id: &'static str,
        func: &'static str,
        args: Vec<(LeanIntWidth, u128, &'static str)>,
        ret_w: LeanIntWidth,
        ret_kind: IntKind,
        ret_rust: &'static str,
        expected: Option<u128>,
    }

    let probes = [
        Probe {
            id: "union_le_byte0",
            func: "union_u32_to_byte",
            args: vec![(LeanIntWidth::I32, 0x0403_0201, "u32"), (LeanIntWidth::Isize, 0, "usize")],
            ret_w: LeanIntWidth::I8,
            ret_kind: IntKind::U8,
            ret_rust: "u8",
            expected: Some(0x01),
        },
        Probe {
            id: "union_le_byte3",
            func: "union_u32_to_byte",
            args: vec![(LeanIntWidth::I32, 0x0403_0201, "u32"), (LeanIntWidth::Isize, 3, "usize")],
            ret_w: LeanIntWidth::I8,
            ret_kind: IntKind::U8,
            ret_rust: "u8",
            expected: Some(0x04),
        },
        Probe {
            id: "union_tail_preserved",
            func: "union_overwrite_preserves_tail",
            args: vec![
                (LeanIntWidth::I64, 0x0807_0605_0403_0201, "u64"),
                (LeanIntWidth::I32, 0xaabb_ccdd, "u32"),
            ],
            ret_w: LeanIntWidth::I64,
            ret_kind: IntKind::U64,
            ret_rust: "u64",
            expected: Some(0x0807_0605_aabb_ccdd),
        },
        Probe {
            id: "union_ref_roundtrip",
            func: "union_ref_roundtrip",
            args: vec![(LeanIntWidth::I32, 0xdead_beef, "u32")],
            ret_w: LeanIntWidth::I32,
            ret_kind: IntKind::U32,
            ret_rust: "u32",
            expected: Some(0xdead_beef),
        },
        Probe {
            id: "union_uninit_tail_ub",
            func: "union_uninit_tail_read_ub",
            args: vec![(LeanIntWidth::I32, 0x1234_5678, "u32")],
            ret_w: LeanIntWidth::I64,
            ret_kind: IntKind::U64,
            ret_rust: "u64",
            expected: None,
        },
        Probe {
            id: "union_invalid_bool_ub",
            func: "union_invalid_bool_ub",
            args: vec![(LeanIntWidth::I8, 2, "u8")],
            ret_w: LeanIntWidth::I8,
            ret_kind: IntKind::U8,
            ret_rust: "u8",
            expected: None,
        },
    ];

    let mk_query = |p: &Probe| LeanQuery {
        args: p.args.iter().map(|(w, v, _)| -> LeanVal { scalar_val(*w, *v) }).collect(),
        caller_mem: vec![],
    };

    let mut batch_lean = format!("{BATCH_LEAN_PREAMBLE}\n");
    for p in &probes {
        let q = mk_query(p);
        let q_lit = render_lean_query_literal(&q);
        if let Some(exp) = p.expected {
            batch_lean.push_str(&format!(
                "theorem case_{} : isScalar {} {} (runCase prog_{} {q_lit}) = true := by \
                 decide +kernel\n",
                p.id,
                width_str(p.ret_w).0,
                exp,
                p.func
            ));
        } else {
            batch_lean.push_str(&format!(
                "theorem case_{} : isUb (runCase prog_{} {q_lit}) = true := by decide +kernel\n",
                p.id, p.func
            ));
        }
    }
    batch_lean.push_str(
        "private theorem union_and_rawptr_codec_and_aggregate_kernel :\n\
             let uTy : MirTy := .union_ ⟨902, 8, 3, [0, 0]⟩ [.int .i32 false, .int .i64 false]\n\
             let uVal : Val := .bytes [.init 1 none, .init 2 none, .init 3 none, .init 4 none,\n\
               .uninit, .uninit, .uninit, .uninit]\n\
             let sliceU8 : MirTy := .slice (.int .i8 false)\n\
             let p : PtrVal := ⟨some 3, 8, .isize⟩\n\
             let tys : List MirTy := [.rawPtr .shared sliceU8, .rawPtr .shared .unit, .int .isize false]\n\
             let locals : List LocalSlot := [.immediate none, .immediate (some (.ptr p)),\n\
               .immediate (some (.scalar ⟨.isize, false, BitVec.ofNat 128 5⟩))]\n\
             ((match encodeValV2 profileV2TargetEndian uTy uVal with\n\
               | .ok bs => decodeValV2 profileV2TargetEndian uTy bs\n\
               | .error k => .error k) = .ok (some uVal)) ∧\n\
             (evalRvalueV2 tys locals MemoryState.empty (.rawPtr .shared sliceU8)\n\
               (.aggregateRawPtr sliceU8 .shared\n\
                 (.copy { localId := 1, projection := [] })\n\
                 (.copy { localId := 2, projection := [] })) =\n\
               .ok (.slicePtr p 5, locals, MemoryState.empty)) :=\n\
             ⟨rfl, rfl⟩\n",
    );
    env.check_lean_file(&cap_dir, &compiled.lean_path, "UnionRawPtrMatrix.lean", &batch_lean);

    let mut miri_src = String::from(UNION_PROBES_FNS);
    for p in &probes {
        let args_str = p
            .args
            .iter()
            .map(|(_, v, r)| format!("core::hint::black_box({v:#x}_{r})"))
            .collect::<Vec<_>>()
            .join(", ");
        miri_src.push_str(&format!(
            "\npub fn miri_{}() -> {} {{ {}({args_str}) }}\n",
            p.id, p.ret_rust, p.func
        ));
    }
    let miri_src_path = work_dir.join("union_miri.rs");
    fs::write(&miri_src_path, miri_src).expect("write Miri source");
    let miri_cases: Vec<_> = probes
        .iter()
        .map(|p| {
            let (exp, val) = match p.expected {
                Some(bits) => {
                    (Expectation::Pass, Some(MirValue::Int { int_kind: p.ret_kind, bits }))
                }
                None => (Expectation::Ub, None),
            };
            mk_miri_case(p.id, &miri_src_path, &format!("miri_{}", p.id), exp, val)
        })
        .collect();
    let miri_outcomes =
        env.miri_session.run_cases(&miri_cases).expect("execute live Miri batch for union probes");

    for p in &probes {
        let lean_leg = match p.expected {
            Some(bits) => {
                LegOutcome::Ok(canonical_mir_value(&MirValue::Int { int_kind: p.ret_kind, bits }))
            }
            None => LegOutcome::Ub("lean_kernel_proved_ub".into()),
        };
        let miri_leg = observed_to_leg(&miri_outcomes[p.id]);
        let body_id = compiled.body_ids_by_fn[p.func];
        let mirror_leg = env
            .run_mir_eval_query(&cap_dir, &compiled.capture_json, body_id, &mk_query(p))
            .unwrap_or_else(|| LegOutcome::Unsupported("mir_eval_not_opted_in".into()));
        let v = classify_three_way(&miri_leg, &lean_leg, &mirror_leg, true, false);
        assert!(
            !v.blocks_merge,
            "three-way gate blocked on {}: miri={miri_leg:?} lean={lean_leg:?} \
             mirror={mirror_leg:?} verdict={v:?}",
            p.id
        );
        assert!(
            matches!(v.disposition, ThreeWayDisposition::Pass3Way | ThreeWayDisposition::MirrorLag),
            "{}: miri={miri_leg:?} lean={lean_leg:?} mirror={mirror_leg:?}",
            p.id
        );
    }
}
