// Copyright 2026 The Fuchsia Authors
//
// Licensed under a BSD-style license <LICENSE-BSD>, Apache License, Version 2.0
// <LICENSE-APACHE or https://www.apache.org/licenses/LICENSE-2.0>, or the MIT
// license <LICENSE-MIT or https://opensource.org/licenses/MIT>, at your option.
// This file may not be copied, modified, or distributed except according to
// those terms.

// Page-singleton WebAssembly runtime pool for Anneal (`anneal.rs`).
// Manages at most one isolated Worker per engine (`core`, `conron`, `nanoda`,
// `spec_lower`, `lean`), dual-digest fixture fetching, automatic `nanoda` trap
// recovery, OPFS warm probing, lazy Lean overlay mounting (`foundation_ir`,
// `trusted`), 3-stage `resolveCapture -> resolveSpec -> runCheck` pipeline,
// and lazy CodeMirror 6 loading.

const TIER1_TIMEOUT_MS = 15_000;
const LEAN_TIMEOUT_MS = 45_000;
const RUSTC_CAPTURE_TIMEOUT_MS = 10_000;
const RUSTC_WARM_TIMEOUT_MS = 180_000;

// Span-preserving stripper for `#[anneal::...]` / `#![anneal::...]` attributes.
// Replaces non-newline characters inside Anneal attributes with ASCII spaces so
// standalone `#![no_std]` rustc diagnostics map 1-to-1 to editor line/column spans.
export function stripAnnealAttributesPreservingSpans(src) {
  const s = String(src || "");
  const n = s.length;
  const out = s.split("");
  let i = 0;

  const skipLineComment = () => {
    i += 2;
    while (i < n && s[i] !== "\n") i++;
  };

  const skipBlockComment = () => {
    i += 2;
    let depth = 1;
    while (i < n && depth > 0) {
      if (s[i] === "/" && s[i + 1] === "*") {
        depth++;
        i += 2;
      } else if (s[i] === "*" && s[i + 1] === "/") {
        depth--;
        i += 2;
      } else {
        i++;
      }
    }
  };

  const skipQuoted = (quote) => {
    i++;
    while (i < n) {
      if (s[i] === "\\") {
        i += 2;
        continue;
      }
      if (s[i] === quote) {
        i++;
        return;
      }
      i++;
    }
  };

  const trySkipRawString = () => {
    let j = i;
    if ((s[j] === "b" || s[j] === "c") && s[j + 1] === "r") j += 2;
    else if (s[j] === "r") j += 1;
    else return false;
    let hashes = 0;
    while (j < n && s[j] === "#") {
      hashes++;
      j++;
    }
    if (s[j] !== '"') return false;
    j++;
    while (j < n) {
      if (s[j] === '"') {
        let k = j + 1;
        let matched = 0;
        while (matched < hashes && k < n && s[k] === "#") {
          matched++;
          k++;
        }
        if (matched === hashes) {
          i = k;
          return true;
        }
      }
      j++;
    }
    i = n;
    return true;
  };

  const trySkipCharLiteral = () => {
    if (s[i] !== "'") return false;
    if (i + 2 < n && s[i + 1] === "\\") {
      let j = i + 2;
      while (j < n && j < i + 12 && s[j] !== "'" && s[j] !== "\n") j++;
      if (j < n && s[j] === "'") {
        i = j + 1;
        return true;
      }
      return false;
    }
    if (i + 2 < n && s[i + 2] === "'" && s[i + 1] !== "\n") {
      i += 3;
      return true;
    }
    return false;
  };

  while (i < n) {
    const ch = s[i];
    if (ch === "/" && s[i + 1] === "/") {
      skipLineComment();
      continue;
    }
    if (ch === "/" && s[i + 1] === "*") {
      skipBlockComment();
      continue;
    }
    if ((ch === "r" || ch === "b" || ch === "c") && trySkipRawString()) {
      continue;
    }
    if (ch === '"') {
      skipQuoted('"');
      continue;
    }
    if (ch === "'" && trySkipCharLiteral()) {
      continue;
    }
    if (ch === "#") {
      const start = i;
      let j = i + 1;
      while (j < n && /\s/.test(s[j])) j++;
      if (s[j] === "!") {
        j++;
        while (j < n && /\s/.test(s[j])) j++;
      }
      if (s[j] === "[") {
        let k = j + 1;
        while (k < n && /\s/.test(s[k])) k++;
        const rest = s.slice(k, k + 24);
        if (/^anneal(?:_spec)?(?:\s*::|\s*\(|\s*\])/.test(rest)) {
          // Scan balanced brackets respecting nested comments/strings.
          i = j + 1;
          let depth = 1;
          while (i < n && depth > 0) {
            if (s[i] === "/" && s[i + 1] === "/") {
              skipLineComment();
              continue;
            }
            if (s[i] === "/" && s[i + 1] === "*") {
              skipBlockComment();
              continue;
            }
            if ((s[i] === "r" || s[i] === "b" || s[i] === "c") && trySkipRawString()) {
              continue;
            }
            if (s[i] === '"') {
              skipQuoted('"');
              continue;
            }
            if (s[i] === "'" && trySkipCharLiteral()) {
              continue;
            }
            if (s[i] === "[") depth++;
            else if (s[i] === "]") depth--;
            i++;
          }
          for (let p = start; p < i; p++) {
            if (out[p] !== "\n" && out[p] !== "\r") out[p] = " ";
          }
          continue;
        }
      }
    }
    i++;
  }
  return out.join("");
}

export function parseRustcDiagnostics(stderrText, filename = "lib.rs") {
  const lines = String(stderrText || "").split(/\r?\n/);
  const diagnostics = [];
  for (let idx = 0; idx < lines.length; idx++) {
    const m = /^(error|warning)(?:\[(E\d+)\])?:\s*(.+)$/.exec(lines[idx]);
    if (!m) continue;
    const severity = m[1];
    const code = m[2] || (severity === "error" ? "rustc" : "rustc-warning");
    const message = m[3].trim();
    if (/^aborting due to \d+ previous error/i.test(message)) continue;
    if (/^For more information about this error/i.test(message)) continue;
    let line = null;
    let col = null;
    let spanLen = 1;
    for (let j = idx + 1; j < Math.min(lines.length, idx + 8); j++) {
      const loc = /^\s*-->\s*(.+?):(\d+):(\d+)\s*$/.exec(lines[j]);
      if (loc) {
        const path = loc[1].trim();
        if (!filename || path.endsWith(filename) || path.startsWith("/work/")) {
          line = Number(loc[2]);
          col = Number(loc[3]);
          for (let k = j + 1; k < Math.min(lines.length, j + 6); k++) {
            const carets = /(\^+)/.exec(lines[k]);
            if (carets) {
              spanLen = Math.max(1, carets[1].length);
              break;
            }
          }
        }
        break;
      }
    }
    if (line !== null && col !== null) {
      diagnostics.push({ severity, code, message, line, col, spanLen });
    }
  }
  return diagnostics;
}

function getSiteRoot() {
  const meta = document.querySelector('meta[name="anneal-base-url"]');
  const raw = meta ? meta.getAttribute("content") : "";
  if (raw) {
    const normalized = raw.endsWith("/") ? raw : `${raw}/`;
    try {
      const u = new URL(normalized, window.location.href);
      const isLocal = (h) => h === "127.0.0.1" || h === "localhost";
      if (isLocal(u.hostname) && isLocal(window.location.hostname)) {
        return `${window.location.origin}${u.pathname}`;
      }
      return u.href;
    } catch {
      // Fallback below
    }
  }
  return `${window.location.origin}/`;
}

export function resolveSiteUrl(relPath) {
  const clean = String(relPath || "").replace(/^\/+/, "");
  return new URL(clean, getSiteRoot()).href;
}

async function sha256hex(buf) {
  const digest = await crypto.subtle.digest("SHA-256", buf);
  return [...new Uint8Array(digest)]
    .map((b) => b.toString(16).padStart(2, "0"))
    .join("");
}

function isGzipBytes(buf) {
  const u = new Uint8Array(buf);
  return u.length >= 2 && u[0] === 0x1f && u[1] === 0x8b;
}

export async function verifyAndDecode(buf, { sha256_gz, sha256_raw }, label = "asset") {
  let raw;
  if (isGzipBytes(buf)) {
    if (sha256_gz) {
      const gotGz = await sha256hex(buf);
      if (gotGz !== sha256_gz) {
        throw new Error(`integrity error (${label}): compressed SHA-256 mismatch`);
      }
    }
    raw = await new Response(
      new Blob([buf]).stream().pipeThrough(new DecompressionStream("gzip"))
    ).arrayBuffer();
  } else {
    raw = buf;
  }
  if (sha256_raw) {
    const gotRaw = await sha256hex(raw);
    if (gotRaw !== sha256_raw) {
      throw new Error(`integrity error (${label}): decompressed SHA-256 mismatch`);
    }
  }
  return raw;
}

export function isConstrainedDevice() {
  const ua = navigator.userAgent || "";
  const isMobileUa = /Android|iPhone|iPad|iPod|Mobile/i.test(ua);
  const coarse = typeof matchMedia === "function" && matchMedia("(pointer: coarse)").matches;
  const lowMem = typeof navigator.deviceMemory === "number" && navigator.deviceMemory < 4;
  const saveData = Boolean(navigator.connection && navigator.connection.saveData);
  return isMobileUa || coarse || lowMem || saveData;
}

class ManagedWorker {
  constructor(url) {
    this.url = url;
    this.worker = null;
    this.ready = false;
    this.nextId = 1;
    this.pending = new Map();
    this.onProgress = null;
    this.queue = Promise.resolve();
  }

  _spawn() {
    if (this.worker) return;
    this.worker = new Worker(this.url);
    this.worker.onmessage = (ev) => {
      const msg = ev.data || {};
      if (msg.op === "progress") {
        if (this.onProgress) this.onProgress(msg);
        return;
      }
      const entry = this.pending.get(msg.id);
      if (!entry) return;
      this.pending.delete(msg.id);
      clearTimeout(entry.timer);
      entry.resolve(msg);
    };
    this.worker.onerror = (err) => {
      const message = (err && err.message) || "Worker crashed";
      this._rejectAll(new Error(message));
      this.terminate();
    };
  }

  _rejectAll(err) {
    for (const [, entry] of this.pending) {
      clearTimeout(entry.timer);
      entry.reject(err);
    }
    this.pending.clear();
  }

  terminate() {
    if (this.worker) {
      try {
        this.worker.terminate();
      } catch {
        // ignore
      }
      this.worker = null;
    }
    this.ready = false;
    this._rejectAll(new Error("Worker cancelled or reset"));
  }

  send(payload, transfer = [], timeoutMs = TIER1_TIMEOUT_MS) {
    const run = () =>
      new Promise((resolve, reject) => {
        this._spawn();
        const id = this.nextId++;
        const timer = setTimeout(() => {
          this.pending.delete(id);
          this.terminate();
          reject(new Error(`Worker timed out after ${Math.round(timeoutMs / 1000)}s and was reset`));
        }, timeoutMs);
        this.pending.set(id, { resolve, reject, timer });
        this.worker.postMessage({ id, ...payload }, transfer);
      });
    const next = this.queue.then(run, run);
    this.queue = next.catch(() => {});
    return next;
  }
}

function frameFiveParts(parts) {
  let total = 20;
  for (const p of parts) total += p.byteLength;
  const out = new Uint8Array(total);
  const dv = new DataView(out.buffer);
  let off = 20;
  for (let i = 0; i < 5; i++) {
    const u = new Uint8Array(parts[i]);
    dv.setUint32(i * 4, u.byteLength, true);
    out.set(u, off);
    off += u.byteLength;
  }
  return out.buffer;
}

class AnnealRuntime {
  constructor() {
    this.manifestUrl = resolveSiteUrl("assets/wasm/manifest.json");
    this._manifestPromise = null;
    this._specimenCache = new Map();
    this._fixtureCache = new Map();
    this._workers = new Map();
    this._leanInitPromise = null;
    this._leanMeta = null;
    this._mountedOverlays = new Set();
    this._rustcReady = false;
    this._rustcMeta = null;
    this._rustcWarmPromise = null;
    this._rustcQueue = Promise.resolve();
    this._liveCaptureCache = new Map();
    this._cm6Promise = null;
  }

  async getManifest() {
    if (!this._manifestPromise) {
      this._manifestPromise = fetch(this.manifestUrl, { cache: "no-cache" }).then((r) => {
        if (!r.ok) throw new Error(`manifest fetch failed (${r.status})`);
        return r.json();
      });
    }
    return this._manifestPromise;
  }

  async getSpecimen(id) {
    if (!this._specimenCache.has(id)) {
      const url = resolveSiteUrl(`specimens/${id}.json`);
      const p = fetch(url, { cache: "no-cache" }).then((r) => {
        if (!r.ok) throw new Error(`specimen "${id}" fetch failed (${r.status})`);
        return r.json();
      });
      this._specimenCache.set(id, p);
    }
    return this._specimenCache.get(id);
  }

  async fetchVerifiedAsset(entry, label) {
    const key = `${entry.file}:${entry.sha256_raw || ""}`;
    if (!this._fixtureCache.has(key)) {
      const p = (async () => {
        const assetUrl = new URL(resolveSiteUrl(entry.file));
        const tag = entry.sha256_gz || entry.sha256_raw || "";
        if (tag) assetUrl.searchParams.set("v", tag.slice(0, 12));
        for (let attempt = 0; attempt < 2; attempt++) {
          const resp = await fetch(assetUrl, attempt === 0 ? {} : { cache: "reload" });
          if (!resp.ok) throw new Error(`fixture fetch failed (${resp.status}) for ${entry.file}`);
          const wire = await resp.arrayBuffer();
          try {
            return await verifyAndDecode(wire, entry, label || entry.file);
          } catch (e) {
            if (attempt === 0 && /integrity error/.test(String(e && e.message))) {
              continue;
            }
            throw e;
          }
        }
        throw new Error(`fixture fetch failed for ${entry.file}`);
      })();
      this._fixtureCache.set(key, p);
    }
    const buf = await this._fixtureCache.get(key);
    return buf.slice(0);
  }

  async fetchFixtureBytes(fixtureId) {
    const man = await this.getManifest();
    const ent = man.fixtures && man.fixtures[fixtureId];
    if (!ent) throw new Error(`fixture "${fixtureId}" missing from manifest`);
    return await this.fetchVerifiedAsset(ent, fixtureId);
  }

  async fetchFixtureText(fixtureId) {
    const buf = await this.fetchFixtureBytes(fixtureId);
    return new TextDecoder().decode(buf);
  }

  _getTier1Worker(modKey) {
    if (!this._workers.has(modKey)) {
      this._workers.set(modKey, new ManagedWorker(resolveSiteUrl("js/worker-core.js?v=2")));
    }
    return this._workers.get(modKey);
  }

  async ensureTier1(modKey) {
    const w = this._getTier1Worker(modKey);
    if (!w.ready) {
      const res = await w.send({
        op: "init",
        manifestUrl: this.manifestUrl,
        modKey,
      });
      if (!res.ok) {
        w.terminate();
        throw new Error(res.error || `Failed to initialize ${modKey}`);
      }
      w.ready = true;
      w.info = res.info;
    }
    return w;
  }

  async callTier1(modKey, fn, buffers) {
    const w = await this.ensureTier1(modKey);
    const copies = buffers.map((b) =>
      b instanceof ArrayBuffer
        ? b.slice(0)
        : b.buffer.slice(b.byteOffset, b.byteOffset + b.byteLength)
    );
    const res = await w.send({ op: "call", fn, bufs: copies }, copies, TIER1_TIMEOUT_MS);
    if (res.trapped) {
      w.terminate();
    }
    return res;
  }

  // ---- Stage 1: Capture Provider (pinned fixture OR 100% browser-side rustc.wasm) ----
  _runDisposableRustcOp(payload, timeoutMs, onProgress = null) {
    const run = () =>
      new Promise((resolve, reject) => {
        const worker = new Worker(resolveSiteUrl("js/worker-rustc.js?v=2"), { type: "module" });
        let settled = false;
        const cleanup = () => {
          clearTimeout(timer);
          try {
            worker.terminate();
          } catch {
            // ignore
          }
        };
        const timer = setTimeout(() => {
          if (settled) return;
          settled = true;
          cleanup();
          reject(
            new Error(
              `In-browser rustc worker timed out after ${Math.round(timeoutMs / 1000)}s and was terminated`
            )
          );
        }, timeoutMs);

        worker.onmessage = (ev) => {
          const msg = ev.data || {};
          if (msg.type === "progress") {
            if (onProgress) onProgress(msg);
            return;
          }
          if (settled) return;
          settled = true;
          cleanup();
          resolve(msg);
        };

        worker.onerror = (err) => {
          if (settled) return;
          settled = true;
          cleanup();
          reject(new Error((err && err.message) || "In-browser rustc worker crashed"));
        };

        worker.postMessage({ id: 1, ...payload });
      });

    const next = this._rustcQueue.then(run, run);
    this._rustcQueue = next.catch(() => {});
    return next;
  }

  isRustcReady() {
    return this._rustcReady;
  }

  getRustcMeta() {
    return this._rustcMeta;
  }

  async probeRustcWarm() {
    if (this._rustcReady && this._rustcMeta) {
      return { warm: true, alreadyLoaded: true, totalWireBytes: this._rustcMeta.totalWireBytes || 0 };
    }
    const res = await this._runDisposableRustcOp(
      { op: "opfs_probe", manifestUrl: this.manifestUrl },
      5_000
    );
    return {
      warm: Boolean(res && res.ok && res.warm),
      totalWireBytes: (res && res.totalWireBytes) || 0,
      toolchain: (res && res.toolchain) || null,
    };
  }

  async initRustc(onProgress = null) {
    if (this._rustcReady && this._rustcMeta) return this._rustcMeta;
    if (!this._rustcWarmPromise) {
      this._rustcWarmPromise = this._runDisposableRustcOp(
        { op: "warm_assets", manifestUrl: this.manifestUrl },
        RUSTC_WARM_TIMEOUT_MS,
        onProgress
      )
        .then((res) => {
          if (!res || !res.ok) {
            this._rustcWarmPromise = null;
            throw new Error((res && res.error) || "In-browser Rust compiler initialization failed");
          }
          this._rustcReady = true;
          this._rustcMeta = res.info;
          return res.info;
        })
        .catch((err) => {
          this._rustcWarmPromise = null;
          throw err;
        });
    }
    return await this._rustcWarmPromise;
  }

  async captureRustInBrowser(rustSource, opts = {}) {
    const crateName = opts.crateName || "playground";
    const filename = opts.filename || "lib.rs";
    const scope = opts.scope || "crate";
    const edition = opts.edition || "2024";
    const panicStrategy = opts.panicStrategy || "abort";
    const stripped = stripAnnealAttributesPreservingSpans(rustSource);
    const treeBorrows =
      opts.treeBorrows === true ||
      (opts.treeBorrows !== false &&
        (/\b(?:UnsafeCell|Cell|ManuallyDrop|from_raw_parts|from_raw_parts_mut|copy_nonoverlapping)\b|&raw\s+(?:const|mut)\b/.test(
          stripped
        ) ||
          (/&/.test(stripped) && /\*(?:const|mut)\b|\.(?:as_ptr|as_mut_ptr)\s*\(/.test(stripped))));
    const bodyHash = await sha256hex(new TextEncoder().encode(stripped));
    const cacheKey = `${crateName}:${scope}:${edition}:${panicStrategy}:${treeBorrows ? "tb3" : "v2"}:${bodyHash}`;

    if (!opts.bypassCache && this._liveCaptureCache.has(cacheKey)) {
      const hit = this._liveCaptureCache.get(cacheKey);
      return { ...hit, cacheHit: true, captureMs: 0 };
    }

    const res = await this._runDisposableRustcOp(
      {
        op: "capture",
        manifestUrl: this.manifestUrl,
        rustSource: stripped,
        crateName,
        filename,
        scope,
        select: opts.select || null,
        edition,
        panicStrategy,
        treeBorrows,
      },
      opts.timeoutMs || RUSTC_CAPTURE_TIMEOUT_MS
    );

    if (!res || !res.ok) {
      throw new Error((res && res.error) || "In-browser rustc capture failed");
    }
    let out = res.out || {};
    if (
      !out.ok &&
      (!opts.select || opts.select.length === 0) &&
      scope === "crate" &&
      !out.stderr &&
      /"status"\s*:\s*"unsupported"/.test(out.stdout || "") &&
      /(non-concrete|quantified instantiation)/.test(out.stdout || "")
    ) {
      const concretePubFns = [];
      const fnRe = /\bpub\s+(?:unsafe\s+|const\s+)?fn\s+([A-Za-z_][A-Za-z0-9_]*)\s*(?:<([^>]*)>)?\s*\(/g;
      let m;
      while ((m = fnRe.exec(stripped)) !== null) {
        const g = (m[2] || "").trim();
        if (!g || g.split(",").every((p) => p.trim().startsWith("'"))) {
          concretePubFns.push(m[1]);
        }
      }
      if (concretePubFns.length > 0) {
        const retry = await this._runDisposableRustcOp(
          {
            op: "capture",
            manifestUrl: this.manifestUrl,
            rustSource: stripped,
            crateName,
            filename,
            scope,
            select: concretePubFns,
            edition,
            panicStrategy,
            treeBorrows,
          },
          opts.timeoutMs || RUSTC_CAPTURE_TIMEOUT_MS
        );
        if (retry && retry.ok && retry.out && retry.out.ok) {
          out = retry.out;
        }
      }
    }
    const rustcDiagnostics = parseRustcDiagnostics(out.stderr || "", filename);
    const result = {
      ok: Boolean(out.ok),
      rc: out.rc,
      trapped: Boolean(out.trapped),
      trapMessage: out.trapMessage || null,
      captureJson: out.captureJson || null,
      capturedLean: out.capturedLean || null,
      stdout: out.stdout || "",
      stderr: out.stderr || "",
      rustcDiagnostics,
      wasmMemMiB: out.wasmMemMiB || 0,
      usedSyncOpfs: Boolean(out.usedSyncOpfs),
      toolchain: out.toolchain || null,
      timings: out.timings || null,
      captureMs: out.timings ? out.timings.totalMs : 0,
      bodyHash,
      cacheHit: false,
      source: "browser_wasm",
    };

    if (result.ok) {
      if (this._liveCaptureCache.size >= 16) {
        const oldestKey = this._liveCaptureCache.keys().next().value;
        this._liveCaptureCache.delete(oldestKey);
      }
      this._liveCaptureCache.set(cacheKey, result);
    }
    return result;
  }

  async resolveCapture(specimen, rustSource = null, opts = {}) {
    const pipe = specimen && specimen.spec_pipeline;
    if (specimen && specimen.capture_mode === "browser_wasm") {
      return await this.captureRustInBrowser(rustSource || "", {
        crateName: (pipe && pipe.crate_name) || "playground",
        filename: (pipe && pipe.source_label) || "lib.rs",
        scope: (pipe && pipe.scope) || "crate",
        edition: (pipe && pipe.edition) || "2024",
        panicStrategy: (pipe && pipe.panic) || "abort",
        ...opts,
      });
    }
    if (!pipe) return null;
    const [captureJson, capturedLean] = await Promise.all([
      pipe.capture_fixture_id ? this.fetchFixtureText(pipe.capture_fixture_id) : null,
      pipe.captured_lean_fixture_id ? this.fetchFixtureText(pipe.captured_lean_fixture_id) : null,
    ]);
    return { ok: true, captureJson, capturedLean, source: "pinned", cacheHit: true, captureMs: 0 };
  }

  // ---- Stage 2: Spec Lowerer (`anneal_wasm_spec_lower.wasm` on `worker-core.js`) ----
  async lowerSpec(req) {
    const payload = new TextEncoder().encode(JSON.stringify(req));
    return await this.callTier1("spec_lower", "lower_spec", [payload]);
  }

  async resolveSpec(specimen, capture, rustSource) {
    const pipe = specimen && specimen.spec_pipeline;
    if (!pipe) return null;
    const req = {
      sources: [{ label: pipe.source_label || "lib.rs", text: rustSource, module: [] }],
      format: pipe.format || "v1",
      panic: pipe.panic || "abort",
      scope: pipe.scope || "unit",
      safety_docs: pipe.safety_docs || "error",
      targets: pipe.targets || [],
      claim_kind: pipe.claim_kind || null,
      capture_json: capture ? capture.captureJson : null,
      emit_expected_lean: true,
      expected_is_module: true,
    };
    const res = await this.lowerSpec(req);
    return { ...(res.out || {}), ms: res.ms, workerOk: res.ok };
  }

  // ---- Tier-1 MIR / Receipt / Kernel Quorum helpers ----
  async evalMirQuery(fixtureId, query, bodyId = null) {
    const captureJson = await this.fetchFixtureText(fixtureId);
    const req = { capture_json: captureJson, query };
    if (bodyId !== null && bodyId !== undefined) req.body_id = bodyId;
    const payload = new TextEncoder().encode(JSON.stringify(req));
    return await this.callTier1("core", "mir_eval_query", [payload]);
  }

  async probeMirAll(fixtureId, opts = {}) {
    const captureJson = await this.fetchFixtureText(fixtureId);
    return await this.probeMirText(captureJson, opts);
  }

  async probeMirText(captureJson, opts = {}) {
    const req = {
      capture_json: captureJson,
      max_cases: opts.max_cases || 32,
      include_unsafe: Boolean(opts.include_unsafe),
    };
    const payload = new TextEncoder().encode(JSON.stringify(req));
    return await this.callTier1("core", "mir_probe_all", [payload]);
  }

  async inspectReceipt(bytesOrText) {
    const bytes =
      typeof bytesOrText === "string" ? new TextEncoder().encode(bytesOrText) : bytesOrText;
    return await this.callTier1("core", "inspect_receipt", [bytes]);
  }

  async diffReceipts(baseText, headText) {
    const enc = new TextEncoder();
    return await this.callTier1("core", "diff_receipts_json", [
      enc.encode(baseText),
      enc.encode(headText),
    ]);
  }

  async runKernelQuorum(fixtureId) {
    const man = await this.getManifest();
    const ent = man.fixtures && man.fixtures[fixtureId];
    if (!ent) throw new Error(`NDJSON fixture "${fixtureId}" not found`);

    if (ent.kind === "stage1_bundle") {
      const challenge = man.trusted_anchors.challenges[ent.challenge_id];
      const [initBuf, pinsBuf, expectedBuf, proofBuf, metaBuf] = await Promise.all([
        this.fetchVerifiedAsset(man.trusted_anchors.init_primitives_cone, "init_primitives_cone"),
        this.fetchVerifiedAsset(challenge.sysroot_pins, `${ent.challenge_id}:sysroot_pins`),
        this.fetchVerifiedAsset(challenge.expected_cone, `${ent.challenge_id}:expected_cone`),
        this.fetchVerifiedAsset(ent.proof, `${fixtureId}:proof`),
        this.fetchVerifiedAsset(challenge.meta, `${ent.challenge_id}:meta`),
      ]);
      const framed = frameFiveParts([initBuf, pinsBuf, expectedBuf, proofBuf, metaBuf]);
      const [stage1, conron, nanoda] = await Promise.all([
        this.callTier1("core", "audit_ndjson_stage1", [framed]),
        this.callTier1("conron", "check_ndjson", [proofBuf]),
        this.callTier1("nanoda", "verify_ndjson", [proofBuf]),
      ]);
      return { kind: "stage1_bundle", stage1, conron, nanoda };
    }

    const ndjsonBuf = await this.fetchVerifiedAsset(ent, fixtureId);
    const [conron, nanoda] = await Promise.all([
      this.callTier1("conron", "check_ndjson", [ndjsonBuf]),
      this.callTier1("nanoda", "verify_ndjson", [ndjsonBuf]),
    ]);
    return { kind: "ndjson_quorum", stage1: null, conron, nanoda };
  }

  async checkRawNdjson(textOrBytes) {
    const bytes =
      typeof textOrBytes === "string" ? new TextEncoder().encode(textOrBytes) : textOrBytes;
    const [conron, nanoda] = await Promise.all([
      this.callTier1("conron", "check_ndjson", [bytes]),
      this.callTier1("nanoda", "verify_ndjson", [bytes]),
    ]);
    return { kind: "ndjson_quorum", stage1: null, conron, nanoda };
  }

  // ---- Stage 3: Tier-2 Lean 4 Proof Checker + Lazy Overlays ----
  _getLeanWorker() {
    if (!this._workers.has("lean")) {
      this._workers.set("lean", new ManagedWorker(resolveSiteUrl("assets/wasm/worker-lean.js?v=2")));
    }
    return this._workers.get("lean");
  }

  isLeanReady() {
    const w = this._workers.get("lean");
    return Boolean(w && w.ready && this._leanMeta);
  }

  hasLeanOverlays(overlays) {
    if (!Array.isArray(overlays) || overlays.length === 0) return true;
    return overlays.every((k) => this._mountedOverlays.has(k));
  }

  getLeanMeta() {
    return this._leanMeta;
  }

  async probeLeanWarm() {
    const w = this._getLeanWorker();
    if (w.ready && this._leanMeta) return { warm: true, alreadyLoaded: true };
    const res = await w.send({ op: "opfs_probe", manifestUrl: this.manifestUrl }, [], 5_000);
    return { warm: Boolean(res.ok && res.warm), totalWireBytes: res.totalWireBytes || 0 };
  }

  async initLean(onProgress, overlays = []) {
    const w = this._getLeanWorker();
    if (onProgress) w.onProgress = onProgress;
    if (!w.ready || !this._leanMeta) {
      if (!this._leanInitPromise) {
        this._leanInitPromise = w
          .send({ op: "init", manifestUrl: this.manifestUrl, opfsEnabled: true }, [], 180_000)
          .then((res) => {
            if (!res.ok) {
              this._leanInitPromise = null;
              throw new Error(res.error || "Lean 4 initialization failed");
            }
            w.ready = true;
            this._leanMeta = res.info;
            return res.info;
          })
          .catch((err) => {
            this._leanInitPromise = null;
            throw err;
          });
      }
      await this._leanInitPromise;
    }
    for (const overlayKey of overlays || []) {
      await this.ensureLeanOverlay(overlayKey, onProgress);
    }
    return this._leanMeta;
  }

  async ensureLeanOverlay(overlayKey, onProgress) {
    if (this._mountedOverlays.has(overlayKey)) return;
    const w = this._getLeanWorker();
    if (onProgress) w.onProgress = onProgress;
    const res = await w.send(
      { op: "mount_overlay", manifestUrl: this.manifestUrl, overlayKey, opfsEnabled: true },
      [],
      180_000
    );
    if (!res.ok) {
      throw new Error(res.error || `Failed mounting Lean overlay "${overlayKey}"`);
    }
    this._mountedOverlays.add(overlayKey);
    if (this._leanMeta && res.info) {
      this._leanMeta.filesMounted = res.info.filesMounted;
      this._leanMeta.mountedOverlays = res.info.mountedOverlays;
    }
  }

  async checkLean(req) {
    if (!this.isLeanReady()) {
      throw new Error("Lean 4 verifier is not loaded yet");
    }
    const w = this._getLeanWorker();
    const res = await w.send({ op: "check_lean", ...req }, [], LEAN_TIMEOUT_MS);
    if (!res.ok) {
      throw new Error(res.error || "Lean check failed");
    }
    return res.out;
  }

  async runCheck(specimen, { capture, spec, proofBody }) {
    const depModules = [];
    if (capture && capture.capturedLean) {
      depModules.push({ moduleName: "Captured", source: capture.capturedLean });
    }
    if (spec && spec.spec_lean) {
      depModules.push({ moduleName: "Spec", source: spec.spec_lean });
    }
    if (spec && spec.expected_lean) {
      depModules.push({ moduleName: "Expected", source: spec.expected_lean });
    }
    return await this.checkLean({
      filename: (specimen.lean && specimen.lean.filename) || "Proof.lean",
      lockedPreamble: (specimen.lean && specimen.lean.locked_preamble) || "",
      editableBody: proofBody,
      lockedEpilogue: (specimen.lean && specimen.lean.locked_epilogue) || "",
      targetTheorem: (specimen.lean && specimen.lean.target_theorem) || "",
      allowedAxioms: (specimen.lean && specimen.lean.allowed_axioms) || [
        "propext",
        "Classical.choice",
        "Quot.sound",
      ],
      depModules: depModules.length > 0 ? depModules : null,
    });
  }

  cancelLean() {
    const w = this._workers.get("lean");
    if (w) w.terminate();
    this._leanInitPromise = null;
    this._leanMeta = null;
    this._mountedOverlays.clear();
  }

  async clearOpfs() {
    this._liveCaptureCache.clear();
    this._rustcReady = false;
    this._rustcMeta = null;
    this._rustcWarmPromise = null;
    const w = this._getLeanWorker();
    const [leanRes, rustcRes] = await Promise.all([
      w.send({ op: "opfs_clear" }, [], 5_000),
      this._runDisposableRustcOp({ op: "opfs_clear" }, 5_000).catch(() => ({ ok: false })),
    ]);
    return { lean: leanRes, rustc: rustcRes };
  }

  async loadCm6() {
    if (!this._cm6Promise) {
      this._cm6Promise = import(resolveSiteUrl("js/vendor/cm6-anneal.bundle.mjs"));
    }
    return this._cm6Promise;
  }
}

let singleton = null;
export function getAnnealRuntime() {
  if (!singleton) singleton = new AnnealRuntime();
  return singleton;
}
