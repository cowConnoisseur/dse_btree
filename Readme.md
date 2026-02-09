## B-tree implementation in Rust

This repo implements a B-tree data structure in Rust. Concurrency control is done via optimistic lock coupling and by storing all data packed as atomic 32-bit integers.

The tree supports variable length keys and data. To achieve this, it uses a slotted page layouts for the tree nodes.

## Project overview

For a brief overview of the different components, see `documentation/ProjectStructure.md`.

## Benchmarks

Benchmark usage (commands, environment variables, CSV output format) is documented in `documentation/Benchmarks.md`.
