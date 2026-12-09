// Copyright 2026 The Fuchsia Authors
//
// Licensed under a BSD-style license <LICENSE-BSD>, Apache License, Version 2.0
// <LICENSE-APACHE or https://www.apache.org/licenses/LICENSE-2.0>, or the MIT
// license <LICENSE-MIT or https://opensource.org/licenses/MIT>, at your option.
// This file may not be copied, modified, or distributed except according to
// those terms.

// Anneal Tier-2 Lean 4 v4.35.0 Web Worker driver.
// At build time, `lean-runtime.js` (defining `createLeanModule`) is prepended
// before this file to emit `assets/wasm/worker-lean.js`.
// Single-threaded, zero cross-origin isolation required, zero importScripts,
// dual-digest `.gz.bin` verification, OPFS caching with stale-file cleanup,
// lazy overlay mounting (`mountedPacks` Map), multi-file `depModules`
// compilation with in-worker `compiledModuleCache`, and locked specification
// preamble + `#print axioms` epilogue enforcement.

const OPFS_DIR = "anneal-lean-cache-v1";
const DEFAULT_ALLOWED_AXIOMS = ["propext", "Classical.choice", "Quot.sound"];
const MODULE_EXTS = [".olean", ".olean.server", ".olean.private", ".ir", ".ir.sig"];

let cachedWasmModule = null;
const mountedPacks = new Map(); // packKey -> { dirs: string[], files: Array<{ fullPath, data }> }
const compiledModuleCache = new Map(); // cacheKey -> Map<fullPath, Uint8Array>
let runtimeMeta = null;

async function sha256hex(buf) {
  const data = typeof buf === "string" ? new TextEncoder().encode(buf) : buf;
  const digest = await crypto.subtle.digest("SHA-256", data);
  return [...new Uint8Array(digest)]
    .map((b) => b.toString(16).padStart(2, "0"))
    .join("");
}

function isGzipBytes(buf) {
  const u = new Uint8Array(buf);
  return u.length >= 2 && u[0] === 0x1f && u[1] === 0x8b;
}

async function verifyAndDecode(buf, { sha256_gz, sha256_raw }, label, onDecompress) {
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
    if (onDecompress) onDecompress();
    raw = await new Response(
      new Blob([buf]).stream().pipeThrough(new DecompressionStream("gzip"))
    ).arrayBuffer();
  } else {
    raw = buf;
  }
  const gotRaw = await sha256hex(raw);
  if (gotRaw !== sha256_raw) {
    throw new Error(
      `integrity error (${label}): decompressed SHA-256 mismatch (got ${gotRaw.slice(0, 12)}..., want ${sha256_raw.slice(0, 12)}...)`
    );
  }
  return raw;
}

function postProgress(phase, pct, loaded, total, detail) {
  self.postMessage({
    op: "progress",
    phase,
    pct: Math.max(0, Math.min(100, Math.round(pct))),
    loaded: loaded || 0,
    total: total || 0,
    detail: detail || "",
  });
}

async function getOpfsDir(create = true) {
  if (
    typeof navigator === "undefined" ||
    !navigator.storage ||
    typeof navigator.storage.getDirectory !== "function"
  ) {
    return null;
  }
  try {
    const root = await navigator.storage.getDirectory();
    return await root.getDirectoryHandle(OPFS_DIR, { create });
  } catch {
    return null;
  }
}

async function opfsHasFiles(dir, names) {
  if (!dir) return false;
  try {
    for (const name of names) {
      const fh = await dir.getFileHandle(name);
      const f = await fh.getFile();
      if (!f || f.size === 0) return false;
    }
    return true;
  } catch {
    return false;
  }
}

async function opfsReadVerified(dir, name, expectedRawSha) {
  if (!dir) return null;
  try {
    const fh = await dir.getFileHandle(name);
    const file = await fh.getFile();
    const buf = await file.arrayBuffer();
    if (!buf || buf.byteLength === 0) return null;
    const got = await sha256hex(buf);
    if (got !== expectedRawSha) return null;
    return buf;
  } catch {
    return null;
  }
}

async function opfsWriteBytes(dir, name, buf) {
  if (!dir) return false;
  try {
    const fh = await dir.getFileHandle(name, { create: true });
    const u8 = new Uint8Array(buf);
    if (typeof fh.createSyncAccessHandle === "function") {
      const access = await fh.createSyncAccessHandle();
      try {
        access.truncate(0);
        access.write(u8, { at: 0 });
        access.flush();
      } finally {
        access.close();
      }
      return true;
    }
    if (typeof fh.createWritable === "function") {
      const w = await fh.createWritable();
      await w.write(u8);
      await w.close();
      return true;
    }
  } catch {
    return false;
  }
  return false;
}

async function opfsPruneStale(dir, keepPrefixes, keepNames) {
  if (!dir || typeof dir.entries !== "function") return;
  const keep = new Set(keepNames);
  try {
    for await (const [name] of dir.entries()) {
      if (!keep.has(name) && keepPrefixes.some((p) => name.startsWith(p))) {
        try {
          await dir.removeEntry(name);
        } catch {
          // Best-effort stale cache cleanup.
        }
      }
    }
  } catch {
    // Ignore unsupported async iteration.
  }
}

async function opfsClearAll() {
  if (
    typeof navigator === "undefined" ||
    !navigator.storage ||
    typeof navigator.storage.getDirectory !== "function"
  ) {
    return { ok: true, cleared: false, reason: "OPFS unavailable" };
  }
  try {
    const root = await navigator.storage.getDirectory();
    await root.removeEntry(OPFS_DIR, { recursive: true });
    return { ok: true, cleared: true };
  } catch (e) {
    return { ok: true, cleared: false, reason: String(e && e.message ? e.message : e) };
  }
}

function pinnedAssetUrl(relFile, siteRoot, entry) {
  const url = new URL(relFile, siteRoot);
  const tag = (entry && (entry.sha256_gz || entry.sha256_raw)) || "";
  if (tag) url.searchParams.set("v", tag.slice(0, 12));
  return url;
}

async function fetchWithProgress(url, expectedBytes, onChunk, fetchOpts = {}) {
  const resp = await fetch(url, fetchOpts);
  if (!resp.ok) {
    throw new Error(`fetch failed (${resp.status}) for ${url.pathname}`);
  }
  const hdrLen = Number(resp.headers.get("content-length") || 0);
  const total = hdrLen > 0 ? hdrLen : expectedBytes || 0;
  if (!resp.body || typeof resp.body.getReader !== "function") {
    const buf = await resp.arrayBuffer();
    if (onChunk) onChunk(buf.byteLength, total || buf.byteLength);
    return buf;
  }
  const reader = resp.body.getReader();
  const chunks = [];
  let loaded = 0;
  let lastReport = 0;
  while (true) {
    const { done, value } = await reader.read();
    if (done) break;
    chunks.push(value);
    loaded += value.byteLength;
    if (onChunk && (loaded - lastReport >= 262144 || loaded === total)) {
      lastReport = loaded;
      onChunk(loaded, total || loaded);
    }
  }
  const out = new Uint8Array(loaded);
  let off = 0;
  for (const c of chunks) {
    out.set(c, off);
    off += c.byteLength;
  }
  if (onChunk) onChunk(loaded, total || loaded);
  return out.buffer;
}

function unpackOleanPack(buf) {
  const u8 = new Uint8Array(buf);
  const dv = new DataView(buf);
  const magic = new TextDecoder().decode(u8.subarray(0, 8));
  if (magic !== "ANOL1\0\0\0") {
    throw new Error(`invalid olean pack magic: ${JSON.stringify(magic)}`);
  }
  const count = dv.getUint32(8, true);
  let off = 12;
  const files = [];
  const dirSet = new Set(["/bin", "/lib", "/lib/lean", "/src", "/work"]);
  const td = new TextDecoder();
  for (let i = 0; i < count; i++) {
    const pathLen = dv.getUint32(off, true);
    off += 4;
    const relPath = td.decode(u8.subarray(off, off + pathLen));
    off += pathLen;
    const dataLen = dv.getUint32(off, true);
    off += 4;
    const data = u8.slice(off, off + dataLen);
    off += dataLen;
    const fullPath = "/lib/lean/" + relPath;
    const slash = fullPath.lastIndexOf("/");
    if (slash > 0) dirSet.add(fullPath.slice(0, slash));
    files.push({ fullPath, data });
  }
  return { files, dirs: [...dirSet].sort() };
}

function totalMountedFiles() {
  let count = 0;
  for (const pack of mountedPacks.values()) count += pack.files.length;
  return count;
}

async function fetchVerifiedWithProgress(url, entry, label, onChunk, onDecompress, tamper = false) {
  for (let attempt = 0; attempt < 2; attempt++) {
    const wire = await fetchWithProgress(
      url,
      entry.bytes_gz,
      onChunk,
      attempt === 0 ? {} : { cache: "reload" }
    );
    if (tamper) {
      const u = new Uint8Array(wire);
      u[Math.floor(u.length / 2)] ^= 1;
    }
    try {
      return await verifyAndDecode(wire, entry, label, onDecompress);
    } catch (e) {
      if (attempt === 0 && !tamper && /integrity error/.test(String(e && e.message))) {
        continue;
      }
      throw e;
    }
  }
  throw new Error(`fetch failed for ${label}`);
}

async function probeOpfsWarm(manifestUrl) {
  try {
    const manResp = await fetch(manifestUrl, { cache: "no-cache" });
    if (!manResp.ok) return { warm: false };
    const man = await manResp.json();
    const t2 = man.tier2_lean;
    if (!t2 || !t2.wasm || !t2.foundation) return { warm: false };
    const dir = await getOpfsDir(false);
    const wasmCacheName = `lean-${t2.wasm.sha256_raw.slice(0, 16)}.wasm`;
    const oleanCacheName = `foundation-${t2.foundation.sha256_raw.slice(0, 16)}.anol1`;
    const warm = await opfsHasFiles(dir, [wasmCacheName, oleanCacheName]);
    return { warm, totalWireBytes: (t2.wasm.bytes_gz || 0) + (t2.foundation.bytes_gz || 0) };
  } catch {
    return { warm: false };
  }
}

async function initLean(manifestUrl, opfsEnabled = true, tamper = false) {
  const t0 = performance.now();
  const siteRoot = new URL("../../", new URL("./", manifestUrl));
  postProgress("manifest", 2, 0, 0, "Loading Lean 4 manifest...");
  const manResp = await fetch(manifestUrl, { cache: "no-cache" });
  if (!manResp.ok) throw new Error(`manifest fetch failed (${manResp.status})`);
  const man = await manResp.json();
  const t2 = man.tier2_lean;
  if (!t2 || !t2.wasm || !t2.foundation) {
    throw new Error("tier2_lean entry missing from manifest.json");
  }

  const totalWireBytes = (t2.wasm.bytes_gz || 0) + (t2.foundation.bytes_gz || 0);
  const opfsDir = !tamper && opfsEnabled ? await getOpfsDir(true) : null;
  const wasmCacheName = `lean-${t2.wasm.sha256_raw.slice(0, 16)}.wasm`;
  const oleanCacheName = `foundation-${t2.foundation.sha256_raw.slice(0, 16)}.anol1`;

  let opfsWasmHit = false;
  let opfsOleanHit = false;
  let opfsStored = false;

  let rawWasm = await opfsReadVerified(opfsDir, wasmCacheName, t2.wasm.sha256_raw);
  if (rawWasm) {
    opfsWasmHit = true;
    postProgress("opfs_hit", 50, t2.wasm.bytes_gz, totalWireBytes, "OPFS cache hit: lean.wasm verified");
  } else {
    const wasmUrl = pinnedAssetUrl(t2.wasm.file, siteRoot, t2.wasm);
    rawWasm = await fetchVerifiedWithProgress(
      wasmUrl,
      t2.wasm,
      "lean.wasm",
      (loaded) => {
        const pct = 4 + (loaded / Math.max(1, totalWireBytes)) * 66;
        postProgress(
          "downloading",
          pct,
          loaded,
          totalWireBytes,
          `Downloading Lean 4 v4.35.0 (${(loaded / 1048576).toFixed(1)} / ${(totalWireBytes / 1048576).toFixed(1)} MiB)`
        );
      },
      () => {
        postProgress("decompressing", 72, t2.wasm.bytes_gz, totalWireBytes, "Inflating lean.wasm...");
      },
      tamper
    );
    if (await opfsWriteBytes(opfsDir, wasmCacheName, rawWasm)) opfsStored = true;
  }

  let rawOlean = await opfsReadVerified(opfsDir, oleanCacheName, t2.foundation.sha256_raw);
  if (rawOlean) {
    opfsOleanHit = true;
    postProgress("opfs_hit", 84, totalWireBytes, totalWireBytes, "OPFS cache hit: 51 foundation .oleans verified");
  } else {
    const oleanUrl = pinnedAssetUrl(t2.foundation.file, siteRoot, t2.foundation);
    rawOlean = await fetchVerifiedWithProgress(
      oleanUrl,
      t2.foundation,
      "foundation.anol1",
      (loaded) => {
        const agg = (t2.wasm.bytes_gz || 0) + loaded;
        const pct = 74 + (loaded / Math.max(1, t2.foundation.bytes_gz || 1)) * 14;
        postProgress(
          "downloading",
          pct,
          agg,
          totalWireBytes,
          `Downloading Lean 4 foundation pack (${(agg / 1048576).toFixed(1)} / ${(totalWireBytes / 1048576).toFixed(1)} MiB)`
        );
      },
      () => {
        postProgress("decompressing", 89, totalWireBytes, totalWireBytes, "Unpacking 51 foundation .olean modules...");
      }
    );
    if (await opfsWriteBytes(opfsDir, oleanCacheName, rawOlean)) opfsStored = true;
  }

  if (opfsDir) {
    await opfsPruneStale(opfsDir, ["lean-", "foundation-"], [wasmCacheName, oleanCacheName]);
  }

  postProgress("compiling", 93, totalWireBytes, totalWireBytes, "Compiling Lean 4 WebAssembly module...");
  mountedPacks.set("foundation", unpackOleanPack(rawOlean));
  cachedWasmModule = await WebAssembly.compile(rawWasm);

  const opfsStatus =
    opfsWasmHit && opfsOleanHit
      ? "hit"
      : opfsStored
      ? "stored"
      : opfsDir
      ? "partial"
      : "unavailable (session memory only)";

  runtimeMeta = {
    toolchain: t2.toolchain || "leanprover/lean4:v4.35.0",
    modulesCount: t2.foundation.modules_count || 51,
    filesMounted: totalMountedFiles(),
    mountedOverlays: [...mountedPacks.keys()],
    totalWireBytes,
    opfsStatus,
    sharedArrayBuffer: false,
    bootMs: +(performance.now() - t0).toFixed(1),
  };

  postProgress(
    "ready",
    100,
    totalWireBytes,
    totalWireBytes,
    `Lean 4 v4.35.0 ready (${runtimeMeta.modulesCount} modules · cache: ${opfsStatus})`
  );
  return runtimeMeta;
}

async function mountOverlay(manifestUrl, overlayKey, opfsEnabled = true) {
  if (mountedPacks.has(overlayKey)) {
    return {
      overlayKey,
      alreadyMounted: true,
      filesMounted: totalMountedFiles(),
      mountedOverlays: [...mountedPacks.keys()],
    };
  }
  const t0 = performance.now();
  const siteRoot = new URL("../../", new URL("./", manifestUrl));
  const manResp = await fetch(manifestUrl, { cache: "no-cache" });
  if (!manResp.ok) throw new Error(`manifest fetch failed (${manResp.status})`);
  const man = await manResp.json();
  const overlays = (man.tier2_lean && man.tier2_lean.overlays) || {};
  const ent = overlays[overlayKey];
  if (!ent) {
    throw new Error(`Lean overlay "${overlayKey}" not found in manifest`);
  }

  const opfsDir = opfsEnabled ? await getOpfsDir(true) : null;
  const cacheName = `overlay-${overlayKey}-${ent.sha256_raw.slice(0, 16)}.anol1`;
  let opfsHit = false;
  let rawPack = await opfsReadVerified(opfsDir, cacheName, ent.sha256_raw);
  if (rawPack) {
    opfsHit = true;
    postProgress("opfs_hit", 95, ent.bytes_gz, ent.bytes_gz, `OPFS cache hit: ${overlayKey} overlay verified`);
  } else {
    const packUrl = pinnedAssetUrl(ent.file, siteRoot, ent);
    rawPack = await fetchVerifiedWithProgress(
      packUrl,
      ent,
      `overlay:${overlayKey}`,
      (loaded, total) => {
        const pct = Math.round((loaded / Math.max(1, total)) * 90);
        postProgress(
          "downloading",
          pct,
          loaded,
          total,
          `Downloading ${overlayKey} overlay (${(loaded / 1048576).toFixed(1)} / ${(total / 1048576).toFixed(1)} MiB)`
        );
      },
      () => {
        postProgress("decompressing", 94, ent.bytes_gz, ent.bytes_gz, `Unpacking ${overlayKey} overlay...`);
      }
    );
    await opfsWriteBytes(opfsDir, cacheName, rawPack);
  }

  if (opfsDir) {
    await opfsPruneStale(opfsDir, [`overlay-${overlayKey}-`], [cacheName]);
  }

  const unpacked = unpackOleanPack(rawPack);
  mountedPacks.set(overlayKey, unpacked);
  if (runtimeMeta) {
    runtimeMeta.filesMounted = totalMountedFiles();
    runtimeMeta.mountedOverlays = [...mountedPacks.keys()];
  }
  postProgress("ready", 100, ent.bytes_gz, ent.bytes_gz, `Mounted ${overlayKey} overlay (${unpacked.files.length} files)`);
  return {
    overlayKey,
    alreadyMounted: false,
    opfsHit,
    filesAdded: unpacked.files.length,
    filesMounted: totalMountedFiles(),
    mountedOverlays: [...mountedPacks.keys()],
    ms: +(performance.now() - t0).toFixed(1),
  };
}

function parseLeanOutput(stdoutText, stderrText, rc, targetTheorem, allowedAxiomsList) {
  const allowed = new Set(
    Array.isArray(allowedAxiomsList) && allowedAxiomsList.length > 0
      ? allowedAxiomsList
      : DEFAULT_ALLOWED_AXIOMS
  );
  const diagnostics = [];
  const rawLines = [];
  const axiomsByDecl = {};
  let usesSorry = false;

  for (const line of stdoutText.split("\n")) {
    const trimmed = line.trim();
    if (!trimmed) continue;
    try {
      const obj = JSON.parse(trimmed);
      const norm = {
        ...obj,
        line: (obj.pos && obj.pos.line) || 1,
        col: (obj.pos && obj.pos.column) || 0,
        endLine: (obj.endPos && obj.endPos.line) || (obj.pos && obj.pos.line) || 1,
        endCol: (obj.endPos && obj.endPos.column) || ((obj.pos && obj.pos.column) || 0) + 1,
        message: String(obj.data || ""),
      };
      diagnostics.push(norm);
      const data = norm.message;
      const kind = String(obj.kind || "");
      // Track A empirical fix: Lean v4.35.0 emits `kind: "hasSorry"` and backticked ``declaration uses `sorry` ``.
      if (kind === "hasSorry" || /declaration uses ['`]sorry['`]|sorryAx/.test(data)) {
        usesSorry = true;
      }
      const mNoAx = data.match(/^'([^']+)' does not depend on any axioms$/);
      if (mNoAx) axiomsByDecl[mNoAx[1]] = [];
      const mDep = data.match(/^'([^']+)' depends on axioms:\s*\[([^\]]*)\]$/);
      if (mDep) {
        const list = mDep[2].split(",").map((s) => s.trim()).filter(Boolean);
        axiomsByDecl[mDep[1]] = list;
        if (list.includes("sorryAx")) usesSorry = true;
      }
    } catch {
      rawLines.push(trimmed);
    }
  }

  const errors = diagnostics.filter((d) => d.severity === "error");
  const warnings = diagnostics.filter((d) => d.severity === "warning");
  const infos = diagnostics.filter((d) => d.severity === "information");

  const allAxioms = [...new Set(Object.values(axiomsByDecl).flat())].sort();
  const unpermittedAxioms = allAxioms.filter((a) => !allowed.has(a));
  if (allAxioms.includes("sorryAx")) usesSorry = true;

  let targetMissing = false;
  if (targetTheorem) {
    if (!Object.prototype.hasOwnProperty.call(axiomsByDecl, targetTheorem)) {
      targetMissing = true;
    }
  }

  let verdict = "VERIFIED";
  let ok = true;
  let summaryReason = "";
  if (rc !== 0 || errors.length > 0) {
    verdict = "REJECTED";
    ok = false;
    summaryReason = errors[0] ? String(errors[0].data || "Lean elaboration error") : `Lean exited with rc=${rc}`;
  } else if (usesSorry) {
    verdict = "TAINTED_SORRY";
    ok = false;
    summaryReason = "Proof contains `sorry` (tainted by `sorryAx` axiom).";
  } else if (unpermittedAxioms.length > 0) {
    verdict = "REJECTED_AXIOM";
    ok = false;
    summaryReason = `Unpermitted axiom(s): ${unpermittedAxioms.join(", ")}`;
  } else if (targetMissing) {
    verdict = "REJECTED";
    ok = false;
    summaryReason = `Target theorem "${targetTheorem}" missing from #print axioms audit.`;
  } else {
    summaryReason = allAxioms.length
      ? `Verified in Lean 4 v4.35.0 (permitted axioms: ${allAxioms.join(", ")})`
      : "Verified in Lean 4 v4.35.0 (0 axioms)";
  }

  return {
    ok,
    verdict,
    summaryReason,
    rc,
    errors,
    warnings,
    infos,
    diagnostics,
    axiomsByDecl,
    allAxioms,
    unpermittedAxioms,
    usesSorry,
    targetMissing,
    rawStdout: rawLines.join("\n"),
    stderr: stderrText.trim(),
  };
}

async function runLeanInstance(extraMemfsFiles, mainArgs) {
  let stdoutText = "";
  let stderrText = "";
  const mod = await createLeanModule({
    noInitialRun: true,
    thisProgram: "/bin/lean",
    instantiateWasm(imports, successCallback) {
      WebAssembly.instantiate(cachedWasmModule, imports).then(
        (instance) => successCallback(instance, cachedWasmModule),
        (err) => {
          stderrText += `\ninstantiateWasm error: ${String(err)}`;
        }
      );
      return {};
    },
    preRun: [
      (m) => {
        m.ENV.LEAN_PATH = "/lib/lean";
      },
    ],
    print: (s) => {
      stdoutText += s + "\n";
    },
    printErr: (s) => {
      stderrText += s + "\n";
    },
  });

  for (const pack of mountedPacks.values()) {
    for (const dir of pack.dirs) mod.FS.mkdirTree(dir);
    for (const f of pack.files) mod.FS.writeFile(f.fullPath, f.data);
  }
  mod.FS.mkdirTree("/src");
  mod.FS.mkdirTree("/work");

  for (const [fullPath, bytes] of extraMemfsFiles) {
    const slash = fullPath.lastIndexOf("/");
    if (slash > 0) mod.FS.mkdirTree(fullPath.slice(0, slash));
    mod.FS.writeFile(fullPath, bytes);
  }

  let rc = 0;
  try {
    rc = mod.callMain(mainArgs);
  } catch (e) {
    if (e && typeof e.status === "number") {
      rc = e.status;
    } else {
      rc = 1;
      stderrText += `\n${String(e && e.message ? e.message : e)}`;
    }
  }
  return { mod, rc, stdoutText, stderrText };
}

async function compileDepModules(depModules) {
  const compiledFiles = new Map(); // fullPath -> Uint8Array
  const depTimings = [];
  let rollingDepsHash = "root";

  for (const dep of depModules || []) {
    const modName = String(dep.moduleName || "").replace(/[^A-Za-z0-9_.]/g, "");
    if (!modName) throw new Error("Invalid depModule name");
    const rel = modName.replace(/\./g, "/");
    const srcText = String(dep.source || "");
    const srcHash = await sha256hex(srcText);
    const cacheKey = `${modName}:${srcHash}:${rollingDepsHash}`;
    rollingDepsHash = await sha256hex(`${rollingDepsHash}:${cacheKey}`);

    const cached = compiledModuleCache.get(cacheKey);
    if (cached) {
      for (const [p, b] of cached.entries()) compiledFiles.set(p, b);
      depTimings.push({ moduleName: modName, cached: true, ms: 0 });
      continue;
    }

    const t0 = performance.now();
    const srcPath = `/src/${rel}.lean`;
    const oleanPath = `/lib/lean/${rel}.olean`;
    const inputs = new Map(compiledFiles);
    inputs.set(srcPath, new TextEncoder().encode(srcText));

    const { mod, rc, stdoutText, stderrText } = await runLeanInstance(inputs, [
      "--json",
      "-R",
      "/src",
      "-o",
      oleanPath,
      srcPath,
    ]);
    const ms = +(performance.now() - t0).toFixed(1);
    if (rc !== 0) {
      const parsed = parseLeanOutput(stdoutText, stderrText, rc, "", DEFAULT_ALLOWED_AXIOMS);
      const errDetail = parsed.summaryReason || stderrText || `Failed compiling ${modName}`;
      throw new Error(`Module ${modName} failed (${ms} ms): ${errDetail}`);
    }

    const emitted = new Map();
    for (const ext of MODULE_EXTS) {
      const p = `/lib/lean/${rel}${ext}`;
      try {
        const bytes = mod.FS.readFile(p);
        const copy = new Uint8Array(bytes);
        emitted.set(p, copy);
        compiledFiles.set(p, copy);
      } catch {
        // Optional extension not emitted (e.g. non-module file)
      }
    }
    if (compiledModuleCache.size > 32) {
      const firstKey = compiledModuleCache.keys().next().value;
      compiledModuleCache.delete(firstKey);
    }
    compiledModuleCache.set(cacheKey, emitted);
    depTimings.push({ moduleName: modName, cached: false, ms, files: emitted.size });
  }

  return { compiledFiles, depTimings };
}

async function checkLeanSource({
  filename = "Proof.lean",
  lockedPreamble = "",
  editableBody = "",
  lockedEpilogue = "",
  source = null,
  targetTheorem = "",
  allowedAxioms = DEFAULT_ALLOWED_AXIOMS,
  depModules = null,
}) {
  if (!cachedWasmModule || !mountedPacks.has("foundation")) {
    throw new Error("Lean 4 runtime not initialized yet");
  }
  const safeName = String(filename || "Proof.lean").replace(/[^A-Za-z0-9._-]/g, "_");
  let fullSource;
  if (source !== null && source !== undefined && !lockedPreamble && !lockedEpilogue) {
    fullSource = String(source);
  } else {
    const pre = lockedPreamble ? `${lockedPreamble}\n` : "";
    const epi = lockedEpilogue ? `\n${lockedEpilogue.replace(/^\n+/, "")}` : "";
    fullSource = `${pre}${String(editableBody || "")}${epi}`;
  }

  const t0 = performance.now();
  const { compiledFiles, depTimings } = await compileDepModules(depModules);

  const targetPath = `/work/${safeName}`;
  const inputs = new Map(compiledFiles);
  inputs.set(targetPath, new TextEncoder().encode(fullSource));

  const tProof = performance.now();
  const { rc, stdoutText, stderrText } = await runLeanInstance(inputs, ["--json", targetPath]);
  const proofMs = +(performance.now() - tProof).toFixed(1);
  const elapsedMs = +(performance.now() - t0).toFixed(1);

  const parsed = parseLeanOutput(stdoutText, stderrText, rc, targetTheorem, allowedAxioms);
  return {
    ...parsed,
    elapsedMs,
    proofMs,
    depTimings,
    toolchain: runtimeMeta ? runtimeMeta.toolchain : "leanprover/lean4:v4.35.0",
    filesMounted: totalMountedFiles(),
  };
}

self.onmessage = async (ev) => {
  const msg = ev.data || {};
  const { id, op } = msg;
  const t0 = performance.now();
  try {
    if (op === "opfs_probe") {
      const res = await probeOpfsWarm(msg.manifestUrl);
      self.postMessage({ id, ok: true, ...res, ms: +(performance.now() - t0).toFixed(1) });
    } else if (op === "init") {
      const info = await initLean(msg.manifestUrl, msg.opfsEnabled !== false, !!msg.tamper);
      self.postMessage({ id, ok: true, info, ms: +(performance.now() - t0).toFixed(1) });
    } else if (op === "mount_overlay") {
      const info = await mountOverlay(msg.manifestUrl, msg.overlayKey, msg.opfsEnabled !== false);
      self.postMessage({ id, ok: true, info, ms: +(performance.now() - t0).toFixed(1) });
    } else if (op === "check_lean") {
      const out = await checkLeanSource(msg);
      self.postMessage({ id, ok: true, out, ms: +(performance.now() - t0).toFixed(1) });
    } else if (op === "opfs_clear") {
      const out = await opfsClearAll();
      self.postMessage({ id, ok: true, out, ms: +(performance.now() - t0).toFixed(1) });
    } else {
      self.postMessage({ id, ok: false, error: `unknown op ${String(op)}` });
    }
  } catch (e) {
    self.postMessage({
      id,
      ok: false,
      trapped: e instanceof WebAssembly.RuntimeError || e instanceof RangeError,
      error: String(e && e.message ? e.message : e),
      ms: +(performance.now() - t0).toFixed(1),
    });
  }
};
