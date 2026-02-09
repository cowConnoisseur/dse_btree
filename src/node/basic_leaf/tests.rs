use super::*;
use crate::buffer_manager::PAGE_SIZE;
use crate::memory_view::MemoryViewRW;
use crate::node::ops::{LeafROOps, LeafRWOps};
use crate::slotted::NodeType;
use std::sync::atomic::AtomicU32;

fn new_leaf<'a>(buf: &'a [AtomicU32]) -> BasicLeafRW<'a> {
    let view = MemoryViewRW::new(buf, PAGE_SIZE, 0);
    let sp = SlottedPageRW::<BasicLeafLayout>::new(view);
    sp.init(NodeType::Leaf);
    BasicLeafRW::new(sp)
}

fn new_page_buf() -> Vec<AtomicU32> {
    (0..PAGE_SIZE / 4).map(|_| AtomicU32::new(0)).collect()
}

#[test]
fn insert_and_read_pairs() {
    let buf = new_page_buf();
    let mut leaf = new_leaf(&buf);

    leaf.insert(b"a", b"one").expect("insert a");
    leaf.insert(b"b", b"two").expect("insert b");
    leaf.insert(b"c", b"three").expect("insert c");

    let mut out = [0u8; 3];
    assert!(leaf.get_value(b"a", &mut out));
    assert_eq!(&out, b"one");

    let mut out = [0u8; 3];
    assert!(leaf.get_value(b"b", &mut out));
    assert_eq!(&out, b"two");

    let mut out = [0u8; 5];
    assert!(leaf.get_value(b"c", &mut out));
    assert_eq!(&out, b"three");
}

#[test]
fn insert_remove_validate_and_lookup() {
    let buf = new_page_buf();
    let mut leaf = new_leaf(&buf);

    leaf.insert(b"k1", b"v1").expect("insert k1");
    leaf.insert(b"k2", b"v2").expect("insert k2");
    leaf.insert(b"k3", b"v3").expect("insert k3");

    leaf.remove(b"k2").expect("remove k2");
    leaf.validate();

    let mut out = [0u8; 2];
    assert!(leaf.get_value(b"k1", &mut out));
    assert_eq!(&out, b"v1");
    assert!(leaf.get_value(b"k3", &mut out));
    assert_eq!(&out, b"v3");
    assert!(!leaf.contains_key(b"k2"));
}

#[test]
fn overwrite_existing_key() {
    let buf = new_page_buf();
    let mut leaf = new_leaf(&buf);

    leaf.insert(b"k", b"old").expect("insert k old");
    leaf.insert(b"k2", b"value2").expect("insert k2");
    leaf.insert(b"k", b"newer").expect("insert k new");

    let mut out = [0u8; 5];
    assert!(leaf.get_value(b"k", &mut out));
    assert_eq!(&out, b"newer");
}

#[test]
fn fill_page_until_no_space() {
    let buf = new_page_buf();
    let mut leaf = new_leaf(&buf);

    let free_space = leaf.sp.total_free() as usize;
    let space_per_entry = 2 + 4 + 32 + BasicLeafLayout::SLOT_SIZE; // key len + key + value + slot
    let capacity = free_space / space_per_entry;

    let mut i = 0u32;
    loop {
        let key = i.to_be_bytes();
        let value = [0xAAu8; 32];
        match leaf.insert(&key, &value) {
            Ok(()) => i += 1,
            Err(InsertError::NoSpace) => break,
        }
    }

    assert!(
        i == capacity as u32,
        "expected to insert {} entries, but inserted {}",
        capacity,
        i
    );
    leaf.validate();
}
