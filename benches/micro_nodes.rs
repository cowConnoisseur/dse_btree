//! Micro benchmark for single-threaded insert/read throughput across dataset profiles.

mod common;

use std::hint::black_box;
use std::io::Result as IoResult;
use std::time::{Duration, Instant};

use btree::btree::BTree;
use btree::buffer_manager::SimpleBufferManager;
use btree::format::{BasicFormat, CpeFormat, NodeFormat};
use btree::workload::generate_dataset;

use crate::common::csv::{CsvOutput, csv_cell};

struct MicroRow {
    metric: &'static str,
    ops: usize,
    duration: Duration,
    ops_per_sec: f64,
}

fn main() {
    let iterations = common::bench_iterations("MICRO_ITERS", 5);
    let include_experimental = std::env::var("MICRO_EXPERIMENTAL")
        .map(|v| v == "1")
        .unwrap_or(false);
    let seed = 42u64;

    let mut profiles = common::micro_profiles(seed);
    if include_experimental {
        profiles.extend(common::micro_profiles_experimental(seed));
    }
    let profile_filter = std::env::var("BENCH_PROFILE").ok();
    if let Some(filter) = profile_filter.as_deref() {
        profiles.retain(|p| p.name.contains(filter));
    }

    println!("== microbenchmarks ==");
    println!("iterations per profile: {iterations}");
    if include_experimental {
        println!("experimental profiles: enabled");
    }
    if let Some(filter) = profile_filter {
        println!("profile filter: {filter}");
    }

    let mut csv = CsvOutput::from_env("BENCH_CSV");
    if let Some(csv) = csv.as_mut() {
        write_micro_csv_header(csv).expect("write micro csv header");
        println!("csv output: {}", csv.path);
    }
    println!();

    run_for_format::<BasicFormat>("basic", &profiles, iterations, csv.as_mut());
    run_for_format::<CpeFormat>("cpe", &profiles, iterations, csv.as_mut());
}

fn run_for_format<F: NodeFormat>(
    format_name: &str,
    profiles: &[common::Profile],
    iterations: usize,
    csv: Option<&mut CsvOutput>,
) {
    println!("-- format: {format_name} --");
    let mut csv = csv;

    for profile in profiles {
        println!("generating dataset for profile: {}", profile.name);
        let dataset = generate_dataset(&profile.config).expect("generate micro dataset");
        println!("dataset: complete, running bench");

        let insert_row = measure_insert::<F>(&dataset.pairs, iterations);
        println!("Insert complete, took {:?}", insert_row.duration);

        let read_row = measure_read::<F>(&dataset.pairs, iterations);

        println!(
            "{:<16} insert={:>8.0} ops/s  read={:>8.0} ops/s",
            profile.name, insert_row.ops_per_sec, read_row.ops_per_sec
        );

        if let Some(csv) = csv.as_deref_mut() {
            write_micro_csv_row(csv, format_name, profile, &insert_row, iterations)
                .expect("write micro csv row");
            write_micro_csv_row(csv, format_name, profile, &read_row, iterations)
                .expect("write micro csv row");
        }
    }

    println!();
}

fn measure_insert<F: NodeFormat>(pairs: &[(Vec<u8>, Vec<u8>)], iterations: usize) -> MicroRow {
    let duration = measure_with_setup(
        iterations,
        || BTree::<F>::new(SimpleBufferManager::new()).expect("create tree"),
        |tree| {
            for (k, v) in pairs {
                tree.insert(k, v).expect("insert");
            }
            black_box(tree.root());
        },
    );

    MicroRow {
        metric: "insert",
        ops: pairs.len(),
        duration,
        ops_per_sec: throughput(pairs.len(), duration),
    }
}

fn measure_read<F: NodeFormat>(pairs: &[(Vec<u8>, Vec<u8>)], iterations: usize) -> MicroRow {
    let probe_keys: Vec<Vec<u8>> = pairs.iter().map(|(k, _)| k.clone()).collect();
    let duration = measure_with_setup(
        iterations,
        || {
            let tree = BTree::<F>::new(SimpleBufferManager::new()).expect("create tree");
            for (k, v) in pairs {
                tree.insert(k, v).expect("preload");
            }
            tree
        },
        |tree| {
            let mut out = Vec::new();
            for key in &probe_keys {
                black_box(tree.get(key, &mut out).0);
            }
        },
    );

    MicroRow {
        metric: "read",
        ops: probe_keys.len(),
        duration,
        ops_per_sec: throughput(probe_keys.len(), duration),
    }
}

fn measure_with_setup<S>(
    mut iterations: usize,
    mut setup: impl FnMut() -> S,
    mut run: impl FnMut(&S),
) -> Duration {
    iterations = iterations.max(1);
    let mut best = Duration::MAX;
    for _ in 0..iterations {
        let state = setup();
        let t0 = Instant::now();
        run(&state);
        let elapsed = t0.elapsed();
        if elapsed < best {
            best = elapsed;
        }
    }
    best
}

fn throughput(ops: usize, duration: Duration) -> f64 {
    ops as f64 / duration.as_secs_f64()
}

fn write_micro_csv_header(csv: &mut CsvOutput) -> IoResult<()> {
    csv.write_fields(&[
        "bench".to_string(),
        "format".to_string(),
        "profile".to_string(),
        "seed".to_string(),
        "key_count".to_string(),
        "metric".to_string(),
        "ops".to_string(),
        "seconds".to_string(),
        "ops_per_sec".to_string(),
        "iterations".to_string(),
    ])
}

fn write_micro_csv_row(
    csv: &mut CsvOutput,
    format_name: &str,
    profile: &common::Profile,
    row: &MicroRow,
    iterations: usize,
) -> IoResult<()> {
    csv.write_fields(&[
        "micro".to_string(),
        csv_cell(format_name, csv.delimiter),
        csv_cell(profile.name, csv.delimiter),
        profile.config.seed.to_string(),
        profile.config.key_count.to_string(),
        csv_cell(row.metric, csv.delimiter),
        row.ops.to_string(),
        format!("{:.9}", row.duration.as_secs_f64()),
        format!("{:.3}", row.ops_per_sec),
        iterations.to_string(),
    ])
}
