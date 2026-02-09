use std::cmp::Ordering;

use crate::buffer_manager::PageId;
use crate::layout::SlottedLayout;
use crate::layout::basic::{BasicSlot, CpeInnerLayout};
use crate::memory_view::{MemoryView, MemoryViewRO};
use crate::node::basic_leaf::InsertError;
use crate::node::common::{
    compact_with_scratch, fence_lengths, read_lower_fence, read_upper_fence, total_fence_bytes,
    write_fence_lengths,
};
use crate::node::ops::{InnerROOps, InnerRWOps};
use crate::slotted::{SlottedPageRO, SlottedPageRW};
use crate::trace;

pub struct CpeInnerRO<'g> {
    sp: SlottedPageRO<'g, CpeInnerLayout>,
}

pub struct CpeInnerRW<'g> {
    sp: SlottedPageRW<'g, CpeInnerLayout>,
}

impl<'g> CpeInnerRO<'g> {
    const RIGHTMOST_OFF: usize = 0;
    const PREFIX_LEN_OFF: usize = 8;
    const LOWER_LEN_OFF: usize = 10;
    const UPPER_LEN_OFF: usize = 12;

    pub fn new(sp: SlottedPageRO<'g, CpeInnerLayout>) -> Self {
        Self { sp }
    }

    fn prefix_len(&self) -> usize {
        let uh = self.sp.user_header_view();
        read_u16(&uh, Self::PREFIX_LEN_OFF) as usize
    }

    fn fence_lengths(&self) -> (usize, usize) {
        let uh = self.sp.user_header_view();
        fence_lengths(&uh, Self::LOWER_LEN_OFF, Self::UPPER_LEN_OFF)
    }

    pub fn lower_fence(&self) -> Vec<u8> {
        read_lower_fence(&self.sp, Self::LOWER_LEN_OFF, Self::UPPER_LEN_OFF)
    }

    pub fn upper_fence(&self) -> Vec<u8> {
        read_upper_fence(&self.sp, Self::UPPER_LEN_OFF)
    }

    fn prefix_bytes(&self) -> Vec<u8> {
        let p = self.prefix_len();
        if p == 0 {
            return Vec::new();
        }
        let lower = self.lower_fence();
        if lower.len() >= p {
            return lower[..p].to_vec();
        }
        let upper = self.upper_fence();
        if upper.len() >= p {
            return upper[..p].to_vec();
        }
        Vec::new()
    }

    fn key_bytes(&self, slot_index: usize) -> Vec<u8> {
        let payload = self.sp.payload_ro(slot_index);
        if payload.len() < 2 {
            return self.prefix_bytes();
        }
        let slen = read_u16(&payload, 0) as usize;
        if 2 + slen + 8 > payload.len() {
            return self.prefix_bytes();
        }
        let mut suffix = vec![0u8; slen];
        payload.read_chunk(2, &mut suffix);
        let mut key = self.prefix_bytes();
        key.extend_from_slice(&suffix);
        key
    }

    fn child_at(&self, slot_index: usize) -> PageId {
        let payload = self.sp.payload_ro(slot_index);
        if payload.len() < 10 {
            return 0;
        }
        read_u64(&payload, payload.len() - 8)
    }

    fn find_insert_pos(&self, key: &[u8]) -> usize {
        let prefix_len = self.prefix_len();
        let (lower_len, upper_len) = self.fence_lengths();
        // upper_bound: first key > target
        let mut left = 0usize;
        let mut right = self.sp.slot_count() as usize;
        while left < right {
            let mid = (left + right) / 2;
            if self.compare_slot_key(mid, prefix_len, lower_len, upper_len, key)
                == Ordering::Greater
            {
                right = mid;
            } else {
                left = mid + 1;
            }
        }
        left
    }

    fn compare_slot_key(
        &self,
        slot_index: usize,
        prefix_len: usize,
        lower_len: usize,
        upper_len: usize,
        key: &[u8],
    ) -> Ordering {
        let prefix_cmp = compare_prefix_bytes(&self.sp, prefix_len, lower_len, upper_len, key);
        if prefix_cmp != Ordering::Equal {
            return prefix_cmp;
        }

        let payload = self.sp.payload_ro(slot_index);
        if payload.len() < 2 {
            return Ordering::Less;
        }
        let slen = read_u16(&payload, 0) as usize;
        if 2 + slen + 8 > payload.len() {
            return Ordering::Less;
        }

        let suffix_view: MemoryViewRO<'_> =
            MemoryView::new(payload.data(), slen, payload.offset() + 2);
        suffix_view.compare_to_slice(&key[prefix_len..])
    }

    fn key_matches_prefix(
        &self,
        key: &[u8],
        prefix_len: usize,
        lower_len: usize,
        upper_len: usize,
    ) -> bool {
        compare_prefix_bytes(&self.sp, prefix_len, lower_len, upper_len, key) == Ordering::Equal
    }
}

impl<'g> CpeInnerRW<'g> {
    const RIGHTMOST_OFF: usize = 0;
    const PREFIX_LEN_OFF: usize = 8;
    const LOWER_LEN_OFF: usize = 10;
    const UPPER_LEN_OFF: usize = 12;

    pub fn new(sp: SlottedPageRW<'g, CpeInnerLayout>) -> Self {
        Self { sp }
    }

    fn prefix_len(&self) -> usize {
        let uh = self.sp.user_header_view();
        read_u16(&uh, Self::PREFIX_LEN_OFF) as usize
    }

    fn set_prefix_len(&self, n: usize) {
        let uh = self.sp.user_header_view();
        uh.write_from(&(n as u16).to_be_bytes(), Self::PREFIX_LEN_OFF);
    }

    pub fn lower_fence(&self) -> Vec<u8> {
        CpeInnerRO {
            sp: self.sp.as_ro(),
        }
        .lower_fence()
    }

    pub fn upper_fence(&self) -> Vec<u8> {
        CpeInnerRO {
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

        let old_prefix = self.prefix_len();
        let new_prefix = common_prefix_len(lower, upper);

        let mut entries: Vec<(Vec<u8>, PageId)> = Vec::new();
        if old_prefix != new_prefix {
            let n = self.sp.slot_count() as usize;
            if trace::enabled() {
                trace::log(&format!(
                    "cpe_inner prefix changed in set_fences: old_prefix={} new_prefix={} entries_rewritten={}",
                    old_prefix, new_prefix, n
                ));
            }
            entries.reserve(n);
            for i in 0..n {
                entries.push((self.key_bytes(i), self.child_at(i)));
            }
            for i in (0..n).rev() {
                self.remove_at(i);
            }
        }

        if trace::enabled() {
            trace::log(&format!(
                "compact cpe_inner(set_fences): reserved={} old_total={} new_total={} old_prefix={} new_prefix={} slots={}",
                new_total,
                old_total,
                new_total,
                old_prefix,
                new_prefix,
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
        self.set_prefix_len(new_prefix);

        for (k, child) in entries.iter() {
            let pos = self.find_insert_pos(k);
            let payload = self.encode_payload(k, *child);
            self.insert_payload_at(pos, &payload)
                .expect("reinsert during CPE fence update failed");
        }
        Ok(())
    }

    pub fn split_into<'a, 'b>(left: &mut CpeInnerRW<'a>, right: &mut CpeInnerRW<'b>) -> Vec<u8> {
        let total = left.sp.slot_count() as usize;
        assert!(total > 1, "split requires at least 2 entries");
        let mid = total / 2;
        let old_lower = left.lower_fence();
        let old_upper = left.upper_fence();

        let sep_key = left.key_bytes(mid);
        let sep_child = left.child_at(mid);
        let old_rightmost = left.rightmost_child_internal();

        let mut entries: Vec<(Vec<u8>, PageId)> = Vec::with_capacity(total - mid - 1);
        for i in (mid + 1)..total {
            entries.push((left.key_bytes(i), left.child_at(i)));
        }

        for i in (mid..total).rev() {
            left.remove_at(i);
        }

        if left.sp.total_free() as usize > (left.sp.free_end() - left.sp.free_start()) as usize {
            let uh = left.sp.user_header_view();
            let reserved = total_fence_bytes(&uh, Self::LOWER_LEN_OFF, Self::UPPER_LEN_OFF);
            if trace::enabled() {
                trace::log(&format!(
                    "compact cpe_inner(split_left): reserved={} prefix_len={} slots={}",
                    reserved,
                    left.prefix_len(),
                    left.sp.slot_count()
                ));
            }
            compact_with_scratch(&left.sp, reserved);
        }

        left.set_rightmost_child_internal(sep_child);
        right.set_rightmost_child_internal(old_rightmost);
        right
            .set_fences(&sep_key, &old_upper)
            .expect("setting right CPE inner fences failed");
        for (key, child) in entries.iter() {
            right
                .insert_separator(key, *child)
                .expect("right CPE inner insert during split failed");
        }
        left.set_fences(&old_lower, &sep_key)
            .expect("setting left CPE inner fences failed");

        sep_key
    }

    fn key_bytes(&self, slot_index: usize) -> Vec<u8> {
        CpeInnerRO {
            sp: self.sp.as_ro(),
        }
        .key_bytes(slot_index)
    }

    fn child_at(&self, slot_index: usize) -> PageId {
        CpeInnerRO {
            sp: self.sp.as_ro(),
        }
        .child_at(slot_index)
    }

    fn find_insert_pos(&self, key: &[u8]) -> usize {
        CpeInnerRO {
            sp: self.sp.as_ro(),
        }
        .find_insert_pos(key)
    }

    fn compare_slot_key(
        &self,
        slot_index: usize,
        prefix_len: usize,
        lower_len: usize,
        upper_len: usize,
        key: &[u8],
    ) -> Ordering {
        CpeInnerRO {
            sp: self.sp.as_ro(),
        }
        .compare_slot_key(slot_index, prefix_len, lower_len, upper_len, key)
    }

    fn set_rightmost_child_internal(&self, child: PageId) {
        let view = self.sp.user_header_view();
        view.write_from(&child.to_be_bytes(), Self::RIGHTMOST_OFF);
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

    fn ensure_space(&self, payload_len: usize) -> Result<(), InsertError> {
        if self.sp.can_insert(payload_len) {
            return Ok(());
        }
        let needed = payload_len + CpeInnerLayout::SLOT_SIZE;
        if self.sp.total_free() as usize >= needed {
            let uh = self.sp.user_header_view();
            let reserved = total_fence_bytes(&uh, Self::LOWER_LEN_OFF, Self::UPPER_LEN_OFF);
            if trace::enabled() {
                trace::log(&format!(
                    "compact cpe_inner(ensure_space): payload_len={} reserved={} prefix_len={} slots={}",
                    payload_len,
                    reserved,
                    self.prefix_len(),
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

    fn encode_payload(&self, key: &[u8], left_child: PageId) -> Vec<u8> {
        let p = self.prefix_len();
        let ro = CpeInnerRO {
            sp: self.sp.as_ro(),
        };
        let (lower_len, upper_len) = ro.fence_lengths();
        assert!(
            ro.key_matches_prefix(key, p, lower_len, upper_len),
            "key outside CPE prefix"
        );
        let suffix = &key[p.min(key.len())..];
        let mut payload = Vec::with_capacity(2 + suffix.len() + 8);
        payload.extend_from_slice(&(suffix.len() as u16).to_be_bytes());
        payload.extend_from_slice(suffix);
        payload.extend_from_slice(&left_child.to_be_bytes());
        payload
    }

    fn insert_payload_at(&self, pos: usize, payload: &[u8]) -> Result<(), InsertError> {
        self.ensure_space(payload.len())?;
        let offset = self
            .sp
            .insert_payload(payload)
            .ok_or(InsertError::NoSpace)?;
        let slot = CpeInnerLayout::make_slot(offset, payload.len() as u16);
        self.sp.insert_slot(pos, slot).ok_or(InsertError::NoSpace)?;
        Ok(())
    }
}

impl<'g> InnerROOps for CpeInnerRO<'g> {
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
        (self.key_bytes(slot_index), self.child_at(slot_index))
    }

    fn lower_fence(&self) -> Vec<u8> {
        CpeInnerRO::lower_fence(self)
    }

    fn upper_fence(&self) -> Vec<u8> {
        CpeInnerRO::upper_fence(self)
    }

    fn free_bytes(&self) -> usize {
        self.sp.total_free() as usize
    }

    fn validate(&self) {
        let slots = self.sp.slot_count() as usize;
        for i in 0..slots {
            let payload = self.sp.payload_ro(i);
            let slen = read_u16(&payload, 0) as usize;
            assert!(2 + slen + 8 <= payload.len(), "suffix out of bounds");
            if i + 1 < slots {
                assert!(self.key_bytes(i) < self.key_bytes(i + 1), "keys not sorted");
            }
        }
    }
}

impl<'g> InnerROOps for CpeInnerRW<'g> {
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
        (self.key_bytes(slot_index), self.child_at(slot_index))
    }

    fn lower_fence(&self) -> Vec<u8> {
        CpeInnerRW::lower_fence(self)
    }

    fn upper_fence(&self) -> Vec<u8> {
        CpeInnerRW::upper_fence(self)
    }

    fn free_bytes(&self) -> usize {
        self.sp.total_free() as usize
    }

    fn validate(&self) {
        CpeInnerRO {
            sp: self.sp.as_ro(),
        }
        .validate();
    }
}

impl<'g> InnerRWOps for CpeInnerRW<'g> {
    fn insert_separator(&mut self, key: &[u8], left_child: PageId) -> Result<(), InsertError> {
        let mut old_payload: Option<Vec<u8>> = None;
        let pos = {
            let p = self.prefix_len();
            let ro = CpeInnerRO {
                sp: self.sp.as_ro(),
            };
            let (lower_len, upper_len) = ro.fence_lengths();
            let mut left = 0usize;
            let mut right = self.sp.slot_count() as usize;
            while left < right {
                let mid = (left + right) / 2;
                match self.compare_slot_key(mid, p, lower_len, upper_len, key) {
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

        let payload = self.encode_payload(key, left_child);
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

fn read_u16<M>(view: &MemoryView<'_, M>, offset: usize) -> u16 {
    let mut buf = [0u8; 2];
    view.read_chunk(offset, &mut buf);
    u16::from_be_bytes(buf)
}

fn common_prefix_len(a: &[u8], b: &[u8]) -> usize {
    let n = a.len().min(b.len());
    for i in 0..n {
        if a[i] != b[i] {
            return i;
        }
    }
    n
}

fn compare_prefix_bytes<L: SlottedLayout>(
    sp: &SlottedPageRO<'_, L>,
    prefix_len: usize,
    lower_len: usize,
    upper_len: usize,
    key: &[u8],
) -> Ordering {
    if prefix_len == 0 {
        return Ordering::Equal;
    }
    if lower_len + upper_len > sp.heap_size() {
        return Ordering::Less;
    }

    let cmp_len = prefix_len.min(key.len());
    let mut tmp = [0u8; 64];
    let mut compared = 0usize;
    let prefix_heap_start = if lower_len >= prefix_len {
        sp.heap_size() - (lower_len + upper_len)
    } else {
        sp.heap_size() - upper_len
    };
    if prefix_heap_start + cmp_len > sp.heap_size() {
        return Ordering::Less;
    }

    while compared < cmp_len {
        let n = (cmp_len - compared).min(tmp.len());
        sp.read_heap_bytes(prefix_heap_start + compared, &mut tmp[..n]);
        let ord = tmp[..n].cmp(&key[compared..compared + n]);
        if ord != Ordering::Equal {
            return ord;
        }
        compared += n;
    }

    if key.len() < prefix_len {
        Ordering::Greater
    } else {
        Ordering::Equal
    }
}
