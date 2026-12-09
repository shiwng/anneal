#!/usr/bin/env node
// Copyright 2026 The Fuchsia Authors
//
// Licensed under a BSD-style license <LICENSE-BSD>, Apache License, Version 2.0
// <LICENSE-APACHE or https://www.apache.org/licenses/LICENSE-2.0>, or the MIT
// license <LICENSE-MIT or https://opensource.org/licenses/MIT>, at your option.
// This file may not be copied, modified, or distributed except according to
// those terms.

// Compile genuine 32-bit wasm32 `.olean` + `.ir` packs for:
//   1. `lean-foundation-v4.35.0.anol1.gz.bin`    (51 Init.* + Init, 3-ext base)
//   2. `lean-foundation-ir-v4.35.0.anol1.gz.bin` (51 Init.* + Init, .ir/.ir.sig overlay)
//   3. `lean-trusted-v4.35.0.anol1.gz.bin`       (35 Trusted.* modules, 5-ext overlay)
// using the pinned single-threaded Emscripten `lean-v4.35.0.wasm`.

import fs from "node:fs";
import path from "node:path";
import zlib from "node:zlib";
import crypto from "node:crypto";
import { spawn } from "node:child_process";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const ALL_EXTS = [".olean", ".olean.server", ".olean.private", ".ir", ".ir.sig"];
const BASE_EXTS = [".olean", ".olean.server", ".olean.private"];
const IR_EXTS = [".ir", ".ir.sig"];

function modToRel(mod) {
  return mod.replace(/\./g, "/");
}

function sha256(buf) {
  return crypto.createHash("sha256").update(buf).digest("hex");
}

function packFiles(entries) {
  const parts = [];
  const hdr = Buffer.alloc(12);
  hdr.write("ANOL1\0\0\0", 0, 8, "ascii");
  hdr.writeUInt32LE(entries.length, 8);
  parts.push(hdr);
  for (const { relPath, data } of entries) {
    const pb = Buffer.from(relPath, "utf8");
    const l1 = Buffer.alloc(4);
    l1.writeUInt32LE(pb.length, 0);
    const l2 = Buffer.alloc(4);
    l2.writeUInt32LE(data.length, 0);
    parts.push(l1, pb, l2, data);
  }
  return Buffer.concat(parts);
}

function parseArgs(argv) {
  const out = {};
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a.startsWith("--")) {
      const k = a.slice(2);
      const next = argv[i + 1];
      if (next !== undefined && !next.startsWith("--")) {
        out[k] = next;
        i++;
      } else {
        out[k] = true;
      }
    }
  }
  return out;
}

// ---------------- Worker mode: compile 1 Lean module in isolated Node proc ----------------
if (process.argv[2] === "--compile-one") {
  const cfg = JSON.parse(process.argv[3]);
  const { mod, srcFile, outLib, leanJs, leanWasmRaw, deps } = cfg;
  const rel = modToRel(mod);
  const createLean = require(leanJs);

  let out = "";
  let err = "";
  const t0 = Date.now();
  let m;
  try {
    m = await createLean({
      noInitialRun: true,
      thisProgram: "/bin/lean",
      locateFile: () => leanWasmRaw,
      preRun: [(inst) => { inst.ENV.LEAN_PATH = "/lib/lean"; }],
      print: (s) => { out += s + "\n"; },
      printErr: (s) => { err += s + "\n"; },
    });
  } catch (e) {
    console.error(`BOOT FAIL ${mod}:`, e && e.name, e && e.message);
    process.exit(1);
  }

  m.FS.mkdirTree("/bin");
  m.FS.mkdirTree("/lib/lean");
  m.FS.mkdirTree("/src/" + path.dirname(rel));
  m.FS.mkdirTree("/lib/lean/" + path.dirname(rel));

  for (const dep of deps) {
    const drel = modToRel(dep);
    const dir = path.dirname(drel);
    if (dir !== ".") m.FS.mkdirTree("/lib/lean/" + dir);
    for (const ext of ALL_EXTS) {
      const hostP = path.join(outLib, drel + ext);
      if (fs.existsSync(hostP)) {
        m.FS.writeFile("/lib/lean/" + drel + ext, fs.readFileSync(hostP));
      }
    }
  }

  m.FS.writeFile("/src/" + rel + ".lean", fs.readFileSync(srcFile));
  let rc = 0;
  try {
    rc = m.callMain([
      "-DmaxHeartbeats=0",
      "-R", "/src",
      "-o", "/lib/lean/" + rel + ".olean",
      "/src/" + rel + ".lean",
    ]);
  } catch (e) {
    if (e && typeof e.status === "number") {
      rc = e.status;
    } else {
      console.error(`RUN FAIL ${mod}:`, e && e.name, e && e.message, "\nOUT:", out.slice(0, 1000), "\nERR:", err.slice(0, 1000));
      process.exit(1);
    }
  }
  const dt = Date.now() - t0;
  if (rc !== 0) {
    console.error(`FAIL ${mod} (rc=${rc}, ${dt}ms):\n${out.slice(0, 2000)}\n${err.slice(0, 2000)}`);
    process.exit(1);
  }
  fs.mkdirSync(path.join(outLib, path.dirname(rel)), { recursive: true });
  const sizes = {};
  for (const ext of ALL_EXTS) {
    const vp = "/lib/lean/" + rel + ext;
    try {
      const data = m.FS.readFile(vp);
      fs.writeFileSync(path.join(outLib, rel + ext), data);
      sizes[ext] = data.length;
    } catch {}
  }
  console.log(`OK ${mod} (${dt}ms) ${JSON.stringify(sizes)}`);
  process.exit(0);
}

// ---------------- Coordinator mode ----------------
const args = parseArgs(process.argv.slice(2));
const leanRuntimeJs = path.resolve(args["lean-runtime-js"]);
const leanWasmGz = path.resolve(args["lean-wasm-gz"]);
const leanSrc = path.resolve(args["lean-src"]);
const trustedSrc = path.resolve(args["trusted-src"]);
const dagFile = path.resolve(args["dag"]);
const workDir = path.resolve(args["work-dir"]);
const outDir = path.resolve(args["out-dir"]);
const concurrency = Number(args["jobs"] || 24);

const outLib = path.join(workDir, "oleans-wasm32");
const leanWasmRaw = path.join(workDir, "lean.wasm");
fs.mkdirSync(outLib, { recursive: true });
fs.mkdirSync(outDir, { recursive: true });

// Decompress lean.wasm once into workDir for worker reuse
const gzWasmBytes = fs.readFileSync(leanWasmGz);
const rawWasmBytes = zlib.gunzipSync(gzWasmBytes);
if (!fs.existsSync(leanWasmRaw) || fs.statSync(leanWasmRaw).size !== rawWasmBytes.length) {
  fs.writeFileSync(leanWasmRaw, rawWasmBytes);
}

// 1. Load 51-module Init.* foundation DAG
const dag = JSON.parse(fs.readFileSync(dagFile, "utf8"));
const graph = { ...dag.graph };
const initMods = Object.keys(dag.graph).sort();
const srcMap = new Map();
for (const mod of initMods) {
  const p = path.join(leanSrc, modToRel(mod) + ".lean");
  if (!fs.existsSync(p)) throw new Error(`Missing Init source: ${p}`);
  srcMap.set(mod, p);
}

// 2. Discover all Trusted.* modules and their import DAG
function walkLean(dir, acc = []) {
  for (const ent of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, ent.name);
    if (ent.isDirectory()) walkLean(full, acc);
    else if (ent.isFile() && ent.name.endsWith(".lean")) acc.push(full);
  }
  return acc;
}

const trustedFiles = walkLean(trustedSrc).sort();
const trustedMods = [];
const initSet = new Set(initMods);
for (const f of trustedFiles) {
  const rel = path.relative(trustedSrc, f).replace(/\.lean$/, "");
  const mod = rel.split(path.sep).join(".");
  trustedMods.push(mod);
  srcMap.set(mod, f);
  const txt = fs.readFileSync(f, "utf8");
  const imps = [];
  for (const line of txt.split("\n")) {
    const m = line.match(/^\s*(?:public\s+|meta\s+)?import\s+([A-Za-z0-9_.]+)/);
    if (m) imps.push(m[1]);
  }
  graph[mod] = imps;
}
trustedMods.sort();
const trustedSet = new Set(trustedMods);

// Verify closure: every Trusted.* import must be in Init.* (51 mods) or Trusted.*
for (const mod of trustedMods) {
  for (const dep of graph[mod]) {
    if (!initSet.has(dep) && !trustedSet.has(dep)) {
      throw new Error(`Trusted module ${mod} imports unbundled module ${dep}`);
    }
  }
}

const allMods = [...initMods, ...trustedMods];
function transDeps(mod) {
  const seen = new Set();
  const stack = [...(graph[mod] || [])];
  while (stack.length) {
    const d = stack.pop();
    if (seen.has(d)) continue;
    seen.add(d);
    for (const nd of graph[d] || []) stack.push(nd);
  }
  return [...seen].sort();
}

const done = new Set();
const inFlight = new Map();
const failed = [];

for (const mod of allMods) {
  const pOlean = path.join(outLib, modToRel(mod) + ".olean");
  const pIr = path.join(outLib, modToRel(mod) + ".ir");
  if (fs.existsSync(pOlean) && fs.statSync(pOlean).size > 0 && fs.existsSync(pIr)) {
    done.add(mod);
  }
}

console.log(
  `Compiling wasm32 Lean modules: ${initMods.length} Init + ${trustedMods.length} Trusted = ${allMods.length} total ` +
  `(${done.size} cached, ${allMods.length - done.size} to build, jobs=${concurrency})`
);

function runOne(mod) {
  return new Promise((resolve, reject) => {
    const payload = JSON.stringify({
      mod,
      srcFile: srcMap.get(mod),
      outLib,
      leanJs: leanRuntimeJs,
      leanWasmRaw,
      deps: transDeps(mod),
    });
    const child = spawn(process.execPath, [new URL(import.meta.url).pathname, "--compile-one", payload], {
      stdio: ["ignore", "pipe", "pipe"],
      env: process.env,
    });
    let log = "";
    child.stdout.on("data", (d) => { log += d.toString(); });
    child.stderr.on("data", (d) => { log += d.toString(); });
    child.on("close", (code) => {
      process.stdout.write(log);
      if (code === 0) resolve();
      else reject(new Error(`${mod} exited ${code}`));
    });
  });
}

const tStart = Date.now();
while (done.size < allMods.length) {
  const ready = allMods.filter(
    (m) => !done.has(m) && !inFlight.has(m) && (graph[m] || []).every((d) => done.has(d))
  );
  if (ready.length === 0 && inFlight.size === 0) {
    throw new Error(`Deadlock in DAG! remaining=${allMods.filter((m) => !done.has(m))}`);
  }
  const slots = Math.max(0, concurrency - inFlight.size);
  for (const mod of ready.slice(0, slots)) {
    const p = runOne(mod)
      .then(() => { inFlight.delete(mod); done.add(mod); })
      .catch((e) => { inFlight.delete(mod); failed.push(e); });
    inFlight.set(mod, p);
  }
  await Promise.race(inFlight.values());
  if (failed.length > 0) throw failed[0];
}
console.log(`Compiled all ${allMods.length} wasm32 modules in ${((Date.now() - tStart) / 1000).toFixed(1)}s!`);

// 3. Compile lightweight umbrella `Init.olean` re-exporting all 51 foundation modules
{
  const initUmbrellaSrc = path.join(workDir, "Init.lean");
  fs.writeFileSync(
    initUmbrellaSrc,
    "module\nprelude\n" + initMods.map((mod) => `public import ${mod}`).join("\n") + "\n"
  );
  const payload = JSON.stringify({
    mod: "Init",
    srcFile: initUmbrellaSrc,
    outLib,
    leanJs: leanRuntimeJs,
    leanWasmRaw,
    deps: initMods,
  });
  await new Promise((resolve, reject) => {
    const child = spawn(process.execPath, [new URL(import.meta.url).pathname, "--compile-one", payload], {
      stdio: "inherit",
      env: process.env,
    });
    child.on("close", (code) => (code === 0 ? resolve() : reject(new Error(`Init umbrella exited ${code}`))));
  });
}

// 4. Pack all 3 ANOL1 bundles
function buildPack(mods, exts, outName) {
  const entries = [];
  for (const mod of mods) {
    const rel = modToRel(mod);
    for (const ext of exts) {
      const hp = path.join(outLib, rel + ext);
      if (fs.existsSync(hp)) {
        entries.push({ relPath: rel + ext, data: fs.readFileSync(hp) });
      }
    }
  }
  const raw = packFiles(entries);
  const gz = zlib.gzipSync(raw, { level: 9 });
  fs.writeFileSync(path.join(outDir, outName), gz);
  return {
    asset_name: outName,
    modules_count: mods.length,
    files_packed: entries.length,
    bytes_gz: gz.length,
    bytes_raw: raw.length,
    sha256_gz: sha256(gz),
    sha256_raw: sha256(raw),
  };
}

const initWithUmbrella = [...initMods, "Init"];
const foundationMeta = buildPack(initWithUmbrella, BASE_EXTS, "lean-foundation-v4.35.0.anol1.gz.bin");
const foundationIrMeta = buildPack(initWithUmbrella, IR_EXTS, "lean-foundation-ir-v4.35.0.anol1.gz.bin");
const trustedMeta = buildPack(trustedMods, ALL_EXTS, "lean-trusted-v4.35.0.anol1.gz.bin");

// Copy lean.wasm.gz -> lean-v4.35.0.wasm.gz.bin and lean-runtime.js into outDir
fs.writeFileSync(path.join(outDir, "lean-v4.35.0.wasm.gz.bin"), gzWasmBytes);
const rtBytes = fs.readFileSync(leanRuntimeJs);
fs.writeFileSync(path.join(outDir, "lean-runtime.js"), rtBytes);

// 5. Real smoke test inside lean.wasm: import Trusted.MirSemantics in a `module` file!
{
  const createLean = require(leanRuntimeJs);
  let out = "";
  let err = "";
  const t0 = Date.now();
  const m = await createLean({
    noInitialRun: true,
    thisProgram: "/bin/lean",
    locateFile: () => leanWasmRaw,
    preRun: [(inst) => { inst.ENV.LEAN_PATH = "/lib/lean"; }],
    print: (s) => { out += s + "\n"; },
    printErr: (s) => { err += s + "\n"; },
  });
  m.FS.mkdirTree("/bin");
  m.FS.mkdirTree("/lib/lean");
  m.FS.mkdirTree("/work");
  for (const mod of [...initWithUmbrella, ...trustedMods]) {
    const rel = modToRel(mod);
    const dir = path.dirname(rel);
    if (dir !== ".") m.FS.mkdirTree("/lib/lean/" + dir);
    for (const ext of ALL_EXTS) {
      const hp = path.join(outLib, rel + ext);
      if (fs.existsSync(hp)) m.FS.writeFile("/lib/lean/" + rel + ext, fs.readFileSync(hp));
    }
  }
  const smokeSrc = `module
prelude
public import Trusted.MirSemantics
public import Trusted.Framework.Bridge

@[expose] public section
theorem trusted_smoke : (1 : Nat) + 1 = 2 := rfl
#print axioms trusted_smoke
end
`;
  m.FS.writeFile("/work/Smoke.lean", smokeSrc);
  let rc = 0;
  try {
    rc = m.callMain(["--json", "/work/Smoke.lean"]);
  } catch (e) {
    if (e && typeof e.status === "number") rc = e.status;
    else throw e;
  }
  console.log(`[SMOKE Trusted.MirSemantics] rc=${rc} (${Date.now() - t0}ms): ${out.trim()} ${err.trim()}`);
  if (rc !== 0) {
    throw new Error(`Trusted.MirSemantics smoke check failed (rc=${rc})`);
  }
}

const pin = {
  schema: "anneal-lean-release-pin/1",
  release_tag: "wasm-lean-v4.35.0-r1",
  repository: "google/anneal",
  toolchain: dag.toolchain || "leanprover/lean4:v4.35.0",
  shared_array_buffer: false,
  assets: {
    lean_wasm: {
      asset_name: "lean-v4.35.0.wasm.gz.bin",
      bytes_gz: gzWasmBytes.length,
      bytes_raw: rawWasmBytes.length,
      sha256_gz: sha256(gzWasmBytes),
      sha256_raw: sha256(rawWasmBytes),
    },
    foundation_pack: {
      ...foundationMeta,
      modules_count: initMods.length,
    },
    lean_runtime_js: {
      asset_name: "lean-runtime.js",
      bytes: rtBytes.length,
      sha256: sha256(rtBytes),
    },
  },
  overlays: {
    foundation_ir: {
      ...foundationIrMeta,
      modules_count: initMods.length,
    },
    trusted: trustedMeta,
  },
};

fs.writeFileSync(path.join(outDir, "lean-release-pin.json"), JSON.stringify(pin, null, 2) + "\n");
console.log("WROTE RELEASE PIN:\n" + JSON.stringify(pin, null, 2));
process.exit(0);
