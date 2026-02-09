use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Barrier};
use std::thread;

use btree::btree::BTree;
use btree::buffer_manager::SimpleBufferManager;
use btree::format::BasicFormat;

#[test]
fn concurrent_read_while_write() {
    let bm = SimpleBufferManager::new();
    let tree: Arc<BTree<BasicFormat>> = Arc::new(BTree::new(bm).expect("create tree"));

    let read_threads = 9;
    let read_iterations = 1_000;
    let write_iterations = 100;
    let num_entries = 100;
    let start = Arc::new(Barrier::new(read_threads + 1));

    let writer_tree = Arc::clone(&tree);
    let writer_start = Arc::clone(&start);
    let writer = thread::spawn(move || {
        writer_start.wait();
        for j in 0..write_iterations {
            for i in 0u32..num_entries {
                let key = i.to_be_bytes();
                let value = [j as u8; 64];
                writer_tree.insert(&key, &value).expect("insert");
            }
        }
    });

    let reader_handles: Vec<_> = (0..read_threads)
        .map(|_| {
            let reader_tree = Arc::clone(&tree);
            let reader_start = Arc::clone(&start);
            thread::spawn(move || {
                reader_start.wait();
                let mut out = Vec::new();
                for _ in 0..read_iterations {
                    for i in 0u32..num_entries {
                        let key = i.to_be_bytes();
                        if reader_tree.get(&key, &mut out).0 {
                            // ensure that read data is valid -> 64 bytes with same value
                            let first_byte = out[0];
                            assert!(out.len() == 64);
                            for &b in &out {
                                assert!(
                                    b == first_byte,
                                    "data corruption detected: expected {}, got {}",
                                    first_byte,
                                    b
                                );
                            }
                        }
                        std::thread::yield_now();
                    }
                }
            })
        })
        .collect();

    writer.join().expect("writer");
    for reader in reader_handles {
        reader.join().expect("reader");
    }
}

#[test]
fn concurrent_writers_disjoint_ranges() {
    let bm = SimpleBufferManager::new();
    let tree: Arc<BTree<BasicFormat>> = Arc::new(BTree::new(bm).expect("create tree"));

    let writer_count = 20;
    let entries_per_writer = 500;
    let start = Arc::new(Barrier::new(writer_count));

    let handles: Vec<_> = (0..writer_count)
        .map(|t| {
            let tree = Arc::clone(&tree);
            let start = Arc::clone(&start);
            thread::spawn(move || {
                start.wait();
                let base = t * entries_per_writer;
                for i in 0u32..entries_per_writer as u32 {
                    let key = (base + i as usize) as u32;
                    let value = [(t + 1) as u8; 32];
                    let page = tree.insert(&key.to_be_bytes(), &value).expect("insert");
                    // for debugging
                    let mut out = Vec::new();
                    let (found, get_page) = tree.get(&key.to_be_bytes(), &mut out);
                    if !found {
                        println!("Test: missing immediately after insert: {:?}. Inserted into {:?}, checked {:?}", key, page, get_page);
                        println!("{}", tree.debug_page_fences_string(get_page));
                        println!("{}", tree.debug_root_string());
                    }
                }
            })
        })
        .collect();

    for h in handles {
        h.join().expect("writer");
    }

    let mut out = Vec::new();
    let mut missing = Vec::new();
    for t in 0..writer_count {
        let base = t * entries_per_writer;
        for i in 0u32..entries_per_writer as u32 {
            let key = (base + i as usize) as u32;
            let (found, _checked_pid) = tree.get(&key.to_be_bytes(), &mut out);
            if !found {
                // println!("{}", tree.debug_root_string());
                missing.push(key);
            } else {
                assert_eq!(out, [(t + 1) as u8; 32]);
            }
        }
    }
    assert!(missing.is_empty(), "missing keys: {:?}", missing);
}

#[test]
fn concurrent_writers_same_key_set() {
    let bm = SimpleBufferManager::new();
    let tree: Arc<BTree<BasicFormat>> = Arc::new(BTree::new(bm).expect("create tree"));

    let writer_count = 8usize;
    let key_count = 64u32;
    let rounds = 100usize;
    let start = Arc::new(Barrier::new(writer_count));

    let handles: Vec<_> = (0..writer_count)
        .map(|t| {
            let tree = Arc::clone(&tree);
            let start = Arc::clone(&start);
            thread::spawn(move || {
                start.wait();
                let value = vec![(t + 1) as u8; 48];
                for _ in 0..rounds {
                    for k in 0..key_count {
                        let _ = tree.insert(&k.to_be_bytes(), &value).expect("insert");
                    }
                }
            })
        })
        .collect();

    for h in handles {
        h.join().expect("writer");
    }

    let mut out = Vec::new();
    for k in 0..key_count {
        let (found, _pid) = tree.get(&k.to_be_bytes(), &mut out);
        assert!(found, "missing key after concurrent overwrites: {}", k);
        assert_eq!(out.len(), 48);
        let tag = out[0];
        assert!(tag >= 1 && tag <= writer_count as u8);
        for &b in &out {
            assert_eq!(b, tag, "corrupt overwrite value for key {}", k);
        }
    }
}

#[test]
// #[ignore = "stress test; currently exposes intermittent read/write race issues"]
fn mixed_read_write_high_split_pressure() {
    let bm = SimpleBufferManager::new();
    let tree: Arc<BTree<BasicFormat>> = Arc::new(BTree::new(bm).expect("create tree"));

    let writers = 4usize;
    let readers = 4usize;
    let entries_per_writer = 1500usize;
    let total_keys = (writers * entries_per_writer) as u32;
    let start = Arc::new(Barrier::new(writers + readers));
    let done = Arc::new(AtomicBool::new(false));

    let writer_handles: Vec<_> = (0..writers)
        .map(|w| {
            let tree = Arc::clone(&tree);
            let start = Arc::clone(&start);
            thread::spawn(move || {
                start.wait();
                let base = w * entries_per_writer;
                for i in 0..entries_per_writer {
                    let key = (base + i) as u32;
                    let mut value = vec![0u8; 128];
                    value[..4].copy_from_slice(&key.to_be_bytes());
                    for b in &mut value[4..] {
                        *b = (w as u8) + 1;
                    }
                    let insert_page = tree.insert(&key.to_be_bytes(), &value).expect("insert");
                    // for debugging
                    let mut out = Vec::new();
                    let (found, get_page) = tree.get(&key.to_be_bytes(), &mut out);
                    if !found {
                        println!("Test: missing immediately after insert: {:?}. Inserted into {:?}, checked {:?}", key, insert_page, get_page);
                        println!("{}", tree.debug_page_key_range_string(get_page));
                    }
                }
            })
        })
        .collect();

    let reader_handles: Vec<_> = (0..readers)
        .map(|r| {
            let tree = Arc::clone(&tree);
            let start = Arc::clone(&start);
            let done = Arc::clone(&done);
            thread::spawn(move || {
                start.wait();
                let mut out = Vec::new();
                let mut key = r as u32;
                while !done.load(Ordering::Acquire) {
                    let (found, _pid) = tree.get(&key.to_be_bytes(), &mut out);
                    if found {
                        assert_eq!(out.len(), 128);
                        let seen_key = u32::from_be_bytes([out[0], out[1], out[2], out[3]]);
                        assert_eq!(seen_key, key, "read wrong value for key {}", key);
                    }
                    key = (key + 17) % total_keys;
                }
            })
        })
        .collect();

    for h in writer_handles {
        h.join().expect("writer");
    }
    done.store(true, Ordering::Release);
    for h in reader_handles {
        h.join().expect("reader");
    }

    let mut out = Vec::new();
    for k in 0..total_keys {
        let (found, _pid) = tree.get(&k.to_be_bytes(), &mut out);
        assert!(found, "missing key after mixed workload: {}", k);
        assert_eq!(out.len(), 128);
        let seen_key = u32::from_be_bytes([out[0], out[1], out[2], out[3]]);
        assert_eq!(seen_key, k, "final wrong value for key {}", k);
    }
}
