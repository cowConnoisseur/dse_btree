## Project Structure

This document contains a brief overview of the project, to make understanding how the different parts come together easier.

### What this project implements
This project is an in-memory, page-based B-Tree with variable sized keys and values as well as optimistic concurrency control.
It separates functionality into different layers: raw page access, slotted-page mechanics, node semantics,
format binding, and tree algorithms.

### High-level architecture

1. `buffer_manager/`
Manages fixed-size pages and per-page versions. It provides optimistic read/write guards
(`FrameReadGuard`, `FrameWriteGuard`) and the retry-safe read helpers.

2. `memory_view/`
Provides byte-level read/write views over `[AtomicU32]` pages (`MemoryViewRO`, `MemoryViewRW`).
Higher levels (slotted page logic,...) access memory via these.

3. `slotted/`
Implements format-agnostic slotted-page operations: accessing header fields, slot directory operations,
payload placement, and compaction.

4. `layout/`
Defines how slot entries and layout-specific metadata are encoded in memory (`SlottedLayout`
and concrete layouts such as `BasicLayout`).

5. `node/`
Implements semantic node behavior (leaf/inner) on top of slotted pages:
key search, insert/update/remove, split helpers, and separator handling.

6. `format/`
Binds compatible node/layout types into a compile-time format configuration used by the B-Tree.

7. `btree/`
Contains tree-level algorithms: traversal/descent, insert/split propagation, retries,
and debugging/test helpers.

### Additional utilities

1. `trace.rs`
Lightweight optional tracing used for debugging concurrency/retry behavior.

2. `workload/`
Utilities for test/benchmark-style workloads.