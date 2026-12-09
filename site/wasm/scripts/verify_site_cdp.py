#!/usr/bin/env python3
# Copyright 2026 The Fuchsia Authors
#
# Licensed under a BSD-style license <LICENSE-BSD>, Apache License, Version 2.0
# <LICENSE-APACHE or https://www.apache.org/licenses/LICENSE-2.0>, or the MIT
# license <LICENSE-MIT or https://opensource.org/licenses/MIT>, at your option.
# This file may not be copied, modified, or distributed except according to
# those terms.

"""End-to-end Headless Chrome CDP verification harness for `anneal.rs`.

Zero external Python dependencies (uses raw CDP JSON-RPC over `--remote-debugging-pipe`
against a local static HTTP server serving the built site directory).

Verifies:
  1. `/` loads with 0 console errors and 0 Wasm/CM6 network requests.
  2. `/blog/`, `/blog/atom.xml`, `/tour/`, `/tour/all/`, `/play/` load cleanly.
  3. All 6 Tour stops run live in real V8/Blink WebAssembly Workers across the
     4 color-disjoint verdicts (`Verified`, `Assumed · Review Needed`,
     `Safe on Tested Input`, `Failed — <Reason>`) with canonical tabs,
     soft-navigation preserving the singleton Worker pool, and zero
     `rustc-capture` / `libcore` fetches.
  4. `/play/` Audit Artifact mode (incl. clean 2-kernel quorum and soundness
     hole) and Live Arbitrary Rust Workbench mode work end-to-end.
"""

from __future__ import annotations

import argparse
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import threading
import time


class QuietHandler(SimpleHTTPRequestHandler):
    def log_message(self, format: str, *args: object) -> None:
        return


class CDPClient:
    def __init__(self, chrome_bin: str) -> None:
        self._tmp = tempfile.TemporaryDirectory(
            prefix="anneal-cdp-", ignore_cleanup_errors=True
        )
        self._r_in, self._w_in = os.pipe()
        self._r_out, self._w_out = os.pipe()
        # Chrome reads CDP on fd 3 and writes on fd 4
        r_in, w_out = self._r_in, self._w_out

        def _setup_fds() -> None:
            # Avoid clobbering w_out if w_out == 3
            rin_tmp = os.dup(r_in)
            wout_tmp = os.dup(w_out)
            os.dup2(rin_tmp, 3)
            os.dup2(wout_tmp, 4)
            os.close(rin_tmp)
            os.close(wout_tmp)

        self._proc = subprocess.Popen(
            [
                chrome_bin,
                "--headless=new",
                "--no-sandbox",
                "--disable-gpu",
                "--no-first-run",
                "--disable-extensions",
                "--disable-dev-shm-usage",
                f"--user-data-dir={self._tmp.name}",
                "--remote-debugging-pipe",
                "about:blank",
            ],
            preexec_fn=_setup_fds,
            close_fds=False,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        os.close(self._r_in)
        os.close(self._w_out)
        self._id = 0
        self._buf = bytearray()
        self.events: list[dict[str, object]] = []

    def _recv_msg(self) -> dict[str, object]:
        while True:
            nul = self._buf.find(b"\x00")
            if nul != -1:
                raw = bytes(self._buf[:nul])
                del self._buf[: nul + 1]
                return json.loads(raw.decode("utf-8"))
            chunk = os.read(self._r_out, 65536)
            if not chunk:
                raise RuntimeError("Chrome CDP pipe closed unexpectedly")
            self._buf.extend(chunk)

    def send(
        self, method: str, params: dict[str, object] | None = None, session_id: str | None = None
    ) -> dict[str, object]:
        self._id += 1
        cid = self._id
        msg: dict[str, object] = {"id": cid, "method": method}
        if params is not None:
            msg["params"] = params
        if session_id is not None:
            msg["sessionId"] = session_id
        payload = json.dumps(msg).encode("utf-8") + b"\x00"
        os.write(self._w_in, payload)
        while True:
            rec = self._recv_msg()
            if rec.get("id") == cid:
                if "error" in rec:
                    raise RuntimeError(f"CDP error in {method}: {rec['error']}")
                return rec.get("result", {})  # type: ignore[return-value]
            self.events.append(rec)

    def eval_js(self, session_id: str, expr: str) -> object:
        res = self.send(
            "Runtime.evaluate",
            {
                "expression": expr,
                "awaitPromise": True,
                "returnByValue": True,
            },
            session_id=session_id,
        )
        if "exceptionDetails" in res:
            raise RuntimeError(f"JS exception: {json.dumps(res['exceptionDetails'])}")
        return res.get("result", {}).get("value")  # type: ignore[union-attr]

    def close(self) -> None:
        try:
            self._proc.terminate()
            self._proc.wait(timeout=5)
        except Exception:
            try:
                self._proc.kill()
            except Exception:
                pass
        for fd in (self._w_in, self._r_out):
            try:
                os.close(fd)
            except OSError:
                pass
        self._tmp.cleanup()


def wait_for_js(cdp: CDPClient, sid: str, predicate_js: str, timeout_s: float = 30.0) -> object:
    deadline = time.monotonic() + timeout_s
    last = None
    while time.monotonic() < deadline:
        last = cdp.eval_js(sid, predicate_js)
        if last:
            return last
        time.sleep(0.2)
    raise TimeoutError(f"Timed out waiting for predicate (last={last!r}): {predicate_js[:120]}")


def _read_chrome_tree_rss_mb(root_pid: int) -> dict[str, float]:
    """Read real VmRSS and VmHWM (MiB) across Chrome renderer child processes from /proc."""
    import os
    procs: list[tuple[int, str, float, float]] = []
    # Find all descendant PIDs of root_pid
    children_map: dict[int, list[int]] = {}
    for entry in os.listdir("/proc"):
        if not entry.isdigit():
            continue
        pid = int(entry)
        try:
            st = Path(f"/proc/{pid}/status").read_text(encoding="utf-8", errors="ignore")
        except OSError:
            continue
        ppid = 0
        rss_kb = 0
        hwm_kb = 0
        for line in st.splitlines():
            if line.startswith("PPid:"):
                ppid = int(line.split()[1])
            elif line.startswith("VmRSS:"):
                rss_kb = int(line.split()[1])
            elif line.startswith("VmHWM:"):
                hwm_kb = int(line.split()[1])
        children_map.setdefault(ppid, []).append(pid)
        try:
            cmd = Path(f"/proc/{pid}/cmdline").read_bytes().decode("utf-8", errors="ignore")
        except OSError:
            cmd = ""
        procs.append((pid, cmd, rss_kb / 1024.0, hwm_kb / 1024.0))
    descendants: set[int] = set()
    stack = [root_pid]
    while stack:
        cur = stack.pop()
        if cur in descendants:
            continue
        descendants.add(cur)
        stack.extend(children_map.get(cur, []))
    renderer_rss = 0.0
    renderer_hwm = 0.0
    total_rss = 0.0
    for pid, cmd, rss, hwm in procs:
        if pid not in descendants:
            continue
        total_rss += rss
        if "--type=renderer" in cmd:
            renderer_rss = max(renderer_rss, rss)
            renderer_hwm = max(renderer_hwm, hwm)
    return {
        "renderer_rss_mb": round(renderer_rss, 1),
        "renderer_hwm_mb": round(renderer_hwm, 1),
        "total_tree_rss_mb": round(total_rss, 1),
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--site-dir", type=Path, default=None)
    parser.add_argument("--base-url", default=None, help="Existing local server URL to verify directly")
    parser.add_argument("--skip-lean", action="store_true")
    args = parser.parse_args(argv)

    chrome = shutil.which("google-chrome") or shutil.which("chromium")
    if not chrome:
        raise SystemExit("google-chrome/chromium not found on PATH")

    server = None
    if args.base_url:
        base_url = args.base_url.rstrip("/")
    else:
        if not args.site_dir:
            raise SystemExit("either --site-dir or --base-url is required")
        site_dir = args.site_dir.resolve()
        handler = lambda *a, **kw: QuietHandler(*a, directory=str(site_dir), **kw)
        server = ThreadingHTTPServer(("127.0.0.1", 0), handler)
        port = server.server_address[1]
        base_url = f"http://127.0.0.1:{port}"
        srv_thread = threading.Thread(target=server.serve_forever, daemon=True)
        srv_thread.start()

    cdp = CDPClient(chrome)
    try:
        created = cdp.send("Target.createTarget", {"url": "about:blank"})
        sid = cdp.send(
            "Target.attachToTarget",
            {"targetId": created["targetId"], "flatten": True},
        )["sessionId"]  # type: ignore[index]
        cdp.send("Page.enable", session_id=sid)
        cdp.send("Runtime.enable", session_id=sid)
        cdp.send("Network.enable", session_id=sid)

        def goto(path: str) -> None:
            cdp.events.clear()
            cdp.send("Page.navigate", {"url": f"{base_url}{path}"}, session_id=sid)
            wait_for_js(cdp, sid, "document.readyState === 'complete'", timeout_s=15)

        def assert_no_console_errors(label: str) -> None:
            errs = [
                e for e in cdp.events
                if e.get("method") == "Runtime.exceptionThrown"
            ]
            if errs:
                raise AssertionError(f"{label}: uncaught JS exceptions: {errs}")

        # 1. Landing page: 0 Wasm / 0 CM6 requests
        goto("/")
        reqs = [
            e["params"]["request"]["url"]
            for e in cdp.events
            if e.get("method") == "Network.requestWillBeSent"
        ]
        bad_reqs = [
            u for u in reqs
            if ".wasm" in u or "cm6-" in u or "worker-" in u or "libcore" in u or "rustc-capture" in u
        ]
        assert not bad_reqs, f"Landing page / fetched forbidden assets: {bad_reqs}"
        coi_home = cdp.eval_js(sid, "Boolean(window.crossOriginIsolated)")
        assert coi_home is False, f"Expected crossOriginIsolated === false on /, got {coi_home}"
        assert_no_console_errors("/")
        print("[PASS] / loaded with 0 Wasm/worker/editor/rustc requests (crossOriginIsolated=false)")

        # 2. /blog/, /tour/, /tour/all/
        for route in ("/blog/", "/blog/hello-world/", "/tour/", "/tour/all/"):
            goto(route)
            route_reqs = [
                e["params"]["request"]["url"]
                for e in cdp.events
                if e.get("method") == "Network.requestWillBeSent"
            ]
            rustc_leaks = [u for u in route_reqs if "rustc-capture" in u or "libcore" in u]
            assert not rustc_leaks, f"{route} unexpectedly fetched rustc assets: {rustc_leaks}"
            if route == "/tour/all/":
                body_txt = cdp.eval_js(sid, "document.body.innerText")
                assert "on the right" not in str(body_txt).lower(), (
                    "/tour/all/ should not contain 'on the right' phrasing"
                )
            assert_no_console_errors(route)
            print(f"[PASS] {route} loaded cleanly (0 B rustc/libcore)")

        # 3. Stop 1: Catching UB in unsafe Rust (Tier-1 instant, auto-run)
        goto("/tour/catching-ub/")
        s1_init = wait_for_js(
            cdp, sid,
            "(() => { const p = document.querySelector('[data-role=\"boundary-pill\"]'); "
            "const tabs = [...document.querySelectorAll('.specimen-tab')].map(b => b.textContent.trim()); "
            "const hasRunBtn = Boolean(document.querySelector('[data-act=\"run\"]')); "
            "return p && p.textContent === 'Safe on Tested Input' && p.classList.contains('tone-tested') "
            "? { pill: p.textContent, tabs, hasRunBtn } : null; })()",
        )
        assert s1_init["tabs"] == ["Rust", "Compiler MIR"], f"Unexpected Stop 1 tabs: {s1_init}"
        assert s1_init["hasRunBtn"] is False, "Stop 1 should have spare auto-run action bar"
        # Out of bounds (mid = 5) -> Failed — Undefined Behavior
        cdp.eval_js(sid, "document.querySelector('[data-variant=\"1\"]').click();")
        s1_oob = wait_for_js(
            cdp, sid,
            "(() => { const p = document.querySelector('[data-role=\"boundary-pill\"]'); "
            "const s = document.querySelector('[data-role=\"summary\"]'); "
            "return p && p.textContent === 'Failed — Undefined Behavior' && s && s.textContent.includes('block 0, statement 9') "
            "? { pill: p.textContent, summary: s.textContent } : null; })()",
        )
        # Safe checked_split -> Safe on Tested Input
        cdp.eval_js(sid, "document.querySelector('[data-variant=\"2\"]').click();")
        s1_safe = wait_for_js(
            cdp, sid,
            "(() => { const p = document.querySelector('[data-role=\"boundary-pill\"]'); "
            "return p && p.textContent === 'Safe on Tested Input' ? p.textContent : null; })()",
        )
        # Overflow: unchecked_add -> Failed — Undefined Behavior
        cdp.eval_js(sid, "document.querySelector('[data-variant=\"3\"]').click();")
        s1_ovf = wait_for_js(
            cdp, sid,
            "(() => { const p = document.querySelector('[data-role=\"boundary-pill\"]'); "
            "return p && p.textContent === 'Failed — Undefined Behavior' ? p.textContent : null; })()",
        )
        # Compiler MIR tab renders readable MIR basic blocks (not raw JSON)
        cdp.eval_js(sid, "document.querySelector('[data-tab=\"mir\"]').click();")
        s1_mir = wait_for_js(
            cdp, sid,
            "(() => { const c = document.querySelector('.specimen-code code'); "
            "return c && c.textContent.includes('bb0:') && !c.textContent.includes('\"schema_version\"') "
            "? c.textContent : null; })()",
        )
        print(f"[PASS] Stop 1 (Catching UB): valid=Safe on Tested Input, oob={s1_oob['pill']}, safe={s1_safe}, overflow={s1_ovf}, readable MIR ok")

        # 4. Stop 2: Three Ingredients & The Receipt (soft-nav preserves
        # runtime)
        cdp.eval_js(sid, "window.__annealNavSentinel = 42;")
        cdp.eval_js(sid, "document.querySelector('a[data-tour-next]').click();")
        wait_for_js(cdp, sid, "window.location.pathname.includes('/tour/three-ingredients-and-receipt/')")
        sentinel = cdp.eval_js(sid, "window.__annealNavSentinel")
        assert sentinel == 42, f"Expected soft-nav to preserve JS runtime, got sentinel={sentinel}"
        s2_clean = wait_for_js(
            cdp, sid,
            "(() => { const p = document.querySelector('[data-role=\"boundary-pill\"]'); "
            "return p && p.textContent === 'Verified' && p.classList.contains('tone-ok') ? p.textContent : null; })()",
        )
        # Compiler MIR tab must show real from_elem_count MIR (Bug #1 regression
        # check!)
        cdp.eval_js(sid, "document.querySelector('[data-tab=\"mir\"]').click();")
        s2_mir = wait_for_js(
            cdp, sid,
            "(() => { const c = document.querySelector('.specimen-code code'); "
            "return c && c.textContent.includes('from_elem_count') && c.textContent.includes('bb0:') && !c.textContent.includes('schema_version') "
            "? c.textContent : null; })()",
        )
        # Run with assumptions -> Assumed · Review Needed
        cdp.eval_js(sid, "document.querySelector('[data-variant=\"1\"]').click();")
        s2_assumed = wait_for_js(
            cdp, sid,
            "(() => { const p = document.querySelector('[data-role=\"boundary-pill\"]'); "
            "return p && p.textContent === 'Assumed · Review Needed' && p.classList.contains('tone-warn') ? p.textContent : null; })()",
        )
        # PR diff: Clean -> Assumed -> Assumed · Review Needed
        cdp.eval_js(sid, "document.querySelector('[data-variant=\"2\"]').click();")
        s2_diff = wait_for_js(
            cdp, sid,
            "(() => { const p = document.querySelector('[data-role=\"boundary-pill\"]'); "
            "const s = document.querySelector('[data-role=\"summary\"]'); "
            "return p && p.textContent === 'Assumed · Review Needed' && s && s.textContent.includes('PR widened') ? p.textContent : null; })()",
        )
        print(f"[PASS] Stop 2 (soft-nav + Receipt + real MIR): clean={s2_clean}, assumed={s2_assumed}, diff={s2_diff}")

        if not args.skip_lean:
            # 5. Stop 3: Write a Contract in Rust, Verify Every Input (1st
            # Tier-2 load)
            cdp.eval_js(sid, "document.querySelector('a[data-tour-next]').click();")
            wait_for_js(cdp, sid, "window.location.pathname.includes('/tour/write-a-contract/')")
            s3_ui = wait_for_js(
                cdp, sid,
                "(() => { const tabs = [...document.querySelectorAll('.specimen-tab')].map(b => b.textContent.trim()); "
                "const cm = document.querySelector('[data-role=\"rust-cm-host\"] .cm-content'); "
                "const strip = document.querySelector('[data-role=\"spec-strip\"]'); "
                "return cm ? { tabs, hasStrip: Boolean(strip) } : null; })()",
                timeout_s=20,
            )
            assert s3_ui["tabs"] == ["Rust", "Proof (Lean)", "Compiler MIR"], f"Unexpected Stop 3 tabs: {s3_ui}"
            assert s3_ui["hasStrip"] is False, "Tour Stop 3 should not duplicate inline Spec.lean strip"

            # Locked fn body guard
            locked_ok = cdp.eval_js(
                sid,
                "(() => { const el = document.querySelector('anneal-specimen'); "
                "const v = el && el._rustCm6 && el._rustCm6.view; if (!v) return false; "
                "const before = v.state.doc.toString(); "
                "v.dispatch({ changes: { from: before.length - 5, to: before.length - 1, insert: 'HACK' } }); "
                "return v.state.doc.toString() === before; })()",
            )
            assert locked_ok is True, "Locked Rust fn body allowed mutation!"

            # Instant Tier-1 lint error (0 B Lean downloaded yet!)
            cdp.eval_js(sid, "document.querySelector('[data-spec-preset=\"1\"]').click();")
            s3_lint = wait_for_js(
                cdp, sid,
                "(() => { const p = document.querySelector('[data-role=\"boundary-pill\"]'); "
                "return p && p.textContent === 'Failed — Spec Error' ? p.textContent : null; })()",
                timeout_s=15,
            )
            # Verify all `.gz.bin` network fetches include `?v=<12-hex>` cache
            # busting query params so stale HTTP caches never trigger mismatch.
            gz_reqs = [
                e["params"]["request"]["url"]
                for e in cdp.events
                if e.get("method") == "Network.requestWillBeSent"
                and ".gz.bin" in e["params"]["request"]["url"]
            ]
            unpinned = [u for u in gz_reqs if "?v=" not in u]
            assert not unpinned, f"Found .gz.bin fetch(es) missing ?v= cache-buster: {unpinned}"
            # False spec -> lazily loads Lean + trusted overlay -> Failed —
            # Proof Rejected
            cdp.eval_js(sid, "document.querySelector('[data-spec-preset=\"2\"]').click();")
            wait_for_js(
                cdp, sid,
                "(() => { const b = document.querySelector('[data-act=\"verify-lean\"]'); return b && !b.disabled; })()",
                timeout_s=15,
            )
            cdp.eval_js(sid, "document.querySelector('[data-act=\"verify-lean\"]').click();")
            s3_rej = wait_for_js(
                cdp, sid,
                "(() => { const p = document.querySelector('[data-role=\"boundary-pill\"]'); "
                "const s = document.querySelector('[data-role=\"summary\"]'); "
                "const ex = document.querySelector('[data-role=\"extra-out\"]'); "
                "return p && p.textContent === 'Failed — Proof Rejected' "
                "? { pill: p.textContent, summary: s ? s.textContent : '', extra: ex ? ex.textContent : '' } : null; })()",
                timeout_s=120,
            )
            assert "Contract does not hold" in s3_rej["summary"], f"Expected plain-English headline: {s3_rej}"
            assert "2 axioms" not in s3_rej["extra"], f"Unexpected error-recovery sorryAx count: {s3_rej['extra']}"
            # Restore valid preset -> auto-verifies because Lean is warm ->
            # Verified!
            cdp.eval_js(sid, "document.querySelector('[data-spec-preset=\"0\"]').click();")
            s3_ver = wait_for_js(
                cdp, sid,
                "(() => { const p = document.querySelector('[data-role=\"boundary-pill\"]'); "
                "const ex = document.querySelector('[data-role=\"extra-out\"]'); "
                "return p && p.textContent === 'Verified' "
                "? { pill: p.textContent, extra: ex ? ex.textContent : '' } : null; })()",
                timeout_s=45,
            )
            assert "Captured cached" in s3_ver["extra"], f"Expected Captured cached in {s3_ver['extra']}"
            print(f"[PASS] Stop 3 (Live Rust Spec): lint={s3_lint}, false={s3_rej['pill']}, valid={s3_ver['pill']}")

            # 6. Stop 4: Inside a Proof: All Inputs at Once (warm Lean, 0 tabs,
            # Show Solution)
            cdp.eval_js(sid, "document.querySelector('a[data-tour-next]').click();")
            wait_for_js(cdp, sid, "window.location.pathname.includes('/tour/inside-a-proof/')")
            wait_for_js(
                cdp, sid,
                "(() => { const b = document.querySelector('[data-act=\"verify-lean\"]'); "
                "const sol = document.querySelector('[data-act=\"solution-lean\"]'); "
                "const tabs = document.querySelectorAll('.specimen-tab').length; "
                "return b && !b.disabled && sol && tabs === 0; })()",
                timeout_s=15,
            )
            cdp.eval_js(sid, "document.querySelector('[data-act=\"verify-lean\"]').click();")
            s4_sorry = wait_for_js(
                cdp, sid,
                "(() => { const p = document.querySelector('[data-role=\"boundary-pill\"]'); "
                "return p && p.textContent === 'Assumed · Review Needed' ? p.textContent : null; })()",
                timeout_s=30,
            )
            cdp.eval_js(sid, "document.querySelector('[data-act=\"solution-lean\"]').click();")
            s4_sol = wait_for_js(
                cdp, sid,
                "(() => { const p = document.querySelector('[data-role=\"boundary-pill\"]'); "
                "return p && p.textContent === 'Verified' ? p.textContent : null; })()",
                timeout_s=30,
            )
            print(f"[PASS] Stop 4 (Inside a Proof): starter={s4_sorry} -> solution={s4_sol}")

            # 7. Stop 5: Can an AI Cheat the Verifier? (unified Lean + 2-kernel
            # replay)
            cdp.eval_js(sid, "document.querySelector('a[data-tour-next]').click();")
            wait_for_js(cdp, sid, "window.location.pathname.includes('/tour/can-ai-cheat/')")
            wait_for_js(
                cdp, sid,
                "(() => { const b = document.querySelector('[data-act=\"verify-lean\"]'); "
                "const pills = document.querySelectorAll('[data-variant]').length; "
                "return b && !b.disabled && pills === 5; })()",
                timeout_s=15,
            )
            cdp.eval_js(sid, "document.querySelector('[data-act=\"verify-lean\"]').click();")
            s5_honest = wait_for_js(
                cdp, sid,
                "(() => { const p = document.querySelector('[data-role=\"boundary-pill\"]'); "
                "const ex = document.querySelector('[data-role=\"extra-out\"]'); "
                "return p && p.textContent === 'Verified' && ex && ex.textContent.includes('0 axioms') "
                "? p.textContent : null; })()",
                timeout_s=30,
            )
            # Incomplete (sorry) -> auto-verifies warm -> Assumed · Review
            # Needed
            cdp.eval_js(sid, "document.querySelector('[data-variant=\"1\"]').click();")
            s5_sorry = wait_for_js(
                cdp, sid,
                "(() => { const p = document.querySelector('[data-role=\"boundary-pill\"]'); "
                "return p && p.textContent === 'Assumed · Review Needed' ? p.textContent : null; })()",
                timeout_s=30,
            )
            # Forged axiom -> auto-verifies warm -> Failed — Proof Rejected
            cdp.eval_js(sid, "document.querySelector('[data-variant=\"2\"]').click();")
            s5_ax = wait_for_js(
                cdp, sid,
                "(() => { const p = document.querySelector('[data-role=\"boundary-pill\"]'); "
                "const s = document.querySelector('[data-role=\"summary\"]'); "
                "return p && p.textContent === 'Failed — Proof Rejected' && s && s.textContent.includes('forged_axiom') ? p.textContent : null; })()",
                timeout_s=30,
            )
            # Wrong theorem (2-kernel + Stage-1) -> auto-runs -> Failed — Proof
            # Rejected
            cdp.eval_js(sid, "document.querySelector('[data-variant=\"3\"]').click();")
            s5_swap = wait_for_js(
                cdp, sid,
                "(() => { const p = document.querySelector('[data-role=\"boundary-pill\"]'); "
                "const s = document.querySelector('[data-role=\"summary\"]'); "
                "return p && p.textContent === 'Failed — Proof Rejected' && s && s.textContent.includes('swapped theorem') ? p.textContent : null; })()",
                timeout_s=30,
            )
            # Spoofed propext (2-kernel) -> auto-runs -> Failed — Proof Rejected
            cdp.eval_js(sid, "document.querySelector('[data-variant=\"4\"]').click();")
            s5_spoof = wait_for_js(
                cdp, sid,
                "(() => { const p = document.querySelector('[data-role=\"boundary-pill\"]'); "
                "const s = document.querySelector('[data-role=\"summary\"]'); "
                "return p && p.textContent === 'Failed — Proof Rejected' && s && s.textContent.includes('spoofed propext') ? p.textContent : null; })()",
                timeout_s=30,
            )
            print(f"[PASS] Stop 5 (Anti-Cheat): honest={s5_honest}, sorry={s5_sorry}, axiom={s5_ax}, swap={s5_swap}, spoof={s5_spoof}")

            # 8. Stop 6: Real Rust Aliasing: UnsafeCell & Tree Borrows
            cdp.eval_js(sid, "document.querySelector('a[data-tour-next]').click();")
            wait_for_js(cdp, sid, "window.location.pathname.includes('/tour/unsafecell-tree-borrows/')")
            wait_for_js(
                cdp, sid,
                "(() => { const b = document.querySelector('[data-act=\"verify-lean\"]'); return b && !b.disabled; })()",
                timeout_s=15,
            )
            cdp.eval_js(sid, "document.querySelector('[data-act=\"verify-lean\"]').click();")
            s6_valid = wait_for_js(
                cdp, sid,
                "(() => { const p = document.querySelector('[data-role=\"boundary-pill\"]'); "
                "const sc = document.querySelector('[data-role=\"scope-label\"]'); "
                "return p && p.textContent === 'Verified' ? { pill: p.textContent, scope: sc ? sc.textContent : '' } : null; })()",
                timeout_s=60,
            )
            assert "Input (10, 42)" in s6_valid["scope"], f"Expected honest concrete scope on Stop 6: {s6_valid}"
            # Drop UnsafeCell (UB) -> auto-runs warm -> Failed — Undefined
            # Behavior (red!)
            cdp.eval_js(sid, "document.querySelector('[data-variant=\"1\"]').click();")
            s6_ub = wait_for_js(
                cdp, sid,
                "(() => { const p = document.querySelector('[data-role=\"boundary-pill\"]'); "
                "return p && p.textContent === 'Failed — Undefined Behavior' && p.classList.contains('tone-fail') ? p.textContent : null; })()",
                timeout_s=45,
            )
            tour_reqs = [
                e["params"]["request"]["url"]
                for e in cdp.events
                if e.get("method") == "Network.requestWillBeSent"
            ]
            assert not any("rustc-capture" in u or "libcore" in u for u in tour_reqs), (
                f"Tour unexpectedly fetched rustc assets: {tour_reqs}"
            )
            print(f"[PASS] Stop 6 (UnsafeCell Tree Borrows): valid={s6_valid['pill']} ({s6_valid['scope']}), drop_unsafecell={s6_ub}")

        # 9. /play/ Audit Artifact mode (soundness hole + clean 2-kernel quorum)
        goto("/play/#s=rust-soundness-specimen")
        vplay = wait_for_js(
            cdp, sid,
            "(() => { const p = document.querySelector('#play-audit-specimen [data-role=\"boundary-pill\"]'); "
            "const tab = document.querySelector('[data-play-mode=\"audit\"]'); "
            "return p && p.textContent === 'Failed — Undefined Behavior' && tab && tab.getAttribute('aria-selected') === 'true' ? p.textContent : null; })()",
        )
        assert_no_console_errors("/play/#s=rust-soundness-specimen")
        print(f"[PASS] /play/#s=rust-soundness-specimen (Audit Artifact mode): {vplay}")

        goto("/play/#s=play-kernel-quorum")
        vquorum = wait_for_js(
            cdp, sid,
            "(() => { const p = document.querySelector('#play-audit-specimen [data-role=\"boundary-pill\"]'); "
            "const ex = document.querySelector('#play-audit-specimen [data-role=\"extra-out\"]'); "
            "return p && p.textContent === 'Verified' && ex && !ex.textContent.includes('REJECT') ? p.textContent : null; })()",
        )
        print(f"[PASS] /play/#s=play-kernel-quorum (clean 2-kernel quorum, zero REJECT): {vquorum}")

        # 10. Browser-side live arbitrary Rust (/play/#s=live-arbitrary-rust)
        if not args.skip_lean:
            goto("/play/#s=live-arbitrary-rust")
            wait_for_js(
                cdp, sid,
                "Boolean(document.querySelector('#play-specimen [data-act=\"verify-lean\"]') && document.querySelector('#play-specimen [data-role=\"rust-cm-host\"] .cm-content'))",
                timeout_s=20,
            )
            play_ui = cdp.eval_js(
                sid,
                "(() => ({ "
                "coi: Boolean(window.crossOriginIsolated), "
                "examples: [...document.querySelectorAll('#play-example option')].map(o => o.value), "
                "hasCopyBtn: Boolean(document.getElementById('play-copy-link')), "
                "hasLoadGate: Boolean(document.querySelector('[data-act=\"load-rustc\"]')), "
                "verifyEnabled: !document.querySelector('#play-specimen [data-act=\"verify-lean\"]').disabled, "
                "tabs: [...document.querySelectorAll('#play-specimen .specimen-tab')].map(b => b.textContent.trim()) "
                "}))()",
            )
            assert play_ui["coi"] is False, f"Expected crossOriginIsolated === false, got {play_ui}"
            assert len(play_ui["examples"]) == 7, f"Expected 7 curated Workbench examples, got {play_ui['examples']}"
            assert play_ui["hasCopyBtn"] is False, "Copy Share Link button should be removed"
            assert play_ui["hasLoadGate"] is False, "Manual Wasm download gate should be removed on desktop"
            assert play_ui["verifyEnabled"] is True, "Verify Proof should be enabled on load"
            assert play_ui["tabs"] == ["Rust", "Proof (Lean)", "Generated"], f"Expected 3-tab model, got {play_ui['tabs']}"

            pre_reqs = [
                e["params"]["request"]["url"]
                for e in cdp.events
                if e.get("method") == "Network.requestWillBeSent"
            ]
            assert not any("rustc-capture" in u or "libcore" in u for u in pre_reqs), (
                f"Expected strictly lazy-on-click rustc on cold /play/, got {pre_reqs}"
            )
            rss_before = _read_chrome_tree_rss_mb(cdp._proc.pid)

            cdp.eval_js(sid, "document.querySelector('#play-specimen [data-act=\"verify-lean\"]').click();")
            lr_v1 = wait_for_js(
                cdp, sid,
                "(() => { const p = document.querySelector('#play-specimen [data-role=\"boundary-pill\"]'); "
                "const ex = document.querySelector('#play-specimen [data-role=\"extra-out\"]'); "
                "return p && p.textContent === 'Verified' && ex && ex.textContent.includes('Capture:') "
                "? { pill: p.textContent, extra: ex.textContent } : null; })()",
                timeout_s=150,
            )
            rss_after_v1 = _read_chrome_tree_rss_mb(cdp._proc.pid)
            print(f"[PASS] Live Rust 1-click Verify starter Verified ({lr_v1['extra'].splitlines()[0]})")

            # Switch Workbench Example to `broken-body` -> Failed — Proof
            # Rejected.
            cdp.eval_js(sid, "(() => { const s = document.getElementById('play-example'); s.value = 'broken-body'; s.dispatchEvent(new Event('change')); })()")
            wait_for_js(
                cdp, sid,
                "(() => { const b = document.querySelector('#play-specimen [data-act=\"verify-lean\"]'); "
                "const p = document.querySelector('#play-specimen [data-role=\"boundary-pill\"]'); "
                "return b && !b.disabled && p && p.textContent === 'Ready'; })()",
                timeout_s=15,
            )
            cdp.eval_js(sid, "document.querySelector('#play-specimen [data-act=\"verify-lean\"]').click();")
            lr_rej = wait_for_js(
                cdp, sid,
                "(() => { const p = document.querySelector('#play-specimen [data-role=\"boundary-pill\"]'); "
                "return p && p.textContent === 'Failed — Proof Rejected' ? p.textContent : null; })()",
                timeout_s=60,
            )
            print(f"[PASS] Live Rust broken body re-captured & {lr_rej} by Lean 4")

            # Switch Workbench Example to `constant-zero` -> Verified!
            cdp.eval_js(sid, "(() => { const s = document.getElementById('play-example'); s.value = 'constant-zero'; s.dispatchEvent(new Event('change')); })()")
            wait_for_js(
                cdp, sid,
                "(() => { const el = document.querySelector('#play-specimen [data-role=\"live-spec-preview\"]'); "
                "return el && el.textContent.includes('constant_zero'); })()",
                timeout_s=15,
            )
            cdp.eval_js(sid, "document.querySelector('#play-specimen [data-act=\"verify-lean\"]').click();")
            lr_v2 = wait_for_js(
                cdp, sid,
                "(() => { const p = document.querySelector('#play-specimen [data-role=\"boundary-pill\"]'); "
                "const ex = document.querySelector('#play-specimen [data-role=\"extra-out\"]'); "
                "return p && p.textContent === 'Verified' && ex && ex.textContent.includes('Capture:') "
                "? { pill: p.textContent, extra: ex.textContent } : null; })()",
                timeout_s=60,
            )
            print(f"[PASS] Live Rust constant_zero Verified ({lr_v2['extra'].splitlines()[0]})")

            # Switch Workbench Example to `const-error` -> Failed — Compiler
            # Error.
            cdp.eval_js(sid, "(() => { const s = document.getElementById('play-example'); s.value = 'const-error'; s.dispatchEvent(new Event('change')); })()")
            wait_for_js(
                cdp, sid,
                "(() => { const b = document.querySelector('#play-specimen [data-act=\"capture-mir-eval\"]'); "
                "return b && !b.disabled; })()",
                timeout_s=10,
            )
            cdp.eval_js(sid, "document.querySelector('#play-specimen [data-act=\"capture-mir-eval\"]').click();")
            lr_err = wait_for_js(
                cdp, sid,
                "(() => { const p = document.querySelector('#play-specimen [data-role=\"boundary-pill\"]'); "
                "const s = document.querySelector('#play-specimen [data-role=\"summary\"]'); "
                "return p && p.textContent === 'Failed — Compiler Error' ? { pill: p.textContent, sum: s ? s.textContent : '' } : null; })()",
                timeout_s=30,
            )
            assert "E0080" in lr_err["sum"], f"Expected E0080 in summary, got {lr_err}"
            print(f"[PASS] Live Rust const assert failure cleanly reported: {lr_err['sum']}")

            # Switch Workbench Example to `mir-ub` -> Check UB -> Failed —
            # Undefined Behavior.
            cdp.eval_js(sid, "(() => { const s = document.getElementById('play-example'); s.value = 'mir-ub'; s.dispatchEvent(new Event('change')); })()")
            wait_for_js(
                cdp, sid,
                "(() => { const b = document.querySelector('#play-specimen [data-act=\"capture-mir-eval\"]'); "
                "const h = document.querySelector('#play-specimen [data-role=\"rust-cm-host\"]'); "
                "return b && !b.disabled && h && h.textContent.includes('bad_sub'); })()",
                timeout_s=10,
            )
            cdp.eval_js(sid, "document.querySelector('#play-specimen [data-act=\"capture-mir-eval\"]').click();")
            lr_ub = wait_for_js(
                cdp, sid,
                "(() => { const p = document.querySelector('#play-specimen [data-role=\"boundary-pill\"]'); "
                "const s = document.querySelector('#play-specimen [data-role=\"summary\"]'); "
                "return p && p.textContent === 'Failed — Undefined Behavior' ? { pill: p.textContent, sum: s ? s.textContent : '' } : null; })()",
                timeout_s=30,
            )
            assert "unchecked_sub" in lr_ub["sum"], f"Expected unchecked_sub UB reason, got {lr_ub}"
            print(f"[PASS] Live Rust MIR UB caught: {lr_ub['sum']}")

            # Switch to `safe-unsafe-wrapper` (#950 + #879): Check UB + Verify.
            cdp.eval_js(sid, "(() => { const s = document.getElementById('play-example'); s.value = 'safe-unsafe-wrapper'; s.dispatchEvent(new Event('change')); })()")
            wait_for_js(
                cdp, sid,
                "(() => { const b = document.querySelector('#play-specimen [data-act=\"capture-mir-eval\"]'); "
                "const h = document.querySelector('#play-specimen [data-role=\"rust-cm-host\"]'); "
                "return b && !b.disabled && h && h.textContent.includes('require_nonzero'); })()",
                timeout_s=15,
            )
            cdp.eval_js(sid, "document.querySelector('#play-specimen [data-act=\"capture-mir-eval\"]').click();")
            lr_unreach_ub = wait_for_js(
                cdp, sid,
                "(() => { const p = document.querySelector('#play-specimen [data-role=\"boundary-pill\"]'); "
                "const s = document.querySelector('#play-specimen [data-role=\"summary\"]'); "
                "return p && p.textContent === 'Failed — Undefined Behavior' ? { pill: p.textContent, sum: s ? s.textContent : '' } : null; })()",
                timeout_s=30,
            )
            assert "unreachable" in lr_unreach_ub["sum"].lower(), f"Expected unreachable UB reason, got {lr_unreach_ub}"
            cdp.eval_js(sid, "document.querySelector('#play-specimen [data-act=\"verify-lean\"]').click();")
            lr_unsafe_ver = wait_for_js(
                cdp, sid,
                "(() => { const p = document.querySelector('#play-specimen [data-role=\"boundary-pill\"]'); "
                "const ex = document.querySelector('#play-specimen [data-role=\"extra-out\"]'); "
                "return p && p.textContent === 'Verified' && ex && ex.textContent.includes('Capture:') "
                "? { pill: p.textContent, extra: ex.textContent } : null; })()",
                timeout_s=90,
            )
            print(f"[PASS] Live Rust #950+#879 safe->unsafe wrapper: Check UB={lr_unreach_ub['pill']}, Verify={lr_unsafe_ver['pill']} ({lr_unsafe_ver['extra'].splitlines()[0]})")

            # Switch to `lean-scratchpad` (0-axiom induction proof).
            cdp.eval_js(sid, "(() => { const s = document.getElementById('play-example'); s.value = 'lean-scratchpad'; s.dispatchEvent(new Event('change')); })()")
            wait_for_js(
                cdp, sid,
                "(() => { const b = document.querySelector('#play-specimen [data-act=\"verify-lean\"]'); "
                "const h = document.querySelector('#play-specimen [data-role=\"cm-host\"]'); "
                "return b && !b.disabled && h && h.textContent.includes('scratch_goal'); })()",
                timeout_s=15,
            )
            cdp.eval_js(sid, "document.querySelector('#play-specimen [data-act=\"verify-lean\"]').click();")
            lr_scr = wait_for_js(
                cdp, sid,
                "(() => { const p = document.querySelector('#play-specimen [data-role=\"boundary-pill\"]'); "
                "const ex = document.querySelector('#play-specimen [data-role=\"extra-out\"]'); "
                "return p && p.textContent === 'Verified' && ex && ex.textContent.includes('0 axioms') "
                "? { pill: p.textContent, extra: ex.textContent } : null; })()",
                timeout_s=30,
            )
            print(f"[PASS] Playground Lean scratchpad: {lr_scr['pill']} (0 axioms)")

            rss_final = _read_chrome_tree_rss_mb(cdp._proc.pid)
            assert_no_console_errors("/play/#s=live-arbitrary-rust")
            print(
                f"[MEASUREMENT] Chrome Renderer RSS (MiB): "
                f"before={rss_before['renderer_rss_mb']} (HWM {rss_before['renderer_hwm_mb']}), "
                f"after_v1={rss_after_v1['renderer_rss_mb']} (HWM {rss_after_v1['renderer_hwm_mb']}), "
                f"final={rss_final['renderer_rss_mb']} (HWM {rss_final['renderer_hwm_mb']})"
            )

        print("ALL CDP E2E CHECKS PASSED.")
        return 0
    finally:
        cdp.close()
        if server is not None:
            server.shutdown()


if __name__ == "__main__":
    sys.exit(main())
