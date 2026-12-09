// Copyright 2026 The Fuchsia Authors
//
// Licensed under a BSD-style license <LICENSE-BSD>, Apache License, Version 2.0
// <LICENSE-APACHE or https://www.apache.org/licenses/LICENSE-2.0>, or the MIT
// license <LICENSE-MIT or https://opensource.org/licenses/MIT>, at your option.
// This file may not be copied, modified, or distributed except according to
// those terms.

// Guided Tour controller (`/tour/<slug>/`).
// Implements ~40-line progressive soft-navigation between static Zola stop
// pages so AnnealRuntime and warm Tier-1/Tier-2 Workers (including the
// compiled 123 MiB Lean 4 Wasm module) survive stop transitions intact.

import "./specimen-runtime.js";

function markVisitedAndRefreshDots() {
  const specimenEl = document.getElementById("tour-specimen");
  const currentId = specimenEl ? specimenEl.getAttribute("specimen-id") : "";
  if (currentId) {
    try {
      const k = `anneal.tour.visited.${currentId}`;
      localStorage.setItem(k, "1");
    } catch {
      // ignore
    }
  }
  document.querySelectorAll(".tour-toc-drawer [data-specimen-id]").forEach((a) => {
    const sid = a.getAttribute("data-specimen-id");
    const dot = a.querySelector(".tour-dot");
    if (!dot || !sid) return;
    let solved = false;
    let visited = false;
    try {
      const raw = localStorage.getItem(`anneal.tour.v1.${sid}`);
      if (raw && JSON.parse(raw).solved) solved = true;
      visited = Boolean(localStorage.getItem(`anneal.tour.visited.${sid}`));
    } catch {
      // ignore
    }
    dot.textContent = solved ? "●" : visited ? "◐" : "○";
    dot.classList.toggle("is-solved", solved);
    a.classList.toggle("is-current", sid === currentId);
  });
}

// ~40-line progressive soft-navigation preserving live Workers across `/tour/*`.
async function softNavigate(url, push = true) {
  try {
    const resp = await fetch(url, { credentials: "same-origin" });
    if (!resp.ok) throw new Error(`HTTP ${resp.status}`);
    const html = await resp.text();
    const doc = new DOMParser().parseFromString(html, "text/html");
    const nextProse = doc.querySelector(".tour-prose");
    const nextSpec = doc.querySelector("#tour-specimen");
    const nextTopSummary = doc.querySelector(".tour-toc-details > summary");
    const nextNav = doc.querySelector(".tour-nav-controls");
    if (!nextProse || !nextSpec) {
      window.location.href = url;
      return;
    }

    document.title = doc.title;
    const curProse = document.querySelector(".tour-prose");
    const curTopSummary = document.querySelector(".tour-toc-details > summary");
    const curNav = document.querySelector(".tour-nav-controls");
    const curSpec = document.getElementById("tour-specimen");

    if (curProse) curProse.replaceWith(nextProse);
    if (curTopSummary && nextTopSummary) curTopSummary.innerHTML = nextTopSummary.innerHTML;
    if (curNav && nextNav) curNav.innerHTML = nextNav.innerHTML;

    const details = document.querySelector(".tour-toc-details");
    if (details) details.open = false;

    const nextId = nextSpec.getAttribute("specimen-id");
    if (curSpec && nextId) {
      curSpec.setAttribute("specimen-id", nextId);
    }

    if (push) history.pushState({ url }, "", url);
    const prosePane = document.querySelector(".tour-prose-pane");
    if (prosePane) prosePane.scrollTop = 0;
    markVisitedAndRefreshDots();
  } catch {
    window.location.href = url;
  }
}

function initTour() {
  markVisitedAndRefreshDots();

  // Intercept internal `/tour/<slug>/` links (excluding `/tour/` and `/tour/all/`).
  document.addEventListener("click", (ev) => {
    if (ev.defaultPrevented || ev.metaKey || ev.ctrlKey || ev.shiftKey || ev.altKey) return;
    const a = ev.target.closest("a[data-tour-soft]");
    if (!a || !a.href) return;
    ev.preventDefault();
    softNavigate(a.href, true);
  });

  window.addEventListener("popstate", () => {
    softNavigate(window.location.href, false);
  });

  document.addEventListener("anneal-specimen-solved", () => {
    markVisitedAndRefreshDots();
  });

  // Mobile sticky Guide | Workbench toggle
  document.querySelectorAll(".tour-mobile-toggle button").forEach((btn) => {
    btn.addEventListener("click", () => {
      const pane = btn.getAttribute("data-pane");
      document.body.setAttribute("data-mobile-pane", pane);
      document.querySelectorAll(".tour-mobile-toggle button").forEach((b) =>
        b.setAttribute("aria-pressed", b === btn ? "true" : "false")
      );
    });
  });

  // Keyboard navigation: Alt+Left / Alt+Right (or bare Left/Right outside editors/inputs)
  document.addEventListener("keydown", (ev) => {
    if (ev.key !== "ArrowLeft" && ev.key !== "ArrowRight") return;
    const tag = (document.activeElement && document.activeElement.tagName) || "";
    const inEditable =
      tag === "INPUT" ||
      tag === "TEXTAREA" ||
      tag === "SELECT" ||
      Boolean(document.activeElement && document.activeElement.closest(".cm-editor"));
    if (!ev.altKey && inEditable) return;
    if (!ev.altKey && ev.target !== document.body) return;
    const selector = ev.key === "ArrowLeft" ? 'a[data-tour-prev]' : 'a[data-tour-next]';
    const link = document.querySelector(selector);
    if (link && link.href && !link.classList.contains("is-disabled")) {
      ev.preventDefault();
      softNavigate(link.href, true);
    }
  });
}

initTour();
