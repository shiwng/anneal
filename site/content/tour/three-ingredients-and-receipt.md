+++
# Copyright 2026 The Fuchsia Authors
#
# Licensed under a BSD-style license <LICENSE-BSD>, Apache License, Version 2.0
# <LICENSE-APACHE or https://www.apache.org/licenses/LICENSE-2.0>, or the MIT
# license <LICENSE-MIT or https://opensource.org/licenses/MIT>, at your option.
# This file may not be copied, modified, or distributed except according to
# those terms.

title = "Three Ingredients & The Receipt"
description = "How program, spec, and proof produce one auditable receipt."
weight = 2

[extra]
chapter = "Trust Model"
read_time = "1 min"
specimen_id = "tour-02-three-ingredients"
+++

Anneal checks three ingredients against each other: your **program** (captured
`rustc` MIR), your **specification** (intended contract), and an untrusted
**proof** (in Lean 4).

Its single output is a machine-checkable **Receipt** separating what was
**proven** from what was **assumed**. Because proofs are verified by a kernel,
human reviewers only audit two small surfaces: your specifications and any
assumptions listed in the receipt.

When a pull request enables an unmodeled unstable feature, the receipt diff
surfaces the new assumption immediately — never hiding it behind a green check.

<div class="tour-task-box">
<span class="tour-task-label">Try It</span>
<ol>
  <li>Inspect <strong>Clean run</strong>: zero taint flags and zero unreviewed
      assumptions.</li>
  <li>Switch to <strong>Run with assumptions</strong> to see Anneal flag
      unmodeled unstable features in amber.</li>
  <li>Click <strong>PR diff: Clean -&gt; Assumed</strong> to see how code review
      catches a widened trust boundary in one glance.</li>
</ol>
</div>
