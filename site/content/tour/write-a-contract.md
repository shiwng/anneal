+++
# Copyright 2026 The Fuchsia Authors
#
# Licensed under a BSD-style license <LICENSE-BSD>, Apache License, Version 2.0
# <LICENSE-APACHE or https://www.apache.org/licenses/LICENSE-2.0>, or the MIT
# license <LICENSE-MIT or https://opensource.org/licenses/MIT>, at your option.
# This file may not be copied, modified, or distributed except according to
# those terms.

title = "Write a Contract in Rust, Verify Every Input"
description = "Edit an inline Rust contract and prove it for every input."
weight = 3

[extra]
chapter = "Rust Contracts"
read_time = "2 min"
specimen_id = "tour-03-write-a-contract"
+++

You do not need to learn Lean 4 to use Anneal. Write contracts directly on Rust
functions with `#[anneal::spec(...)]`.

Anneal lowers your attribute immediately in the browser and rejects ambiguous
expressions before Lean even starts. When you click **Verify**, Lean 4 proves
your contract against the real captured MIR for **every possible `usize`
input** at once — not just a handful of test cases.

<div class="tour-task-box">
<span class="tour-task-label">Try It</span>
<ol>
  <li>Click <strong>Ambiguous + (lint)</strong> to see an instant Rust-style
      lint requiring explicit <code>math(...)</code> or wrapping semantics.</li>
  <li>Click <strong>Valid: ret == elems</strong> and press
      <strong>Verify (⌘↵)</strong> to prove the contract for all inputs.</li>
  <li>Click <strong>False: ret == elems + 1</strong> and watch Lean reject the
      false contract against captured MIR.</li>
</ol>
</div>
