use super::*;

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
fn read_into_full_words() {
    let data = [0x01u8, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08];
    let buf = atomic_buf_from_be_bytes(&data);
    let view = MemoryViewRO::new(&buf, data.len(), 0);

    let mut out = [0u8; 8];
    view.copy_entire_data(&mut out);
    assert_eq!(out, data);
}

#[test]
fn read_into_partial_word() {
    let data = [0x01u8, 0x02, 0x03, 0x04, 0x05, 0x06];
    let buf = atomic_buf_from_be_bytes(&data);
    let view = MemoryViewRO::new(&buf, data.len(), 0);

    let mut out = [0u8; 6];
    view.copy_entire_data(&mut out);
    assert_eq!(out, data);
}

#[test]
fn read_into_with_offset() {
    let data = [0xAAu8, 0xBB, 0xCC, 0xDD, 0x01, 0x02, 0x03, 0x04];
    let buf = atomic_buf_from_be_bytes(&data);
    let view = MemoryViewRO::new(&buf, 4, 4);

    let mut out = [0u8; 4];
    view.copy_entire_data(&mut out);
    assert_eq!(out, [0x01, 0x02, 0x03, 0x04]);
}

#[test]
fn read_into_unaligned() {
    let data = [0xAAu8, 0xBB, 0xCC, 0xDD, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06];
    let buf = atomic_buf_from_be_bytes(&data);
    let view = MemoryViewRO::new(&buf, 5, 5);

    let mut out = [0u8; 5];
    view.copy_entire_data(&mut out);
    assert_eq!(out, [0x02, 0x03, 0x04, 0x05, 0x06]);
}

#[test]
fn read_chunk_within_word() {
    let data = [0x11u8, 0x22, 0x33, 0x44];
    let buf = atomic_buf_from_be_bytes(&data);
    let view = MemoryViewRO::new(&buf, data.len(), 0);

    let mut out = [0u8; 2];
    view.read_chunk(1, &mut out);
    assert_eq!(out, [0x22, 0x33]);
}

#[test]
fn read_chunk_across_words() {
    let data = [0xAAu8, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF];
    let buf = atomic_buf_from_be_bytes(&data);
    let view = MemoryViewRO::new(&buf, data.len(), 0);

    let mut out = [0u8; 4];
    view.read_chunk(2, &mut out);
    assert_eq!(out, [0xCC, 0xDD, 0xEE, 0xFF]);
}

#[test]
fn compare_to_u8_equal_and_ordering() {
    let data = [0x01u8, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08];
    let buf = atomic_buf_from_be_bytes(&data);
    let view = MemoryViewRO::new(&buf, data.len(), 0);
    let smaller_data = [0x01u8, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x07];
    let larger_data = [0x01u8, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x09];
    assert_eq!(view.compare_to_slice(&data), std::cmp::Ordering::Equal);
    assert_eq!(
        view.compare_to_slice(&smaller_data),
        std::cmp::Ordering::Greater
    );
    assert_eq!(
        view.compare_to_slice(&larger_data),
        std::cmp::Ordering::Less
    );
}

#[test]
fn compare_to_memory_view_equal_and_ordering() {
    let data = [0x10u8, 0x20, 0x30, 0x40, 0x50, 0x60, 0x70, 0x80];
    let buf_a = atomic_buf_from_be_bytes(&data);
    let buf_b = atomic_buf_from_be_bytes(&data);
    let view_a = MemoryViewRO::new(&buf_a, data.len(), 0);
    let view_b = MemoryViewRO::new(&buf_b, data.len(), 0);

    assert_eq!(view_a.compare_to(&view_b), std::cmp::Ordering::Equal);

    let data_c = [0x10u8, 0x20, 0x30, 0x40, 0x50, 0x60, 0x70, 0x81];
    let buf_c = atomic_buf_from_be_bytes(&data_c);
    let view_c = MemoryViewRO::new(&buf_c, data_c.len(), 0);

    assert_eq!(view_a.compare_to(&view_c), std::cmp::Ordering::Less);
    assert_eq!(view_c.compare_to(&view_a), std::cmp::Ordering::Greater);
}

#[test]
fn compare_to_slice_unaligned_short_key() {
    let data = [0xAAu8, 0x11, 0x22, 0xBB, 0xCC];
    let buf = atomic_buf_from_be_bytes(&data);
    let view = MemoryViewRO::new(&buf, 2, 1);
    assert_eq!(
        view.compare_to_slice(&[0x11, 0x22]),
        std::cmp::Ordering::Equal
    );
    assert_eq!(
        view.compare_to_slice(&[0x11, 0x23]),
        std::cmp::Ordering::Less
    );
    assert_eq!(
        view.compare_to_slice(&[0x11, 0x21]),
        std::cmp::Ordering::Greater
    );
}

#[test]
fn compare_to_memory_view_unaligned_same_alignment() {
    let data_a = [0xAAu8, 0x10, 0x20, 0x30, 0x40, 0xBB];
    let data_b = [0xCCu8, 0x10, 0x20, 0x30, 0x41, 0xDD];
    let buf_a = atomic_buf_from_be_bytes(&data_a);
    let buf_b = atomic_buf_from_be_bytes(&data_b);
    let view_a = MemoryViewRO::new(&buf_a, 4, 1);
    let view_b = MemoryViewRO::new(&buf_b, 4, 1);
    assert_eq!(view_a.compare_to(&view_b), std::cmp::Ordering::Less);
    assert_eq!(view_b.compare_to(&view_a), std::cmp::Ordering::Greater);
}

#[test]
fn compare_to_memory_view_unaligned_different_alignment() {
    let data_a = [0xAAu8, 0x01, 0x02, 0x03, 0x04, 0xBB];
    let data_b = [0xCCu8, 0x01, 0x02, 0x03, 0x05, 0xDD];
    let buf_a = atomic_buf_from_be_bytes(&data_a);
    let buf_b = atomic_buf_from_be_bytes(&data_b);
    let view_a = MemoryViewRO::new(&buf_a, 4, 1);
    let view_b = MemoryViewRO::new(&buf_b, 4, 2);
    assert_eq!(view_a.compare_to(&view_b), std::cmp::Ordering::Less);
    assert_eq!(view_b.compare_to(&view_a), std::cmp::Ordering::Greater);
}

#[test]
fn write_from_unaligned_start_preserves_outer_bytes() {
    let data = [0xAAu8, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF, 0x11, 0x22];
    let buf = atomic_buf_from_be_bytes(&data);
    let view = MemoryViewRW::new(&buf, data.len(), 0);

    let input = [0x01u8, 0x02, 0x03];
    view.write_from(&input, 1);

    let full_view = MemoryViewRO::new(&buf, data.len(), 0);
    let mut out = [0u8; 8];
    full_view.copy_entire_data(&mut out);
    assert_eq!(out, [0xAA, 0x01, 0x02, 0x03, 0xEE, 0xFF, 0x11, 0x22]);
}

#[test]
fn write_from_unaligned_across_word_preserves_outer_bytes() {
    let data = [0xAAu8, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF, 0x11, 0x22];
    let buf = atomic_buf_from_be_bytes(&data);
    let view = MemoryViewRW::new(&buf, data.len(), 0);

    let input = [0x09u8, 0x09, 0x09];
    view.write_from(&input, 3);

    let full_view = MemoryViewRO::new(&buf, data.len(), 0);
    let mut out = [0u8; 8];
    full_view.copy_entire_data(&mut out);
    assert_eq!(out, [0xAA, 0xBB, 0xCC, 0x09, 0x09, 0x09, 0x11, 0x22]);
}

#[test]
fn write_from_unaligned_in_offset_view_preserves_outer_bytes() {
    let data = [0x10u8, 0x20, 0x30, 0x40, 0x50, 0x60, 0x70, 0x80];
    let buf = atomic_buf_from_be_bytes(&data);
    let view = MemoryViewRW::new(&buf, 4, 2);

    let input = [0xABu8, 0xCD];
    view.write_from(&input, 1);

    let full_view = MemoryViewRO::new(&buf, data.len(), 0);
    let mut out = [0u8; 8];
    full_view.copy_entire_data(&mut out);
    assert_eq!(out, [0x10, 0x20, 0x30, 0xAB, 0xCD, 0x60, 0x70, 0x80]);
}

#[test]
fn copy_from_aligned_fast_path() {
    let src_bytes = [0x01u8, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08];
    let dst_bytes = [0xFFu8; 8];
    let src_buf = atomic_buf_from_be_bytes(&src_bytes);
    let dst_buf = atomic_buf_from_be_bytes(&dst_bytes);

    let src_view = MemoryViewRO::new(&src_buf, src_bytes.len(), 0);
    let dst_view = MemoryViewRW::new(&dst_buf, dst_bytes.len(), 0);
    dst_view.copy_from(&src_view);

    let full_view = MemoryViewRO::new(&dst_buf, dst_bytes.len(), 0);
    let mut out = [0u8; 8];
    full_view.copy_entire_data(&mut out);
    assert_eq!(out, src_bytes);
}

#[test]
fn copy_from_equally_offset_unaligned_fast_path() {
    let src_bytes = [0xAAu8, 0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0xBB, 0xCC];
    let dst_bytes = [0x00u8, 0xF0, 0xF1, 0xF2, 0xF3, 0xF4, 0xF5, 0xF6, 0xDD, 0xEE];
    let src_buf = atomic_buf_from_be_bytes(&src_bytes);
    let dst_buf = atomic_buf_from_be_bytes(&dst_bytes);

    let src_view = MemoryViewRO::new(&src_buf, 7, 1);
    let dst_view = MemoryViewRW::new(&dst_buf, 7, 1);
    dst_view.copy_from(&src_view);

    let full_view = MemoryViewRO::new(&dst_buf, dst_bytes.len(), 0);
    let mut out = [0u8; 10];
    full_view.copy_entire_data(&mut out);

    assert_eq!(out[0], 0x00);
    assert_eq!(&out[1..8], &src_bytes[1..8]);
    assert_eq!(out[8], 0xDD);
    assert_eq!(out[9], 0xEE);
}

#[test]
fn copy_from_fallback_different_alignment() {
    let src_bytes = [0xAAu8, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0xBB];
    let dst_bytes = [0x10u8, 0x20, 0x30, 0x40, 0x50, 0x60, 0x70, 0x80];
    let src_buf = atomic_buf_from_be_bytes(&src_bytes);
    let dst_buf = atomic_buf_from_be_bytes(&dst_bytes);

    let src_view = MemoryViewRO::new(&src_buf, 6, 1);
    let dst_view = MemoryViewRW::new(&dst_buf, 6, 0);
    dst_view.copy_from(&src_view);

    let full_view = MemoryViewRO::new(&dst_buf, dst_bytes.len(), 0);
    let mut out = [0u8; 8];
    full_view.copy_entire_data(&mut out);

    assert_eq!(&out[0..6], &src_bytes[1..7]);
    assert_eq!(out[6], 0x70);
    assert_eq!(out[7], 0x80);
}
