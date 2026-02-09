use super::SlottedLayout;
use super::basic::{BasicLeafLayout, BasicSlot};
use crate::memory_view::{MemoryViewRO, MemoryViewRW};
use std::sync::atomic::AtomicU32;

fn atomic_buf_from_be_bytes(bytes: &[u8]) -> Vec<AtomicU32> {
    let mut buf = Vec::new();
    for chunk in bytes.chunks(4) {
        let mut word_bytes = [0u8; 4];
        word_bytes[..chunk.len()].copy_from_slice(chunk);
        buf.push(AtomicU32::new(u32::from_be_bytes(word_bytes)));
    }
    buf
}

#[test]
fn read_slot_reads_correct_entry() {
    let bytes = [
        0x00, 0xAA, 0x00, 0xBB, // slot 0: offset=0x00AA, length=0x00BB
        0x00, 0xCC, 0x00, 0xDD, // slot 1: offset=0x00CC, length=0x00DD
    ];
    let buf = atomic_buf_from_be_bytes(&bytes);
    let view = MemoryViewRO::new(&buf, bytes.len(), 0);

    let slot0 = BasicLeafLayout::read_slot(&view, 0);
    let slot1 = BasicLeafLayout::read_slot(&view, 1);

    assert_eq!(slot0.offset, 0x00AA);
    assert_eq!(slot0.length, 0x00BB);
    assert_eq!(slot1.offset, 0x00CC);
    assert_eq!(slot1.length, 0x00DD);
}

#[test]
fn write_slot_writes_expected_bytes() {
    let bytes = [0u8; 8];
    let buf = atomic_buf_from_be_bytes(&bytes);
    let view = MemoryViewRW::new(&buf, bytes.len(), 0);

    let slot1 = BasicSlot {
        offset: 0x00AA,
        length: 0x00BB,
    };
    let slot2 = BasicSlot {
        offset: 0x00CC,
        length: 0x00DD,
    };
    BasicLeafLayout::write_slot(&view, 0, &slot1);
    BasicLeafLayout::write_slot(&view, 1, &slot2);

    let mut out = [0u8; 4];
    view.read_chunk(0, &mut out);
    assert_eq!(out, [0x00, 0xAA, 0x00, 0xBB]);
    view.read_chunk(4, &mut out);
    assert_eq!(out, [0x00, 0xCC, 0x00, 0xDD]);
}

#[test]
fn slot_write_read_roundtrip() {
    let bytes = [0u8; 4];
    let buf = atomic_buf_from_be_bytes(&bytes);
    let view = MemoryViewRW::new(&buf, bytes.len(), 0);

    let slot = BasicSlot {
        offset: 0x1234,
        length: 0x5678,
    };
    BasicLeafLayout::write_slot(&view, 0, &slot);

    let read_slot = BasicLeafLayout::read_slot(&view, 0);
    assert_eq!(slot, read_slot);
}
