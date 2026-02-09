use std::sync::atomic::Ordering;
use std::sync::{Arc, Barrier};

use super::*;

#[test]
fn allocate_pages_until_full() {
    let bm = SimpleBufferManager::new();
    for _ in 0..NUM_PAGES {
        assert!(bm.allocate_page().is_ok());
    }
    assert_eq!(bm.allocate_page(), Err(OutOfMemoryError));
}

#[test]
fn write_then_read_roundtrip() {
    let bm = SimpleBufferManager::new();
    let page_id = bm.allocate_page().expect("allocate page");

    let input = [0xAAu8, 0xBB, 0xCC, 0xDD, 0x01, 0x02, 0x03, 0x04];
    {
        let guard = bm.fix_write(page_id);
        guard.view().write_from(&input, 0);
        // "locked" properly
        assert_eq!(bm.get_version(page_id).load(Ordering::Acquire), 1);
    }

    let guard = bm.fix_read(page_id);
    let mut out = [0u8; 8];
    guard.view().read_chunk(0, &mut out);
    assert!(guard.is_valid());
    assert_eq!(out, input);
    // One write
    assert_eq!(bm.get_version(page_id).load(Ordering::Acquire), 2);
}

#[test]
fn read_helper_returns_consistent_snapshot() {
    let bm = SimpleBufferManager::new();
    let page_id = bm.allocate_page().expect("allocate page");

    let input = [0x10u8, 0x20, 0x30, 0x40];
    {
        let guard = bm.fix_write(page_id);
        guard.view().write_from(&input, 0);
    }

    let out = bm.read_with_retry(page_id, |view| {
        let mut buf = [0u8; 4];
        view.read_chunk(0, &mut buf);
        buf
    });
    assert_eq!(out, input);
}

#[test]
// Make sure if a reader considers what it read valid, it actually is valid.
// This is done by having the current iteration written twice.
// Readers should never see different values if read is valid.
fn optimistic_read_no_torn_snapshots() {
    let bm = Arc::new(SimpleBufferManager::new());
    let page_id = bm.allocate_page().expect("allocate page");

    // Barrier should make race more likely to happen
    let start = Arc::new(Barrier::new(2));

    let write_iterations = 100_000u32;
    let read_iterations = 200_000u32;

    // Writer thread
    let writer_bm = Arc::clone(&bm);
    let writer_start = Arc::clone(&start);
    let writer_handle = std::thread::spawn(move || {
        writer_start.wait();
        for i in 0u32..=write_iterations {
            let guard = writer_bm.fix_write(page_id);
            let data = i.to_be_bytes();
            guard.view().write_from(&data, 0);

            guard.view().write_from(&data, 4);
        }
    });

    // Reader thread
    let reader_bm = Arc::clone(&bm);
    let reader_start = Arc::clone(&start);
    let reader_handle = std::thread::spawn(move || {
        reader_start.wait();
        let mut retries = 0;
        for _ in 0u32..read_iterations {
            let out = reader_bm.read_with_retry_count_attempts(page_id, |view| {
                let mut buf1 = [0u8; 4];
                view.read_chunk(0, &mut buf1);
                let mut buf2 = [0u8; 4];
                view.read_chunk(4, &mut buf2);
                // read_with_retry only returns the value if the read is valid
                buf1.cmp(&buf2)
            });
            assert_eq!(out.0, std::cmp::Ordering::Equal, "Torn read detected");
            retries += out.1;
        }

        println!("Total retries: {}", retries);
    });

    writer_handle.join().unwrap();
    reader_handle.join().unwrap();
}

#[test]
// Each writer writes its thread id and iteration to the page and increments a write counter.
// If everything works, the final value should be one of the written values and
// write_counter == num_writers * writes_per_thread.
fn multiple_writers_serialize_correctly() {
    let bm = Arc::new(SimpleBufferManager::new());
    let page_id = bm.allocate_page().expect("allocate page");

    let num_writers = 4;
    let writes_per_thread = 500_000u32;

    let mut handles = Vec::new();
    for t in 0u32..num_writers {
        let thread_bm = Arc::clone(&bm);
        let handle = std::thread::spawn(move || {
            for i in 0u32..writes_per_thread {
                let guard = thread_bm.fix_write(page_id);

                guard.view().write_from(&t.to_be_bytes(), 0);
                guard.view().write_from(&i.to_be_bytes(), 4);
                let mut out = [0u8; 4];
                guard.view().read_chunk(8, &mut out);
                let mut count = u32::from_be_bytes(out);
                count += 1;
                guard.view().write_from(&count.to_be_bytes(), 8);
            }
        });
        handles.push(handle);
    }

    for handle in handles {
        handle.join().unwrap();
    }

    // Final read to verify data is one of the written values
    let guard = bm.fix_read(page_id);
    let mut t_buf = [0u8; 4];
    guard.view().read_chunk(0, &mut t_buf);
    let mut i_buf = [0u8; 4];
    guard.view().read_chunk(4, &mut i_buf);
    let mut count_buf = [0u8; 4];
    guard.view().read_chunk(8, &mut count_buf);
    let final_count = u32::from_be_bytes(count_buf);
    assert_eq!(
        final_count,
        num_writers * writes_per_thread,
        "Final write count incorrect"
    );

    let final_t = u32::from_be_bytes(t_buf);
    let final_i = u32::from_be_bytes(i_buf);
    assert!(
        final_i == writes_per_thread - 1,
        "Final iteration incorrect"
    );
    assert!(
        final_t < num_writers,
        "Final thread id incorrect. How does that even happen?"
    );
}
