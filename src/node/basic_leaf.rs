use crate::layout::SlottedLayout;
use crate::layout::basic::{BasicLeafLayout, BasicSlot};
use crate::memory_view::{MemoryView, MemoryViewRO};
use crate::node::common::{
    compact_with_scratch, lower_fence_view, read_lower_fence, read_upper_fence, total_fence_bytes,
    upper_fence_view, write_fence_lengths,
};
use crate::node::ops::{LeafROOps, LeafRWOps};
use crate::slotted::{SlottedPageRO, SlottedPageRW};
use crate::trace;
use std::cmp::Ordering;

pub struct BasicLeafRO<'g> {
    sp: SlottedPageRO<'g, BasicLeafLayout>,
}

pub struct BasicLeafRW<'g> {
    sp: SlottedPageRW<'g, BasicLeafLayout>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsertError {
    NoSpace,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoveError {
    NotFound,
}

impl<'g> BasicLeafRO<'g> {
    const LOWER_LEN_OFF: usize = 0;
    const UPPER_LEN_OFF: usize = 2;

    pub fn new(sp: SlottedPageRO<'g, BasicLeafLayout>) -> Self {
        Self { sp }
    }

    pub fn lower_fence(&self) -> Vec<u8> {
        read_lower_fence(&self.sp, Self::LOWER_LEN_OFF, Self::UPPER_LEN_OFF)
    }

    fn lower_fence_view(&self) -> Option<MemoryViewRO<'g>> {
        lower_fence_view(&self.sp, Self::LOWER_LEN_OFF, Self::UPPER_LEN_OFF)
    }

    pub fn upper_fence(&self) -> Vec<u8> {
        read_upper_fence(&self.sp, Self::UPPER_LEN_OFF)
    }

    fn upper_fence_view(&self) -> Option<MemoryViewRO<'g>> {
        upper_fence_view(&self.sp, Self::UPPER_LEN_OFF)
    }

    fn find_key(&self, key: &[u8]) -> Option<usize> {
        self.find_insert_pos(key).ok()
    }

    fn find_insert_pos(&self, key: &[u8]) -> Result<usize, usize> {
        let mut left = 0usize;
        let mut right = self.sp.slot_count() as usize;
        while left < right {
            let mid = (left + right) / 2;
            let cmp = self.compare_key_at(mid, key);
            match cmp {
                Ordering::Less => left = mid + 1,
                Ordering::Greater => right = mid,
                Ordering::Equal => return Ok(mid),
            }
        }
        Err(left)
    }

    fn compare_key_at(&self, slot_index: usize, key: &[u8]) -> Ordering {
        let key_view = self.key_view(slot_index);
        key_view.compare_to_slice(key)
    }

    fn key_view(&self, slot_index: usize) -> MemoryViewRO<'g> {
        let payload = self.sp.payload_ro(slot_index);
        if payload.len() < 2 {
            return MemoryView::new(payload.data(), 0, payload.offset());
        }
        let klen = read_u16(&payload, 0) as usize;
        if 2 + klen > payload.len() {
            return MemoryView::new(payload.data(), 0, payload.offset());
        }
        MemoryView::new(payload.data(), klen, payload.offset() + 2)
    }

    fn value_view(&self, slot_index: usize) -> MemoryViewRO<'g> {
        let payload = self.sp.payload_ro(slot_index);
        if payload.len() < 2 {
            return MemoryView::new(payload.data(), 0, payload.offset());
        }
        let klen = read_u16(&payload, 0) as usize;
        let total_len = payload.len();
        if 2 + klen > total_len {
            return MemoryView::new(payload.data(), 0, payload.offset());
        }
        let vlen = total_len - 2 - klen;
        if vlen > self.sp.heap_size() {
            return MemoryView::new(payload.data(), 0, payload.offset());
        }
        MemoryView::new(payload.data(), vlen, payload.offset() + 2 + klen)
    }
}

impl<'g> BasicLeafRW<'g> {
    const LOWER_LEN_OFF: usize = 0;
    const UPPER_LEN_OFF: usize = 2;

    pub fn new(sp: SlottedPageRW<'g, BasicLeafLayout>) -> Self {
        Self { sp }
    }

    pub fn lower_fence(&self) -> Vec<u8> {
        BasicLeafRO {
            sp: self.sp.as_ro(),
        }
        .lower_fence()
    }

    pub fn upper_fence(&self) -> Vec<u8> {
        BasicLeafRO {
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
                "compact basic_leaf(set_fences): reserved={} old_total={} new_total={} slots={}",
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

    pub fn split_into<'a, 'b>(left: &mut BasicLeafRW<'a>, right: &mut BasicLeafRW<'b>) -> Vec<u8> {
        let total = left.sp.slot_count() as usize;
        assert!(total > 1, "split requires at least 2 entries");
        let mid = total / 2;
        let old_lower_fence = left.lower_fence();
        let old_upper_fence = left.upper_fence();

        let mut entries: Vec<(Vec<u8>, Vec<u8>)> = Vec::with_capacity(total - mid);
        for i in mid..total {
            let key = left.key_bytes(i);
            let value = left.value_bytes(i);
            entries.push((key, value));
        }
        let sep_key = entries
            .first()
            .expect("split produced no right entries")
            .0
            .clone();

        for i in (mid..total).rev() {
            left.remove_at(i);
        }

        if left.sp.total_free() as usize > (left.sp.free_end() - left.sp.free_start()) as usize {
            let uh = left.sp.user_header_view();
            let reserved = total_fence_bytes(&uh, Self::LOWER_LEN_OFF, Self::UPPER_LEN_OFF);
            if trace::enabled() {
                trace::log(&format!(
                    "compact basic_leaf(split_left): reserved={} slots={}",
                    reserved,
                    left.sp.slot_count()
                ));
            }
            compact_with_scratch(&left.sp, reserved);
        }

        right
            .set_fences(&sep_key, &old_upper_fence)
            .expect("setting right leaf fences failed");

        for (key, value) in entries.iter() {
            right
                .insert(key, value)
                .expect("right leaf insert during split failed");
        }

        left.set_fences(&old_lower_fence, &sep_key)
            .expect("setting left leaf fences failed");

        sep_key
    }

    fn remove_at(&self, idx: usize) -> BasicSlot {
        self.sp.remove_slot(idx).expect("remove slot failed")
    }

    fn find_key(&self, key: &[u8]) -> Option<usize> {
        self.find_insert_pos(key).ok()
    }

    fn find_insert_pos(&self, key: &[u8]) -> Result<usize, usize> {
        let mut left = 0usize;
        let mut right = self.sp.slot_count() as usize;
        while left < right {
            let mid = (left + right) / 2;
            let cmp = self.compare_key_at(mid, key);
            match cmp {
                Ordering::Less => left = mid + 1,
                Ordering::Greater => right = mid,
                Ordering::Equal => return Ok(mid),
            }
        }
        Err(left)
    }

    fn compare_key_at(&self, slot_index: usize, key: &[u8]) -> Ordering {
        let key_view = self.key_view(slot_index);
        key_view.compare_to_slice(key)
    }

    fn key_view(&self, slot_index: usize) -> MemoryViewRO<'g> {
        let payload = self.sp.payload_ro(slot_index);
        if payload.len() < 2 {
            return MemoryView::new(payload.data(), 0, payload.offset());
        }
        let klen = read_u16(&payload, 0) as usize;
        if 2 + klen > payload.len() {
            return MemoryView::new(payload.data(), 0, payload.offset());
        }
        MemoryView::new(payload.data(), klen, payload.offset() + 2)
    }

    fn value_view(&self, slot_index: usize) -> MemoryViewRO<'g> {
        let payload = self.sp.payload_ro(slot_index);
        if payload.len() < 2 {
            return MemoryView::new(payload.data(), 0, payload.offset());
        }
        let klen = read_u16(&payload, 0) as usize;
        let total_len = payload.len();
        if 2 + klen > total_len {
            return MemoryView::new(payload.data(), 0, payload.offset());
        }
        let vlen = total_len - 2 - klen;
        MemoryView::new(payload.data(), vlen, payload.offset() + 2 + klen)
    }

    fn key_bytes(&self, slot_index: usize) -> Vec<u8> {
        let key_view = self.key_view(slot_index);
        let mut out = vec![0u8; key_view.len()];
        key_view.copy_entire_data(&mut out);
        out
    }

    fn value_bytes(&self, slot_index: usize) -> Vec<u8> {
        let value_view = self.value_view(slot_index);
        let mut out = vec![0u8; value_view.len()];
        value_view.copy_entire_data(&mut out);
        out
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
        let slot = BasicLeafLayout::make_slot(offset, payload.len() as u16);
        self.sp.insert_slot(pos, slot).ok_or(InsertError::NoSpace)?;
        Ok(())
    }

    fn ensure_space(&self, payload_len: usize) -> Result<(), InsertError> {
        if self.sp.can_insert(payload_len) {
            return Ok(());
        }
        let needed = payload_len + BasicLeafLayout::SLOT_SIZE;
        if self.sp.total_free() as usize >= needed {
            let uh = self.sp.user_header_view();
            let reserved = total_fence_bytes(&uh, Self::LOWER_LEN_OFF, Self::UPPER_LEN_OFF);
            if trace::enabled() {
                trace::log(&format!(
                    "compact basic_leaf(ensure_space): payload_len={} reserved={} slots={}",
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

impl<'g> LeafROOps for BasicLeafRO<'g> {
    fn entry_count(&self) -> usize {
        self.sp.slot_count() as usize
    }

    fn contains_key(&self, key: &[u8]) -> bool {
        self.find_key(key).is_some()
    }

    fn get_value(&self, key: &[u8], out: &mut [u8]) -> bool {
        let idx = match self.find_key(key) {
            Some(i) => i,
            None => return false,
        };
        let value_view = self.value_view(idx);
        if out.len() < value_view.len() {
            return false;
        }
        value_view.copy_entire_data(out);
        true
    }

    fn get_value_vec(&self, key: &[u8]) -> Option<Vec<u8>> {
        let idx = self.find_key(key)?;
        let value_view = self.value_view(idx);
        let mut out = vec![0u8; value_view.len()];
        value_view.copy_entire_data(&mut out);
        Some(out)
    }

    fn slot_key(&self, slot_index: usize) -> Vec<u8> {
        let key_view = self.key_view(slot_index);
        let mut out = vec![0u8; key_view.len()];
        key_view.copy_entire_data(&mut out);
        out
    }

    fn lower_fence(&self) -> Vec<u8> {
        BasicLeafRO::lower_fence(self)
    }

    fn upper_fence(&self) -> Vec<u8> {
        BasicLeafRO::upper_fence(self)
    }

    fn key_in_fence_range(&self, key: &[u8]) -> bool {
        if let Some(lower) = self.lower_fence_view()
            && lower.compare_to_slice(key) == Ordering::Greater
        {
            return false;
        }
        if let Some(upper) = self.upper_fence_view()
            && upper.compare_to_slice(key) != Ordering::Greater
        {
            return false;
        }
        true
    }

    fn free_bytes(&self) -> usize {
        self.sp.total_free() as usize
    }

    fn validate(&self) {
        let slots = self.sp.slot_count() as usize;
        for i in 0..slots {
            let payload = self.sp.payload_ro(i);
            let klen = read_u16(&payload, 0) as usize;
            assert!(2 + klen <= payload.len(), "key length out of bounds");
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

impl<'g> LeafROOps for BasicLeafRW<'g> {
    fn entry_count(&self) -> usize {
        self.sp.slot_count() as usize
    }

    fn contains_key(&self, key: &[u8]) -> bool {
        self.find_key(key).is_some()
    }

    fn get_value(&self, key: &[u8], out: &mut [u8]) -> bool {
        let idx = match self.find_key(key) {
            Some(i) => i,
            None => return false,
        };
        let value_view = self.value_view(idx);
        value_view.copy_entire_data(out);
        true
    }

    fn get_value_vec(&self, key: &[u8]) -> Option<Vec<u8>> {
        BasicLeafRO {
            sp: self.sp.as_ro(),
        }
        .get_value_vec(key)
    }

    fn slot_key(&self, slot_index: usize) -> Vec<u8> {
        BasicLeafRO {
            sp: self.sp.as_ro(),
        }
        .slot_key(slot_index)
    }

    fn lower_fence(&self) -> Vec<u8> {
        BasicLeafRW::lower_fence(self)
    }

    fn upper_fence(&self) -> Vec<u8> {
        BasicLeafRW::upper_fence(self)
    }

    fn key_in_fence_range(&self, key: &[u8]) -> bool {
        BasicLeafRO {
            sp: self.sp.as_ro(),
        }
        .key_in_fence_range(key)
    }

    fn free_bytes(&self) -> usize {
        self.sp.total_free() as usize
    }

    fn validate(&self) {
        BasicLeafRO {
            sp: self.sp.as_ro(),
        }
        .validate();
    }
}

impl<'g> LeafRWOps for BasicLeafRW<'g> {
    fn insert(&mut self, key: &[u8], value: &[u8]) -> Result<(), InsertError> {
        let mut old_payload: Option<Vec<u8>> = None;
        let pos = match self.find_insert_pos(key) {
            Ok(existing) => {
                old_payload = Some(self.read_payload_bytes(existing));
                self.remove_at(existing);
                existing
            }
            Err(insert_pos) => insert_pos,
        };

        let payload_len = 2usize + key.len() + value.len();
        if self.ensure_space(payload_len).is_err() {
            if let Some(old) = old_payload {
                self.restore_payload(pos, &old);
            }
            return Err(InsertError::NoSpace);
        }

        let mut payload = Vec::with_capacity(payload_len);
        payload.extend_from_slice(&(key.len() as u16).to_be_bytes());
        payload.extend_from_slice(key);
        payload.extend_from_slice(value);

        if self.insert_payload_at(pos, &payload).is_err() {
            if let Some(old) = old_payload {
                self.restore_payload(pos, &old);
            }
            return Err(InsertError::NoSpace);
        }
        Ok(())
    }

    fn remove(&mut self, key: &[u8]) -> Result<(), RemoveError> {
        let idx = self.find_key(key).ok_or(RemoveError::NotFound)?;
        self.remove_at(idx);
        Ok(())
    }
}

fn read_u16<M>(view: &MemoryView<'_, M>, offset: usize) -> u16 {
    let mut buf = [0u8; 2];
    view.read_chunk(offset, &mut buf);
    u16::from_be_bytes(buf)
}

#[cfg(test)]
mod tests;
