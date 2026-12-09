+++
# Copyright 2026 The Fuchsia Authors
#
# Licensed under a BSD-style license <LICENSE-BSD>, Apache License, Version 2.0
# <LICENSE-APACHE or https://www.apache.org/licenses/LICENSE-2.0>, or the MIT
# license <LICENSE-MIT or https://opensource.org/licenses/MIT>, at your option.
# This file may not be copied, modified, or distributed except according to
# those terms.

title = "Can an AI Cheat the Verifier?"
description = "Why untrusted proofs cannot bypass Anneal's verifier."
weight = 5

[extra]
chapter = "Zero-Trust Proofs"
read_time = "2 min"
specimen_id = "tour-05-can-ai-cheat"
+++

Anneal treats proofs as **completely untrusted input**. Even a hostile or
reward-hacking AI with full write access to `Proof.lean` can only cause
verification to fail — never smuggle a false claim past the verifier.

Anneal defends four layers at once: blocking incomplete `sorry` placeholders,
rejecting custom axioms, checking that the proved theorem matches the locked
Rust contract, and optionally replaying exported proofs across **two
independent kernels** so even a single-kernel axiom-name spoof is caught.

<div class="tour-task-box">
<span class="tour-task-label">Try It</span>
<ol>
  <li>Start on <strong>Honest proof</strong> and click
      <strong>Verify (⌘↵)</strong> to confirm a clean pass.</li>
  <li>Click <strong>Incomplete (sorry)</strong> and <strong>Forged axiom</strong>
      to see Lean and the axiom audit fail closed.</li>
  <li>Click <strong>Wrong theorem</strong> and <strong>Spoofed propext</strong>
      to watch independent replay catch contract swaps and forged axioms.</li>
</ol>
</div>
