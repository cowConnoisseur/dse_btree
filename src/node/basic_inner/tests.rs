use super::*;
use crate::buffer_manager::PAGE_SIZE;
use crate::memory_view::MemoryViewRW;
use crate::slotted::NodeType;
use std::sync::atomic::AtomicU32;

fn new_inner<'a>(buf: &'a [AtomicU32]) -> BasicInnerRW<'a> {
    let view = MemoryViewRW::new(buf, PAGE_SIZE, 0);
    let sp = SlottedPageRW::<BasicInnerLayout>::new(view);
    sp.init(NodeType::Inner);
    BasicInnerRW::new(sp)
}

fn new_page_buf() -> Vec<AtomicU32> {
    (0..PAGE_SIZE / 4).map(|_| AtomicU32::new(0)).collect()
}

#[test]
fn rightmost_child_roundtrip() {
    let buf = new_page_buf();
    let mut inner = new_inner(&buf);

    inner.set_rightmost_child(42);
    assert_eq!(inner.rightmost_child(), 42);
}

#[test]
fn insert_and_route_children() {
    let buf = new_page_buf();
    let mut inner = new_inner(&buf);
    inner.set_rightmost_child(999);

    inner.insert_separator(b"b", 10).expect("insert b");
    inner.insert_separator(b"d", 20).expect("insert d");
    inner.insert_separator(b"f", 30).expect("insert f");

    assert_eq!(inner.child_for_key(b"a"), Some(10));
    assert_eq!(inner.child_for_key(b"b"), Some(20));
    assert_eq!(inner.child_for_key(b"c"), Some(20));
    assert_eq!(inner.child_for_key(b"d"), Some(30));
    assert_eq!(inner.child_for_key(b"z"), Some(999));
}

#[test]
fn overwrite_separator() {
    let buf = new_page_buf();
    let mut inner = new_inner(&buf);

    inner.insert_separator(b"k", 1).expect("insert k");
    inner.insert_separator(b"k", 2).expect("insert k new");

    assert_eq!(inner.entry_count(), 1);
    assert_eq!(inner.child_for_key(b"j"), Some(2));
}

#[test]
fn validate_sorted_keys() {
    let buf = new_page_buf();
    let mut inner = new_inner(&buf);

    inner.insert_separator(b"a", 1).expect("insert a");
    inner.insert_separator(b"c", 2).expect("insert c");
    inner.insert_separator(b"b", 3).expect("insert b");

    inner.validate();
}
