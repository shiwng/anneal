// Copyright 2026 The Fuchsia Authors
//
// Licensed under a BSD-style license <LICENSE-BSD>, Apache License, Version 2.0
// <LICENSE-APACHE or https://www.apache.org/licenses/LICENSE-2.0>, or the MIT
// license <LICENSE-MIT or https://opensource.org/licenses/MIT>, at your option.
// This file may not be copied, modified, or distributed except according to
// those terms.

//! Actionable diagnostic classification and hints for `cargo anneal verify`
//! failure receipts.
//!
//! Maps opaque compiler, capture, cargo-shortcut, syntactic-preflight, timeout,
//! and Lean JSON diagnostic payloads to stable [`DiagnosticCode`] tags and
//! concise developer guidance without mutating the underlying
//! [`FailureReceipt`](crate::verify) `detail` contract.

use std::{borrow::Cow, path::Path};

use serde_json::Value;

const MAX_ERROR_DIAGNOSTICS: usize = 64;
const MAX_NON_ERROR_DIAGNOSTICS: usize = 8;
const PREDICATE_HEAD_BYTES: usize = 4096;
const PREDICATE_TAIL_BYTES: usize = 2048;

/// Closed taxonomy of diagnostic tags printed in human-readable failure cards
/// (kept strictly outside Receipt v3 JSON).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiagnosticCode {
    SandboxTimeout,
    AuditPolicyViolation,
    LeanKernelDeepRecursion,
    LeanMaxRecDepth,
    LeanMaxHeartbeats,
    LeanRestrictedFoundation,
    LeanRewriteMotiveInvalid,
    LeanDsimpNoProgress,
    LeanTypeOrDefeqMismatch,
    LeanUnsolvedGoals,
    LeanCompileOther,
    CaptureUnsupported,
    CaptureCompilerFailed,
    RetentionEexist,
    OperationalOther,
}

impl DiagnosticCode {
    /// Exhaustive variants matching [`Self::ALL`] for unit tests.
    #[cfg(test)]
    pub const VARIANTS: &[Self] = &[
        Self::SandboxTimeout,
        Self::AuditPolicyViolation,
        Self::LeanKernelDeepRecursion,
        Self::LeanMaxRecDepth,
        Self::LeanMaxHeartbeats,
        Self::LeanRestrictedFoundation,
        Self::LeanRewriteMotiveInvalid,
        Self::LeanDsimpNoProgress,
        Self::LeanTypeOrDefeqMismatch,
        Self::LeanUnsolvedGoals,
        Self::LeanCompileOther,
        Self::CaptureUnsupported,
        Self::CaptureCompilerFailed,
        Self::RetentionEexist,
        Self::OperationalOther,
    ];

    /// Exhaustive wire codes for human-card formatting and unit tests.
    #[cfg(test)]
    pub const ALL: &[&'static str] = &[
        "sandbox_timeout",
        "audit_policy_violation",
        "lean_kernel_deep_recursion",
        "lean_max_rec_depth",
        "lean_max_heartbeats",
        "lean_restricted_foundation",
        "lean_rewrite_motive_invalid",
        "lean_dsimp_no_progress",
        "lean_type_or_defeq_mismatch",
        "lean_unsolved_goals",
        "lean_compile_other",
        "capture_unsupported",
        "capture_compiler_failed",
        "retention_eexist",
        "operational_other",
    ];

    /// Stable snake_case code string emitted in human failure cards.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SandboxTimeout => "sandbox_timeout",
            Self::AuditPolicyViolation => "audit_policy_violation",
            Self::LeanKernelDeepRecursion => "lean_kernel_deep_recursion",
            Self::LeanMaxRecDepth => "lean_max_rec_depth",
            Self::LeanMaxHeartbeats => "lean_max_heartbeats",
            Self::LeanRestrictedFoundation => "lean_restricted_foundation",
            Self::LeanRewriteMotiveInvalid => "lean_rewrite_motive_invalid",
            Self::LeanDsimpNoProgress => "lean_dsimp_no_progress",
            Self::LeanTypeOrDefeqMismatch => "lean_type_or_defeq_mismatch",
            Self::LeanUnsolvedGoals => "lean_unsolved_goals",
            Self::LeanCompileOther => "lean_compile_other",
            Self::CaptureUnsupported => "capture_unsupported",
            Self::CaptureCompilerFailed => "capture_compiler_failed",
            Self::RetentionEexist => "retention_eexist",
            Self::OperationalOther => "operational_other",
        }
    }
}

/// Combined structured classification and optional developer hint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Classification {
    pub code: DiagnosticCode,
    pub hint: Option<String>,
}

/// Pattern rule mapping a substring in a failure detail to a developer hint.
struct DetailRule {
    needle: &'static str,
    hint: &'static str,
}

/// The hint for every `Drop` refusal: an unsupported type in drop glue, or a
/// `Drop` terminator whose glue the model does not run.
const DROP_GLUE_HINT: &str = "Profile v2 runs the drop glue of `Vec` and `Box` and walks tuples, arrays, \
                              crate-local structs, payload enums, and self-recursive ADTs field by \
                              field; it refuses other `Drop` impls, `ManuallyDrop`, non-trivial drop \
                              paths, and generic types. Keep such values out of verified functions or \
                              narrow scope with `--select <fn>`.";

const CARGO_RULES: &[DetailRule] = &[
    DetailRule {
        needle: "cannot inspect Cargo manifest",
        hint: "Pass `--manifest-path path/to/Cargo.toml` pointing to an existing library crate \
               manifest, or run from the crate root.",
    },
    DetailRule {
        needle: "choose a package Cargo.toml, not a virtual workspace",
        hint: "Pass `--manifest-path path/to/crate/Cargo.toml` for a concrete workspace member \
               instead of the virtual workspace root.",
    },
    DetailRule {
        needle: "does not have feature",
        hint: "Check `[features]` in `Cargo.toml` and adjust `--features`.",
    },
    DetailRule {
        needle: "Cargo shortcut",
        hint: "The `--manifest-path` Cargo shortcut supports single library or binary crates \
               without active normal/build dependencies, build scripts, or proc-macros (use \
               `--features`, `--all-features`, or `--no-default-features` to configure package \
               features). For other crates, pass `--request <file>` (run `cargo anneal skill \
               --example` for a template) or `verify rustc`.",
    },
    DetailRule {
        needle: "cargo metadata probe directory",
        hint: "The `--manifest-path` Cargo shortcut executes `cargo metadata` from a temporary \
               directory under `$TMPDIR` and refuses `rust-toolchain` or `rust-toolchain.toml` \
               files along its resolved ancestry. Unset `TMPDIR` or point it at a clean \
               directory, or pass `--request <file>` / `verify rustc`.",
    },
    DetailRule {
        needle: "explicit configured compilation",
        hint: "The `--manifest-path` Cargo shortcut rejects build scripts, proc-macros, \
               and `.cargo/config` files that set anything beyond the \
               `[alias]`, `[term]`, `[doc]`, `[cargo-new]`, and `[future-incompat-report]` \
               tables (plus `[net]`, `[registries]`, `[registry]`, and `[source]` strictly above \
               the workspace root or in `$CARGO_HOME`). Use `cargo anneal verify --request <file>` \
               (see `cargo anneal skill --example`) or `verify rustc`.",
    },
];

const UNSUPPORTED_CAPTURE_RULES: &[DetailRule] = &[
    DetailRule {
        needle: "body mixes reference and raw-pointer locals",
        hint: "Profile v2 does not model Rust's pointer aliasing rules, so a function may use \
               references or raw pointers but not both, and cannot convert between them. Split \
               the reference-based and raw-pointer-based logic into separate functions or narrow \
               scope with `--select <fn>`.",
    },
    DetailRule {
        needle: "outside the Profile v2 type fragment",
        hint: "Profile v2 admits single-level references and raw pointers to scalars, fixed \
               arrays, admitted structs, and integer slices (`&T`, `&mut T`, `&[T]`, \
               `*const T`, `*mut T`); nested references, pointers to references, and slices \
               of non-integer elements are not supported yet. Refactor the selected function or \
               narrow scope with `--select <fn>`.",
    },
    DetailRule {
        needle: "unsupported type: ",
        hint: "Capture refuses this Rust type. Profile v2 admits scalars, fieldless local enums, \
               tuples, fixed arrays, admitted crate-local structs, \
               `RangeTo<usize>`/`RangeFrom<usize>`, shared `&str`, and single-level \
               references and raw pointers to scalars, fixed arrays, admitted structs, and \
               integer slices; references or pointers to other types (such as `&mut str` or \
               `*const str`) are not supported yet. Refactor the selected function or narrow \
               scope with `--select <fn>`.",
    },
    DetailRule {
        needle: "structs with a Drop impl are unsupported",
        hint: "Profile v2 admits non-generic crate-local structs without a `Drop` impl, \
               interior mutability, `repr(packed)`, or reference/pointer fields. Remove the \
               `Drop` impl or narrow scope with `--select <fn>`.",
    },
    DetailRule {
        needle: "cleanup unwinds on",
        hint: "A panicking `Assert` or call has a cleanup (drop) path on unwind, which Profile v2 \
               does not support yet. Keep values with drop glue out of verified functions or \
               narrow scope with `--select <fn>`.",
    },
    DetailRule {
        needle: "unsupported core call",
        hint: "Capture admits only the modeled subset of sysroot `core`/`alloc` calls \
               (see `docs/generated/mir_coverage.md` and `docs/semantics/PROFILE_CARD.md`). \
               Inline the helper logic or narrow scope with `--select <fn>`.",
    },
    DetailRule {
        needle: "CallSource::Use call terminators are unsupported",
        hint: "Capture rejects `CallSource::Use` clones under every MIR profile, because later \
               codegen may rewrite them to bitwise copies; avoid implicit use-clones or narrow \
               scope with `--select <fn>`.",
    },
    DetailRule {
        needle: "external call to non-core",
        hint: "Capture admits non-generic intra-crate calls and the modeled sysroot \
               `core`/`alloc` call subset (see `docs/generated/mir_coverage.md` and \
               `docs/semantics/PROFILE_CARD.md`), not calls to other external crates. \
               Inline the helper or narrow scope with `--select <fn>`.",
    },
    DetailRule {
        needle: "calls to generic or monomorphized functions",
        hint: "Capture does not support calls to generic crate-local functions yet. Make the \
               helper non-generic or narrow scope with `--select <fn>`.",
    },
    DetailRule {
        needle: "unsupported terminator: Call",
        hint: "Capture admits returning calls only to non-generic crate-local functions, the \
               provided `PartialEq::ne`, and a closed set of `core` functions. Inline other \
               helpers or verify a leaf function via `--select <fn>`.",
    },
    DetailRule { needle: "in drop glue: ", hint: DROP_GLUE_HINT },
    DetailRule { needle: "terminator: Drop of ", hint: DROP_GLUE_HINT },
    DetailRule {
        needle: "place projections are unsupported",
        hint: "A call's return value must be written to an unprojected local; storing it \
               directly into a field, through a dereference, or into a tuple element is not \
               supported yet. Bind the result to a temporary local before assigning it, or narrow \
               scope with `--select <fn>`.",
    },
    DetailRule {
        needle: "recursive payload enums are unsupported",
        hint: "Profile v2 admits a self-recursive payload enum only through a direct `Box<Self>` \
               or `Vec<Self>` field, not mutually recursive or inline cycles; narrow scope with \
               `--select <fn>`.",
    },
];

const AUDIT_POLICY_RULES: &[DetailRule] = &[
    DetailRule {
        needle: "Lean.Parser.Term.sorry",
        hint: "`sorry` is strictly forbidden in specification modules even when \
               `--allow-sorry-in-proof` is passed. Remove `sorry` from `Spec.lean`; place temporary \
               proof holes only in `Proof.lean`.",
    },
    DetailRule {
        needle: "Lean.Parser.Tactic.tacticSorry",
        hint: "`sorry` is strictly forbidden in specification modules even when \
               `--allow-sorry-in-proof` is passed. Remove `sorry` from `Spec.lean`; place temporary \
               proof holes only in `Proof.lean`.",
    },
    DetailRule {
        needle: "policy:unapproved axiom sorryAx",
        hint: "Your proof contains `sorry`. Complete the proof in `Proof.lean`, or pass \
               `--allow-sorry-in-proof` during local prototyping (taints the verification receipt).",
    },
    DetailRule {
        needle: "policy:target theorem type differs from Expected",
        hint: "Your proof theorem (`Proof.verify` by default) does not match `Expected.claim` (or \
               `--spec-decl`). Run `cargo anneal init`, `cargo anneal skill spec-authoring`, or \
               `cargo anneal skill --example` to check the required theorem signature.",
    },
];

const SPEC_CANNOT_IMPORT_HINT: &str = "Specification modules (`Spec`) must stay pure and may only \
                                       import `Trusted.*` or other specification/model modules; \
                                       move proof automation imports such as `Anneal.MirWp` into \
                                       `Proof.lean`.";

fn is_spec_cannot_import_detail(detail: &str) -> bool {
    detail.split_once(" cannot import ").is_some_and(|(lhs, _)| is_spec_module(lhs))
}

fn match_rule(rules: &[DetailRule], text: &str) -> Option<&'static str> {
    rules.iter().find(|rule| text.contains(rule.needle)).map(|rule| rule.hint)
}

/// Classify a verification failure into a [`DiagnosticCode`] and optional
/// developer hint without mutating the underlying receipt detail.
pub fn classify_and_hint(
    status: &str,
    phase: &str,
    reason: Option<&str>,
    detail: &str,
    authored_sources: &[(&str, &str)],
) -> Classification {
    // Priority 1: strict timeout precedence before any JSON parse, source
    // buffer scan, or policy rule evaluation (anti-spoofing guarantee).
    let parsed_timeout = hint_for_child_timeout(detail);
    if phase == "sandbox-timeout" || parsed_timeout.is_some() {
        return Classification {
            code: DiagnosticCode::SandboxTimeout,
            hint: parsed_timeout.flatten(),
        };
    }
    match phase {
        "capture-tool" | "toolchain" => Classification {
            code: DiagnosticCode::OperationalOther,
            hint: Some(hint_for_capture_tool(phase, detail)),
        },
        "cargo" => Classification {
            code: DiagnosticCode::OperationalOther,
            hint: match_rule(CARGO_RULES, detail).map(str::to_owned),
        },
        "proof" => Classification {
            code: DiagnosticCode::OperationalOther,
            hint: hint_for_proof_phase(detail),
        },
        "capture" => Classification {
            code: if status == "compiler_failed" {
                DiagnosticCode::CaptureCompilerFailed
            } else if status == "unsupported" {
                DiagnosticCode::CaptureUnsupported
            } else {
                DiagnosticCode::OperationalOther
            },
            hint: hint_for_capture(status, detail),
        },
        "sandbox" => Classification {
            code: DiagnosticCode::OperationalOther,
            hint: hint_for_sandbox(detail),
        },
        "audit" => classify_audit(status, reason, detail, authored_sources),
        "retention" if detail.contains("already exists") || detail.contains("File exists") => {
            Classification {
                code: DiagnosticCode::RetentionEexist,
                hint: Some(
                    "Pass a new non-existent directory path to `--artifacts <dir>`, or add \
                     `--overwrite-artifacts` to replace an artifact directory that `verify` wrote \
                     earlier; other existing paths are never overwritten."
                        .into(),
                ),
            }
        }
        _ => Classification { code: DiagnosticCode::OperationalOther, hint: None },
    }
}

/// Produce a concise, human-actionable hint for a verification failure receipt,
/// returning `None` when the raw `detail` is already self-explanatory.
#[cfg(test)]
pub fn hint_for_failure(status: &str, phase: &str, detail: &str) -> Option<String> {
    classify_and_hint(status, phase, None, detail, &[]).hint
}

fn hint_for_capture_tool(phase: &str, detail: &str) -> String {
    let same_toolchain = same_toolchain_requirement();
    if detail.contains("explicit --capture, --sysroot, and --lean") {
        return format!(
            "Rebuild with the default `setup` feature for bundled discovery, or pass all three \
             tool paths: `--capture`, `--sysroot`, and `--lean`. {same_toolchain}"
        );
    }
    #[cfg(feature = "setup")]
    {
        if phase == "toolchain" {
            return format!(
                "Run `cargo anneal setup` to install the matching Anneal toolchain bundle, or \
                 pass explicit `--capture`, `--sysroot`, and `--lean` paths. {same_toolchain}"
            );
        }
        format!(
            "No usable `anneal-rustc-capture` binary or installed Anneal toolchain bundle was \
             found. Check `--capture` if passed explicitly, or run `cargo anneal setup \
             --local-archive <archive>` (or pass `--capture`, `--sysroot`, and `--lean`). \
             {same_toolchain}"
        )
    }
    #[cfg(not(feature = "setup"))]
    {
        let _ = phase;
        format!(
            "Pass matching explicit `--capture`, `--sysroot`, and `--lean` paths for the pinned \
             Anneal toolchain (or rebuild with the default `setup` feature). {same_toolchain}"
        )
    }
}

// Mirrors the private `verify.rs` pins that `parse_capture_receipt`
// enforces; `hint_pins_match_verify_pins` fails if they drift.
const EXPECTED_CAPTURE_SCHEMA_VERSION: u32 = 5;
const EXPECTED_RUSTC_COMMIT: &str = "f8a08b688cbe60acc386ed1fbd1b7cbaaf5576b1";

fn same_toolchain_requirement() -> String {
    format!(
        "An explicit `--capture` and `--sysroot` must come from the same Anneal toolchain: \
         capture schema {EXPECTED_CAPTURE_SCHEMA_VERSION} built from `rust-lang/rust` commit \
         `{EXPECTED_RUSTC_COMMIT}`."
    )
}

fn hint_for_proof_phase(detail: &str) -> Option<String> {
    if detail.contains("cannot inspect proof directory") {
        return Some(
            "Create starter Lean files with `cargo anneal init`, or pass `--proof-dir <DIR>` \
             pointing to an existing directory containing `Spec.lean` and `Proof.lean`."
                .into(),
        );
    }
    if detail.contains("specification and theorem must have their declared source roles") {
        return Some(
            "Expected both a specification module (`Spec.lean`) and a proof module \
             (`Proof.lean`). Run `cargo anneal init` to scaffold starter files or see `cargo \
             anneal skill --example`."
                .into(),
        );
    }
    None
}

fn hint_for_capture(status: &str, detail: &str) -> Option<String> {
    if detail == "unexpected capture schema or compiler" {
        return Some(format!(
            "The capture receipt's schema or compiler commit does not match this `cargo anneal`. \
             {} Reinstall a matching bundle with `cargo anneal setup`.",
            same_toolchain_requirement()
        ));
    }
    if status == "compiler_failed" {
        return Some(
            "`rustc` failed to compile the crate; fix the Rust compiler diagnostics printed on \
             stderr and re-run `cargo anneal verify`."
                .into(),
        );
    }
    let envelope: Value = serde_json::from_str(detail).ok()?;
    if let Some(items) = envelope["unsupported"].as_array()
        && !items.is_empty()
    {
        let mut summaries = Vec::new();
        let mut guidance: Option<&str> = None;
        for item in items {
            let path = item["path"].as_str().unwrap_or("<item>");
            let reason = item["reason"].as_str().unwrap_or("unsupported construct");
            if guidance.is_none() {
                guidance = match_rule(UNSUPPORTED_CAPTURE_RULES, reason);
            }
            if summaries.len() < 2 {
                summaries.push(format!("`{path}`: {reason}"));
            }
        }
        let extra =
            if items.len() > 2 { format!(" (+{} more)", items.len() - 2) } else { String::new() };
        let fallback = "Narrow verification scope to a supported function with `--select <fn>`, \
                        or see `cargo anneal skill` for the MIR Profile v1 (scalar) and Profile \
                        v2 (references, raw pointers, and integer slices) bounds.";
        let advice = guidance.unwrap_or(fallback);
        return Some(format!("Unsupported MIR in {}{extra}. {advice}", summaries.join("; ")));
    }
    if let Some(diags) = envelope["diagnostics"].as_array() {
        let msgs: Vec<&str> = diags.iter().filter_map(Value::as_str).collect();
        if let Some(advice) = msgs.iter().find_map(|msg| match_rule(UNSUPPORTED_CAPTURE_RULES, msg))
        {
            return Some(format!("Capture rejected compilation: {}. {advice}", msgs.join("; ")));
        }
        if !msgs.is_empty() {
            return Some(format!(
                "Capture rejected compilation: {}. See `cargo anneal skill` for the MIR Profile \
                 v1 (scalar) and Profile v2 (references, raw pointers, and integer slices) \
                 requirements.",
                msgs.join("; ")
            ));
        }
    }
    None
}

fn is_spec_module(target: &str) -> bool {
    target == "Spec" || target.starts_with("Spec.")
}

fn hint_for_sandbox(detail: &str) -> Option<String> {
    if detail.contains("elaborator containment unavailable")
        || detail.contains("RequireBwrap containment failed")
        || detail.contains("OS elaborator containment requires Linux")
    {
        return Some(
            "OS elaborator containment requires either unprivileged user namespaces for \
             bubblewrap (`bwrap`; on Ubuntu 24.04+, allow unprivileged userns or add an AppArmor \
             profile for `bwrap`) or Linux Landlock ABI >= 3 with seccomp-BPF (kernel >= 5.19). \
             For local alpha testing only, pass `--allow-unsandboxed-elaboration` (taints the \
             verification receipt)."
                .into(),
        );
    }
    None
}

struct ScannedLeanDiag {
    base_kind: String,
    window: String,
    file: String,
    raw_file: String,
    line_no: Option<u64>,
    col_no: Option<u64>,
    summary: String,
}

fn floor_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn ceil_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx < s.len() && !s.is_char_boundary(idx) {
        idx += 1;
    }
    idx
}

fn head_tail_window(data: &str) -> String {
    if data.len() <= PREDICATE_HEAD_BYTES + PREDICATE_TAIL_BYTES {
        return data.to_owned();
    }
    let head_end = floor_char_boundary(data, PREDICATE_HEAD_BYTES);
    let tail_start = ceil_char_boundary(data, data.len().saturating_sub(PREDICATE_TAIL_BYTES));
    format!("{}\n{}", &data[..head_end], &data[tail_start..])
}

fn normalize_base_kind(mut kind: &str) -> String {
    while let Some(rest) = kind.strip_prefix("nested.") {
        kind = rest;
    }
    kind.to_owned()
}

fn format_diag_summary(
    file: &str,
    line_no: Option<u64>,
    col_no: Option<u64>,
    window: &str,
) -> String {
    let compact: String = window.split_whitespace().collect::<Vec<_>>().join(" ");
    let truncated: String = compact.chars().take(140).collect();
    let ellipsis = if compact.chars().count() > 140 { "..." } else { "" };
    let loc = match (line_no, col_no) {
        (Some(l), Some(c)) => format!("{file}:{l}:{c}"),
        _ => file.to_owned(),
    };
    format!("{loc}: {truncated}{ellipsis}")
}

fn scan_lean_diagnostics(detail: &str) -> (Vec<ScannedLeanDiag>, Vec<ScannedLeanDiag>, usize) {
    let mut errors = Vec::new();
    let mut non_errors = Vec::new();
    let mut total_errors = 0usize;
    for line in detail.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with('{') {
            continue;
        }
        let Ok(msg) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let Some(severity) = msg["severity"].as_str() else {
            continue;
        };
        let Some(data) = msg["data"].as_str() else {
            continue;
        };
        let base_kind = normalize_base_kind(msg["kind"].as_str().unwrap_or(""));
        let window = head_tail_window(data);
        let raw_file = msg["fileName"].as_str().unwrap_or("Proof.lean").replace('\\', "/");
        let file = display_lean_filename(&raw_file).to_owned();
        let line_no = msg["pos"]["line"].as_u64();
        let col_no = msg["pos"]["column"].as_u64();
        let summary = format_diag_summary(&file, line_no, col_no, &window);
        let rec = ScannedLeanDiag { base_kind, window, file, raw_file, line_no, col_no, summary };
        if severity == "error" {
            total_errors += 1;
            if errors.len() < MAX_ERROR_DIAGNOSTICS {
                errors.push(rec);
            }
        } else if non_errors.len() < MAX_NON_ERROR_DIAGNOSTICS {
            non_errors.push(rec);
        }
    }
    (errors, non_errors, total_errors)
}

fn strip_leading_lean_comments_and_module(src: &str) -> &str {
    let mut rest = src;
    loop {
        rest = rest.trim_start();
        if let Some(after) = rest.strip_prefix("--") {
            rest = after.split_once('\n').map_or("", |(_, tail)| tail);
            continue;
        }
        if let Some(after) = rest.strip_prefix("/-") {
            let mut depth = 1usize;
            let bytes = after.as_bytes();
            let mut i = 0usize;
            while i < bytes.len() && depth > 0 {
                if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'-' {
                    depth += 1;
                    i += 2;
                } else if i + 1 < bytes.len() && bytes[i] == b'-' && bytes[i + 1] == b'/' {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            if depth > 0 {
                return "";
            }
            rest = &after[i..];
            continue;
        }
        if let Some(after) = rest.strip_prefix("module")
            && (after.is_empty()
                || after.starts_with(char::is_whitespace)
                || after.starts_with("--")
                || after.starts_with("/-"))
        {
            rest = after;
            continue;
        }
        return rest;
    }
}

fn first_code_line_is_prelude(src: &str) -> bool {
    let trimmed = strip_leading_lean_comments_and_module(src);
    trimmed == "prelude"
        || trimmed
            .strip_prefix("prelude")
            .is_some_and(|rest| rest.chars().next().is_some_and(|c| c.is_whitespace()))
}

fn matches_authored_lean_path(diag: &ScannedLeanDiag, name: &str) -> bool {
    let norm = name.replace('\\', "/");
    diag.raw_file == norm
        || diag.raw_file.strip_suffix(&norm).is_some_and(|prefix| prefix.ends_with('/'))
}

fn unique_match<'a>(mut iter: impl Iterator<Item = &'a (&'a str, &'a str)>) -> Option<&'a str> {
    match (iter.next(), iter.next()) {
        (Some((_, content)), None) => Some(*content),
        _ => None,
    }
}

fn prelude_operator_hit(diag: &ScannedLeanDiag, authored_sources: &[(&str, &str)]) -> bool {
    if diag.window.trim() != "expected token" {
        return false;
    }
    let (Some(line_no), Some(col_no)) = (diag.line_no, diag.col_no) else {
        return false;
    };
    let Some(src) = unique_match(
        authored_sources.iter().filter(|(name, _)| matches_authored_lean_path(diag, name)),
    )
    .or_else(|| {
        unique_match(
            authored_sources
                .iter()
                .filter(|(name, _)| *name == diag.file || display_lean_filename(name) == diag.file),
        )
    }) else {
        return false;
    };
    if !first_code_line_is_prelude(src) {
        return false;
    }
    let Some(line_idx) = usize::try_from(line_no).ok().and_then(|n| n.checked_sub(1)) else {
        return false;
    };
    let Some(col_idx) = usize::try_from(col_no).ok() else {
        return false;
    };
    let Some(line_text) = src.lines().nth(line_idx) else {
        return false;
    };
    let Some((byte_off, _)) = line_text.char_indices().nth(col_idx) else {
        return false;
    };
    let mut rest = &line_text[byte_off..];
    for _ in 0..2 {
        if let Some(after) = rest.strip_prefix(' ') {
            rest = after;
        } else {
            break;
        }
    }
    rest.starts_with('%')
        || (rest.starts_with("==") && !rest.starts_with("==="))
        || (rest.starts_with('/') && !rest.starts_with("/-") && !rest.starts_with("//"))
}

fn format_first_error_prefix<'a>(first: Option<&'a ScannedLeanDiag>, total: usize) -> Cow<'a, str> {
    match first {
        Some(f) => {
            let extra = if total > 1 {
                format!(" (+{} more Lean diagnostic(s))", total - 1)
            } else {
                String::new()
            };
            Cow::Owned(format!("{}{extra}. ", f.summary))
        }
        None => Cow::Borrowed(""),
    }
}

fn classify_audit(
    status: &str,
    reason: Option<&str>,
    detail: &str,
    authored_sources: &[(&str, &str)],
) -> Classification {
    let (errs, non_errs, total_errs) = scan_lean_diagnostics(detail);
    let prefix = format_first_error_prefix(errs.first(), total_errs);
    let is_lean_compiler_output = !errs.is_empty()
        || !non_errs.is_empty()
        || detail.starts_with("Lean exited ")
        || detail.starts_with("Lean terminated by signal ");

    // Priority 2: sandbox containment errors (for callers routed under `audit`)
    // and audit policy rules / spec preflight violations. Never let unguarded
    // substrings inside Lean compiler stdout/stderr JSON override compiler
    // diagnostics or higher-priority Lean errors.
    if !is_lean_compiler_output {
        if let Some(hint) = hint_for_sandbox(detail) {
            return Classification { code: DiagnosticCode::OperationalOther, hint: Some(hint) };
        }
        if is_spec_cannot_import_detail(detail) {
            return Classification {
                code: DiagnosticCode::AuditPolicyViolation,
                hint: Some(SPEC_CANNOT_IMPORT_HINT.to_owned()),
            };
        }
        if let Some(hint) = match_rule(AUDIT_POLICY_RULES, detail) {
            return Classification {
                code: DiagnosticCode::AuditPolicyViolation,
                hint: Some(hint.to_owned()),
            };
        }
        if let Some((module, target)) = parse_unsupported_import(detail) {
            let hint = if module == "Init" {
                if is_spec_module(target) {
                    format!(
                        "Lean specification module `{target}` must begin with `prelude` as its \
                         first non-comment line (without `prelude`, Lean implicitly imports \
                         `Init`) and import only pinned `Trusted.*` or supported checked math \
                         modules (such as `Trusted.MirSemantics`). For local unpinned sysroot \
                         imports, pass `--allow-unpinned-lean --lean <path>`."
                    )
                } else {
                    format!(
                        "Lean module `{target}` must begin with `prelude` as its first non-comment \
                         line (without `prelude`, Lean implicitly imports `Init`) and import only \
                         pinned modules such as `Trusted.MirSemantics` or `Anneal.MirWp`. For \
                         local unpinned sysroot imports, pass `--allow-unpinned-lean --lean \
                         <path>`."
                    )
                }
            } else if is_spec_module(target) {
                format!(
                    "`{module}` is not in the pinned import lock for specification module \
                     `{target}`. Specifications must begin with `prelude` and may only import \
                     pinned `Trusted.*` or supported checked math modules (never `Anneal.*`), or \
                     pass `--allow-unpinned-lean --lean <path>` for local sysroot imports."
                )
            } else {
                format!(
                    "`{module}` is not in the pinned import lock for `{target}`. Import only \
                     pinned `Trusted.*` / `Anneal.*` / supported checked math modules (and begin \
                     the file with `prelude`), or pass `--allow-unpinned-lean --lean <path>` for \
                     local experimentation."
                )
            };
            return Classification {
                code: DiagnosticCode::LeanRestrictedFoundation,
                hint: Some(hint),
            };
        }
        if let Some(kind) = detail.strip_prefix("policy:unsupported declaration kind ") {
            let cmd = kind
                .strip_suffix(" in specification")
                .unwrap_or(kind)
                .rsplit('.')
                .next()
                .unwrap_or(kind);
            return Classification {
                code: DiagnosticCode::AuditPolicyViolation,
                hint: Some(format!(
                    "Specification modules permit pure definitions and theorems (`def`, `abbrev`, \
                     `theorem`, `structure`, `inductive`, `class inductive`, `instance`); `{cmd}` \
                     is disallowed in `Spec.lean`. Move examples or proof helpers into \
                     `Proof.lean`."
                )),
            };
        }
        if detail.starts_with("policy:") {
            let hint = detail.contains("in specification").then(|| {
                "Specification modules are validated under a strict pure syntactic subset before \
                 elaboration. Move tactical proofs and Lean commands out of `Spec.lean` into \
                 `Proof.lean`."
                    .into()
            });
            return Classification { code: DiagnosticCode::AuditPolicyViolation, hint };
        }
    }

    if errs.is_empty()
        && (detail.contains("exceeds size cap")
            || detail.contains("grew past size cap")
            || detail.contains("regular file exceeds ")
            || detail.contains("regular file exceeded "))
        && detail.contains("result.json")
    {
        let max_cap = crate::sandbox::MAX_CONFIGURABLE_INSPECTOR_RESULT_BYTES;
        let at_ceiling = detail.contains(&format!(" {max_cap} bytes)"))
            || detail.contains(&format!("({max_cap} bytes)"))
            || detail.contains(&format!(" {max_cap}-byte limit"));
        return Classification {
            code: DiagnosticCode::OperationalOther,
            hint: (!at_ceiling).then(|| {
                "Inspector output `result.json` exceeded the output size cap (default 64 MiB). \
                 Pass `--max-inspector-output-bytes <BYTES>` (up to 1 GiB) to raise the limit for \
                 large crate exports."
                    .into()
            }),
        };
    }

    // Priority 3: kernel deep recursion (suppress Lean's misleading
    // maxRecDepth tip).
    if let Some(kerr) = errs.iter().find(|e| e.window.starts_with("(kernel) deep recursion")) {
        let loc_prefix = kerr
            .summary
            .split(", use `set_option maxRecDepth")
            .next()
            .unwrap_or(&kerr.summary)
            .trim_end_matches('.');
        let extra = if total_errs > 1 {
            format!(" (+{} more Lean diagnostic(s))", total_errs - 1)
        } else {
            String::new()
        };
        return Classification {
            code: DiagnosticCode::LeanKernelDeepRecursion,
            hint: Some(format!(
                "{loc_prefix}{extra}. Lean's kernel hit deep recursion (often from symbolically \
                 unfolding `2^128` in `Int.subNatNat`/`truncateScalar` or large `rfl` terms); \
                 raising `maxRecDepth` will not fix this. Use abstract-width helper lemmas in \
                 `Anneal.MirWp.Scalars` instead of unfolding `Ops.lean` internals (see `cargo \
                 anneal skill proof-scaling`)."
            )),
        };
    }

    // Priority 4: runtime.maxHeartbeats (matches `stage.rs` resource
    // precedence).
    if errs.iter().any(|e| e.base_kind == "runtime.maxHeartbeats")
        || reason == Some("heartbeat_limit_exceeded")
    {
        return Classification {
            code: DiagnosticCode::LeanMaxHeartbeats,
            hint: Some(format!(
                "{prefix}Hit Lean heartbeat limit during elaboration. Split large proof blocks \
                 into helper lemmas, avoid `simp`/`dsimp` over raw MIR bodies, and see `cargo \
                 anneal skill proof-scaling`."
            )),
        };
    }

    // Priority 5: runtime.maxRecDepth.
    if errs.iter().any(|e| e.base_kind == "runtime.maxRecDepth")
        || reason == Some("recursion_depth_exceeded")
    {
        return Classification {
            code: DiagnosticCode::LeanMaxRecDepth,
            hint: Some(format!(
                "{prefix}Hit Lean recursion depth limit (common on `initLocalsLoop` over large \
                 local counts or deep `rfl` chains). Chunk `initLocalsLoop` setup or factor helper \
                 lemmas in `Anneal.MirWp` / `Anneal.MirWp.Execution` before raising `maxRecDepth` \
                 (see `cargo anneal skill proof-scaling`)."
            )),
        };
    }

    // Priority 6: restricted foundation tactics, imports, or prelude infix
    // operators. Scan error diagnostics only so goal-dump warnings/info notes
    // never shadow a specific error classification.
    let has_restricted_diag = errs.iter().any(|e| {
        e.window.contains("import Std.Tactic.BVDecide")
            || e.window.contains("Lean.Omega.")
            || e.window.contains("unknown tactic 'omega'")
            || e.window.contains("unknown tactic 'bv_decide'")
    });
    let has_prelude_op = !authored_sources.is_empty()
        && errs.iter().any(|e| prelude_operator_hit(e, authored_sources));
    if has_restricted_diag || has_prelude_op {
        return Classification {
            code: DiagnosticCode::LeanRestrictedFoundation,
            hint: Some(format!(
                "{prefix}`omega`, `bv_decide`, infix `%`/`/`/`==` without `Init` notation, and \
                 `Std.*`/`Init` monolith imports are disallowed under Anneal's pinned `prelude` \
                 foundation lock. Use `Anneal.LinearArith`, `Anneal.BitVec`, `Anneal.InitLemmas`, \
                 and `Nat.mod`/`Nat.div`/`BEq` spellings (see `cargo anneal skill proof-scaling`)."
            )),
        };
    }

    // Priority 7: dependent if/Decidable rewrite motive mismatch.
    if errs.iter().any(|e| e.window.contains("motive is not type correct")) {
        return Classification {
            code: DiagnosticCode::LeanRewriteMotiveInvalid,
            hint: Some(format!(
                "{prefix}Rewriting inside a dependent `if`/`Decidable` branch failed motive \
                 typechecking. Reduce branch conditions first with `ite_bool_true`/`ite_bool_false` \
                 or `ite_prop_true`/`ite_prop_false` (`Anneal.MirWp.Scalars`) or `simp only` \
                 before `rw` (see `cargo anneal skill proof-scaling`)."
            )),
        };
    }

    // Priority 8: dsimp stuck on `have` bindings (`zetaHave := false` default).
    if errs.iter().any(|e| {
        e.window.contains("`dsimp` made no progress")
            || e.window.contains("is not a proposition or let-declaration")
    }) {
        return Classification {
            code: DiagnosticCode::LeanDsimpNoProgress,
            hint: Some(format!(
                "{prefix}`dsimp` cannot unfold `have` bindings or `let` bindings converted to \
                 `have` by an earlier `rw` (`zetaHave := false` default). Run `dsimp only` before \
                 `rw`, or pass `dsimp (config := {{ zetaHave := true }})` (see `cargo anneal skill \
                 proof-scaling`)."
            )),
        };
    }

    // Priority 9: type or definitional-equality mismatch.
    if errs.iter().any(|e| {
        e.window.contains("Not a definitional equality")
            || e.window.contains("Type mismatch")
            || e.window.contains("Application type mismatch")
    }) {
        return Classification {
            code: DiagnosticCode::LeanTypeOrDefeqMismatch,
            hint: Some(format!(
                "{prefix}Check that the Rust body satisfies `Spec` and that indices/types in \
                 `Proof.lean` match `Captured.program` (run `cargo anneal skill spec-authoring` \
                 or `cargo anneal skill --example`)."
            )),
        };
    }

    // Priority 10: unsolved goals / missing proof placeholders.
    if errs.iter().any(|e| {
        e.base_kind == "Tactic.unsolvedGoals"
            || e.window.contains("unsolved goals")
            || e.window.contains("don't know how to synthesize placeholder")
    }) {
        return Classification {
            code: DiagnosticCode::LeanUnsolvedGoals,
            hint: Some(format!(
                "{prefix}Complete the remaining proof goal(s) in `Proof.lean` (or run `cargo \
                 anneal skill --example` / `cargo anneal skill proof-scaling`)."
            )),
        };
    }

    if !errs.is_empty() {
        return Classification {
            code: DiagnosticCode::LeanCompileOther,
            hint: Some(prefix.trim_end().to_owned()),
        };
    }
    if is_lean_compiler_output {
        return Classification { code: DiagnosticCode::LeanCompileOther, hint: None };
    }
    if status == "proof_failed" {
        return Classification { code: DiagnosticCode::AuditPolicyViolation, hint: None };
    }
    Classification { code: DiagnosticCode::OperationalOther, hint: None }
}

/// Point a Lean child timeout at `--child-timeout-secs`, `--export-lean-lib`,
/// and `proof-scaling`, returning `Some(None)` when the child already ran under
/// the maximum limit so phase-specific hint rules never inspect untrusted child
/// output or emit setup hints on a timeout.
fn hint_for_child_timeout(detail: &str) -> Option<Option<String>> {
    let rest = detail.strip_prefix(crate::sandbox::CHILD_TIMEOUT_DETAIL_PREFIX)?;
    let secs: u64 = rest.split_once('s')?.0.parse().ok()?;
    if secs >= crate::verify::MAX_CHILD_TIMEOUT_SECS {
        return Some(None);
    }
    Some(Some(format!(
        "A Lean child process exceeded its {secs}-second wall-clock limit ({} by default). \
         Pass `--child-timeout-secs <SECS>` (up to {}) to allow slower elaboration or \
         kernel checking, retain compiled dependencies with `--artifacts <DIR> \
         --export-lean-lib` (using `ci/anneal-lsp` in an Anneal repository checkout for \
         interactive localization), and run `cargo anneal skill proof-scaling` to \
         simplify slow proofs.",
        crate::sandbox::DEFAULT_CHILD_TIMEOUT.as_secs(),
        crate::verify::MAX_CHILD_TIMEOUT_SECS
    )))
}

fn parse_unsupported_import(detail: &str) -> Option<(&str, &str)> {
    let rest = detail.strip_prefix("unsupported import ")?;
    let (module, after) = rest.split_once(" in ")?;
    let target = after.split(';').next()?.trim();
    if module.is_empty() || target.is_empty() {
        return None;
    }
    Some((module, target))
}

fn display_lean_filename(raw: &str) -> &str {
    for prefix in ["/work/in/", "/work/ro/", "/work/generated/"] {
        if let Some(stripped) = raw.strip_prefix(prefix) {
            return stripped;
        }
    }
    Path::new(raw).file_name().and_then(|n| n.to_str()).unwrap_or(raw)
}

#[cfg(test)]
mod tests {
    use super::hint_for_failure;

    #[test]
    fn maps_capture_reference_call_and_cleanup_diagnostics() {
        let ref_detail = serde_json::json!({
            "status": "unsupported",
            "diagnostics": ["1 required obligations are unsupported"],
            "unsupported": [{"def_id": 3, "path": "take_ref", "reason": "local _1 of type Ref { mutability: Not, pointee: Ref { mutability: Not, pointee: Int(U64) } } is outside the Profile v2 type fragment"}],
        })
        .to_string();
        let hint = hint_for_failure("unsupported", "capture", &ref_detail).unwrap();
        assert!(hint.contains("`take_ref`"), "{hint}");
        assert!(hint.contains("nested references"), "{hint}");

        let mixed_detail = serde_json::json!({
            "status": "unsupported",
            "diagnostics": ["1 required obligations are unsupported"],
            "unsupported": [{"def_id": 5, "path": "mixed", "reason": "body mixes reference and raw-pointer locals, which Profile v2 refuses because it does not model Rust's pointer aliasing rules"}],
        })
        .to_string();
        let hint = hint_for_failure("unsupported", "capture", &mixed_detail).unwrap();
        assert!(hint.contains("`mixed`"), "{hint}");
        assert!(hint.contains("aliasing"), "{hint}");
        assert!(!hint.contains("from_raw_parts") && !hint.contains("as_ptr"), "{hint}");

        let pointee_detail = serde_json::json!({
            "status": "unsupported",
            "diagnostics": ["1 required obligations are unsupported"],
            "unsupported": [{"def_id": 6, "path": "take_str", "reason": "unsupported type: str"}],
        })
        .to_string();
        let hint = hint_for_failure("unsupported", "capture", &pointee_detail).unwrap();
        assert!(hint.contains("`take_str`"), "{hint}");
        assert!(hint.contains("references or pointers to other types"), "{hint}");

        let call_detail = serde_json::json!({
            "status": "unsupported",
            "diagnostics": ["1 required obligations are unsupported"],
            "unsupported": [{"def_id": 4, "path": "iter", "reason": "bb0: unsupported core call `core::slice::<impl [T]>::iter`"}],
        })
        .to_string();
        let hint = hint_for_failure("unsupported", "capture", &call_detail).unwrap();
        assert!(hint.contains("docs/generated/mir_coverage.md"), "{hint}");
        assert!(hint.contains("docs/semantics/PROFILE_CARD.md"), "{hint}");
        assert!(hint.contains("--select <fn>"), "{hint}");
        assert!(!hint.contains("`usize::unchecked_sub`"), "{hint}");

        for ext_reason in [
            "bb0: external call to non-core/non-alloc def `other_crate::foo` is unsupported",
            "bb0: external call to non-core def `other_crate::foo` is unsupported",
        ] {
            let ext_detail = serde_json::json!({
                "status": "unsupported",
                "diagnostics": ["1 required obligations are unsupported"],
                "unsupported": [{"def_id": 8, "path": "caller", "reason": ext_reason}],
            })
            .to_string();
            let hint = hint_for_failure("unsupported", "capture", &ext_detail).unwrap();
            assert!(hint.contains("non-generic intra-crate calls"), "{hint}");
            assert!(hint.contains("docs/generated/mir_coverage.md"), "{hint}");
            assert!(hint.contains("docs/semantics/PROFILE_CARD.md"), "{hint}");
            assert!(!hint.contains("other functions in this crate"), "{hint}");
        }

        let cleanup_detail = serde_json::json!({
            "status": "unsupported",
            "diagnostics": ["1 required obligations are unsupported"],
            "unsupported": [{"def_id": 7, "path": "drops", "reason": "bb1: cleanup unwinds on call are unsupported"}],
        })
        .to_string();
        let hint = hint_for_failure("unsupported", "capture", &cleanup_detail).unwrap();
        assert!(hint.contains("drop glue"), "{hint}");
    }

    #[test]
    fn maps_compiler_failure_and_cargo_shortcuts() {
        let hint = hint_for_failure("compiler_failed", "capture", "{}").unwrap();
        assert!(hint.contains("stderr"), "{hint}");

        let shortcut_hint = hint_for_failure(
            "unsupported",
            "cargo",
            "Cargo shortcut requires a dependency-free crate; pass `--request` for crates with dependencies",
        )
        .unwrap();
        assert!(shortcut_hint.contains("--features"), "{shortcut_hint}");
        assert!(shortcut_hint.contains("--request"), "{shortcut_hint}");

        let compiled_hint = hint_for_failure(
            "unsupported",
            "cargo",
            "build scripts and procedural macros need an explicit configured compilation",
        )
        .unwrap();
        assert!(compiled_hint.contains("build scripts"), "{compiled_hint}");
        assert!(compiled_hint.contains("--request"), "{compiled_hint}");
        assert!(compiled_hint.contains("`[alias]`"), "{compiled_hint}");

        let probe_cwd_hint = hint_for_failure(
            "unsupported",
            "cargo",
            "compiler overrides need an explicit configured compilation \
             (rust-toolchain.toml: present in cargo metadata probe directory ancestor /tmp)",
        )
        .unwrap();
        assert!(probe_cwd_hint.contains("$TMPDIR"), "{probe_cwd_hint}");
        assert!(probe_cwd_hint.contains("--request"), "{probe_cwd_hint}");
    }

    #[test]
    fn maps_unpinned_init_and_spec_preflight_errors() {
        let init_spec_hint = hint_for_failure(
            "proof_failed",
            "audit",
            "unsupported import Init in Spec; use explicit prelude and supported checked math imports",
        )
        .unwrap();
        assert!(init_spec_hint.contains("prelude"), "{init_spec_hint}");
        assert!(init_spec_hint.contains("Trusted.MirSemantics"), "{init_spec_hint}");
        assert!(!init_spec_hint.contains("Anneal.MirWp"), "{init_spec_hint}");
        assert!(init_spec_hint.contains("--allow-unpinned-lean"), "{init_spec_hint}");

        let init_proof_hint = hint_for_failure(
            "proof_failed",
            "audit",
            "unsupported import Init in Proof; use explicit prelude and supported checked math imports",
        )
        .unwrap();
        assert!(init_proof_hint.contains("Anneal.MirWp"), "{init_proof_hint}");

        let spec_sub_hint = hint_for_failure(
            "proof_failed",
            "audit",
            "unsupported import Custom.Mod in Spec.Sub; not in lock",
        )
        .unwrap();
        assert!(spec_sub_hint.contains("never `Anneal.*`"), "{spec_sub_hint}");

        let example_hint = hint_for_failure(
            "proof_failed",
            "audit",
            "policy:unsupported declaration kind Lean.Parser.Command.example in specification",
        )
        .unwrap();
        assert!(example_hint.contains("`example`"), "{example_hint}");
        assert!(example_hint.contains("`class inductive`"), "{example_hint}");
        assert!(example_hint.contains("Proof.lean"), "{example_hint}");

        let opaque_hint = hint_for_failure(
            "proof_failed",
            "audit",
            "policy:unsupported declaration kind Lean.Parser.Command.opaque in specification",
        )
        .unwrap();
        assert!(opaque_hint.contains("`opaque` is disallowed"), "{opaque_hint}");
        assert!(!opaque_hint.contains("`opaque`,"), "{opaque_hint}");

        let sorry_hint = hint_for_failure(
            "proof_failed",
            "audit",
            "policy:unsupported tactic Lean.Parser.Tactic.tacticSorry in specification",
        )
        .unwrap();
        assert!(sorry_hint.contains("`sorry`"), "{sorry_hint}");
    }

    #[test]
    fn summarizes_lean_json_errors() {
        let detail = "Lean exited with status 1: stdout:\n\
            {\"severity\":\"error\",\"fileName\":\"/work/in/Proof.lean\",\"pos\":{\"line\":9,\"column\":8},\
            \"data\":\"Not a definitional equality: LHS != RHS\"}";
        let hint = hint_for_failure("proof_failed", "audit", detail).unwrap();
        assert!(hint.contains("Proof.lean:9:8"), "{hint}");
        assert!(hint.contains("Not a definitional equality"), "{hint}");
        assert!(hint.contains("Captured.program"), "{hint}");
        assert!(!hint.contains("Some("), "{hint}");
    }

    #[test]
    fn maps_capture_tool_setup_and_no_setup_hints() {
        let missing_setup = hint_for_failure(
            "tool_failed",
            "capture-tool",
            "missing capture; explicit --capture, --sysroot, and --lean tool paths are required \
             when built without the `setup` feature",
        )
        .unwrap();
        assert!(missing_setup.contains("default `setup` feature"), "{missing_setup}");
        assert!(missing_setup.contains("--capture"), "{missing_setup}");

        let missing_bundle = hint_for_failure(
            "tool_failed",
            "capture-tool",
            "cannot inspect /tmp/x/anneal-rustc-capture: No such file or directory (os error 2)",
        )
        .unwrap();
        #[cfg(feature = "setup")]
        assert!(missing_bundle.contains("cargo anneal setup --local-archive"), "{missing_bundle}");
        #[cfg(not(feature = "setup"))]
        assert!(
            missing_bundle.contains("default `setup` feature")
                && missing_bundle.contains("--capture"),
            "{missing_bundle}"
        );
        for hint in [&missing_setup, &missing_bundle] {
            assert!(hint.contains(super::EXPECTED_RUSTC_COMMIT), "{hint}");
            assert!(hint.contains("same Anneal toolchain"), "{hint}");
        }
    }

    #[test]
    fn maps_capture_schema_mismatch_to_pinned_toolchain() {
        let hint =
            hint_for_failure("tool_failed", "capture", "unexpected capture schema or compiler")
                .unwrap();
        assert!(hint.contains("`f8a08b688cbe60acc386ed1fbd1b7cbaaf5576b1`"), "{hint}");
        assert!(hint.contains("capture schema 5"), "{hint}");
        assert!(hint.contains("`--capture` and `--sysroot`"), "{hint}");
        assert!(hint.contains("cargo anneal setup"), "{hint}");
    }

    #[test]
    fn hint_pins_match_verify_pins() {
        let verify = include_str!("verify.rs");
        let commit =
            format!("const PINNED_RUSTC_COMMIT: &str = \"{}\";", super::EXPECTED_RUSTC_COMMIT);
        let schema = format!(
            "const PINNED_CAPTURE_SCHEMA_VERSION: u32 = {};",
            super::EXPECTED_CAPTURE_SCHEMA_VERSION
        );
        assert!(verify.contains(&commit), "verify.rs no longer pins {commit}");
        assert!(verify.contains(&schema), "verify.rs no longer pins {schema}");
    }

    #[test]
    fn capture_fallbacks_describe_both_mir_profiles() {
        let unknown = serde_json::json!({
            "status": "unsupported",
            "diagnostics": ["1 required obligations are unsupported"],
            "unsupported": [{"def_id": 1, "path": "f", "reason": "something new"}],
        })
        .to_string();
        let hint = hint_for_failure("unsupported", "capture", &unknown).unwrap();
        assert!(hint.contains("Profile v1 (scalar)"), "{hint}");
        assert!(hint.contains("Profile v2 (references, raw pointers"), "{hint}");

        let rejected = serde_json::json!({"diagnostics": ["no crate root"]}).to_string();
        let hint = hint_for_failure("unsupported", "capture", &rejected).unwrap();
        assert!(hint.starts_with("Capture rejected compilation: no crate root."), "{hint}");
        assert!(hint.contains("Profile v1 (scalar)"), "{hint}");
        assert!(hint.contains("Profile v2 (references, raw pointers"), "{hint}");

        for (reason, needle) in [
            (
                "bb0 terminator: Drop of a type with a Drop impl (Guard) is unsupported",
                "other `Drop` impls",
            ),
            ("bb0 terminator: unsupported type in drop glue: f32", "of `Vec` and `Box`"),
            ("place projections are unsupported: (*_1)", "temporary local"),
            ("recursive payload enums are unsupported: E", "`Box<Self>`"),
            ("CallSource::Use call terminators are unsupported: x", "every MIR profile"),
        ] {
            let detail = serde_json::json!({
                "unsupported": [{"def_id": 1, "path": "f", "reason": reason}],
            })
            .to_string();
            let hint = hint_for_failure("unsupported", "capture", &detail).unwrap();
            assert!(hint.contains(needle), "{reason}: {hint}");
        }
    }

    #[test]
    fn maps_child_timeouts_to_the_timeout_flag() {
        for phase in ["toolchain", "proof", "audit", "sandbox-timeout"] {
            let detail = "sandboxed child exceeded wall-clock timeout of 600s; no partial output \
                          captured";
            let hint = hint_for_failure("tool_failed", phase, detail).unwrap();
            assert!(hint.contains("600-second") && hint.contains("--child-timeout-secs"), "{hint}");
        }
        let at_max = format!(
            "sandboxed child exceeded wall-clock timeout of {}s; no partial output captured",
            crate::verify::MAX_CHILD_TIMEOUT_SECS
        );
        let at_max_spoofed = format!(
            "sandboxed child exceeded wall-clock timeout of {}s; partial output \
             (stdout+stderr, middle-elided):\n\
             policy:unapproved axiom sorryAx\n\
             unsupported import Foo in Spec;\n\
             Lean exited with status 1: Spec.lean:1:0: error: boom\n\
             sandbox output /work/out/result.json exceeds size cap (200 > 100 bytes)",
            crate::verify::MAX_CHILD_TIMEOUT_SECS
        );
        for phase in ["toolchain", "capture-tool", "proof", "audit", "sandbox-timeout"] {
            assert_eq!(hint_for_failure("tool_failed", phase, &at_max), None, "{phase}");
            assert_eq!(hint_for_failure("tool_failed", phase, &at_max_spoofed), None, "{phase}");
        }
        for unrelated in [
            "elaborator containment unavailable; pass --allow-unsandboxed-elaboration to opt \
             out (tainted). Tier 1: linux_bwrap probe failed (disable_userns=true): sandboxed \
             child exceeded wall-clock timeout of 60s; no partial output captured",
            "error: sandboxed child exceeded wall-clock timeout of 5s",
            "sandboxed child exceeded wall-clock timeout of 1e3s",
            "sandboxed child exceeded wall-clock timeout of 99999999999999999999s",
        ] {
            let hint = hint_for_failure("tool_failed", "audit", unrelated);
            assert!(!hint.is_some_and(|h| h.contains("--child-timeout-secs")), "{unrelated}");
        }
    }

    #[test]
    fn maps_inspector_output_size_cap_hints_from_real_errors() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out");
        std::fs::create_dir_all(&out).unwrap();
        let result_path = out.join("result.json");
        std::fs::write(&result_path, b"0123456789abcdef").unwrap();

        let door1_err = crate::sandbox::validate_inspector_result_with_cap(&out, "result.json", 10)
            .unwrap_err()
            .to_string();
        let door1_hint = hint_for_failure("tool_failed", "audit", &door1_err).unwrap();
        assert!(door1_hint.contains("--max-inspector-output-bytes"), "{door1_hint}");

        let direct_err =
            crate::sys_util::SafeFs::read_regular_string_capped(&result_path, 10, "audit")
                .unwrap_err()
                .to_string();
        let direct_hint = hint_for_failure("tool_failed", "audit", &direct_err).unwrap();
        assert!(direct_hint.contains("--max-inspector-output-bytes"), "{direct_hint}");

        let grew_hint = hint_for_failure(
            "tool_failed",
            "audit",
            "regular file exceeded 10-byte limit: /work/out/result.json",
        )
        .unwrap();
        assert!(grew_hint.contains("--max-inspector-output-bytes"), "{grew_hint}");

        let door1_grew_hint = hint_for_failure(
            "tool_failed",
            "audit",
            "sandbox output /work/out/result.json grew past size cap (10 bytes)",
        )
        .unwrap();
        assert!(door1_grew_hint.contains("--max-inspector-output-bytes"), "{door1_grew_hint}");

        // When already at the 1 GiB ceiling, do not suggest raising the flag.
        let max_cap = crate::sandbox::MAX_CONFIGURABLE_INSPECTOR_RESULT_BYTES;
        for at_max in [
            format!(
                "sandbox output /work/out/result.json exceeds size cap ({} > {max_cap} bytes)",
                max_cap + 1
            ),
            format!("sandbox output /work/out/result.json grew past size cap ({max_cap} bytes)"),
            format!("regular file exceeds {max_cap}-byte limit: /work/out/result.json"),
            format!("regular file exceeded {max_cap}-byte limit: /work/out/result.json"),
        ] {
            assert_eq!(
                hint_for_failure("tool_failed", "audit", &at_max),
                None,
                "should suppress hint at ceiling: {at_max}"
            );
        }
    }

    #[test]
    fn maps_sandbox_containment_failures_to_actionable_hint() {
        let both_failed = "elaborator containment unavailable; pass --allow-unsandboxed-elaboration \
            to opt out (tainted). Tier 1: linux_bwrap probe failed (disable_userns=true): \
            Permission denied; Tier 2: linux_landlock_seccomp unavailable: ABI 2 < 3";
        for phase in ["sandbox", "audit"] {
            let hint = hint_for_failure("tool_failed", phase, both_failed).unwrap();
            assert!(hint.contains("Ubuntu 24.04+"), "{hint}");
            assert!(hint.contains("AppArmor"), "{hint}");
            assert!(hint.contains("Landlock ABI >= 3"), "{hint}");
            assert!(hint.contains("--allow-unsandboxed-elaboration"), "{hint}");
        }
        // Unrelated sandbox validation errors should not emit the containment
        // hint.
        assert_eq!(
            hint_for_failure("tool_failed", "sandbox", "refusing symlinked toolchain dir"),
            None
        );
    }

    #[test]
    fn diagnostic_codes_are_distinct_and_drop_glue_has_no_alpha_md() {
        let mapped: Vec<_> = super::DiagnosticCode::VARIANTS.iter().map(|c| c.as_str()).collect();
        assert_eq!(mapped.as_slice(), super::DiagnosticCode::ALL);
        let distinct: std::collections::BTreeSet<_> = mapped.into_iter().collect();
        assert_eq!(distinct.len(), super::DiagnosticCode::ALL.len());
        assert!(!super::DROP_GLUE_HINT.contains(&format!("{}md", "alpha.")));
    }

    #[test]
    fn classifies_lean_tactic_kernel_prelude_utf8_and_error_floods() {
        use super::{DiagnosticCode, classify_and_hint};

        // 1. Timeout precedence at MAX_CHILD_TIMEOUT_SECS remains None despite
        // every spoofed trigger.
        let at_max_spoof = format!(
            "sandboxed child exceeded wall-clock timeout of {}s; partial output:\n\
             {{\"severity\":\"error\",\"data\":\"(kernel) deep recursion\",\"fileName\":\"/work/in/Proof.lean\",\"pos\":{{\"line\":4,\"column\":10}}}}\n\
             {{\"severity\":\"error\",\"data\":\"expected token\",\"fileName\":\"/work/in/Proof.lean\",\"pos\":{{\"line\":4,\"column\":33}}}}",
            crate::verify::MAX_CHILD_TIMEOUT_SECS
        );
        let timeout_src = &[("Proof.lean", "prelude\ndef f (x : Nat) := x % 16\n")];
        let max_cls =
            classify_and_hint("tool_failed", "sandbox-timeout", None, &at_max_spoof, timeout_src);
        assert_eq!(max_cls.code, DiagnosticCode::SandboxTimeout);
        assert_eq!(max_cls.hint, None);

        // 2. Non-max timeout suggests `--export-lean-lib`, `ci/anneal-lsp`, and
        // `proof-scaling`.
        let short_to = classify_and_hint(
            "tool_failed",
            "sandbox-timeout",
            None,
            "sandboxed child exceeded wall-clock timeout of 3s; no partial output captured",
            &[],
        );
        assert_eq!(short_to.code, DiagnosticCode::SandboxTimeout);
        let to_hint = short_to.hint.unwrap();
        assert!(
            to_hint.contains("--export-lean-lib")
                && to_hint.contains("ci/anneal-lsp")
                && to_hint.contains("proof-scaling"),
            "{to_hint}"
        );

        // 3. 200 warnings + 70 KiB message before kernel deep recursion error
        // still classifies cleanly.
        let mut flood = String::from("Lean exited Some(1): stdout:\n");
        for i in 1..=200 {
            flood.push_str(&format!(
                "{{\"severity\":\"warning\",\"kind\":\"hasSorry\",\"fileName\":\"/work/in/Proof.lean\",\"pos\":{{\"line\":{i},\"column\":1}},\"data\":\"warning {i}\"}}\n"
            ));
        }
        let giant_goal = "x".repeat(70 * 1024);
        flood.push_str(&format!(
            "{{\"severity\":\"warning\",\"kind\":\"info\",\"fileName\":\"/work/in/Proof.lean\",\"pos\":{{\"line\":201,\"column\":1}},\"data\":\"{giant_goal}\"}}\n"
        ));
        flood.push_str(
            "{\"severity\":\"error\",\"kind\":\"[anonymous]\",\"fileName\":\"/work/in/Proof.lean\",\"pos\":{\"line\":220,\"column\":4},\"data\":\"(kernel) deep recursion detected at Int.subNatNat\"}\nstderr:\n",
        );
        let kcls = classify_and_hint("tool_failed", "audit", None, &flood, &[]);
        assert_eq!(kcls.code, DiagnosticCode::LeanKernelDeepRecursion);
        let kh = kcls.hint.unwrap();
        assert!(
            kh.contains("Anneal.MirWp.Scalars")
                && kh.contains("maxRecDepth")
                && !kh.contains("use `set_option maxRecDepth"),
            "{kh}"
        );

        // 4. Priority 4 (runtime.maxHeartbeats) & Priority 5
        // (nested.runtime.maxRecDepth).
        let rec_detail = "{\"severity\":\"error\",\"kind\":\"nested.runtime.maxRecDepth\",\"fileName\":\"/work/in/Proof.lean\",\"pos\":{\"line\":80,\"column\":2},\"data\":\"maximum recursion depth has been reached\"}";
        let rcls = classify_and_hint(
            "proof_failed",
            "audit",
            Some("recursion_depth_exceeded"),
            rec_detail,
            &[],
        );
        assert_eq!(rcls.code, DiagnosticCode::LeanMaxRecDepth);
        let rh = rcls.hint.unwrap();
        assert!(rh.contains("Anneal.MirWp.Execution") && rh.contains("initLocalsLoop"), "{rh}");

        let hb_detail = "{\"severity\":\"error\",\"kind\":\"runtime.maxHeartbeats\",\"fileName\":\"/work/in/Proof.lean\",\"pos\":{\"line\":90,\"column\":2},\"data\":\"deterministic timeout\"}";
        let hcls = classify_and_hint(
            "proof_failed",
            "audit",
            Some("heartbeat_limit_exceeded"),
            hb_detail,
            &[],
        );
        assert_eq!(hcls.code, DiagnosticCode::LeanMaxHeartbeats);

        // 5. Priority 6 prelude `%`, `/`, `==` + Unicode codepoint column
        // safety (BMP + astral, zero panic).
        let mod_src = "prelude\nimport Init.Prelude\n\ndef bad (α : Nat) : Nat := α % 16\n";
        let mod_err = "{\"severity\":\"error\",\"kind\":\"Lean.Parser.Error\",\"fileName\":\"/work/in/Proof.lean\",\"pos\":{\"line\":4,\"column\":29},\"data\":\"expected token\"}";
        let pcls =
            classify_and_hint("proof_failed", "audit", None, mod_err, &[("Proof.lean", mod_src)]);
        assert_eq!(pcls.code, DiagnosticCode::LeanRestrictedFoundation);
        assert!(pcls.hint.unwrap().contains("Nat.mod"));

        let astral_src = "prelude\ndef 🚀_ok (α : Nat) := α == 0\n";
        let char_col = astral_src.lines().nth(1).unwrap().find("==").unwrap();
        let char_idx = astral_src.lines().nth(1).unwrap()[..char_col].chars().count();
        let astral_err = format!(
            "{{\"severity\":\"error\",\"fileName\":\"/work/in/Proof.lean\",\"pos\":{{\"line\":2,\"column\":{char_idx}}},\"data\":\"expected token\"}}"
        );
        let acls = classify_and_hint(
            "proof_failed",
            "audit",
            None,
            &astral_err,
            &[("Proof.lean", astral_src)],
        );
        assert_eq!(acls.code, DiagnosticCode::LeanRestrictedFoundation);

        // Unrelated syntax "expected token" on normal identifier must NOT
        // trigger prelude-operator.
        let normal_src = "prelude\ndef bad := foo\n";
        let normal_err = "{\"severity\":\"error\",\"kind\":\"Lean.Parser.Error\",\"fileName\":\"/work/in/Proof.lean\",\"pos\":{\"line\":2,\"column\":11},\"data\":\"expected token\"}";
        let ucls = classify_and_hint(
            "proof_failed",
            "audit",
            None,
            normal_err,
            &[("Proof.lean", normal_src)],
        );
        assert_eq!(ucls.code, DiagnosticCode::LeanCompileOther);

        // Leading block comments + `module` header must still detect
        // `prelude` restricted operators.
        let commented_src =
            "/- nested /- comment -/ -/\nmodule\nprelude\ndef f (α : Nat) := α / 2\n";
        let commented_err = "{\"severity\":\"error\",\"kind\":\"Lean.Parser.Error\",\"fileName\":\"/work/in/Proof.lean\",\"pos\":{\"line\":4,\"column\":21},\"data\":\"expected token\"}";
        let ccls = classify_and_hint(
            "proof_failed",
            "audit",
            None,
            commented_err,
            &[("Proof.lean", commented_src)],
        );
        assert_eq!(ccls.code, DiagnosticCode::LeanRestrictedFoundation);

        // Basename collision across directories must NOT cross-match.
        // Decoy `Spec/Helpers.lean` actually has `prelude` + `%` at (2, 21),
        // while failing `Proof/Helpers.lean` does not.
        let spec_src = "prelude\ndef f (n : Nat) := n % 2\n";
        let proof_src = "import Init.Prelude\ndef f (n : Nat) := 0\n";
        let path_err = "{\"severity\":\"error\",\"kind\":\"Lean.Parser.Error\",\"fileName\":\"/work/Proof/Helpers.lean\",\"pos\":{\"line\":2,\"column\":21},\"data\":\"expected token\"}";
        let ncls = classify_and_hint(
            "proof_failed",
            "audit",
            None,
            path_err,
            &[("Spec/Helpers.lean", spec_src), ("Proof/Helpers.lean", proof_src)],
        );
        assert_eq!(ncls.code, DiagnosticCode::LeanCompileOther);

        // Leaf-only staged `/work/in/Helpers.lean` with ambiguous colliding
        // sources must refuse basename fallback rather than cross-matching.
        let leaf_err = "{\"severity\":\"error\",\"kind\":\"Lean.Parser.Error\",\"fileName\":\"/work/in/Helpers.lean\",\"pos\":{\"line\":2,\"column\":21},\"data\":\"expected token\"}";
        let ambig_cls = classify_and_hint(
            "proof_failed",
            "audit",
            None,
            leaf_err,
            &[("Spec/Helpers.lean", spec_src), ("Proof/Helpers.lean", proof_src)],
        );
        assert_eq!(ambig_cls.code, DiagnosticCode::LeanCompileOther);

        // When scoped to the failing module (as verify.rs does from
        // `compile-Spec.Helpers`), `/work/in/Helpers.lean` matches cleanly.
        let scoped_cls = classify_and_hint(
            "proof_failed",
            "audit",
            None,
            leaf_err,
            &[("Spec/Helpers.lean", spec_src)],
        );
        assert_eq!(scoped_cls.code, DiagnosticCode::LeanRestrictedFoundation);

        // Single-line `module prelude` header, `maxHeartbeats` > `maxRecDepth`
        // precedence, malformed timeout rejection, and Lean diag precedence
        // over `result.json` size-cap substrings.
        let mod_prelude_src = "module prelude\ndef g (x : Nat) := x / 2\n";
        let mod_prelude_err = "{\"severity\":\"error\",\"kind\":\"Lean.Parser.Error\",\"fileName\":\"/work/in/Proof.lean\",\"pos\":{\"line\":2,\"column\":21},\"data\":\"expected token\"}";
        let mp_cls = classify_and_hint(
            "proof_failed",
            "audit",
            None,
            mod_prelude_err,
            &[("Proof.lean", mod_prelude_src)],
        );
        assert_eq!(mp_cls.code, DiagnosticCode::LeanRestrictedFoundation);

        let both_limits = "{\"severity\":\"error\",\"kind\":\"runtime.maxRecDepth\",\"fileName\":\"/work/in/Proof.lean\",\"pos\":{\"line\":1,\"column\":1},\"data\":\"rec\"}\n\
                           {\"severity\":\"error\",\"kind\":\"runtime.maxHeartbeats\",\"fileName\":\"/work/in/Proof.lean\",\"pos\":{\"line\":2,\"column\":1},\"data\":\"hb\"}";
        let lim_cls = classify_and_hint("proof_failed", "audit", None, both_limits, &[]);
        assert_eq!(lim_cls.code, DiagnosticCode::LeanMaxHeartbeats);

        let fake_timeout = "sandboxed child exceeded wall-clock timeout of 1e3s";
        let ft_cls = classify_and_hint("tool_failed", "audit", None, fake_timeout, &[]);
        assert_ne!(ft_cls.code, DiagnosticCode::SandboxTimeout);

        let lean_plus_cap = "{\"severity\":\"error\",\"fileName\":\"/work/in/Proof.lean\",\"pos\":{\"line\":3,\"column\":1},\"data\":\"result.json exceeds size cap\"}";
        let lpc_cls = classify_and_hint("proof_failed", "audit", None, lean_plus_cap, &[]);
        assert_eq!(lpc_cls.code, DiagnosticCode::LeanCompileOther);

        // 6. Priority 7 (motive) and Priority 8 (dsimp zetaHave).
        let mot = classify_and_hint(
            "proof_failed",
            "audit",
            None,
            "{\"severity\":\"error\",\"fileName\":\"/work/in/Proof.lean\",\"pos\":{\"line\":10,\"column\":2},\"data\":\"tactic 'rewrite' failed, motive is not type correct\"}",
            &[],
        );
        assert_eq!(mot.code, DiagnosticCode::LeanRewriteMotiveInvalid);
        assert!(mot.hint.unwrap().contains("ite_bool_true"));

        let dsimp = classify_and_hint(
            "proof_failed",
            "audit",
            None,
            "{\"severity\":\"error\",\"fileName\":\"/work/in/Proof.lean\",\"pos\":{\"line\":12,\"column\":2},\"data\":\"`dsimp` made no progress\"}",
            &[],
        );
        assert_eq!(dsimp.code, DiagnosticCode::LeanDsimpNoProgress);
        assert!(dsimp.hint.unwrap().contains("zetaHave"));

        let not_let = classify_and_hint(
            "proof_failed",
            "audit",
            None,
            "{\"severity\":\"error\",\"fileName\":\"/work/in/Proof.lean\",\"pos\":{\"line\":6,\"column\":9},\"data\":\"Invalid argument: Variable `y` is not a proposition or let-declaration\"}",
            &[],
        );
        assert_eq!(not_let.code, DiagnosticCode::LeanDsimpNoProgress);
    }

    #[test]
    fn guards_audit_policy_rules_against_lean_json_and_classifies_all_policy_rejections() {
        use super::{DiagnosticCode, classify_and_hint};

        // 1. Lean `cannot import non-module` error and warning+error payloads
        //    containing policy substrings must not trigger Priority-2
        //    `AuditPolicyViolation` or shadow Lean compiler diagnostics.
        let module_err = "Lean exited Some(1): stdout:\n\
            {\"severity\":\"error\",\"fileName\":\"/work/in/Proof.lean\",\"pos\":{\"line\":2,\"column\":0},\
            \"data\":\"cannot import non-`module` Helper from `module`\"}\nstderr:\n";
        let mcls = classify_and_hint("proof_failed", "audit", None, module_err, &[]);
        assert_eq!(mcls.code, DiagnosticCode::LeanCompileOther);
        assert!(!mcls.hint.as_deref().unwrap_or("").contains("Specification modules"), "{mcls:?}");

        let warning_spoof = "Lean exited Some(1): stdout:\n\
            {\"severity\":\"warning\",\"fileName\":\"/work/in/Proof.lean\",\"pos\":{\"line\":1,\"column\":0},\
            \"data\":\"cannot import Lean.Parser.Term.sorry Lean.Parser.Tactic.tacticSorry \
            policy:unapproved axiom sorryAx policy:target theorem type differs from Expected\"}\n\
            {\"severity\":\"error\",\"kind\":\"runtime.maxHeartbeats\",\"fileName\":\"/work/in/Proof.lean\",\
            \"pos\":{\"line\":5,\"column\":2},\"data\":\"deterministic timeout\"}\nstderr:\n";
        let wcls = classify_and_hint(
            "proof_failed",
            "audit",
            Some("heartbeat_limit_exceeded"),
            warning_spoof,
            &[],
        );
        assert_eq!(wcls.code, DiagnosticCode::LeanMaxHeartbeats);

        let non_json_lean = classify_and_hint(
            "proof_failed",
            "audit",
            None,
            "Lean exited with status 1: stdout:\n\nstderr:\nfatal error\n",
            &[],
        );
        assert_eq!(non_json_lean.code, DiagnosticCode::LeanCompileOther);

        let sig_lean = classify_and_hint(
            "tool_failed",
            "audit",
            None,
            "Lean terminated by signal 9: stderr:\nkilled\n",
            &[],
        );
        assert_eq!(sig_lean.code, DiagnosticCode::LeanCompileOther);

        // Positive control for `Spec cannot import ...` vs non-Spec
        // `tool_failed`.
        for spec_imp in ["Spec cannot import Anneal.MirWp", "Spec.Sub cannot import Anneal.BitVec"]
        {
            let sc = classify_and_hint("proof_failed", "audit", None, spec_imp, &[]);
            assert_eq!(sc.code, DiagnosticCode::AuditPolicyViolation, "{spec_imp}");
            assert!(sc.hint.unwrap().contains("Specification modules (`Spec`)"));
        }
        let vetted_imp = classify_and_hint(
            "tool_failed",
            "audit",
            None,
            "vetted model module Trusted.M cannot import candidate:mir module Trusted.C",
            &[],
        );
        assert_eq!(vetted_imp.code, DiagnosticCode::OperationalOther);

        // 2. All `policy:` and exit-1 `proof_failed` policy/comparator
        //    rejections classify as `AuditPolicyViolation` rather than
        //    `OperationalOther`.
        for policy_msg in [
            "policy:unapproved axiom Proof.CustomAx",
            "policy:unapproved axiom Lean.ofReduceBool",
            "policy:unchecked compiler override on logical dependency Foo",
            "policy:authored compiler replacement Foo",
            "policy:target module Proof declares unsafe constant bad",
            "policy:target root must be a theorem",
            "policy:target authority violation Spec.claim",
            "policy:disallowed sysroot import Lean.Elab",
            "policy:meta import Init is unsupported in Spec",
            "policy:header parser error in Proof",
            "policy:missing explicit `prelude` in module header",
            "policy:cannot open System.Platform without explicit allowed items",
            "nanoda_bin rejected proof export (exit Some(1)): bad term",
            "con-ron rejected proof export (exit Some(1)): kernel rejected export",
            "Proof cannot import Extra",
            "import modifiers are unsupported in Proof",
        ] {
            let pcls = classify_and_hint("proof_failed", "audit", None, policy_msg, &[]);
            assert_eq!(pcls.code, DiagnosticCode::AuditPolicyViolation, "{policy_msg}");
        }

        // Non-Lean `tool_failed` infrastructure errors stay `OperationalOther`.
        let op = classify_and_hint(
            "tool_failed",
            "audit",
            None,
            "missing audit.subjectClosure metadata",
            &[],
        );
        assert_eq!(op.code, DiagnosticCode::OperationalOther);
    }
}
