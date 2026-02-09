use super::page::*;
use crate::buffer_manager::PAGE_SIZE;
use crate::layout::SlottedLayout;
use crate::layout::basic::BasicLeafLayout;
use crate::memory_view::MemoryViewRW;
use std::sync::atomic::AtomicU32;

fn new_page_buf() -> Vec<AtomicU32> {
    (0..PAGE_SIZE / 4).map(|_| AtomicU32::new(0)).collect()
}

#[test]
fn insert_and_read_payloads() {
    let buf = new_page_buf();
    let view = MemoryViewRW::new(&buf, PAGE_SIZE, 0);
    let sp = SlottedPageRW::<BasicLeafLayout>::new(view);
    sp.init(NodeType::Leaf);

    let a = b"abc";
    let b = b"defg";

    let off_a = sp.insert_payload(a).expect("insert a");
    sp.insert_slot(0, BasicLeafLayout::make_slot(off_a, a.len() as u16))
        .expect("insert slot a");

    let off_b = sp.insert_payload(b).expect("insert b");
    sp.insert_slot(1, BasicLeafLayout::make_slot(off_b, b.len() as u16))
        .expect("insert slot b");

    let mut out_a = [0u8; 3];
    sp.payload_ro(0).copy_entire_data(&mut out_a);
    assert_eq!(&out_a, a, "read back a");

    let mut out_b = [0u8; 4];
    sp.payload_ro(1).copy_entire_data(&mut out_b);
    assert_eq!(&out_b, b, "read back b");
}

#[test]
fn header_fields_after_insert_and_remove() {
    let buf = new_page_buf();
    let view = MemoryViewRW::new(&buf, PAGE_SIZE, 0);
    let sp = SlottedPageRW::<BasicLeafLayout>::new(view);
    sp.init(NodeType::Leaf);

    let heap_size = sp.heap_size();
    assert_eq!(sp.slot_count(), 0);
    assert_eq!(sp.free_start(), 0);
    assert_eq!(sp.free_end() as usize, heap_size);
    assert_eq!(sp.total_free() as usize, heap_size);

    let p1 = b"one";
    let p2 = b"two!!";

    let off1 = sp.insert_payload(p1).expect("insert p1");
    sp.insert_slot(0, BasicLeafLayout::make_slot(off1, p1.len() as u16))
        .expect("insert slot 0");
    let off2 = sp.insert_payload(p2).expect("insert p2");
    sp.insert_slot(1, BasicLeafLayout::make_slot(off2, p2.len() as u16))
        .expect("insert slot 1");

    assert_eq!(sp.slot_count(), 2);
    assert_eq!(sp.free_start() as usize, 2 * BasicLeafLayout::SLOT_SIZE);
    assert_eq!(sp.free_end() as usize, heap_size - (p1.len() + p2.len()));
    assert_eq!(
        sp.total_free() as usize,
        heap_size - (p1.len() + p2.len() + 2 * BasicLeafLayout::SLOT_SIZE)
    );

    sp.remove_slot(0).expect("remove slot 0");

    assert_eq!(sp.slot_count(), 1);
    assert_eq!(sp.free_start() as usize, BasicLeafLayout::SLOT_SIZE);
    assert_eq!(sp.free_end() as usize, heap_size - (p1.len() + p2.len()));
    assert_eq!(
        sp.total_free() as usize,
        heap_size - (p2.len() + BasicLeafLayout::SLOT_SIZE)
    );
    // ensure non-deleted slot/payload is intact
    let mut out2 = [0u8; 5];
    sp.payload_ro(0).copy_entire_data(&mut out2);
    assert_eq!(&out2, p2, "read back non-deleted payload");
}

#[test]
fn compact_fragments_payloads() {
    let buf = new_page_buf();
    let shadow_buf = new_page_buf();
    let view = MemoryViewRW::new(&buf, PAGE_SIZE, 0);
    let shadow_view = MemoryViewRW::new(&shadow_buf, PAGE_SIZE, 0);
    let sp = SlottedPageRW::<BasicLeafLayout>::new(view);
    sp.init(NodeType::Leaf);

    let p1 = b"aaa";
    let p2 = b"bbbb";
    let p3 = b"cc";

    let off1 = sp.insert_payload(p1).expect("insert p1");
    sp.insert_slot(0, BasicLeafLayout::make_slot(off1, p1.len() as u16))
        .expect("insert slot 0");
    let off2 = sp.insert_payload(p2).expect("insert p2");
    sp.insert_slot(1, BasicLeafLayout::make_slot(off2, p2.len() as u16))
        .expect("insert slot 1");
    let off3 = sp.insert_payload(p3).expect("insert p3");
    sp.insert_slot(2, BasicLeafLayout::make_slot(off3, p3.len() as u16))
        .expect("insert slot 2");

    sp.remove_slot(1).expect("remove slot 1");

    sp.compact(&shadow_view);

    assert_eq!(sp.slot_count(), 2);
    let heap_size = sp.heap_size();
    assert_eq!(sp.free_end() as usize, heap_size - (p1.len() + p3.len()));
    assert_eq!(sp.free_start() as usize, 2 * BasicLeafLayout::SLOT_SIZE);

    let slot0 = sp.read_slot(0);
    let slot1 = sp.read_slot(1);
    assert_eq!(
        BasicLeafLayout::slot_offset(&slot0) as usize,
        heap_size - p1.len()
    );
    assert_eq!(
        BasicLeafLayout::slot_offset(&slot1) as usize,
        heap_size - p1.len() - p3.len()
    );

    let mut out1 = [0u8; 3];
    sp.payload_ro(0).copy_entire_data(&mut out1);
    assert_eq!(&out1, p1, "read back p1 after compact");
    let mut out3 = [0u8; 2];
    sp.payload_ro(1).copy_entire_data(&mut out3);
    assert_eq!(&out3, p3, "read back p3 after compact");
}
