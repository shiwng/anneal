+++
# Copyright 2026 The Fuchsia Authors
#
# Licensed under a BSD-style license <LICENSE-BSD>, Apache License, Version 2.0
# <LICENSE-APACHE or https://www.apache.org/licenses/LICENSE-2.0>, or the MIT
# license <LICENSE-MIT or https://opensource.org/licenses/MIT>, at your option.
# This file may not be copied, modified, or distributed except according to
# those terms.

title = "Inside a Proof: All Inputs at Once"
description = "Peek inside a one-line Lean 4 proof covering all inputs."
weight = 4

[extra]
chapter = "Universal Proof"
read_time = "2 min"
specimen_id = "tour-04-inside-a-proof"
+++

In Stop 1, dragging `mid` tested one slice at a time. A formal proof covers
*every* valid `len` and `mid` simultaneously: whenever `mid <= len`, the two
halves preserve the total length (`mid + (len - mid) = len`).

Normally, automation or an AI agent writes this proof — **you do not need to
write Lean to use Anneal**, and clicking **Show Solution** is completely fine.
Notice that the specification at the top of the file is **locked**: the proof
cannot weaken the claim it is asked to prove.

<div class="tour-task-box">
<span class="tour-task-label">Try It</span>
<ol>
  <li>Click <strong>Verify (⌘↵)</strong> on the starter buffer: Lean flags
      <code>sorry</code> as <strong>Assumed · Review Needed</strong>.</li>
  <li>Replace <code>sorry</code> with <code>Nat.add_sub_of_le</code>
      (or click <strong>Show Solution</strong>) and press
      <strong>Verify (⌘↵)</strong> to turn it green.</li>
</ol>
</div>
