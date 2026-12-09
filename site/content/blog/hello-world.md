+++
# Copyright 2026 The Fuchsia Authors
#
# Licensed under a BSD-style license <LICENSE-BSD>, Apache License, Version 2.0
# <LICENSE-APACHE or https://www.apache.org/licenses/LICENSE-2.0>, or the MIT
# license <LICENSE-MIT or https://opensource.org/licenses/MIT>, at your option.
# This file may not be copied, modified, or distributed except according to
# those terms.

title = "Hello, Anneal"
date = 2026-12-10
description = "First notes from the Anneal verification framework."

[extra]
author = "The Anneal Team"
+++

Welcome to the Anneal blog.

Anneal is a formal verification and optimization framework for Rust programs,
built on Lean 4. It takes three artifacts — your Rust **program** (captured as
real `rustc` MIR), your **specification**, and an untrusted **proof** — and
emits a structured **receipt** separating what has been *proven*, what is being
*assumed*, and what *failed*.

Anneal is alpha software in active development. Soundness is not yet promised
or independently audited, and we fail closed on unsupported Rust constructs so
gaps stay visible rather than silent.

We will use this space for technical deep dives on MIR semantics, proof
engineering, kernel auditing, and real-world Rust verification results. You can
subscribe via the [Atom feed](https://anneal.rs/blog/atom.xml) or follow
development on [GitHub](https://github.com/google/anneal).
