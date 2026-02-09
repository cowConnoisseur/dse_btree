//! Implements slotted pages on top of MemoryView and SlottedLayout.
//!
//! Slotted pages are generic, i.e. have minimal knowledge of b-tree semantics.
//!
//! Like with MemoryView, readonly and read-write versions are provided.

use std::marker::PhantomData;

use crate::buffer_manager::PAGE_SIZE;
use crate::layout::SlottedLayout;
use crate::memory_view::{MemoryView, MemoryViewRO, MemoryViewRW};

const HEADER_SIZE: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeType {
    Leaf = 1,
    Inner = 2,
}

/// Describes what the header looks like unpacked from AtomicU32s
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Header {
    node_type: u8,
    // unused: u8
    slot_count: u16,
    free_start: u16,
    free_end: u16,
    total_free: u16,
    // unused: u16
}

// reading and writing the entire header is probably more expensive than necessary a lot of the time. It's fairly simple though, should this actually prove to be a bottleneck, it can always be improved later.
fn read_header<M>(page: &MemoryView<'_, M>) -> Header {
    let mut buf = [0u8; HEADER_SIZE];
    page.read_chunk(0, &mut buf);
    Header {
        node_type: buf[0],
        slot_count: u16::from_be_bytes([buf[2], buf[3]]),
        free_start: u16::from_be_bytes([buf[4], buf[5]]),
        free_end: u16::from_be_bytes([buf[6], buf[7]]),
        total_free: u16::from_be_bytes([buf[8], buf[9]]),
    }
}

fn write_header(page: &MemoryViewRW<'_>, header: &Header) {
    let mut buf = [0u8; HEADER_SIZE];
    buf[0] = header.node_type;
    buf[2..4].copy_from_slice(&header.slot_count.to_be_bytes());
    buf[4..6].copy_from_slice(&header.free_start.to_be_bytes());
    buf[6..8].copy_from_slice(&header.free_end.to_be_bytes());
    buf[8..10].copy_from_slice(&header.total_free.to_be_bytes());
    page.write_from(&buf, 0);
}

fn heap_base_for_layout<L: SlottedLayout>() -> usize {
    HEADER_SIZE + L::USER_HEADER_SIZE
}

fn heap_size_for_page<L: SlottedLayout, M>(page: &MemoryView<'_, M>) -> usize {
    page.len() - heap_base_for_layout::<L>()
}

// This is probably not necessary, slot count should always be a valid (although not necessarily correct - version validation comes later) value. This was added while hunting for bugs and should not hurt to keep.
fn clamped_slot_count<L: SlottedLayout, M>(page: &MemoryView<'_, M>) -> u16 {
    let raw = read_header(page).slot_count as usize;
    let max_slots = heap_size_for_page::<L, _>(page) / L::SLOT_SIZE;
    raw.min(max_slots) as u16
}

fn slot_payload_range<L: SlottedLayout>(
    slot: &L::Slot,
    heap_size: usize,
) -> Option<(usize, usize)> {
    let offset = L::slot_offset(slot) as usize;
    let length = L::slot_length(slot) as usize;
    if offset > heap_size || offset + length > heap_size {
        None
    } else {
        Some((offset, length))
    }
}

pub struct SlottedPageRO<'g, L: SlottedLayout> {
    page: MemoryViewRO<'g>,
    _layout: PhantomData<L>,
}

pub struct SlottedPageRW<'g, L: SlottedLayout> {
    page: MemoryViewRW<'g>,
    _layout: PhantomData<L>,
}

impl<'g, L: SlottedLayout> SlottedPageRO<'g, L> {
    fn header(&self) -> Header {
        read_header(&self.page)
    }

    pub fn new(page: MemoryViewRO<'g>) -> Self {
        assert!(
            page.offset() == 0 && page.len() == PAGE_SIZE,
            "SlottedPage requires a full page view starting at offset 0"
        );
        Self {
            page,
            _layout: PhantomData,
        }
    }

    pub fn node_type(&self) -> u8 {
        self.header().node_type
    }

    pub fn slot_count(&self) -> u16 {
        clamped_slot_count::<L, _>(&self.page)
    }

    pub fn free_start(&self) -> u16 {
        self.header().free_start
    }

    pub fn free_end(&self) -> u16 {
        self.header().free_end
    }

    pub fn total_free(&self) -> u16 {
        self.header().total_free
    }

    pub fn heap_base(&self) -> usize {
        heap_base_for_layout::<L>()
    }

    pub fn heap_size(&self) -> usize {
        heap_size_for_page::<L, _>(&self.page)
    }

    pub fn user_header_view(&self) -> MemoryViewRO<'g> {
        MemoryView::new(self.page.data(), L::USER_HEADER_SIZE, HEADER_SIZE)
    }

    fn heap_view(&self) -> MemoryViewRO<'g> {
        MemoryView::new(self.page.data(), self.heap_size(), self.heap_base())
    }

    pub fn read_slot(&self, slot_index: usize) -> L::Slot {
        L::read_slot(&self.heap_view(), slot_index)
    }

    pub fn payload_ro(&self, slot_index: usize) -> MemoryViewRO<'g> {
        let slot = self.read_slot(slot_index);
        let heap_size = self.heap_size();
        match slot_payload_range::<L>(&slot, heap_size) {
            Some((offset, length)) => {
                MemoryView::new(self.page.data(), length, self.heap_base() + offset)
            }
            None => MemoryView::new(self.page.data(), 0, self.heap_base() + heap_size),
        }
    }

    pub fn read_heap_bytes(&self, heap_offset: usize, out: &mut [u8]) {
        assert!(
            heap_offset + out.len() <= self.heap_size(),
            "heap read out of bounds"
        );
        self.page.read_chunk(self.heap_base() + heap_offset, out);
    }
}

impl<'g, L: SlottedLayout> SlottedPageRW<'g, L> {
    fn header(&self) -> Header {
        read_header(&self.page)
    }

    fn shift_slots_right_one(&self, start: usize, end_exclusive: usize) {
        for i in (start..end_exclusive).rev() {
            let prev = self.read_slot(i);
            self.write_slot(i + 1, &prev);
        }
    }

    fn shift_slots_left_one(&self, start: usize, end_exclusive: usize) {
        for i in start..end_exclusive {
            let next = self.read_slot(i);
            self.write_slot(i - 1, &next);
        }
    }

    pub fn new(page: MemoryViewRW<'g>) -> Self {
        assert!(
            page.offset() == 0 && page.len() == PAGE_SIZE,
            "SlottedPage requires a full page view starting at offset 0"
        );
        Self {
            page,
            _layout: PhantomData,
        }
    }

    pub fn as_ro(&self) -> SlottedPageRO<'g, L> {
        let ro = MemoryViewRO::new(self.page.data(), self.page.len(), self.page.offset());
        SlottedPageRO::new(ro)
    }

    pub fn node_type(&self) -> u8 {
        self.header().node_type
    }

    pub fn set_node_type(&self, node_type: u8) {
        let mut header = self.header();
        header.node_type = node_type;
        write_header(&self.page, &header);
    }

    pub fn slot_count(&self) -> u16 {
        clamped_slot_count::<L, _>(&self.page)
    }

    pub fn free_start(&self) -> u16 {
        self.header().free_start
    }

    pub fn free_end(&self) -> u16 {
        self.header().free_end
    }

    pub fn total_free(&self) -> u16 {
        self.header().total_free
    }

    pub fn heap_base(&self) -> usize {
        heap_base_for_layout::<L>()
    }

    pub fn heap_size(&self) -> usize {
        heap_size_for_page::<L, _>(&self.page)
    }

    pub fn user_header_view(&self) -> MemoryViewRW<'g> {
        MemoryView::new(self.page.data(), L::USER_HEADER_SIZE, HEADER_SIZE)
    }

    fn heap_view(&self) -> MemoryViewRW<'g> {
        MemoryView::new(self.page.data(), self.heap_size(), self.heap_base())
    }

    pub fn read_slot(&self, slot_index: usize) -> L::Slot {
        L::read_slot(&self.heap_view(), slot_index)
    }

    pub fn write_slot(&self, slot_index: usize, slot: &L::Slot) {
        L::write_slot(&self.heap_view(), slot_index, slot);
    }

    pub fn payload_ro(&self, slot_index: usize) -> MemoryViewRO<'g> {
        let slot = self.read_slot(slot_index);
        let heap_size = self.heap_size();
        match slot_payload_range::<L>(&slot, heap_size) {
            Some((offset, length)) => {
                MemoryView::new(self.page.data(), length, self.heap_base() + offset)
            }
            None => MemoryView::new(self.page.data(), 0, self.heap_base() + heap_size),
        }
    }

    pub fn payload_rw(&self, slot_index: usize) -> MemoryViewRW<'g> {
        let slot = self.read_slot(slot_index);
        let heap_size = self.heap_size();
        let (offset, length) =
            slot_payload_range::<L>(&slot, heap_size).expect("slot payload out of bounds");
        MemoryView::new(self.page.data(), length, self.heap_base() + offset)
    }

    pub fn init(&self, node_type: NodeType) {
        let heap_size = self.heap_size();
        assert!(heap_size <= u16::MAX as usize);
        if L::USER_HEADER_SIZE > 0 {
            let zeros = vec![0u8; L::USER_HEADER_SIZE];
            self.page.write_from(&zeros, HEADER_SIZE);
        }
        let header = Header {
            node_type: node_type as u8,
            slot_count: 0,
            free_start: 0,
            free_end: heap_size as u16,
            total_free: heap_size as u16,
        };
        write_header(&self.page, &header);
    }

    pub fn contiguous_free_bytes(&self) -> usize {
        let h = self.header();
        h.free_end.saturating_sub(h.free_start) as usize
    }

    /// Reserves bytes at the end of the heap, e.g. to store fences
    pub fn reserve_tail(&self, bytes: usize) -> bool {
        if self.contiguous_free_bytes() < bytes {
            return false;
        }
        let mut h = read_header(&self.page);
        h.free_end = h.free_end.saturating_sub(bytes as u16);
        h.total_free = h.total_free.saturating_sub(bytes as u16);
        write_header(&self.page, &h);
        true
    }

    pub fn release_tail(&self, bytes: usize) {
        let mut h = read_header(&self.page);
        h.free_end = h.free_end.saturating_add(bytes as u16);
        h.total_free = h.total_free.saturating_add(bytes as u16);
        write_header(&self.page, &h);
    }

    pub fn write_heap_bytes(&self, heap_offset: usize, data: &[u8]) {
        assert!(
            heap_offset + data.len() <= self.heap_size(),
            "heap write out of bounds"
        );
        self.page.write_from(data, self.heap_base() + heap_offset);
    }

    pub fn read_heap_bytes(&self, heap_offset: usize, out: &mut [u8]) {
        assert!(
            heap_offset + out.len() <= self.heap_size(),
            "heap read out of bounds"
        );
        self.page.read_chunk(self.heap_base() + heap_offset, out);
    }

    pub fn can_insert(&self, nbytes: usize) -> bool {
        let header = read_header(&self.page);
        assert!(
            header.free_start <= header.free_end,
            "invalid free space in header: free_start={}, free_end={}",
            header.free_start,
            header.free_end
        );
        let usable = (header.free_end - header.free_start) as usize;
        usable >= nbytes + L::SLOT_SIZE
    }

    // TODO: It might make sense to also allow inserting from a MemoryView directly. Doing that might save an extra copy when splitting nodes
    /// writes payload to the end of the free space, updates header and returns payload's offset. Caller is responsible for inserting corresponding slot
    pub fn insert_payload(&self, bytes: &[u8]) -> Option<u16> {
        let nbytes = bytes.len();
        if !self.can_insert(nbytes) {
            return None;
        }

        let mut header = read_header(&self.page);
        let new_free_end = header.free_end - nbytes as u16;
        let write_offset = self.heap_base() + new_free_end as usize;
        self.page.write_from(bytes, write_offset);
        header.free_end = new_free_end;
        header.total_free -= nbytes as u16;
        write_header(&self.page, &header);
        Some(new_free_end)
    }

    /// Inserts a slot at the given position, shifting existing slots to the right and updates the header. Caller should have inserted the payload first to get the correct offset
    pub fn insert_slot(&self, pos: usize, slot: L::Slot) -> Option<()> {
        let mut header = self.header();
        let slot_count = header.slot_count as usize;
        if pos > slot_count {
            return None;
        }
        if !self.can_insert(L::SLOT_SIZE) {
            return None;
        }

        self.shift_slots_right_one(pos, slot_count);

        self.write_slot(pos, &slot);
        header.slot_count += 1;
        header.free_start += L::SLOT_SIZE as u16;
        header.total_free -= L::SLOT_SIZE as u16;
        write_header(&self.page, &header);
        Some(())
    }

    /// removes the slot at the given index, update header. Only reclaims payload's heap space if payload is at the end of the free space. Likely to cause fragmentation, page can be compacted to reclaim space.
    pub fn remove_slot(&self, pos: usize) -> Option<L::Slot> {
        let mut header = self.header();
        let slot_count = header.slot_count as usize;
        if pos >= slot_count {
            return None;
        }

        let removed = self.read_slot(pos);
        self.shift_slots_left_one(pos + 1, slot_count);

        header.slot_count -= 1;
        header.free_start -= L::SLOT_SIZE as u16;
        // if the payload starts at the end of the heap, we can reclaim its space right away. total_free increases either way
        let removed_offset = L::slot_offset(&removed);
        let removed_length = L::slot_length(&removed);
        if removed_offset == header.free_end {
            header.free_end += removed_length;
        }

        header.total_free += L::SLOT_SIZE as u16;
        header.total_free += L::slot_length(&removed);
        write_header(&self.page, &header);
        Some(removed)
    }

    pub fn compact(&self, shadow_page: &MemoryViewRW<'_>) {
        self.compact_with_reserved(shadow_page, 0);
    }

    /// Compacts the page by creating a shadow copy that only contains the payloads associated with existing slots, reclaiming space lost to fragmentation. Protects last `reserved_tail` bytes of the heap, even if they don't belong to a slot (e.g. fences).
    pub fn compact_with_reserved(&self, shadow_page: &MemoryViewRW<'_>, reserved_tail: usize) {
        let mut header = self.header();
        let slot_count = header.slot_count as usize;
        let heap_base = self.heap_base();
        let heap_size = self.heap_size();
        assert_eq!(
            shadow_page.len(),
            self.page.len(),
            "shadow page must match page length"
        );
        assert!(reserved_tail <= heap_size, "reserved tail out of bounds");

        let shadow_heap = MemoryView::new(shadow_page.data(), heap_size, heap_base);

        if reserved_tail > 0 {
            let start = heap_size - reserved_tail;
            let mut reserved = vec![0u8; reserved_tail];
            self.page.read_chunk(heap_base + start, &mut reserved);
            shadow_heap.write_from(&reserved, start);
        }

        let mut new_free_end = (heap_size - reserved_tail) as u16;
        for i in 0..slot_count {
            let slot = self.read_slot(i);
            let length = L::slot_length(&slot);
            if length == 0 {
                continue;
            }

            let old_offset = L::slot_offset(&slot);
            assert!(
                old_offset as usize + length as usize <= heap_size,
                "slot payload out of bounds during compact"
            );

            new_free_end -= length;
            let new_offset = new_free_end;
            let src_payload = MemoryViewRO::new(
                self.page.data(),
                length as usize,
                heap_base + old_offset as usize,
            );
            let dst_payload = MemoryViewRW::new(
                shadow_heap.data(),
                length as usize,
                heap_base + new_offset as usize,
            );
            dst_payload.copy_from(&src_payload);

            let new_slot = L::make_slot(new_offset, length);
            L::write_slot(&shadow_heap, i, &new_slot);
        }

        header.free_end = new_free_end;
        header.free_start = (slot_count * L::SLOT_SIZE) as u16;
        header.total_free = header.free_end.saturating_sub(header.free_start);
        let target_heap = MemoryViewRW::new(self.page.data(), heap_size, heap_base);
        target_heap.copy_from(&shadow_heap);
        write_header(&self.page, &header);
    }
}
