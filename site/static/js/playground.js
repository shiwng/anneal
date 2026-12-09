// Copyright 2026 The Fuchsia Authors
//
// Licensed under a BSD-style license <LICENSE-BSD>, Apache License, Version 2.0
// <LICENSE-APACHE or https://www.apache.org/licenses/LICENSE-2.0>, or the MIT
// license <LICENSE-MIT or https://opensource.org/licenses/MIT>, at your option.
// This file may not be copied, modified, or distributed except according to
// those terms.

import "./specimen-runtime.js";
import { getAnnealRuntime } from "./anneal-runtime.js";

// Curated Workbench examples (7 focused Rust/Spec/Lean starting points)
const WORKBENCH_EXAMPLES = [
  {
    key: "identity",
    label: "Identity function + spec (verified)",
    specimenId: "live-arbitrary-rust",
    presetId: "valid-identity",
  },
  {
    key: "safe-unsafe-wrapper",
    label: "Safe wrapper -> unsafe fn (verified)",
    specimenId: "play-safe-unsafe-wrapper",
    presetId: null,
  },
  {
    key: "constant-zero",
    label: "Constant zero + spec (verified)",
    specimenId: "live-arbitrary-rust",
    presetId: "valid-constant-zero",
  },
  {
    key: "broken-body",
    label: "Broken body (proof fails)",
    specimenId: "live-arbitrary-rust",
    presetId: "mutated-body",
  },
  {
    key: "mir-ub",
    label: "Unsafe unchecked_sub (UB caught)",
    specimenId: "live-arbitrary-rust",
    presetId: "mir-ub",
  },
  {
    key: "const-error",
    label: "Const eval error (E0080)",
    specimenId: "live-arbitrary-rust",
    presetId: "const-error",
  },
  {
    key: "lean-scratchpad",
    label: "Lean 4 scratchpad (pure Lean)",
    specimenId: "play-lean-scratchpad",
    presetId: null,
  },
];

// Curated Audit Artifact views (unifies Receipt v3, Receipt Diff, 2-Kernel Quorum, Soundness, and BYO paste)
const AUDIT_ITEMS = [
  {
    key: "byo",
    label: "Paste Your Own Receipt v3 or NDJSON Proof",
    specimenId: null,
    variantId: null,
  },
  {
    key: "receipt-v3",
    label: "Receipt v3 Trust Boundary (Clean vs. Assumed)",
    specimenId: "tour-02-three-ingredients",
    variantId: "clean",
  },
  {
    key: "receipt-diff",
    label: "Receipt v3 Diff (Detecting New Taint)",
    specimenId: "tour-02-three-ingredients",
    variantId: "pr_diff",
  },
  {
    key: "kernel-quorum",
    label: "2-Kernel Proof Quorum (Red-Team Attacks)",
    specimenId: "play-kernel-quorum",
    variantId: "clean",
  },
  {
    key: "soundness",
    label: "Safe-Rust Soundness Hole (MIR UB Demo)",
    specimenId: "rust-soundness-specimen",
    variantId: null,
  },
];

function parseHash() {
  const raw = (window.location.hash || "").replace(/^#/, "");
  const params = new URLSearchParams(raw);
  return {
    mode: params.get("mode") || "",
    s: params.get("s") || params.get("preset") || "",
    v: params.get("v") || "",
  };
}

function setHash(paramsObj) {
  const params = new URLSearchParams();
  for (const [k, val] of Object.entries(paramsObj)) {
    if (val) params.set(k, val);
  }
  const next = params.toString() ? `#${params.toString()}` : "";
  if (window.location.hash !== next) {
    history.replaceState(null, "", next || window.location.pathname);
  }
}

async function initPlayground() {
  const modeBtns = [...document.querySelectorAll("[data-play-mode]")];
  const wbPanel = document.getElementById("play-panel-workbench");
  const auditPanel = document.getElementById("play-panel-audit");
  const wbSelect = document.getElementById("play-example");
  const wbSpecimen = document.getElementById("play-specimen");
  const auditSelect = document.getElementById("play-audit-select");
  const auditByo = document.getElementById("play-audit-byo");
  const auditSpecimen = document.getElementById("play-audit-specimen");

  if (!wbSelect || !wbSpecimen || !auditSelect || !auditSpecimen) return;

  wbSelect.innerHTML = WORKBENCH_EXAMPLES.map(
    (ex) => `<option value="${ex.key}">${ex.label}</option>`
  ).join("");

  auditSelect.innerHTML = AUDIT_ITEMS.map(
    (item) => `<option value="${item.key}">${item.label}</option>`
  ).join("");

  let currentMode = "workbench";
  let loadedWbSpecimenId = null;

  function setMode(mode) {
    currentMode = mode === "audit" ? "audit" : "workbench";
    modeBtns.forEach((b) =>
      b.setAttribute(
        "aria-selected",
        b.getAttribute("data-play-mode") === currentMode ? "true" : "false"
      )
    );
    wbPanel.hidden = currentMode !== "workbench";
    auditPanel.hidden = currentMode !== "audit";
  }

  async function loadWorkbenchExample(exampleKey, updateUrl = false) {
    const ex = WORKBENCH_EXAMPLES.find((x) => x.key === exampleKey) || WORKBENCH_EXAMPLES[0];
    wbSelect.value = ex.key;
    if (updateUrl) {
      setHash({ s: ex.specimenId, v: ex.presetId && ex.presetId !== "valid-identity" ? ex.presetId : "" });
    }
    if (loadedWbSpecimenId === ex.specimenId && ex.presetId) {
      await wbSpecimen.applyRustPreset(ex.presetId);
    } else {
      loadedWbSpecimenId = ex.specimenId;
      await wbSpecimen.loadSpecimen(ex.specimenId, ex.presetId);
    }
  }

  async function loadAuditItem(auditKey, variantId = null, updateUrl = false) {
    const item = AUDIT_ITEMS.find((x) => x.key === auditKey) || AUDIT_ITEMS[0];
    auditSelect.value = item.key;
    if (!item.specimenId) {
      auditByo.hidden = false;
      auditSpecimen.hidden = true;
      if (updateUrl) setHash({ mode: "audit" });
      return;
    }
    auditByo.hidden = true;
    auditSpecimen.hidden = false;
    const effectiveVariant = variantId || item.variantId || null;
    if (updateUrl) setHash({ s: item.specimenId, v: effectiveVariant || "" });
    await auditSpecimen.loadSpecimen(item.specimenId, effectiveVariant);
  }

  async function applyHashRoute() {
    const { mode, s, v } = parseHash();
    if (mode === "audit" && !s) {
      setMode("audit");
      await loadAuditItem("byo", null, false);
      return;
    }
    if (s) {
      // Check curated Audit items first (supports /play/#s=rust-soundness-specimen etc.)
      const auditMatch =
        AUDIT_ITEMS.find((x) => x.specimenId === s && (!v || x.variantId === v)) ||
        AUDIT_ITEMS.find((x) => x.specimenId === s);
      if (auditMatch) {
        setMode("audit");
        await loadAuditItem(auditMatch.key, v || null, false);
        return;
      }
      // Check curated Workbench examples (supports /play/#s=live-arbitrary-rust&v=...)
      const wbMatch =
        WORKBENCH_EXAMPLES.find((x) => x.specimenId === s && (!v || x.presetId === v)) ||
        WORKBENCH_EXAMPLES.find((x) => x.specimenId === s);
      if (wbMatch) {
        setMode("workbench");
        await loadWorkbenchExample(wbMatch.key, false);
        return;
      }
      // Backward-compatible fallback for any other deep-linked specimen ID
      setMode("workbench");
      loadedWbSpecimenId = s;
      await wbSpecimen.loadSpecimen(s, v || null);
      return;
    }
    setMode("workbench");
    await loadWorkbenchExample(WORKBENCH_EXAMPLES[0].key, false);
  }

  modeBtns.forEach((btn) => {
    btn.addEventListener("click", async () => {
      const nextMode = btn.getAttribute("data-play-mode");
      if (nextMode === currentMode) return;
      setMode(nextMode);
      if (nextMode === "audit") {
        await loadAuditItem(auditSelect.value || "byo", null, true);
      } else {
        await loadWorkbenchExample(wbSelect.value || WORKBENCH_EXAMPLES[0].key, true);
      }
    });
  });

  wbSelect.addEventListener("change", async () => {
    await loadWorkbenchExample(wbSelect.value, true);
  });

  auditSelect.addEventListener("change", async () => {
    await loadAuditItem(auditSelect.value, null, true);
  });

  window.addEventListener("hashchange", async () => {
    await applyHashRoute();
  });

  // Bring-Your-Own Receipt / NDJSON verification inside Audit Artifact mode
  const byoInput = document.getElementById("byo-input");
  const byoOut = document.getElementById("byo-output");
  const byoReceiptBtn = document.getElementById("byo-inspect-receipt");
  const byoNdjsonBtn = document.getElementById("byo-check-ndjson");

  if (byoReceiptBtn && byoInput && byoOut) {
    byoReceiptBtn.addEventListener("click", async () => {
      byoOut.hidden = false;
      byoOut.textContent = "Validating Receipt Schema v3...";
      try {
        const res = await getAnnealRuntime().inspectReceipt(byoInput.value);
        byoOut.innerHTML = `<pre style="margin:0;white-space:pre-wrap;font-family:var(--mono);font-size:0.78rem">${JSON.stringify(res, null, 2)}</pre>`;
      } catch (e) {
        byoOut.textContent = `Error: ${e.message || e}`;
      }
    });
  }

  if (byoNdjsonBtn && byoInput && byoOut) {
    byoNdjsonBtn.addEventListener("click", async () => {
      byoOut.hidden = false;
      byoOut.textContent = "Running independent con-ron + nanoda quorum...";
      try {
        const res = await getAnnealRuntime().checkRawNdjson(byoInput.value);
        byoOut.innerHTML = `<pre style="margin:0;white-space:pre-wrap;font-family:var(--mono);font-size:0.78rem">${JSON.stringify(res, null, 2)}</pre>`;
      } catch (e) {
        byoOut.textContent = `Error: ${e.message || e}`;
      }
    });
  }

  await applyHashRoute();
}

initPlayground();
