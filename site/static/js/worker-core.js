// Copyright 2026 The Fuchsia Authors
//
// Licensed under a BSD-style license <LICENSE-BSD>, Apache License, Version 2.0
// <LICENSE-APACHE or https://www.apache.org/licenses/LICENSE-2.0>, or the MIT
// license <LICENSE-MIT or https://opensource.org/licenses/MIT>, at your option.
// This file may not be copied, modified, or distributed except according to
// those terms.

// Parameterized Classic Web Worker for Anneal Tier-1 Wasm modules
// (`core`, `conron`, `nanoda`).
// Zero host imports (`imports: {}`), zero `eval`, zero `importScripts`,
// dual-digest magic-byte (`0x1f 0x8b`) SHA-256 verification before instantiation.

let inst = null;
let mod = null;
let modKey = "";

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

async function verifyAndDecode(buf, { sha256_gz, sha256_raw }, label) {
  let raw;
  if (isGzipBytes(buf)) {
    if (sha256_gz) {
      const gotGz = await sha256hex(buf);
      if (gotGz !== sha256_gz) {
        throw new Error(
          `integrity error (${label}): compressed SHA-256 mismatch (got ${gotGz.slice(0, 12)}..., want ${sha256_gz.slice(0, 12)}...)`
        );
      }
    }
    raw = await new Response(
      new Blob([buf]).stream().pipeThrough(new DecompressionStream("gzip"))
    ).arrayBuffer();
  } else {
    raw = buf;
  }
  const gotRaw = await sha256hex(raw);
  if (gotRaw !== sha256_raw) {
    throw new Error(
      `integrity error (${label}): raw SHA-256 mismatch (got ${gotRaw.slice(0, 12)}..., want ${sha256_raw.slice(0, 12)}...)`
    );
  }
  return raw;
}

function readLast() {
  const ptr = inst.exports.wasm_last_ptr() >>> 0;
  const len = inst.exports.wasm_last_len() >>> 0;
  const txt = new TextDecoder().decode(
    new Uint8Array(inst.exports.memory.buffer, ptr, len)
  );
  try {
    return JSON.parse(txt);
  } catch {
    return { ok: false, raw: txt.slice(0, 2000) };
  }
}

function sanitizePanicText(text) {
  return String(text || "")
    .replace(/(?:\/[A-Za-z0-9_.-]+)+\/([A-Za-z0-9_.-]+\.rs:\d+:\d+)/g, "$1")
    .slice(0, 1500);
}

function readStatusSlot() {
  if (!inst || !inst.exports.status_slot_ptr) return null;
  try {
    const slotPtr = inst.exports.status_slot_ptr() >>> 0;
    const view = new DataView(inst.exports.memory.buffer);
    const ptr = view.getUint32(slotPtr, true);
    const len = view.getUint32(slotPtr + 4, true);
    if (!ptr || !len) return { empty: true };
    const raw = new TextDecoder().decode(
      new Uint8Array(inst.exports.memory.buffer, ptr, len)
    );
    try {
      const parsed = JSON.parse(raw);
      return {
        empty: false,
        msg: sanitizePanicText(parsed.error || raw),
        parsed,
      };
    } catch {
      return { empty: false, msg: sanitizePanicText(raw) };
    }
  } catch (e) {
    return { empty: true, readErr: String(e) };
  }
}

function pinnedAssetUrl(relFile, siteRoot, entry) {
  const url = new URL(relFile, siteRoot);
  const tag = (entry && (entry.sha256_gz || entry.sha256_raw)) || "";
  if (tag) url.searchParams.set("v", tag.slice(0, 12));
  return url;
}

async function fetchVerifiedWasm(wasmUrl, ent, label, tamper) {
  for (let attempt = 0; attempt < 2; attempt++) {
    const resp = await fetch(wasmUrl, attempt === 0 ? {} : { cache: "reload" });
    if (!resp.ok) {
      throw new Error(`wasm fetch failed (${resp.status}) for ${ent.file}`);
    }
    const wireBuf = await resp.arrayBuffer();
    if (tamper) {
      const u = new Uint8Array(wireBuf);
      u[Math.floor(u.length / 2)] ^= 1;
    }
    try {
      const rawBuf = await verifyAndDecode(wireBuf, ent, label);
      return { wireBuf, rawBuf };
    } catch (e) {
      // Retry once with `cache: "reload"` to heal stale HTTP caches on rebuild.
      if (attempt === 0 && !tamper && /integrity error/.test(String(e && e.message))) {
        continue;
      }
      throw e;
    }
  }
  throw new Error(`wasm fetch failed for ${ent.file}`);
}

async function init(manifestUrl, key, tamper) {
  modKey = String(key || "");
  const baseUrl = new URL("./", manifestUrl);
  // manifestUrl is `<site>/assets/wasm/manifest.json`, so site root is `../../`
  const siteRoot = new URL("../../", baseUrl);

  const manResp = await fetch(manifestUrl, { cache: "no-cache" });
  if (!manResp.ok) {
    throw new Error(`manifest fetch failed (${manResp.status})`);
  }
  const man = await manResp.json();
  const ent = man.tier1 && man.tier1[modKey];
  if (!ent) {
    throw new Error(`Tier-1 module "${modKey}" missing from manifest`);
  }
  const wasmUrl = pinnedAssetUrl(ent.file, siteRoot, ent);
  const { wireBuf, rawBuf } = await fetchVerifiedWasm(wasmUrl, ent, modKey, tamper);
  const result = await WebAssembly.instantiate(rawBuf, {});
  inst = result.instance;
  mod = result.module;

  const importCount = WebAssembly.Module.imports(mod).length;
  if (importCount !== 0) {
    inst = null;
    mod = null;
    throw new Error(
      `module "${modKey}" declared ${importCount} host imports (expected 0)`
    );
  }
  let engine = null;
  if (typeof inst.exports.engine_info === "function") {
    inst.exports.engine_info();
    engine = readLast();
  }
  return {
    modKey,
    imports: importCount,
    bytesGz: ent.bytes_gz || wireBuf.byteLength,
    bytesRaw: rawBuf.byteLength,
    sha256Raw: ent.sha256_raw,
    engine,
  };
}

function callExport(fn, bufs) {
  if (!inst || typeof inst.exports[fn] !== "function") {
    throw new Error(`export "${fn}" unavailable on "${modKey}"`);
  }
  const allocs = [];
  const args = [];
  try {
    for (const b of bufs) {
      const u = new Uint8Array(b);
      if (u.length === 0) {
        args.push(0, 0);
        continue;
      }
      const p = inst.exports.wasm_alloc(u.length) >>> 0;
      if (!p) {
        return {
          rc: -1,
          allocFail: true,
          out: { ok: false, error: `wasm_alloc failed for ${u.length} bytes` },
        };
      }
      new Uint8Array(inst.exports.memory.buffer, p, u.length).set(u);
      allocs.push([p, u.length]);
      args.push(p, u.length);
    }
    const rc = inst.exports[fn](...args);
    const out = readLast();
    return { rc, out };
  } finally {
    if (inst && typeof inst.exports.wasm_dealloc === "function") {
      for (const [p, len] of allocs) {
        try {
          inst.exports.wasm_dealloc(p, len);
        } catch {
          // Linear memory is discarded when AnnealRuntime respawns a trapped Worker.
        }
      }
    }
  }
}

self.onmessage = async (ev) => {
  const { id, op, manifestUrl, modKey: key, fn, bufs, tamper } = ev.data || {};
  const t0 = performance.now();
  try {
    if (op === "init") {
      const info = await init(manifestUrl, key, !!tamper);
      self.postMessage({ id, ok: true, info, ms: +(performance.now() - t0).toFixed(1) });
    } else if (op === "call") {
      const r = callExport(fn, bufs || []);
      self.postMessage({
        id,
        ok: true,
        ...r,
        ms: +(performance.now() - t0).toFixed(1),
        memBytes: inst ? inst.exports.memory.buffer.byteLength : 0,
      });
    } else {
      self.postMessage({
        id,
        ok: false,
        error: `unknown op ${String(op)}`,
        ms: +(performance.now() - t0).toFixed(1),
      });
    }
  } catch (e) {
    const status = readStatusSlot();
    const isRuntime = e instanceof WebAssembly.RuntimeError;
    const isRange = e instanceof RangeError;
    const isFatalTrap = isRuntime || isRange;
    let trapKind = "error";
    let errorMsg = sanitizePanicText((e && e.message) || e);
    if (isFatalTrap) {
      if (status && !status.empty && status.msg) {
        trapKind = "panic";
        errorMsg = status.msg;
      } else {
        trapKind = "hard_exit_or_stack";
        errorMsg =
          modKey === "nanoda"
            ? "nanoda hard-aborted (unpermitted axiom such as sorryAx or invalid proof triggered process::exit; Worker auto-respawns)"
            : `${modKey} trapped (${(e && e.name) || "trap"}: ${errorMsg})`;
      }
    }
    self.postMessage({
      id,
      ok: false,
      trapped: isFatalTrap,
      trapKind,
      error: errorMsg,
      status,
      ms: +(performance.now() - t0).toFixed(1),
      memBytes: inst ? inst.exports.memory.buffer.byteLength : 0,
    });
  }
};
