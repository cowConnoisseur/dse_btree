## Benchmark Guide

This project currently provides two benchmark binaries:

- `micro_nodes`: single-thread throughput for inserts and point reads.
- `macro_tree`: mixed read/write workload with concurrent reader and writer threads.

Both benchmarks are regular Rust bench targets and are intended to be run with `cargo bench --bench <name>`.

### Quick Start

Run micro benchmark:

```bash
cargo bench --bench micro_nodes
```

Run macro benchmark:

```bash
cargo bench --bench macro_tree
```

Run both and write CSV:

```bash
BENCH_CSV=bench_results.csv cargo bench --bench micro_nodes
BENCH_CSV=bench_results.csv BENCH_CSV_APPEND=1 cargo bench --bench macro_tree
```

### Environment Variables

Shared:

- `BENCH_CSV`: output CSV path. If unset, no CSV is written.
- `BENCH_CSV_APPEND=1`: append rows instead of truncating output file.
- `BENCH_CSV_DELIMITER`: single-character delimiter (default: `,`).
- `BENCH_PROFILE`: substring filter for profile names.

Micro benchmark specific:

- `MICRO_ITERS`: number of timing iterations per profile (default: `5`).
- `MICRO_EXPERIMENTAL=1`: include additional experimental profiles.

Macro benchmark specific:

- `MACRO_ITERS`: number of timing iterations per profile (default: `3`).
- `MACRO_READERS`: concurrent reader thread count (default: `4`).
- `MACRO_WRITERS`: concurrent writer thread count (default: `4`).

### CSV Format

Common columns:

- `bench`: `micro` or `macro`
- `format`: `basic` or `cpe`
- `profile`: workload profile name
- `seed`: dataset seed
- `key_count`: number of key/value pairs
- `metric`: metric label (for example `insert`, `read`, `mixed_writes`)
- `ops`: operations counted for throughput
- `seconds`: best run duration in seconds
- `ops_per_sec`: throughput
- `iterations`: number of timing iterations used

Macro-only extra columns:

- `readers`: reader thread count
- `writers`: writer thread count

### Notes on Interpretation

- Both benchmarks report the **best** run across iterations (minimum elapsed time).
- Dataset generation and setup are outside the timed inner loops where possible.