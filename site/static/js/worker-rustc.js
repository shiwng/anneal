// Copyright 2026 The Fuchsia Authors
//
// Licensed under a BSD-style license <LICENSE-BSD>, Apache License, Version 2.0
// <LICENSE-APACHE or https://www.apache.org/licenses/LICENSE-2.0>, or the MIT
// license <LICENSE-MIT or https://opensource.org/licenses/MIT>, at your option.
// This file may not be copied, modified, or distributed except according to
// those terms.

// Disposable module Web Worker for 100% browser-side arbitrary Rust MIR capture
// via `anneal-rustc-capture.wasm` + mono-capable `libcore.rmeta` mounted over
// OPFS `SyncOPFSFile` (`FileSystemSyncAccessHandle`, 0 B JS heap copy of the
// 57.6 MiB sysroot). Main thread terminates this worker immediately after each
// capture so peak browser RAM stays `max(rustc, lean)`.

import {
  ConsoleStdout,
  Directory,
  File,
  OpenFile,
  PreopenDirectory,
  SyncOPFSFile,
  WASI,
  WASIProcExit,
} from "./vendor/browser_wasi_shim.mjs";

const OPFS_DIR = "anneal-rustc-v1";

function postProgress(phase, pct, loaded, total, detail) {
  self.postMessage({
    type: "progress",
    phase,
    pct: Math.max(0, Math.min(100, Math.round(pct))),
    loaded: loaded || 0,
    total: total || 0,
    detail: detail || "",
  });
}

async function sha256hex(buf) {
  const hash = await crypto.subtle.digest("SHA-256", buf);
  return [...new Uint8Array(hash)]
    .map((b) => b.toString(16).padStart(2, "0"))
    .join("");
}

function isGzipMagic(buf) {
  const u = new Uint8Array(buf);
  return u.byteLength >= 2 && u[0] === 0x1f && u[1] === 0x8b;
}

async function gunzipBuffer(buf) {
  if (typeof DecompressionStream !== "function") {
    throw new Error("DecompressionStream('gzip') is unavailable in this browser.");
  }
  const ds = new DecompressionStream("gzip");
  const stream = new Blob([buf]).stream().pipeThrough(ds);
  return await new Response(stream).arrayBuffer();
}

async function verifyAndDecode(wireBuf, entry, label, onInflating) {
  let rawBuf;
  if (isGzipMagic(wireBuf)) {
    if (entry.sha256_gz) {
      const gotGz = await sha256hex(wireBuf);
      if (gotGz !== entry.sha256_gz) {
        throw new Error(
          `Integrity check failed for ${label} (compressed): expected ${entry.sha256_gz.slice(0, 12)}, got ${gotGz.slice(0, 12)}`
        );
      }
    }
    if (onInflating) onInflating();
    rawBuf = await gunzipBuffer(wireBuf);
  } else {
    rawBuf = wireBuf;
  }
  if (entry.sha256_raw) {
    const gotRaw = await sha256hex(rawBuf);
    if (gotRaw !== entry.sha256_raw) {
      throw new Error(
        `Integrity check failed for ${label} (raw): expected ${entry.sha256_raw.slice(0, 12)}, got ${gotRaw.slice(0, 12)}`
      );
    }
  }
  return rawBuf;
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

async function opfsFileMatchesSize(dir, name, expectedRawBytes) {
  if (!dir) return false;
  try {
    const fh = await dir.getFileHandle(name);
    const file = await fh.getFile();
    return expectedRawBytes ? file.size === expectedRawBytes : file.size > 0;
  } catch {
    return false;
  }
}

async function opfsWriteBuffer(dir, name, arrayBuf) {
  if (!dir) return false;
  try {
    const fh = await dir.getFileHandle(name, { create: true });
    if (typeof fh.createSyncAccessHandle === "function") {
      const sync = await fh.createSyncAccessHandle();
      try {
        sync.truncate(0);
        sync.write(new Uint8Array(arrayBuf), { at: 0 });
        sync.flush();
      } finally {
        sync.close();
      }
      return true;
    }
    if (typeof fh.createWritable === "function") {
      const w = await fh.createWritable();
      await w.write(arrayBuf);
      await w.close();
      return true;
    }
  } catch {
    // OPFS write denied / quota exceeded; caller falls back to memory
  }
  return false;
}

async function opfsPruneStale(dir, keepNames) {
  if (!dir || typeof dir.entries !== "function") return;
  const keep = new Set(keepNames);
  try {
    for await (const [name] of dir.entries()) {
      if (!keep.has(name)) {
        try {
          await dir.removeEntry(name);
        } catch {
          // ignore
        }
      }
    }
  } catch {
    // ignore
  }
}

async function opfsClearAll() {
  if (
    typeof navigator === "undefined" ||
    !navigator.storage ||
    typeof navigator.storage.getDirectory !== "function"
  ) {
    return { ok: true, cleared: false };
  }
  try {
    const root = await navigator.storage.getDirectory();
    await root.removeEntry(OPFS_DIR, { recursive: true });
    return { ok: true, cleared: true };
  } catch {
    return { ok: true, cleared: false };
  }
}

function cacheNames(assets) {
  return {
    wasm: `rustc-${assets.capture_wasm.sha256_raw.slice(0, 16)}.wasm`,
    core: `libcore-${assets.sysroot_core.sha256_raw.slice(0, 16)}.rmeta`,
    cb: `libcb-${assets.sysroot_compiler_builtins.sha256_raw.slice(0, 16)}.rmeta`,
  };
}

async function fetchVerifiedWithProgress(url, entry, label, onChunk, onInflating) {
  for (let attempt = 0; attempt < 2; attempt++) {
    const wire = await fetchWithProgress(
      url,
      entry.bytes_gz,
      onChunk,
      attempt === 0 ? {} : { cache: "reload" }
    );
    try {
      return await verifyAndDecode(wire, entry, label, onInflating);
    } catch (e) {
      if (attempt === 0 && /Integrity check failed/.test(String(e && e.message))) {
        continue;
      }
      throw e;
    }
  }
  throw new Error(`fetch failed for ${label}`);
}

async function loadManifestRustc(manifestUrl) {
  const siteRoot = new URL("../../", new URL("./", manifestUrl));
  const resp = await fetch(manifestUrl, { cache: "no-cache" });
  if (!resp.ok) throw new Error(`manifest fetch failed (${resp.status})`);
  const man = await resp.json();
  const r2 = man.tier2_rustc;
  if (!r2 || !r2.assets || !r2.assets.capture_wasm || !r2.assets.sysroot_core || !r2.assets.sysroot_compiler_builtins) {
    throw new Error("tier2_rustc assets missing from manifest.json");
  }
  return { siteRoot, r2 };
}

async function probeOpfsWarm(manifestUrl) {
  try {
    const { r2 } = await loadManifestRustc(manifestUrl);
    const a = r2.assets;
    const names = cacheNames(a);
    const dir = await getOpfsDir(false);
    const totalWireBytes =
      (a.capture_wasm.bytes_gz || 0) +
      (a.sysroot_core.bytes_gz || 0) +
      (a.sysroot_compiler_builtins.bytes_gz || 0);
    if (!dir) return { warm: false, totalWireBytes };
    const [okW, okC, okB] = await Promise.all([
      opfsFileMatchesSize(dir, names.wasm, a.capture_wasm.bytes_raw),
      opfsFileMatchesSize(dir, names.core, a.sysroot_core.bytes_raw),
      opfsFileMatchesSize(dir, names.cb, a.sysroot_compiler_builtins.bytes_raw),
    ]);
    return { warm: okW && okC && okB, totalWireBytes, toolchain: r2.toolchain };
  } catch {
    return { warm: false, totalWireBytes: 0 };
  }
}

async function warmAssets(manifestUrl) {
  const t0 = performance.now();
  postProgress("manifest", 2, 0, 0, "Loading Rust Wasm compiler manifest...");
  const { siteRoot, r2 } = await loadManifestRustc(manifestUrl);
  const a = r2.assets;
  const names = cacheNames(a);
  const totalWireBytes =
    (a.capture_wasm.bytes_gz || 0) +
    (a.sysroot_core.bytes_gz || 0) +
    (a.sysroot_compiler_builtins.bytes_gz || 0);
  const dir = await getOpfsDir(true);
  let opfsStored = Boolean(dir);
  let downloadedBytes = 0;

  const ensureOne = async (key, cacheName, entry, label, pctBase, pctSpan) => {
    if (await opfsFileMatchesSize(dir, cacheName, entry.bytes_raw)) {
      downloadedBytes += entry.bytes_gz || 0;
      postProgress(
        "opfs_hit",
        pctBase + pctSpan,
        downloadedBytes,
        totalWireBytes,
        `OPFS cache hit: ${label}`
      );
      return;
    }
    const url = pinnedAssetUrl(entry.file, siteRoot, entry);
    const raw = await fetchVerifiedWithProgress(
      url,
      entry,
      label,
      (loaded, total) => {
        const agg = downloadedBytes + loaded;
        const frac = loaded / Math.max(1, total || entry.bytes_gz || 1);
        postProgress(
          "downloading",
          pctBase + frac * (pctSpan * 0.8),
          agg,
          totalWireBytes,
          `Downloading ${label} (${(agg / 1048576).toFixed(1)} / ${(totalWireBytes / 1048576).toFixed(1)} MiB)`
        );
      },
      () => {
        postProgress(
          "decompressing",
          pctBase + pctSpan * 0.88,
          downloadedBytes + (entry.bytes_gz || 0),
          totalWireBytes,
          `Inflating & verifying ${label}...`
        );
      }
    );
    if (dir) {
      const wrote = await opfsWriteBuffer(dir, cacheName, raw);
      if (!wrote) opfsStored = false;
    }
    downloadedBytes += entry.bytes_gz || 0;
    postProgress(
      "cached",
      pctBase + pctSpan,
      downloadedBytes,
      totalWireBytes,
      `Cached ${label} in OPFS`
    );
  };

  await ensureOne("capture_wasm", names.wasm, a.capture_wasm, "anneal-rustc-capture.wasm", 4, 38);
  await ensureOne("sysroot_core", names.core, a.sysroot_core, "libcore.rmeta (mono)", 42, 52);
  await ensureOne(
    "sysroot_compiler_builtins",
    names.cb,
    a.sysroot_compiler_builtins,
    "libcompiler_builtins.rmeta",
    94,
    4
  );

  if (dir) {
    await opfsPruneStale(dir, [names.wasm, names.core, names.cb]);
  }
  postProgress("ready", 100, totalWireBytes, totalWireBytes, "In-browser Rust compiler ready (OPFS)");
  return {
    toolchain: r2.toolchain,
    target: r2.target,
    opfsReady: opfsStored,
    totalWireBytes,
    ms: +(performance.now() - t0).toFixed(1),
  };
}

function findFile(dir, relPath) {
  let cur = dir;
  for (const part of relPath.split("/").filter(Boolean)) {
    if (!cur || !cur.contents) return null;
    cur = cur.contents.get(part);
  }
  return cur && cur.data ? cur.data : null;
}

async function runCapture({
  manifestUrl,
  rustSource,
  crateName = "playground",
  filename = "lib.rs",
  scope = "crate",
  select = null,
  edition = "2024",
  panicStrategy = "abort",
  treeBorrows = false,
}) {
  const t0 = performance.now();
  const { siteRoot, r2 } = await loadManifestRustc(manifestUrl);
  const a = r2.assets;
  const names = cacheNames(a);
  const dir = await getOpfsDir(false);

  // 1. Load & compile anneal-rustc-capture.wasm (from OPFS if warm, else verified fetch)
  let rawWasm = null;
  if (dir && (await opfsFileMatchesSize(dir, names.wasm, a.capture_wasm.bytes_raw))) {
    const fh = await dir.getFileHandle(names.wasm);
    rawWasm = await (await fh.getFile()).arrayBuffer();
  } else {
    rawWasm = await fetchVerifiedWithProgress(
      pinnedAssetUrl(a.capture_wasm.file, siteRoot, a.capture_wasm),
      a.capture_wasm,
      "anneal-rustc-capture.wasm"
    );
  }
  const tLoadWasm = performance.now();
  const wasmModule = await WebAssembly.compile(rawWasm);
  rawWasm = null; // Release raw buffer promptly before Wasm linear memory allocation
  const tCompile = performance.now();

  // 2. Mount libcore.rmeta & libcompiler_builtins.rmeta via OPFS SyncOPFSFile
  //    (zero 57.6 MiB JS heap ArrayBuffer copy!). Fallback to File(bytes) if OPFS unavailable.
  let coreInode = null;
  let cbInode = null;
  let coreSync = null;
  let cbSync = null;
  let usedSyncOpfs = false;

  try {
    if (
      dir &&
      (await opfsFileMatchesSize(dir, names.core, a.sysroot_core.bytes_raw)) &&
      (await opfsFileMatchesSize(dir, names.cb, a.sysroot_compiler_builtins.bytes_raw))
    ) {
      const coreFh = await dir.getFileHandle(names.core);
      const cbFh = await dir.getFileHandle(names.cb);
      if (typeof coreFh.createSyncAccessHandle === "function") {
        coreSync = await coreFh.createSyncAccessHandle();
        cbSync = await cbFh.createSyncAccessHandle();
        coreInode = new SyncOPFSFile(coreSync, { readonly: true });
        cbInode = new SyncOPFSFile(cbSync, { readonly: true });
        usedSyncOpfs = true;
      } else {
        coreInode = new File(new Uint8Array(await (await coreFh.getFile()).arrayBuffer()), { readonly: true });
        cbInode = new File(new Uint8Array(await (await cbFh.getFile()).arrayBuffer()), { readonly: true });
      }
    } else {
      const [coreRaw, cbRaw] = await Promise.all([
        fetchVerifiedWithProgress(
          pinnedAssetUrl(a.sysroot_core.file, siteRoot, a.sysroot_core),
          a.sysroot_core,
          "libcore.rmeta"
        ),
        fetchVerifiedWithProgress(
          pinnedAssetUrl(a.sysroot_compiler_builtins.file, siteRoot, a.sysroot_compiler_builtins),
          a.sysroot_compiler_builtins,
          "libcompiler_builtins.rmeta"
        ),
      ]);
      coreInode = new File(new Uint8Array(coreRaw), { readonly: true });
      cbInode = new File(new Uint8Array(cbRaw), { readonly: true });
    }

    const tMount = performance.now();
    const stdoutChunks = [];
    const stderrChunks = [];
    const dec = new TextDecoder();

    const outPreopen = new PreopenDirectory("/out", []);
    const workPreopen = new PreopenDirectory("/work", [
      [filename, new File(new TextEncoder().encode(rustSource))],
    ]);
    const sysrootPreopen = new PreopenDirectory("/sysroot", [
      [
        "lib",
        new Directory([
          [
            "rustlib",
            new Directory([
              [
                "x86_64-unknown-linux-gnu",
                new Directory([
                  [
                    "lib",
                    new Directory([
                      ["libcore.rmeta", coreInode],
                      ["libcompiler_builtins.rmeta", cbInode],
                    ]),
                  ],
                ]),
              ],
            ]),
          ],
        ]),
      ],
    ]);
    const tmpPreopen = new PreopenDirectory("/tmp", []);

    const scopeArgs =
      Array.isArray(select) && select.length > 0
        ? select.flatMap((s) => ["--select", s])
        : ["--scope", scope];
    const args = [
      "anneal-rustc-capture",
      "capture",
      ...(treeBorrows ? ["--experimental-tree-borrows"] : []),
      "--sysroot", "/sysroot",
      "--target", "x86_64-unknown-linux-gnu",
      "--crate-type", "lib",
      "--crate-name", crateName,
      "--edition", edition,
      "--panic", panicStrategy,
      ...scopeArgs,
      "--crate-root", `/work/${filename}`,
      "--source-file", `/work/${filename}`,
      "--out-dir", "/out/pub",
    ];
    const env = ["TMPDIR=/tmp"];
    const fds = [
      new OpenFile(new File([])),
      ConsoleStdout.lineBuffered((line) => stdoutChunks.push(line)),
      ConsoleStdout.lineBuffered((line) => stderrChunks.push(line)),
      sysrootPreopen,
      workPreopen,
      outPreopen,
      tmpPreopen,
    ];

    const wasi = new WASI(args, env, fds, { debug: false });
    const tInst0 = performance.now();
    const inst = await WebAssembly.instantiate(wasmModule, {
      wasi_snapshot_preview1: wasi.wasiImport,
    });
    const tInst1 = performance.now();

    let rc = 0;
    let trapped = false;
    let trapMessage = null;
    try {
      rc = wasi.start(inst);
    } catch (e) {
      if (e instanceof WASIProcExit) {
        rc = e.code;
      } else {
        // Under panic=abort, rustc FatalError raises an unreachable trap after printing diagnostics to stderr.
        trapped = true;
        rc = 1;
        trapMessage = String(e && e.message ? e.message : e);
      }
    }
    const tEnd = performance.now();

    const wasmMemMiB = +(inst.exports.memory.buffer.byteLength / 1048576).toFixed(2);
    const capJsonBytes = findFile(outPreopen.dir, "pub/capture.json");
    const capLeanBytes = findFile(outPreopen.dir, "pub/Captured.lean");
    const captureJson = capJsonBytes ? dec.decode(capJsonBytes) : null;
    const capturedLean = capLeanBytes ? dec.decode(capLeanBytes) : null;
    const stdout = stdoutChunks.join("\n").trim();
    const stderr = stderrChunks.join("\n").trim();

    const ok = rc === 0 && !trapped && Boolean(captureJson) && Boolean(capturedLean);
    return {
      ok,
      rc,
      trapped,
      trapMessage,
      captureJson,
      capturedLean,
      stdout,
      stderr,
      wasmMemMiB,
      usedSyncOpfs,
      toolchain: r2.toolchain,
      timings: {
        loadWasmMs: +(tLoadWasm - t0).toFixed(1),
        compileMs: +(tCompile - tLoadWasm).toFixed(1),
        mountMs: +(tMount - tCompile).toFixed(1),
        instantiateMs: +(tInst1 - tInst0).toFixed(1),
        execMs: +(tEnd - tInst1).toFixed(1),
        totalMs: +(tEnd - t0).toFixed(1),
      },
    };
  } finally {
    if (coreSync) {
      try { coreSync.close(); } catch { /* ignore */ }
    }
    if (cbSync) {
      try { cbSync.close(); } catch { /* ignore */ }
    }
  }
}

self.onmessage = async (ev) => {
  const msg = ev.data || {};
  const { id, op } = msg;
  try {
    if (op === "opfs_probe") {
      const res = await probeOpfsWarm(msg.manifestUrl);
      self.postMessage({ id, ok: true, ...res });
    } else if (op === "warm_assets") {
      const info = await warmAssets(msg.manifestUrl);
      self.postMessage({ id, ok: true, info });
    } else if (op === "capture") {
      const out = await runCapture(msg);
      self.postMessage({ id, ok: true, out });
    } else if (op === "opfs_clear") {
      const out = await opfsClearAll();
      self.postMessage({ id, ok: true, out });
    } else {
      self.postMessage({ id, ok: false, error: `unknown rustc op: ${String(op)}` });
    }
  } catch (e) {
    self.postMessage({
      id,
      ok: false,
      error: String(e && e.message ? e.message : e),
    });
  }
};
