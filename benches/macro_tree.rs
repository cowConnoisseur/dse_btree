//! Macro benchmark for concurrent mixed read/write throughput across dataset profiles.

mod common;

use std::io::Result as IoResult;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Barrier};
use std::thread;
use std::time::{Duration, Instant};

use btree::btree::BTree;
use btree::buffer_manager::SimpleBufferManager;
use btree::format::{BasicFormat, CpeFormat, NodeFormat};
use btree::workload::generate_dataset;

use crate::common::csv::{CsvOutput, csv_cell};

#[derive(Clone, Copy)]
struct MacroScenario {
    readers: usize,
    writers: usize,
}

struct MacroRow {
    metric: &'static str,
    ops: usize,
    duration: Duration,
    ops_per_sec: f64,
}

fn main() {
    let iterations = common::bench_iterations("MACRO_ITERS", 3);
    let mut profiles = common::macro_profiles();
    let profile_filter = std::env::var("BENCH_PROFILE").ok();
    if let Some(filter) = profile_filter.as_deref() {
        profiles.retain(|p| p.name.contains(filter));
    }

    let scenario = macro_scenario_from_env();

    println!("== macrobenchmarks ==");
    println!(
        "iterations per profile: {iterations}, readers={}, writers={}",
        scenario.readers, scenario.writers
    );
    if let Some(filter) = profile_filter {
        println!("profile filter: {filter}");
    }

    let mut csv = CsvOutput::from_env("BENCH_CSV");
    if let Some(csv) = csv.as_mut() {
        write_macro_csv_header(csv).expect("write macro csv header");
        println!("csv output: {}", csv.path);
    }
    println!();

    run_for_format::<BasicFormat>("basic", &profiles, iterations, scenario, csv.as_mut());
    run_for_format::<CpeFormat>("cpe", &profiles, iterations, scenario, csv.as_mut());
}

fn run_for_format<F: NodeFormat + Send + Sync + 'static>(
    format_name: &str,
    profiles: &[common::Profile],
    iterations: usize,
    scenario: MacroScenario,
    csv: Option<&mut CsvOutput>,
) {
    println!("-- format: {format_name} --");
    let mut csv = csv;

    for profile in profiles {
        let dataset = generate_dataset(&profile.config).expect("generate macro dataset");
        let row = measure_mixed_writes::<F>(Arc::new(dataset.pairs), iterations, scenario);

        println!("{:<16} writes={:>8.0} ops/s", profile.name, row.ops_per_sec);
        if let Some(csv) = csv.as_deref_mut() {
            write_macro_csv_row(csv, format_name, profile, &row, iterations, scenario)
                .expect("write macro csv row");
        }
    }

    println!();
}

fn measure_mixed_writes<F: NodeFormat + Send + Sync + 'static>(
    keys_values: Arc<Vec<(Vec<u8>, Vec<u8>)>>,
    iterations: usize,
    scenario: MacroScenario,
) -> MacroRow {
    let duration = measure(iterations, || {
        run_mixed_workload::<F>(Arc::clone(&keys_values), scenario)
    });

    MacroRow {
        metric: "mixed_writes",
        ops: keys_values.len(),
        duration,
        ops_per_sec: throughput(keys_values.len(), duration),
    }
}

fn run_mixed_workload<F: NodeFormat + Send + Sync + 'static>(
    keys_values: Arc<Vec<(Vec<u8>, Vec<u8>)>>,
    scenario: MacroScenario,
) -> Duration {
    let tree: Arc<BTree<F>> =
        Arc::new(BTree::new(SimpleBufferManager::new()).expect("create benchmark tree"));
    let writer_chunks = split_chunks(keys_values.len(), scenario.writers);
    let read_keys: Arc<Vec<Vec<u8>>> =
        Arc::new(keys_values.iter().map(|(k, _)| k.clone()).collect());

    let start = Arc::new(Barrier::new(scenario.readers + scenario.writers + 1));
    let done = Arc::new(AtomicBool::new(false));
    let mut handles = Vec::with_capacity(scenario.readers + scenario.writers);

    for (start_i, end_i) in writer_chunks {
        let tree = Arc::clone(&tree);
        let data = Arc::clone(&keys_values);
        let start_barrier = Arc::clone(&start);
        handles.push(thread::spawn(move || {
            start_barrier.wait();
            for i in start_i..end_i {
                let (k, v) = &data[i];
                tree.insert(k, v).expect("writer insert");
            }
        }));
    }

    for rid in 0..scenario.readers {
        let tree = Arc::clone(&tree);
        let keys = Arc::clone(&read_keys);
        let start_barrier = Arc::clone(&start);
        let done = Arc::clone(&done);
        handles.push(thread::spawn(move || {
            start_barrier.wait();
            let mut out = Vec::new();
            let mut idx = rid % keys.len();
            while !done.load(Ordering::Acquire) {
                let _ = tree.get(&keys[idx], &mut out);
                idx += 1;
                if idx == keys.len() {
                    idx = 0;
                }
            }
        }));
    }

    let t0 = Instant::now();
    start.wait();
    for h in handles.drain(..scenario.writers) {
        h.join().expect("writer thread");
    }
    done.store(true, Ordering::Release);
    for h in handles {
        h.join().expect("reader thread");
    }
    t0.elapsed()
}

fn macro_scenario_from_env() -> MacroScenario {
    let readers = common::bench_iterations("MACRO_READERS", 4);
    let writers = common::bench_iterations("MACRO_WRITERS", 4);
    MacroScenario { readers, writers }
}

fn split_chunks(total: usize, parts: usize) -> Vec<(usize, usize)> {
    let mut chunks = Vec::with_capacity(parts);
    let base = total / parts;
    let rem = total % parts;
    let mut start = 0usize;

    for i in 0..parts {
        let len = base + usize::from(i < rem);
        let end = start + len;
        chunks.push((start, end));
        start = end;
    }

    chunks
}

fn write_macro_csv_header(csv: &mut CsvOutput) -> IoResult<()> {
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
        "readers".to_string(),
        "writers".to_string(),
    ])
}

fn write_macro_csv_row(
    csv: &mut CsvOutput,
    format_name: &str,
    profile: &common::Profile,
    row: &MacroRow,
    iterations: usize,
    scenario: MacroScenario,
) -> IoResult<()> {
    csv.write_fields(&[
        "macro".to_string(),
        csv_cell(format_name, csv.delimiter),
        csv_cell(profile.name, csv.delimiter),
        profile.config.seed.to_string(),
        profile.config.key_count.to_string(),
        csv_cell(row.metric, csv.delimiter),
        row.ops.to_string(),
        format!("{:.9}", row.duration.as_secs_f64()),
        format!("{:.3}", row.ops_per_sec),
        iterations.to_string(),
        scenario.readers.to_string(),
        scenario.writers.to_string(),
    ])
}

fn measure(mut iterations: usize, mut f: impl FnMut() -> Duration) -> Duration {
    iterations = iterations.max(1);
    let mut best = Duration::MAX;
    for _ in 0..iterations {
        let elapsed = f();
        if elapsed < best {
            best = elapsed;
        }
    }
    best
}

fn throughput(ops: usize, duration: Duration) -> f64 {
    ops as f64 / duration.as_secs_f64()
}
