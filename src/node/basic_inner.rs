use std::cmp::Ordering;

use crate::buffer_manager::PageId;
use crate::layout::SlottedLayout;
use crate::layout::basic::{BasicInnerLayout, BasicSlot};
use crate::memory_view::{MemoryView, MemoryViewRO};
use crate::node::basic_leaf::InsertError;
use crate::node::common::{
    compact_with_scratch, read_lower_fence, read_upper_fence, total_fence_bytes,
    write_fence_lengths,
};
use crate::node::ops::{InnerROOps, InnerRWOps};
use crate::slotted::{SlottedPageRO, SlottedPageRW};
use crate::trace;

pub struct BasicInnerRO<'g> {
    sp: SlottedPageRO<'g, BasicInnerLayout>,
}

pub struct BasicInnerRW<'g> {
    sp: SlottedPageRW<'g, BasicInnerLayout>,
}

impl<'g> BasicInnerRO<'g> {
    const RIGHTMOST_OFF: usize = 0;
    const LOWER_LEN_OFF: usize = 8;
    const UPPER_LEN_OFF: usize = 10;

    pub fn new(sp: SlottedPageRO<'g, BasicInnerLayout>) -> Self {
        Self { sp }
    }

    pub fn lower_fence(&self) -> Vec<u8> {
        read_lower_fence(&self.sp, Self::LOWER_LEN_OFF, Self::UPPER_LEN_OFF)
    }

    pub fn upper_fence(&self) -> Vec<u8> {
        read_upper_fence(&self.sp, Self::UPPER_LEN_OFF)
    }

    fn key_view(&self, slot_index: usize) -> MemoryViewRO<'g> {
        let payload = self.sp.payload_ro(slot_index);
        let total_len = payload.len();
        if total_len < 8 {
            return MemoryView::new(payload.data(), 0, payload.offset());
        }
        let klen = total_len - 8;
        MemoryView::new(payload.data(), klen, payload.offset())
    }

    fn child_at(&self, slot_index: usize) -> PageId {
        let payload = self.sp.payload_ro(slot_index);
        let total_len = payload.len();
        if total_len < 8 {
            return 0;
        }
        read_u64(&payload, total_len - 8)
    }

    fn find_insert_pos(&self, key: &[u8]) -> usize {
        // upper_bound: first key > target
        let mut left = 0usize;
        let mut right = self.sp.slot_count() as usize;
        while left < right {
            let mid = (left + right) / 2;
            let cmp = self.key_view(mid).compare_to_slice(key);
            if cmp == Ordering::Greater {
                right = mid;
            } else {
                left = mid + 1;
            }
        }
        left
    }
}

impl<'g> BasicInnerRW<'g> {
    const RIGHTMOST_OFF: usize = 0;
    const LOWER_LEN_OFF: usize = 8;
    const UPPER_LEN_OFF: usize = 10;

    pub fn new(sp: SlottedPageRW<'g, BasicInnerLayout>) -> Self {
        Self { sp }
    }

    pub fn lower_fence(&self) -> Vec<u8> {
        BasicInnerRO {
            sp: self.sp.as_ro(),
        }
        .lower_fence()
    }

    pub fn upper_fence(&self) -> Vec<u8> {
        BasicInnerRO {
            sp: self.sp.as_ro(),
        }
        .upper_fence()
    }

    pub fn set_fences(&self, lower: &[u8], upper: &[u8]) -> Result<(), InsertError> {
        let uh = self.sp.user_header_view();
        let old_total = total_fence_bytes(&uh, Self::LOWER_LEN_OFF, Self::UPPER_LEN_OFF);

        let new_total = lower.len() + upper.len();
        if new_total > old_total && (new_total - old_total) > self.sp.total_free() as usize {
            return Err(InsertError::NoSpace);
        }

        if trace::enabled() {
            trace::log(&format!(
                "compact basic_inner(set_fences): reserved={} old_total={} new_total={} slots={}",
                new_total,
                old_total,
                new_total,
                self.sp.slot_count()
            ));
        }
        compact_with_scratch(&self.sp, new_total);

        if new_total > 0 {
            let lower_start = self.sp.heap_size() - new_total;
            self.sp.write_heap_bytes(lower_start, lower);
            let upper_start = self.sp.heap_size() - upper.len();
            self.sp.write_heap_bytes(upper_start, upper);
        }
        write_fence_lengths(
            &uh,
            Self::LOWER_LEN_OFF,
            Self::UPPER_LEN_OFF,
            lower.len(),
            upper.len(),
        );
        Ok(())
    }
    // TODO: see if we can improve split performance by avoiding copies
    pub fn split_into<'a, 'b>(
        left: &mut BasicInnerRW<'a>,
        right: &mut BasicInnerRW<'b>,
    ) -> Vec<u8> {
        let total = left.sp.slot_count() as usize;
        assert!(total > 1, "split requires at least 2 entries");
        let mid = total / 2;
        let old_lower_fence = left.lower_fence();
        let old_upper_fence = left.upper_fence();

        let sep_key = left.key_bytes(mid);
        let sep_child = left.child_at(mid);
        let old_rightmost = left.rightmost_child_internal();

        let mut entries: Vec<(Vec<u8>, PageId)> = Vec::with_capacity(total - mid - 1);
        for i in (mid + 1)..total {
            let key = left.key_bytes(i);
            let child = left.child_at(i);
            entries.push((key, child));
        }

        for i in (mid..total).rev() {
            left.remove_at(i);
        }

        left.set_rightmost_child_internal(sep_child);
        right.set_rightmost_child_internal(old_rightmost);
        right
            .set_fences(&sep_key, &old_upper_fence)
            .expect("setting right inner fences failed");

        for (key, child) in entries.iter() {
            right
                .insert_separator(key, *child)
                .expect("right inner insert during split failed");
        }

        left.set_fences(&old_lower_fence, &sep_key)
            .expect("setting left inner fences failed");

        sep_key
    }

    fn key_view(&self, slot_index: usize) -> MemoryViewRO<'g> {
        let payload = self.sp.payload_ro(slot_index);
        let total_len = payload.len();
        if total_len < 8 {
            return MemoryView::new(payload.data(), 0, payload.offset());
        }
        let klen = total_len - 8;
        MemoryView::new(payload.data(), klen, payload.offset())
    }

    fn key_bytes(&self, slot_index: usize) -> Vec<u8> {
        let key_view = self.key_view(slot_index);
        let mut out = vec![0u8; key_view.len()];
        key_view.copy_entire_data(&mut out);
        out
    }

    fn child_at(&self, slot_index: usize) -> PageId {
        let payload = self.sp.payload_ro(slot_index);
        let total_len = payload.len();
        if total_len < 8 {
            return 0;
        }
        read_u64(&payload, total_len - 8)
    }

    fn find_insert_pos(&self, key: &[u8]) -> usize {
        // upper_bound: first key > target
        let mut left = 0usize;
        let mut right = self.sp.slot_count() as usize;
        while left < right {
            let mid = (left + right) / 2;
            let cmp = self.key_view(mid).compare_to_slice(key);
            if cmp == Ordering::Greater {
                right = mid;
            } else {
                left = mid + 1;
            }
        }
        left
    }

    fn set_rightmost_child_internal(&self, child: PageId) {
        let view = self.sp.user_header_view();
        let bytes: [u8; 8] = child.to_be_bytes();
        view.write_from(&bytes, Self::RIGHTMOST_OFF);
    }

    fn rightmost_child_internal(&self) -> PageId {
        read_u64(&self.sp.user_header_view(), Self::RIGHTMOST_OFF)
    }

    fn remove_at(&self, idx: usize) -> BasicSlot {
        self.sp.remove_slot(idx).expect("remove slot failed")
    }

    fn read_payload_bytes(&self, slot_index: usize) -> Vec<u8> {
        let payload = self.sp.payload_ro(slot_index);
        let mut out = vec![0u8; payload.len()];
        payload.copy_entire_data(&mut out);
        out
    }

    fn restore_payload(&self, pos: usize, payload: &[u8]) {
        let _ = self.insert_payload_at(pos, payload);
    }

    fn insert_payload_at(&self, pos: usize, payload: &[u8]) -> Result<(), InsertError> {
        self.ensure_space(payload.len())?;
        let offset = self
            .sp
            .insert_payload(payload)
            .ok_or(InsertError::NoSpace)?;
        let slot = BasicInnerLayout::make_slot(offset, payload.len() as u16);
        self.sp.insert_slot(pos, slot).ok_or(InsertError::NoSpace)?;
        Ok(())
    }

    fn ensure_space(&self, payload_len: usize) -> Result<(), InsertError> {
        if self.sp.can_insert(payload_len) {
            return Ok(());
        }
        let needed = payload_len + BasicInnerLayout::SLOT_SIZE;
        if self.sp.total_free() as usize >= needed {
            let uh = self.sp.user_header_view();
            let reserved = total_fence_bytes(&uh, Self::LOWER_LEN_OFF, Self::UPPER_LEN_OFF);
            if trace::enabled() {
                trace::log(&format!(
                    "compact basic_inner(ensure_space): payload_len={} reserved={} slots={}",
                    payload_len,
                    reserved,
                    self.sp.slot_count()
                ));
            }
            compact_with_scratch(&self.sp, reserved);
            if self.sp.can_insert(payload_len) {
                return Ok(());
            }
        }
        Err(InsertError::NoSpace)
    }
}

impl<'g> InnerROOps for BasicInnerRO<'g> {
    fn entry_count(&self) -> usize {
        self.sp.slot_count() as usize
    }

    fn rightmost_child(&self) -> PageId {
        read_u64(&self.sp.user_header_view(), Self::RIGHTMOST_OFF)
    }

    fn child_for_key(&self, key: &[u8]) -> Option<PageId> {
        let slot_count = self.sp.slot_count() as usize;
        if slot_count == 0 {
            return Some(self.rightmost_child());
        }
        let pos = self.find_insert_pos(key);
        if pos < slot_count {
            Some(self.child_at(pos))
        } else {
            Some(self.rightmost_child())
        }
    }

    fn child_slot_for_key(&self, key: &[u8]) -> Option<usize> {
        let slot_count = self.sp.slot_count() as usize;
        if slot_count == 0 {
            return None;
        }
        let pos = self.find_insert_pos(key);
        if pos < slot_count { Some(pos) } else { None }
    }

    fn slot_key_left_child(&self, slot_index: usize) -> (Vec<u8>, PageId) {
        let key_view = self.key_view(slot_index);
        let mut key = vec![0u8; key_view.len()];
        key_view.copy_entire_data(&mut key);
        (key, self.child_at(slot_index))
    }

    fn lower_fence(&self) -> Vec<u8> {
        BasicInnerRO::lower_fence(self)
    }

    fn upper_fence(&self) -> Vec<u8> {
        BasicInnerRO::upper_fence(self)
    }

    fn free_bytes(&self) -> usize {
        self.sp.total_free() as usize
    }

    fn validate(&self) {
        let slots = self.sp.slot_count() as usize;
        for i in 0..slots {
            let payload = self.sp.payload_ro(i);
            let total_len = payload.len();
            assert!(total_len >= 8, "payload too small for child");
            if i + 1 < slots {
                let key_i = self.key_view(i);
                let key_next = self.key_view(i + 1);
                assert!(
                    key_i.compare_to(&key_next) == Ordering::Less,
                    "keys are not strictly sorted"
                );
            }
        }
    }
}

impl<'g> InnerROOps for BasicInnerRW<'g> {
    fn entry_count(&self) -> usize {
        self.sp.slot_count() as usize
    }

    fn rightmost_child(&self) -> PageId {
        read_u64(&self.sp.user_header_view(), Self::RIGHTMOST_OFF)
    }

    fn child_for_key(&self, key: &[u8]) -> Option<PageId> {
        let slot_count = self.sp.slot_count() as usize;
        if slot_count == 0 {
            return Some(self.rightmost_child());
        }
        let pos = self.find_insert_pos(key);
        if pos < slot_count {
            Some(self.child_at(pos))
        } else {
            Some(self.rightmost_child())
        }
    }

    fn child_slot_for_key(&self, key: &[u8]) -> Option<usize> {
        let slot_count = self.sp.slot_count() as usize;
        if slot_count == 0 {
            return None;
        }
        let pos = self.find_insert_pos(key);
        if pos < slot_count { Some(pos) } else { None }
    }

    fn slot_key_left_child(&self, slot_index: usize) -> (Vec<u8>, PageId) {
        let key_view = self.key_view(slot_index);
        let mut key = vec![0u8; key_view.len()];
        key_view.copy_entire_data(&mut key);
        (key, self.child_at(slot_index))
    }

    fn lower_fence(&self) -> Vec<u8> {
        BasicInnerRW::lower_fence(self)
    }

    fn upper_fence(&self) -> Vec<u8> {
        BasicInnerRW::upper_fence(self)
    }

    fn free_bytes(&self) -> usize {
        self.sp.total_free() as usize
    }

    fn validate(&self) {
        BasicInnerRO {
            sp: self.sp.as_ro(),
        }
        .validate();
    }
}

impl<'g> InnerRWOps for BasicInnerRW<'g> {
    fn insert_separator(&mut self, key: &[u8], left_child: PageId) -> Result<(), InsertError> {
        let mut old_payload: Option<Vec<u8>> = None;
        let pos = {
            // check for existing key via lower_bound
            let mut left = 0usize;
            let mut right = self.sp.slot_count() as usize;
            while left < right {
                let mid = (left + right) / 2;
                let cmp = self.key_view(mid).compare_to_slice(key);
                match cmp {
                    Ordering::Less => left = mid + 1,
                    Ordering::Greater => right = mid,
                    Ordering::Equal => {
                        old_payload = Some(self.read_payload_bytes(mid));
                        self.remove_at(mid);
                        left = mid;
                        right = mid;
                    }
                }
            }
            left
        };

        let payload_len = key.len() + 8;
        if !self.sp.can_insert(payload_len) {
            if let Some(old) = old_payload {
                self.restore_payload(pos, &old);
            }
            return Err(InsertError::NoSpace);
        }

        let mut payload = Vec::with_capacity(payload_len);
        payload.extend_from_slice(key);
        payload.extend_from_slice(&left_child.to_be_bytes());

        if self.insert_payload_at(pos, &payload).is_err() {
            if let Some(old) = old_payload {
                self.restore_payload(pos, &old);
            }
            return Err(InsertError::NoSpace);
        }
        Ok(())
    }

    fn set_rightmost_child(&mut self, child: PageId) {
        self.set_rightmost_child_internal(child);
    }

    fn set_left_child(&mut self, slot_index: usize, child: PageId) {
        let payload = self.sp.payload_rw(slot_index);
        assert!(payload.len() >= 8, "payload too small for child");
        let child_off = payload.len() - 8;
        payload.write_from(&child.to_be_bytes(), child_off);
    }
}

fn read_u64<M>(view: &MemoryView<'_, M>, offset: usize) -> u64 {
    let mut buf = [0u8; 8];
    view.read_chunk(offset, &mut buf);
    u64::from_be_bytes(buf)
}

#[cfg(test)]
mod tests;
