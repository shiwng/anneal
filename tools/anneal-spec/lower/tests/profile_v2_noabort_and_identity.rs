// Copyright 2026 The Fuchsia Authors
//
// Licensed under a BSD-style license <LICENSE-BSD>, Apache License, Version 2.0
// <LICENSE-APACHE or https://www.apache.org/licenses/LICENSE-2.0>, or the MIT
// license <LICENSE-MIT or https://opensource.org/licenses/MIT>, at your option.
// This file may not be copied, modified, or distributed except according to
// those terms.

//! Tests for Profile v2 `SafeContractV2` / `EffectMaskV2.noAbort` lowering
//! (`Format::V2Specs`) and fail-closed `capture.json` identity resolution and
//! non-vacuity checks.

#![forbid(unsafe_code)]

use std::{
    fs,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

use anneal_spec_lower::{
    closure::parse_capture_json, lower_with, CapturedProgramSummary, Format, Lowered, Options,
    PanicStrategy, Scope, Source,
};
use serde_json::{json, Value};

fn src(text: &str) -> [Source; 1] {
    [Source { label: "spec.rs".into(), text: text.into(), module: Vec::new() }]
}

fn lower_v2(text: &str, capture: Option<CapturedProgramSummary>) -> Lowered {
    let sources = src(text);
    let scope = capture.as_ref().map_or(Scope::Unit, |c| c.scope);
    let opts = Options { format: Format::V2Specs, scope, capture, ..Options::default() };
    lower_with(&sources, &opts)
        .unwrap_or_else(|errs| panic!("expected Ok, got:\n{}", errs[0].render(&sources)))
}

fn expect_v2_err(
    text: &str,
    format: Format,
    capture: Option<CapturedProgramSummary>,
    code: &str,
) -> String {
    let sources = src(text);
    let scope = capture.as_ref().map_or(Scope::Unit, |c| c.scope);
    let opts = Options { format, scope, capture, ..Options::default() };
    match lower_with(&sources, &opts) {
        Ok(l) => panic!("expected {code}, but lowering succeeded:\n{}", l.spec_lean),
        Err(errs) => {
            let found = errs.iter().find(|e| e.diag.code == code);
            found
                .unwrap_or_else(|| {
                    let codes: Vec<_> = errs.iter().map(|e| e.diag.code).collect();
                    panic!("expected {code}, got {codes:?}:\n{}", errs[0].render(&sources))
                })
                .render(&sources)
        }
    }
}

fn cap_v2(bodies: Value) -> CapturedProgramSummary {
    let doc = json!({
        "program": {
            "scope": "unit",
            "mir_profile_version": 2,
            "bodies": bodies,
        }
    })
    .to_string();
    parse_capture_json(&doc).expect("valid Profile v2 capture JSON")
}

fn u32_ty() -> Value {
    json!({"kind": "int", "width": "i32", "signed": false})
}

fn usize_ty() -> Value {
    json!({"kind": "int", "width": "isize", "signed": false})
}

fn has_all(hay: &str, needles: &[&str]) {
    for n in needles {
        assert!(hay.contains(n), "missing expected fragment:\n{n}\nin:\n{hay}");
    }
}

fn assert_doc_comments_fit_80_cols(lean: &str) {
    let mut in_doc = false;
    for line in lean.lines() {
        in_doc |= line.starts_with("/--");
        if in_doc {
            assert!(line.chars().count() <= 80, "doc comment exceeds 80 columns: {line}");
        }
        in_doc &= !line.ends_with("-/");
    }
}

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir()
            .join(format!("anneal-spec-v2-specs-{tag}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create scratch dir");
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn default_total_and_may_diverge_lower_to_safe_contract_v2_no_abort() {
    let l = lower_v2(
        "anneal::external_spec! {
            #[anneal::spec(requires(b != 0u32), ensures(|ret| math(ret) == math(a / b)))]
            fn div_exact(a: u32, b: u32) -> u32;
        }",
        None,
    );
    has_all(
        &l.spec_lean,
        &[
            "\nprelude\nimport Trusted.MirSemantics\n",
            "open Trusted.MirAst Trusted.MirSemantics\n",
            "def fn0_id : String :=\n  \"rust-path-v1::div_exact\"",
            "noncomputable def fn0_pre (_q__anneal : Query) : Prop :=",
            "noncomputable def fn0_post (_q__anneal : Query) (_out__anneal : Out) : Prop :=\n  \
             let _ret__anneal : Val := _out__anneal.ret\n",
            "noncomputable def fn0_contract : SafeContractV2 := {\n  \
             behaviorPre := fn0_pre\n  \
             effects := EffectMaskV2.noAbort\n  \
             postReturn := fn0_post\n  \
             postAbort := fun _ _ => False\n}",
            "noncomputable def fn0_nonVacuous (_body__anneal : Body) : Prop :=\n  \
             ∃ _q__anneal : Query,\n    \
             ValidEntryArgsV2 _body__anneal _q__anneal ∧\n    \
             fn0_contract.behaviorPre _q__anneal",
            "noncomputable def bodyMatchesSpecSigV2",
            "bodyMatchesSpecSigV2 _body__anneal false [.int .i32 false, .int .i32 false] (.int \
             .i32 false)",
            "BodySatisfiesSafeContractV2 _p__anneal _defId__anneal _body__anneal fn0_contract",
            "¬ DivergesV2 (entryProgForBody _p__anneal _defId__anneal) _q__anneal",
            "fn0_nonVacuous _body__anneal",
            "noncomputable def specs : SpecsV2 := {\n  safety := fun _ _ => True\n  property := \
             property\n}",
        ],
    );
    assert!(!l.spec_lean.contains("Trusted.Framework"), "{}", l.spec_lean);
    assert!(!l.spec_lean.contains(":= by"), "{}", l.spec_lean);
    assert!(l.spec_closure.is_empty());
    assert_eq!(l.outputs().len(), 2);
    assert_doc_comments_fit_80_cols(&l.spec_lean);

    // Bare `#[anneal::spec]` also lowers to `EffectMaskV2.noAbort` and
    // `¬ DivergesV2`.
    let l_bare = lower_v2(
        "anneal::external_spec! {
            #[anneal::spec]
            fn bare_total(x: u32) -> u32;
        }",
        None,
    );
    has_all(
        &l_bare.spec_lean,
        &[
            "effects := EffectMaskV2.noAbort",
            "postAbort := fun _ _ => False",
            "¬ DivergesV2 (entryProgForBody _p__anneal _defId__anneal) _q__anneal",
        ],
    );

    // `may_diverge` keeps `EffectMaskV2.noAbort` (`noUnwind := true` and
    // `allowAbort := false`, `postAbort := False`), omits `¬ DivergesV2`, and
    // omits unused `let _ret__anneal` when `ensures` does not bind the return
    // value.
    let l_div = lower_v2(
        "anneal::external_spec! {
            #[anneal::spec(may_diverge, ensures(|_| true))]
            fn loop_no_panic(x: u32) -> u32;
        }",
        None,
    );
    has_all(
        &l_div.spec_lean,
        &[
            "effects := EffectMaskV2.noAbort",
            "postAbort := fun _ _ => False",
            "noncomputable def fn0_post (_q__anneal : Query) (_out__anneal : Out) : Prop :=\n  \
             True",
        ],
    );
    assert!(!l_div.spec_lean.contains("DivergesV2"), "{}", l_div.spec_lean);
    assert!(!l_div.spec_lean.contains("let _ret__anneal"), "{}", l_div.spec_lean);
    assert!(l_div.spec_closure.is_empty());
}

#[test]
fn may_panic_lowers_to_allow_abort_true_and_rejects_redundant_defaults_and_may_unwind() {
    let l = lower_v2(
        "anneal::external_spec! {
            #[anneal::spec(may_panic, ensures(|ret| ret == x))]
            fn checked_unwrap(x: u32) -> u32;
        }",
        None,
    );
    has_all(
        &l.spec_lean,
        &[
            "effects := { allowAbort := true }",
            "postAbort := fun _ _ => True",
            "postReturn := fn0_post",
        ],
    );
    assert!(!l.spec_lean.contains("EffectMaskV2.noAbort"), "{}", l.spec_lean);
    assert!(l.spec_closure.is_empty());

    // `may_panic` on `-> !` is admitted with `allowAbort := true`.
    let l_never = lower_v2(
        "anneal::external_spec! {
            #[anneal::spec(may_panic)]
            fn abort_sink() -> !;
        }",
        None,
    );
    has_all(
        &l_never.spec_lean,
        &["effects := { allowAbort := true }", "postAbort := fun _ _ => True"],
    );

    // Retired positive effect defaults (`no_panic`/`total`) fail closed.
    expect_v2_err(
        "anneal::external_spec! { #[anneal::spec(no_panic, may_panic)] fn f(); }",
        Format::V2Specs,
        None,
        "E_ANNEAL_REDUNDANT_EFFECT_DEFAULT",
    );
    expect_v2_err(
        "anneal::external_spec! { #[anneal::spec(total, may_panic)] fn f(); }",
        Format::V2Specs,
        None,
        "E_ANNEAL_REDUNDANT_EFFECT_DEFAULT",
    );

    // `may_unwind` fails closed in `Format::V2Specs` under `--panic abort`.
    let msg = expect_v2_err(
        "anneal::external_spec! { #[anneal::spec(may_unwind)] fn f(); }",
        Format::V2Specs,
        None,
        "E_ANNEAL_MAY_UNWIND_UNDER_ABORT",
    );
    assert!(msg.contains("may_panic") && msg.contains("--panic unwind"), "{msg}");
}

#[test]
fn v2_specs_panic_unwind_and_may_abort_no_abort_parity() {
    let lower_unwind = |src: &str| {
        let opts =
            Options { format: Format::V2Specs, panic: PanicStrategy::Unwind, ..Options::default() };
        lower_with(&[Source { label: "spec.rs".into(), text: src.into(), module: vec![] }], &opts)
            .unwrap_or_else(|errs| panic!("v2-specs unwind lowers: {}", errs[0].diag.message))
    };

    let l_panic = lower_unwind(
        "anneal::external_spec! { #[anneal::spec(may_panic)] fn panic_fn(x: u32) -> u32; }",
    );
    has_all(
        &l_panic.spec_lean,
        &[
            "effects := { noUnwind := false, allowAbort := true }",
            "postUnwind := fun _ _ => True",
            "postAbort := fun _ _ => True",
        ],
    );

    let l_unwind = lower_unwind(
        "anneal::external_spec! { #[anneal::spec(may_unwind)] fn unwind_fn(x: u32) -> u32; }",
    );
    has_all(
        &l_unwind.spec_lean,
        &[
            "effects := { noUnwind := false, allowAbort := false }",
            "postUnwind := fun _ _ => True",
            "postAbort := fun _ _ => False",
        ],
    );

    let l_abort =
        lower_unwind("anneal::external_spec! { #[anneal::spec(may_abort)] fn abort_fn() -> !; }");
    has_all(
        &l_abort.spec_lean,
        &["effects := { allowAbort := true }", "postAbort := fun _ _ => True"],
    );
    assert!(!l_abort.spec_lean.contains("postUnwind"), "{}", l_abort.spec_lean);

    let l_no_abort =
        lower_v2("anneal::external_spec! { #[anneal::spec] fn safe_fn(x: u32) -> u32; }", None);
    has_all(&l_no_abort.spec_lean, &["effects := EffectMaskV2.noAbort"]);

    // `may_abort` is rejected under legacy `v1` and `v2-module`.
    expect_v2_err(
        "anneal::external_spec! { #[anneal::spec(may_abort)] fn f(); }",
        Format::V1,
        None,
        "E_ANNEAL_UNSUPPORTED_CLAUSE",
    );

    // Retired positive default synonyms fail closed under `--panic unwind` too.
    for retired in ["may_unwind, no_unwind", "may_panic, no_unwind", "may_abort, no_abort"] {
        let src = format!("anneal::external_spec! {{ #[anneal::spec({retired})] fn f(); }}");
        let opts =
            Options { format: Format::V2Specs, panic: PanicStrategy::Unwind, ..Options::default() };
        let Err(errs) =
            lower_with(&[Source { label: "spec.rs".into(), text: src, module: vec![] }], &opts)
        else {
            panic!("expected redundant-default error for {retired}");
        };
        assert_eq!(errs[0].diag.code, "E_ANNEAL_REDUNDANT_EFFECT_DEFAULT");
    }
}

#[test]
fn max_steps_in_v2_specs_emits_body_satisfies_safe_step_bound_v2() {
    let cap = cap_v2(json!([
        {
            "identity": "rust-path-v1::parse_hdr",
            "is_unsafe": false,
            "arg_count": 1,
            "local_tys": [usize_ty(), usize_ty()]
        }
    ]));
    let l = lower_v2(
        "anneal::external_spec! {
            #[anneal::spec(max_steps = 4 * len + 12, ensures(|r| r <= len))]
            fn parse_hdr(len: usize) -> usize;
        }",
        Some(cap),
    );
    has_all(
        &l.spec_lean,
        &[
            "noncomputable def reachesDoneWithin",
            "StepV2 _p__anneal _s__anneal (.done _out__anneal)",
            "noncomputable def bodySatisfiesSafeStepBoundV2",
            "def fn0_defId : DefId :=\n  0",
            "noncomputable def fn0_max_steps (_q__anneal : Query) : Nat :=",
            "effects := EffectMaskV2.noAbort",
            "bodySatisfiesSafeStepBoundV2 _p__anneal fn0_defId _body__anneal fn0_contract \
             fn0_max_steps",
        ],
    );
    assert!(!l.spec_lean.contains("DivergesV2"), "{}", l.spec_lean);
    assert_doc_comments_fit_80_cols(&l.spec_lean);
    assert!(l.spec_closure.is_empty());

    expect_v2_err(
        "anneal::external_spec! { #[anneal::spec(may_diverge, max_steps = 4)] fn f(); }",
        Format::V2Specs,
        None,
        "E_ANNEAL_CONFLICTING_EFFECTS",
    );
}

#[test]
fn mismatched_capture_identity_fails_closed_with_actionable_diagnostics() {
    let cap = cap_v2(json!([
        {
            "identity": "rust-path-v1::foo",
            "is_unsafe": false,
            "arg_count": 1,
            "local_tys": [u32_ty(), u32_ty()]
        }
    ]));

    // Identity-prefix mismatch: `"crate::foo"` vs `"rust-path-v1::foo"` fails
    // closed in BOTH `Format::V2Specs` and `Format::V1` with a `crate::` hint.
    let spec_crate_prefix = "anneal::external_spec! {
        #[anneal::spec(target = \"crate::foo\")]
        fn foo(x: u32) -> u32;
    }";
    for fmt in [Format::V2Specs, Format::V1] {
        let msg = expect_v2_err(
            spec_crate_prefix,
            fmt,
            Some(cap.clone()),
            "E_ANNEAL_UNMATCHED_SPEC_IDENTITY",
        );
        has_all(
            &msg,
            &[
                "rust-path-v1::crate::foo",
                "matched 0 bodies in capture manifest",
                "target = \"foo\"",
            ],
        );
    }

    // Wrong module prefix hints matching leaf `foo`.
    let spec_wrong_mod = "anneal::external_spec! {
        mod wrong_mod {
            #[anneal::spec]
            fn foo(x: u32) -> u32;
        }
    }";
    let msg = expect_v2_err(
        spec_wrong_mod,
        Format::V2Specs,
        Some(cap.clone()),
        "E_ANNEAL_UNMATCHED_SPEC_IDENTITY",
    );
    has_all(&msg, &["rust-path-v1::wrong_mod::foo", "`foo`"]);

    // Completely unrelated target lists available captured identities.
    let spec_missing = "anneal::external_spec! {
        #[anneal::spec]
        fn nonexistent(x: u32) -> u32;
    }";
    let msg =
        expect_v2_err(spec_missing, Format::V2Specs, Some(cap), "E_ANNEAL_UNMATCHED_SPEC_IDENTITY");
    has_all(&msg, &["rust-path-v1::nonexistent", "rust-path-v1::foo"]);

    // Duplicate captured body identities fail closed.
    let dup_cap = cap_v2(json!([
        {
            "identity": "rust-path-v1::foo",
            "is_unsafe": false,
            "arg_count": 0,
            "local_tys": [{"kind": "unit"}]
        },
        {
            "identity": "rust-path-v1::foo",
            "is_unsafe": false,
            "arg_count": 0,
            "local_tys": [{"kind": "unit"}]
        }
    ]));
    expect_v2_err(
        "anneal::external_spec! { #[anneal::spec] fn foo(); }",
        Format::V2Specs,
        Some(dup_cap),
        "E_ANNEAL_DUPLICATE_CAPTURE_IDENTITY",
    );

    // Profile v1 capture is rejected by `Format::V2Specs`.
    let cap_v1 = parse_capture_json(
        &json!({
            "program": {
                "scope": "unit",
                "mir_profile_version": 1,
                "bodies": [{
                    "identity": "rust-path-v1::foo",
                    "is_unsafe": false,
                    "arg_count": 0,
                    "local_tys": [{"kind": "unit"}]
                }]
            }
        })
        .to_string(),
    )
    .unwrap();
    expect_v2_err(
        "anneal::external_spec! { #[anneal::spec] fn foo(); }",
        Format::V2Specs,
        Some(cap_v1),
        "E_ANNEAL_INVALID_OPTIONS",
    );
}

#[test]
fn matched_capture_binds_exact_def_id_directly_with_non_vacuity_and_waiver() {
    let cap = cap_v2(json!([
        {
            "identity": "rust-path-v1::unannotated_helper",
            "is_unsafe": false,
            "arg_count": 0,
            "local_tys": [{"kind": "future_unlowered_ty"}]
        },
        {
            "identity": "rust-path-v1::parse_ipv4",
            "is_unsafe": false,
            "arg_count": 1,
            "local_tys": [usize_ty(), usize_ty()]
        },
        {
            "identity": "rust-path-v1::panic_helper",
            "is_unsafe": false,
            "arg_count": 1,
            "local_tys": [u32_ty(), u32_ty()]
        },
        {
            "identity": "rust-path-v1::dead_branch",
            "is_unsafe": false,
            "arg_count": 0,
            "local_tys": [{"kind": "unit"}]
        }
    ]));

    // Sorted order by path:
    //   fn0 = dead_branch  -> defId 3 (vacuous_ok)
    //   fn1 = panic_helper -> defId 2 (may_panic)
    //   fn2 = parse_ipv4   -> defId 1 (no_panic)
    let l = lower_v2(
        "anneal::external_spec! {
            #[anneal::spec(requires(len >= 20usize), ensures(|ret| ret <= len))]
            fn parse_ipv4(len: usize) -> usize;

            #[anneal::spec(may_panic, may_diverge)]
            fn panic_helper(x: u32) -> u32;

            #[anneal::spec(requires(false), vacuous_ok = \"unreachable debug guard\")]
            fn dead_branch();
        }",
        Some(cap),
    );

    has_all(
        &l.spec_lean,
        &[
            "def fn0_id : String :=\n  \"rust-path-v1::dead_branch\"",
            "def fn0_defId : DefId :=\n  3",
            "-- vacuous_ok: unreachable debug guard",
            "match Trusted.MirSemantics.getElem? _p__anneal.bodies fn0_defId with\n  \
             | none => False\n  | some _body__anneal =>\n    _body__anneal.identity = fn0_id ∧\n    \
             bodyMatchesSpecSigV2 _body__anneal false [] (.unit) ∧\n    \
             BodySatisfiesSafeContractV2 _p__anneal fn0_defId _body__anneal fn0_contract",
            "def fn1_id : String :=\n  \"rust-path-v1::panic_helper\"",
            "def fn1_defId : DefId :=\n  2",
            "noncomputable def fn1_contract : SafeContractV2 := {\n  \
             behaviorPre := fun _ => True\n  \
             effects := { allowAbort := true }\n  \
             postReturn := fun _ _ => True\n  \
             postAbort := fun _ _ => True\n}",
            "match Trusted.MirSemantics.getElem? _p__anneal.bodies fn1_defId with",
            "fn1_nonVacuous _body__anneal",
            "def fn2_id : String :=\n  \"rust-path-v1::parse_ipv4\"",
            "def fn2_defId : DefId :=\n  1",
            "noncomputable def fn2_contract : SafeContractV2 := {\n  \
             behaviorPre := fn2_pre\n  \
             effects := EffectMaskV2.noAbort\n  \
             postReturn := fn2_post\n  \
             postAbort := fun _ _ => False\n}",
            "match Trusted.MirSemantics.getElem? _p__anneal.bodies fn2_defId with",
            "fn2_nonVacuous _body__anneal",
            "fn0_obligation _p__anneal ∧\n  fn1_obligation _p__anneal ∧\n  \
             fn2_obligation _p__anneal",
        ],
    );
    // Direct DefId binding must NOT emit an unindexed existential over DefId.
    assert!(!l.spec_lean.contains("∃ (_defId__anneal : DefId)"), "{}", l.spec_lean);
    // `dead_branch` waived inhabitation so `fn0_nonVacuous` is omitted.
    assert!(!l.spec_lean.contains("fn0_nonVacuous"), "{}", l.spec_lean);
    assert!(l.spec_closure.is_empty());
    assert_eq!(l.outputs().len(), 2);
    assert_doc_comments_fit_80_cols(&l.spec_lean);

    // Unannotated `unsafe` body in capture still fails closed in `V2Specs`.
    let unsafe_cap = cap_v2(json!([
        {
            "identity": "rust-path-v1::ok_fn",
            "is_unsafe": false,
            "arg_count": 0,
            "local_tys": [{"kind": "unit"}]
        },
        {
            "identity": "rust-path-v1::unannotated_unsafe",
            "is_unsafe": true,
            "arg_count": 0,
            "local_tys": [{"kind": "unit"}]
        }
    ]));
    expect_v2_err(
        "anneal::external_spec! { #[anneal::spec] fn ok_fn(); }",
        Format::V2Specs,
        Some(unsafe_cap),
        "E_ANNEAL_UNANNOTATED_UNSAFE_CALLEE",
    );
}

#[test]
fn unsafe_fns_emit_nested_safety_dispatch_and_effective_behavior_pre() {
    let cap = cap_v2(json!([
        {
            "identity": "rust-path-v1::a_unsafe",
            "is_unsafe": true,
            "arg_count": 1,
            "local_tys": [u32_ty(), u32_ty()]
        },
        {
            "identity": "rust-path-v1::b_unsafe",
            "is_unsafe": true,
            "arg_count": 1,
            "local_tys": [u32_ty(), u32_ty()]
        }
    ]));
    let l = lower_v2(
        "anneal::external_spec! {
            #[anneal::spec(safety_requires(x > 0u32), requires(x < 100u32))]
            unsafe fn a_unsafe(x: u32) -> u32;

            #[anneal::spec(may_panic, safety_requires(y != 0u32))]
            unsafe fn b_unsafe(y: u32) -> u32;
        }",
        Some(cap),
    );
    has_all(
        &l.spec_lean,
        &[
            "behaviorPre := fn0_safety",
            "behaviorPre := fn1_safety",
            "noncomputable def safety (_id__anneal : String) (_q__anneal : Query) : Prop :=\n  \
             (match stringBeq _id__anneal fn0_id with\n  \
             | true => fn0_safety _q__anneal\n  \
             | false => (match stringBeq _id__anneal fn1_id with\n    \
             | true => fn1_safety _q__anneal\n    \
             | false => True))",
            "safety := safety",
        ],
    );
    // `unsafe fn` folds `requires` into `fn{k}_safety`, so no dead `fn{k}_pre`
    // declaration should be emitted.
    assert!(!l.spec_lean.contains("fn0_pre"), "{}", l.spec_lean);
    assert!(!l.spec_lean.contains("fn1_pre"), "{}", l.spec_lean);
    assert_doc_comments_fit_80_cols(&l.spec_lean);
}

#[test]
fn v2_specs_rejects_signature_mismatches_and_external_stubs_fail_closed() {
    let cap = cap_v2(json!([
        {
            "identity": "rust-path-v1::foo",
            "is_unsafe": false,
            "arg_count": 1,
            "local_tys": [u32_ty(), u32_ty()]
        }
    ]));

    // Marking a safe captured body as `unsafe fn` (e.g. to attach
    // `safety_requires`) must fail closed.
    let msg = expect_v2_err(
        "anneal::external_spec! {
            #[anneal::spec(safety_requires(x > 0u32))]
            unsafe fn foo(x: u32) -> u32;
        }",
        Format::V2Specs,
        Some(cap.clone()),
        "E_ANNEAL_SIGNATURE_MISMATCH",
    );
    has_all(&msg, &["is_unsafe = true", "is_unsafe = false"]);

    // Wrong parameter signedness/width or arity must fail closed.
    let msg = expect_v2_err(
        "anneal::external_spec! {
            #[anneal::spec]
            fn foo(x: i32) -> u32;
        }",
        Format::V2Specs,
        Some(cap.clone()),
        "E_ANNEAL_SIGNATURE_MISMATCH",
    );
    has_all(&msg, &[".int .i32 true", ".int .i32 false"]);

    let msg = expect_v2_err(
        "anneal::external_spec! {
            #[anneal::spec]
            fn foo(x: u32, y: u32) -> u32;
        }",
        Format::V2Specs,
        Some(cap),
        "E_ANNEAL_SIGNATURE_MISMATCH",
    );
    has_all(&msg, &["does not match captured body"]);

    // Unannotated `is_external: true` stubs must fail closed under `V2Specs`
    // because `ProgramVerifiedV2` requires `!body.isExternal`.
    let stub_cap = cap_v2(json!([
        {
            "identity": "rust-path-v1::entry",
            "is_unsafe": false,
            "arg_count": 0,
            "local_tys": [{"kind": "unit"}]
        },
        {
            "identity": "rust-path-v1::asm_stub",
            "is_unsafe": true,
            "is_external": true,
            "arg_count": 0,
            "local_tys": [{"kind": "unit"}]
        }
    ]));
    let msg = expect_v2_err(
        "anneal::external_spec! { #[anneal::spec] fn entry(); }",
        Format::V2Specs,
        Some(stub_cap),
        "E_ANNEAL_UNSUPPORTED_EXTERNAL_STUB",
    );
    has_all(&msg, &["asm_stub", "--format v1", "--format v2-module"]);
}

#[test]
fn cli_v2_specs_out_dir_check_and_unmatched_capture_exit_1() {
    let dir = Scratch::new("cli");
    let spec_path = dir.0.join("spec.rs");
    let cap_ok_path = dir.0.join("capture_ok.json");
    let cap_bad_path = dir.0.join("capture_bad.json");
    let out_dir = dir.0.join("out");

    fs::write(
        &spec_path,
        "anneal::external_spec! {\n\
            #[anneal::spec(ensures(|r| r == x))]\n\
            fn id_u32(x: u32) -> u32;\n\
         }\n",
    )
    .unwrap();
    fs::write(
        &cap_ok_path,
        json!({
            "program": {
                "scope": "unit",
                "mir_profile_version": 2,
                "bodies": [
                    {
                        "identity": "rust-path-v1::helper",
                        "is_unsafe": false,
                        "arg_count": 0,
                        "local_tys": [{"kind": "unit"}]
                    },
                    {
                        "identity": "rust-path-v1::id_u32",
                        "is_unsafe": false,
                        "arg_count": 1,
                        "local_tys": [u32_ty(), u32_ty()]
                    }
                ]
            }
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        &cap_bad_path,
        json!({
            "program": {
                "scope": "unit",
                "mir_profile_version": 2,
                "bodies": [{
                    "identity": "rust-path-v1::other_fn",
                    "is_unsafe": false,
                    "arg_count": 0,
                    "local_tys": [{"kind": "unit"}]
                }]
            }
        })
        .to_string(),
    )
    .unwrap();

    let bin = env!("CARGO_BIN_EXE_anneal-spec-lower");
    let write_out = Command::new(bin)
        .args(["--format", "v2-specs", "--capture-json"])
        .arg(&cap_ok_path)
        .arg("--out-dir")
        .arg(&out_dir)
        .arg(&spec_path)
        .output()
        .expect("run anneal-spec-lower --out-dir");
    assert!(write_out.status.success(), "stderr:\n{}", String::from_utf8_lossy(&write_out.stderr));
    let generated = fs::read_to_string(out_dir.join("Spec.lean")).unwrap();
    has_all(
        &generated,
        &["def fn0_defId : DefId :=\n  1", "effects := EffectMaskV2.noAbort", "SpecsV2"],
    );
    assert!(out_dir.join("spec_span_map.json").is_file());
    assert!(!out_dir.join("spec-surface.golden.json").exists());

    let check_out = Command::new(bin)
        .args(["--format", "v2-specs", "--capture-json"])
        .arg(&cap_ok_path)
        .arg("--check")
        .arg(&out_dir)
        .arg(&spec_path)
        .output()
        .expect("run anneal-spec-lower --check");
    assert!(check_out.status.success(), "stderr:\n{}", String::from_utf8_lossy(&check_out.stderr));

    let bad_out = Command::new(bin)
        .args(["--format", "v2-specs", "--capture-json"])
        .arg(&cap_bad_path)
        .arg("--out-dir")
        .arg(dir.0.join("out_bad"))
        .arg(&spec_path)
        .output()
        .expect("run anneal-spec-lower with unmatched capture");
    assert_eq!(bad_out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&bad_out.stderr);
    assert!(stderr.contains("E_ANNEAL_UNMATCHED_SPEC_IDENTITY"), "{stderr}");
}

#[test]
fn emit_checks_accepts_may_abort_and_no_abort_and_respects_panic_mode() {
    use anneal_spec_lower::emit_checks::{emit_checks, EmitChecksOptions};

    let src_abort = Source {
        label: "abort_spec.rs".into(),
        text: "anneal::external_spec! {
            #[anneal::spec(may_abort, ensures(|ret| ret == x))]
            fn f_may_abort(x: u32) -> u32;

            #[anneal::spec(ensures(|ret| ret == x))]
            fn f_no_abort(x: u32) -> u32;
        }"
        .into(),
        module: Vec::new(),
    };
    let ok = emit_checks(std::slice::from_ref(&src_abort), &EmitChecksOptions::default())
        .unwrap_or_else(|errs| {
            panic!("emit_checks should accept may_abort/no_abort: {}", errs[0].diag.message)
        });
    assert!(ok.wrappers_rs.contains("f_may_abort"), "{}", ok.wrappers_rs);
    assert!(ok.wrappers_rs.contains("f_no_abort"), "{}", ok.wrappers_rs);
    // Under `--panic unwind` (the default for `emit_checks`), `may_abort`
    // forbids unwinding (`noUnwind := true`), so `catch_unwind` must still
    // reject `Err(_)`, while skipping the generated property test (`#[ignore]`)
    // and recording `may_abort` in `unchecked_clauses` because process aborts
    // cannot be caught in-process.
    let report: Value = serde_json::from_str(&ok.report_json).unwrap();
    let fns = report["functions"].as_array().unwrap();
    let f_may_abort_unwind = fns.iter().find(|f| f["function"] == "f_may_abort").unwrap();
    assert_eq!(f_may_abort_unwind["no_panic"], true, "{f_may_abort_unwind}");
    assert_eq!(
        f_may_abort_unwind["harness_skipped_reason"],
        "contract permits process abort (`may_abort`)",
        "{f_may_abort_unwind}"
    );
    assert!(
        f_may_abort_unwind["unchecked_clauses"]
            .as_array()
            .unwrap()
            .iter()
            .any(|u| u["clause_kind"] == "may_abort" && u["clause_role"] == "effect"),
        "{f_may_abort_unwind}"
    );
    assert!(
        ok.tests_rs.contains("#[ignore = \"contract permits process abort (`may_abort`)\"]"),
        "{}",
        ok.tests_rs
    );
    let f_no_abort_unwind = fns.iter().find(|f| f["function"] == "f_no_abort").unwrap();
    assert!(f_no_abort_unwind["harness_skipped_reason"].is_null(), "{f_no_abort_unwind}");

    let abort_opts =
        EmitChecksOptions { panic: PanicStrategy::Abort, ..EmitChecksOptions::default() };
    let ok_abort = emit_checks(&[src_abort], &abort_opts).unwrap_or_else(|errs| {
        panic!("emit_checks under --panic abort should accept may_abort: {}", errs[0].diag.message)
    });
    let report_abort: Value = serde_json::from_str(&ok_abort.report_json).unwrap();
    let fns_abort = report_abort["functions"].as_array().unwrap();
    let f_may_abort_abort = fns_abort.iter().find(|f| f["function"] == "f_may_abort").unwrap();
    assert_eq!(f_may_abort_abort["no_panic"], false, "{f_may_abort_abort}");
    assert_eq!(
        f_may_abort_abort["harness_skipped_reason"], "contract permits process abort (`may_abort`)",
        "{f_may_abort_abort}"
    );
    assert!(
        f_may_abort_abort["unchecked_clauses"]
            .as_array()
            .unwrap()
            .iter()
            .any(|u| u["clause_kind"] == "may_abort" && u["clause_role"] == "effect"),
        "{f_may_abort_abort}"
    );

    let src_unwind = Source {
        label: "unwind_spec.rs".into(),
        text: "anneal::external_spec! { #[anneal::spec(may_unwind)] fn f_unw(x: u32) -> u32; }"
            .into(),
        module: Vec::new(),
    };
    let Err(errs) = emit_checks(&[src_unwind], &abort_opts) else {
        panic!("emit_checks under --panic abort must reject may_unwind");
    };
    assert_eq!(errs[0].diag.code, "E_ANNEAL_MAY_UNWIND_UNDER_ABORT");
}

#[test]
fn v2_specs_capture_json_panic_parity_non_zero_and_never_help() {
    // 1. `capture.json` with `"panic": "unwind"` is adopted by CLI
    //    `--format v2-specs --capture-json`, while conflicting `--panic abort`
    //    fails closed both in CLI and `Options::validate`.
    let dir = Scratch::new("panic_parity");
    let spec_path = dir.0.join("spec.rs");
    let cap_path = dir.0.join("capture.json");
    let out_dir = dir.0.join("out");
    fs::write(
        &spec_path,
        "anneal::external_spec! {\n\
            #[anneal::spec(may_unwind)]\n\
            fn f(x: u32) -> u32;\n\
        }\n",
    )
    .unwrap();
    let cap_unwind_json = json!({
        "program": {
            "scope": "unit",
            "mir_profile_version": 2,
            "panic": "unwind",
            "bodies": [{
                "identity": "rust-path-v1::f",
                "is_unsafe": false,
                "arg_count": 1,
                "local_tys": [u32_ty(), u32_ty()]
            }]
        }
    })
    .to_string();
    fs::write(&cap_path, &cap_unwind_json).unwrap();

    let bin = env!("CARGO_BIN_EXE_anneal-spec-lower");
    let ok_out = Command::new(bin)
        .args(["--format", "v2-specs", "--capture-json"])
        .arg(&cap_path)
        .arg("--out-dir")
        .arg(&out_dir)
        .arg(&spec_path)
        .output()
        .expect("run anneal-spec-lower with unwind capture");
    assert!(ok_out.status.success(), "stderr:\n{}", String::from_utf8_lossy(&ok_out.stderr));
    let generated = fs::read_to_string(out_dir.join("Spec.lean")).unwrap();
    assert!(generated.contains("noUnwind := false"), "{generated}");

    let conflict_out = Command::new(bin)
        .args(["--format", "v2-specs", "--panic", "abort", "--capture-json"])
        .arg(&cap_path)
        .arg("--out-dir")
        .arg(dir.0.join("out_conflict"))
        .arg(&spec_path)
        .output()
        .expect("run anneal-spec-lower with conflicting --panic");
    assert_eq!(conflict_out.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&conflict_out.stderr).contains("conflicts with capture JSON panic"),
        "{}",
        String::from_utf8_lossy(&conflict_out.stderr)
    );

    let cap_unwind = parse_capture_json(&cap_unwind_json).unwrap();
    assert_eq!(cap_unwind.panic, Some(PanicStrategy::Unwind));
    let err = Options {
        format: Format::V2Specs,
        panic: PanicStrategy::Abort,
        capture: Some(cap_unwind),
        ..Options::default()
    }
    .validate()
    .unwrap_err();
    assert!(err.contains("conflicts with capture JSON panic"), "{err}");

    let bad_panic_err = parse_capture_json(
        &json!({
            "program": { "scope": "unit", "mir_profile_version": 2, "panic": "bogus", "bodies": [] }
        })
        .to_string(),
    )
    .unwrap_err();
    assert!(bad_panic_err.contains("unsupported capture panic strategy"), "{bad_panic_err}");

    // 2. `capture_ty_to_lean` and `ty_contains_raw_ptr` handle `non_zero`
    //    types in unannotated safe callees.
    let cap_nz = parse_capture_json(
        &json!({
            "program": {
                "scope": "unit",
                "mir_profile_version": 2,
                "bodies": [
                    {
                        "identity": "rust-path-v1::caller",
                        "is_unsafe": false,
                        "arg_count": 1,
                        "local_tys": [u32_ty(), u32_ty()]
                    },
                    {
                        "identity": "rust-path-v1::nz_helper",
                        "is_unsafe": false,
                        "arg_count": 1,
                        "local_tys": [
                            {"kind": "non_zero", "width": "i32", "signed": false},
                            {"kind": "non_zero", "width": "i32", "signed": false}
                        ]
                    }
                ]
            }
        })
        .to_string(),
    )
    .unwrap();
    let nz_sig = cap_nz.bodies[1].signature.as_ref().expect("non_zero signature should lower");
    assert_eq!(nz_sig.ret_lean, ".nonZero .i32 false");
    assert_eq!(nz_sig.params_lean, vec![".nonZero .i32 false"]);
    assert!(!cap_nz.bodies[1].has_raw_ptr_local);

    // `capture_ty_to_lean` and `ty_contains_raw_ptr` also handle `float`
    // (`f32`/`f64`) types, and refuse unknown float widths.
    let float_capture = |width: &str| {
        parse_capture_json(
            &json!({
                "program": {
                    "scope": "unit",
                    "mir_profile_version": 2,
                    "bodies": [
                        {
                            "identity": "rust-path-v1::float_helper",
                            "is_unsafe": false,
                            "arg_count": 1,
                            "local_tys": [
                                {"kind": "float", "width": width},
                                {"kind": "float", "width": width}
                            ]
                        }
                    ]
                }
            })
            .to_string(),
        )
    };
    let cap_f = float_capture("f64").unwrap();
    let f_sig = cap_f.bodies[0].signature.as_ref().expect("float signature should lower");
    assert_eq!(f_sig.ret_lean, ".float .f64");
    assert_eq!(f_sig.params_lean, vec![".float .f64"]);
    assert!(!cap_f.bodies[0].has_raw_ptr_local);
    let cap_f16 = float_capture("f16").unwrap();
    assert!(cap_f16.bodies[0].signature.is_err());

    // `capture_ty_to_lean` and `ty_contains_raw_ptr` also handle `fn_def` and
    // `fn_ptr` types, and refuse missing `id`s.
    let cap_fn = parse_capture_json(
        &json!({
            "program": {
                "scope": "unit",
                "mir_profile_version": 2,
                "bodies": [
                    {
                        "identity": "rust-path-v1::fn_helper",
                        "is_unsafe": false,
                        "arg_count": 1,
                        "local_tys": [
                            {"kind": "fn_ptr", "id": 23},
                            {"kind": "fn_def", "id": 19}
                        ]
                    }
                ]
            }
        })
        .to_string(),
    )
    .unwrap();
    let fn_sig = cap_fn.bodies[0].signature.as_ref().expect("fn signature should lower");
    assert_eq!(fn_sig.ret_lean, ".fnPtr 23");
    assert_eq!(fn_sig.params_lean, vec![".fnDef 19"]);
    assert!(!cap_fn.bodies[0].has_raw_ptr_local);

    // 3. `E_ANNEAL_UNSATISFIABLE_NEVER_EFFECTS` help under
    //    `--format v2-specs --panic abort` suggests `may_abort` and omits
    //    `may_unwind`.
    let never_src = [Source {
        label: "never.rs".into(),
        text: "anneal::external_spec! { #[anneal::spec] fn die() -> !; }".into(),
        module: Vec::new(),
    }];
    let errs = lower_with(
        &never_src,
        &Options { format: Format::V2Specs, panic: PanicStrategy::Abort, ..Options::default() },
    )
    .err()
    .expect("bare never fn must fail");
    assert_eq!(errs[0].diag.code, "E_ANNEAL_UNSATISFIABLE_NEVER_EFFECTS");
    let help = errs[0].diag.help.as_deref().unwrap_or("");
    assert!(help.contains("may_abort"), "{help}");
    assert!(!help.contains("may_unwind"), "{help}");
}

#[test]
fn unselected_items_do_not_trigger_mode_specific_effect_rejections() {
    let mixed = [Source {
        label: "lib.rs".into(),
        text: r#"
#[anneal::spec(claim = "c_abort", may_abort, ensures(|r| r == x))]
pub fn f_abort(x: u32) -> u32 { x }

#[anneal::spec(claim = "c_unwind", may_unwind, ensures(|r| r == x))]
pub fn f_unwind(x: u32) -> u32 { x }

#[anneal::spec(claim = "c_clean", ensures(|r| r == x))]
pub fn f_clean(x: u32) -> u32 { x }
"#
        .into(),
        module: Vec::new(),
    }];

    // 1. Selecting `c_clean` under `--format v2-module` must succeed even when
    //    unselected items in the same file use `may_abort` or
    //    `may_panic, no_unwind`.
    let out = lower_with(
        &mixed,
        &Options {
            format: Format::V2Module,
            crate_slug: Some("demo".into()),
            claim: Some("c_clean".into()),
            ..Options::default()
        },
    )
    .unwrap_or_else(|es| {
        panic!("unselected may_abort must not break v2-module claim: {}", es[0].diag.message)
    });
    assert!(out.spec_lean.contains("f_clean"));

    // 2. Selecting `c_clean` under `--format v2-specs --panic abort` must
    //    succeed even when an unselected item uses `may_unwind`.
    let out_abort = lower_with(
        &mixed,
        &Options {
            format: Format::V2Specs,
            panic: PanicStrategy::Abort,
            claim: Some("c_clean".into()),
            ..Options::default()
        },
    )
    .unwrap_or_else(|es| {
        panic!(
            "unselected may_unwind must not break v2-specs --panic abort claim: {}",
            es[0].diag.message
        )
    });
    assert!(out_abort.spec_lean.contains("f_clean"));

    // 3. Selecting `c_unwind` under `--format v2-specs --panic abort` still
    //    fails closed with `E_ANNEAL_MAY_UNWIND_UNDER_ABORT`.
    let err_unwind = lower_with(
        &mixed,
        &Options {
            format: Format::V2Specs,
            panic: PanicStrategy::Abort,
            claim: Some("c_unwind".into()),
            ..Options::default()
        },
    )
    .err()
    .expect("selected may_unwind under --panic abort must fail");
    assert_eq!(err_unwind[0].diag.code, "E_ANNEAL_MAY_UNWIND_UNDER_ABORT");

    // 4. Selecting `c_abort` under `--format v2-module` still fails closed.
    let err_abort = lower_with(
        &mixed,
        &Options {
            format: Format::V2Module,
            crate_slug: Some("demo".into()),
            claim: Some("c_abort".into()),
            ..Options::default()
        },
    )
    .err()
    .expect("selected may_abort under v2-module must fail");
    assert_eq!(err_abort[0].diag.code, "E_ANNEAL_UNSUPPORTED_CLAUSE");
}
