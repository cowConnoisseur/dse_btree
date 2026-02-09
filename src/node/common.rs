use std::sync::atomic::AtomicU32;

use crate::buffer_manager::PAGE_SIZE;
use crate::layout::SlottedLayout;
use crate::memory_view::{MemoryView, MemoryViewRO, MemoryViewRW};
use crate::slotted::{SlottedPageRO, SlottedPageRW};

fn read_u16<M>(view: &MemoryView<'_, M>, offset: usize) -> u16 {
    let mut buf = [0u8; 2];
    view.read_chunk(offset, &mut buf);
    u16::from_be_bytes(buf)
}

pub(super) fn fence_lengths<M>(
    user_header: &MemoryView<'_, M>,
    lower_len_off: usize,
    upper_len_off: usize,
) -> (usize, usize) {
    (
        read_u16(user_header, lower_len_off) as usize,
        read_u16(user_header, upper_len_off) as usize,
    )
}

pub(super) fn total_fence_bytes<M>(
    user_header: &MemoryView<'_, M>,
    lower_len_off: usize,
    upper_len_off: usize,
) -> usize {
    let (lower_len, upper_len) = fence_lengths(user_header, lower_len_off, upper_len_off);
    lower_len + upper_len
}

pub(super) fn read_lower_fence<'g, L: SlottedLayout>(
    sp: &SlottedPageRO<'g, L>,
    lower_len_off: usize,
    upper_len_off: usize,
) -> Vec<u8> {
    let uh = sp.user_header_view();
    let (lower_len, upper_len) = fence_lengths(&uh, lower_len_off, upper_len_off);
    let total = lower_len + upper_len;
    if total == 0 || total > sp.heap_size() {
        return Vec::new();
    }
    let start = sp.heap_size() - total;
    let mut out = vec![0u8; lower_len];
    sp.read_heap_bytes(start, &mut out);
    out
}

pub(super) fn lower_fence_view<'g, L: SlottedLayout>(
    sp: &SlottedPageRO<'g, L>,
    lower_len_off: usize,
    upper_len_off: usize,
) -> Option<MemoryViewRO<'g>> {
    let uh = sp.user_header_view();
    let (lower_len, upper_len) = fence_lengths(&uh, lower_len_off, upper_len_off);
    let total = lower_len + upper_len;
    if lower_len == 0 || total == 0 || total > sp.heap_size() {
        return None;
    }
    let start = sp.heap_size() - total;
    let uh = sp.user_header_view();
    Some(MemoryView::new(
        uh.data(),
        lower_len,
        sp.heap_base() + start,
    ))
}

pub(super) fn read_upper_fence<'g, L: SlottedLayout>(
    sp: &SlottedPageRO<'g, L>,
    upper_len_off: usize,
) -> Vec<u8> {
    let uh = sp.user_header_view();
    let upper_len = read_u16(&uh, upper_len_off) as usize;
    if upper_len == 0 || upper_len > sp.heap_size() {
        return Vec::new();
    }
    let start = sp.heap_size() - upper_len;
    let mut out = vec![0u8; upper_len];
    sp.read_heap_bytes(start, &mut out);
    out
}

pub(super) fn upper_fence_view<'g, L: SlottedLayout>(
    sp: &SlottedPageRO<'g, L>,
    upper_len_off: usize,
) -> Option<MemoryViewRO<'g>> {
    let uh = sp.user_header_view();
    let upper_len = read_u16(&uh, upper_len_off) as usize;
    if upper_len == 0 || upper_len > sp.heap_size() {
        return None;
    }
    let start = sp.heap_size() - upper_len;
    let uh = sp.user_header_view();
    Some(MemoryView::new(
        uh.data(),
        upper_len,
        sp.heap_base() + start,
    ))
}

pub(super) fn write_fence_lengths(
    user_header: &MemoryViewRW<'_>,
    lower_len_off: usize,
    upper_len_off: usize,
    lower_len: usize,
    upper_len: usize,
) {
    user_header.write_from(&(lower_len as u16).to_be_bytes(), lower_len_off);
    user_header.write_from(&(upper_len as u16).to_be_bytes(), upper_len_off);
}

pub(super) fn compact_with_scratch<'g, L: SlottedLayout>(
    sp: &SlottedPageRW<'g, L>,
    reserved_tail: usize,
) {
    let scratch: Vec<AtomicU32> = (0..PAGE_SIZE / 4).map(|_| AtomicU32::new(0)).collect();
    let shadow = MemoryViewRW::new(&scratch, PAGE_SIZE, 0);
    sp.compact_with_reserved(&shadow, reserved_tail);
}
