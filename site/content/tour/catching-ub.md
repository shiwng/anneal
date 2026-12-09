+++
# Copyright 2026 The Fuchsia Authors
#
# Licensed under a BSD-style license <LICENSE-BSD>, Apache License, Version 2.0
# <LICENSE-APACHE or https://www.apache.org/licenses/LICENSE-2.0>, or the MIT
# license <LICENSE-MIT or https://opensource.org/licenses/MIT>, at your option.
# This file may not be copied, modified, or distributed except according to
# those terms.

title = "Catching UB in unsafe Rust"
description = "Evaluate real compiler MIR to catch UB in unsafe Rust."
weight = 1

[extra]
chapter = "Why Anneal"
read_time = "1 min"
specimen_id = "tour-01-catching-ub"
+++

Safe Rust guarantees that every type-safe value is memory-safe. In `unsafe`
Rust, `rustc` accepts code even when some inputs trigger **undefined behavior
(UB)**.

Here is unmodified `split_at_unchecked` from `google/zerocopy`. Anneal checks
the **real compiler MIR** that `rustc` emits — not a hand-written model — so
out-of-bounds indexing and unchecked arithmetic overflow fail closed.

Notice the slate-blue badge when `mid <= 4`: **Safe on Tested Input**. Testing
concrete inputs catches bugs quickly, but never proves *every* input is safe.

<div class="tour-task-box">
<span class="tour-task-label">Try It</span>
<ol>
  <li>Drag <strong><code>mid</code></strong> past <code>4</code> (or click
      <strong>Out of bounds (mid = 5)</strong>) to watch Anneal catch UB in real
      compiler MIR.</li>
  <li>Click <strong>Safe checked_split</strong> to see a bounds guard prevent
      UB, and <strong>Overflow: unchecked_add</strong> to see signed overflow
      caught in MIR.</li>
  <li>Open the <strong>Compiler MIR</strong> tab to inspect the exact basic
      blocks Anneal evaluates.</li>
</ol>
</div>
