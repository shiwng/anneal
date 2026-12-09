+++
# Copyright 2026 The Fuchsia Authors
#
# Licensed under a BSD-style license <LICENSE-BSD>, Apache License, Version 2.0
# <LICENSE-APACHE or https://www.apache.org/licenses/LICENSE-2.0>, or the MIT
# license <LICENSE-MIT or https://opensource.org/licenses/MIT>, at your option.
# This file may not be copied, modified, or distributed except according to
# those terms.

title = "Real Rust Aliasing: UnsafeCell & Tree Borrows"
description = "Why UnsafeCell is required for interior mutability."
weight = 6

[extra]
chapter = "Aliasing & Beyond"
read_time = "2 min"
specimen_id = "tour-06-unsafecell-tb"
+++

Rust's safety rules go far beyond integer bounds. Under **Tree Borrows**, a
shared reference `&T` is read-only unless wrapped in `UnsafeCell<T>`.

Casting `&u32` to `*mut u32` and writing through it compiles with `rustc` and
often passes tests — yet it is undefined behavior. Anneal models `UnsafeCell`
freeze spans directly on captured MIR, catching the aliasing violation. *(This
browser check verifies concrete input `(10, 42)` for speed; full symbolic
proofs run locally via `cargo anneal verify`.)*

<div class="tour-task-box">
<span class="tour-task-label">Try It</span>
<ol>
  <li>Click <strong>Verify (⌘↵)</strong> on <strong>MyCell (with
      UnsafeCell)</strong> to confirm interior mutation is UB-free.</li>
  <li>Switch to <strong>Drop UnsafeCell (UB)</strong> to watch Tree Borrows
      catch writing through <code>&amp;u32</code> as undefined behavior.</li>
</ol>
</div>

**What's next?** Write and verify your own arbitrary `#![no_std]` Rust in the
<a href="../../play/">Playground</a>, or install `cargo-anneal` from the
[Alpha Guide](https://github.com/google/anneal/blob/main/docs/alpha.md).
