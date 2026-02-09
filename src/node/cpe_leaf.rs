use std::cmp::Ordering;

use crate::layout::SlottedLayout;
use crate::layout::basic::{BasicSlot, CpeLeafLayout};
use crate::memory_view::{MemoryView, MemoryViewRO};
use crate::node::basic_leaf::{InsertError, RemoveError};
use crate::node::common::{
    compact_with_scratch, fence_lengths, lower_fence_view, read_lower_fence, read_upper_fence,
    total_fence_bytes, upper_fence_view, write_fence_lengths,
};
use crate::node::ops::{LeafROOps, LeafRWOps};
use crate::slotted::{SlottedPageRO, SlottedPageRW};
use crate::trace;

pub struct CpeLeafRO<'g> {
    sp: SlottedPageRO<'g, CpeLeafLayout>,
}

pub struct CpeLeafRW<'g> {
    sp: SlottedPageRW<'g, CpeLeafLayout>,
}

impl<'g> CpeLeafRO<'g> {
    const PREFIX_LEN_OFF: usize = 0;
    const LOWER_LEN_OFF: usize = 2;
    const UPPER_LEN_OFF: usize = 4;

    pub fn new(sp: SlottedPageRO<'g, CpeLeafLayout>) -> Self {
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

    fn lower_fence_view(&self) -> Option<MemoryViewRO<'g>> {
        lower_fence_view(&self.sp, Self::LOWER_LEN_OFF, Self::UPPER_LEN_OFF)
    }

    pub fn upper_fence(&self) -> Vec<u8> {
        read_upper_fence(&self.sp, Self::UPPER_LEN_OFF)
    }

    fn upper_fence_view(&self) -> Option<MemoryViewRO<'g>> {
        upper_fence_view(&self.sp, Self::UPPER_LEN_OFF)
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
        if 2 + slen > payload.len() {
            return self.prefix_bytes();
        }
        let mut suffix = vec![0u8; slen];
        payload.read_chunk(2, &mut suffix);
        let mut key = self.prefix_bytes();
        key.extend_from_slice(&suffix);
        key
    }

    fn value_view(&self, slot_index: usize) -> MemoryViewRO<'g> {
        let payload = self.sp.payload_ro(slot_index);
        if payload.len() < 2 {
            return MemoryView::new(payload.data(), 0, payload.offset());
        }
        let slen = read_u16(&payload, 0) as usize;
        if 2 + slen > payload.len() {
            return MemoryView::new(payload.data(), 0, payload.offset());
        }
        let vlen = payload.len() - 2 - slen;
        MemoryView::new(payload.data(), vlen, payload.offset() + 2 + slen)
    }

    fn find_insert_pos(&self, key: &[u8]) -> Result<usize, usize> {
        let prefix_len = self.prefix_len();
        let (lower_len, upper_len) = self.fence_lengths();
        let mut left = 0usize;
        let mut right = self.sp.slot_count() as usize;
        while left < right {
            let mid = (left + right) / 2;
            match self.compare_slot_key(mid, prefix_len, lower_len, upper_len, key) {
                Ordering::Less => left = mid + 1,
                Ordering::Greater => right = mid,
                Ordering::Equal => return Ok(mid),
            }
        }
        Err(left)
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
        if 2 + slen > payload.len() {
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

impl<'g> CpeLeafRW<'g> {
    const PREFIX_LEN_OFF: usize = 0;
    const LOWER_LEN_OFF: usize = 2;
    const UPPER_LEN_OFF: usize = 4;

    pub fn new(sp: SlottedPageRW<'g, CpeLeafLayout>) -> Self {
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
        CpeLeafRO {
            sp: self.sp.as_ro(),
        }
        .lower_fence()
    }

    pub fn upper_fence(&self) -> Vec<u8> {
        CpeLeafRO {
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

        let mut entries: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
        if old_prefix != new_prefix {
            let n = self.sp.slot_count() as usize;
            if trace::enabled() {
                trace::log(&format!(
                    "cpe_leaf prefix changed in set_fences: old_prefix={} new_prefix={} entries_rewritten={}",
                    old_prefix, new_prefix, n
                ));
            }
            entries.reserve(n);
            for i in 0..n {
                let key = self.key_bytes(i);
                let vv = self.value_view(i);
                let mut value = vec![0u8; vv.len()];
                vv.copy_entire_data(&mut value);
                entries.push((key, value));
            }
            for i in (0..n).rev() {
                self.remove_at(i);
            }
        }

        if trace::enabled() {
            trace::log(&format!(
                "compact cpe_leaf(set_fences): reserved={} old_total={} new_total={} old_prefix={} new_prefix={} slots={}",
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

        for (k, v) in entries.iter() {
            let pos = match self.find_insert_pos(k) {
                Ok(i) => i,
                Err(i) => i,
            };
            let payload = self.encode_payload(k, v);
            self.insert_payload_at(pos, &payload)
                .expect("reinsert during CPE fence update failed");
        }
        Ok(())
    }

    fn key_bytes(&self, slot_index: usize) -> Vec<u8> {
        CpeLeafRO {
            sp: self.sp.as_ro(),
        }
        .key_bytes(slot_index)
    }

    fn value_view(&self, slot_index: usize) -> MemoryViewRO<'g> {
        CpeLeafRO {
            sp: self.sp.as_ro(),
        }
        .value_view(slot_index)
    }

    fn find_insert_pos(&self, key: &[u8]) -> Result<usize, usize> {
        CpeLeafRO {
            sp: self.sp.as_ro(),
        }
        .find_insert_pos(key)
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
        let needed = payload_len + CpeLeafLayout::SLOT_SIZE;
        if self.sp.total_free() as usize >= needed {
            let uh = self.sp.user_header_view();
            let reserved = total_fence_bytes(&uh, Self::LOWER_LEN_OFF, Self::UPPER_LEN_OFF);
            if trace::enabled() {
                trace::log(&format!(
                    "compact cpe_leaf(ensure_space): payload_len={} reserved={} prefix_len={} slots={}",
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

    fn encode_payload(&self, key: &[u8], value: &[u8]) -> Vec<u8> {
        let p = self.prefix_len();
        let ro = CpeLeafRO {
            sp: self.sp.as_ro(),
        };
        let (lower_len, upper_len) = ro.fence_lengths();
        assert!(
            ro.key_matches_prefix(key, p, lower_len, upper_len),
            "key outside CPE prefix"
        );
        let suffix = &key[p.min(key.len())..];
        let mut payload = Vec::with_capacity(2 + suffix.len() + value.len());
        payload.extend_from_slice(&(suffix.len() as u16).to_be_bytes());
        payload.extend_from_slice(suffix);
        payload.extend_from_slice(value);
        payload
    }

    fn insert_payload_at(&self, pos: usize, payload: &[u8]) -> Result<(), InsertError> {
        self.ensure_space(payload.len())?;
        let offset = self
            .sp
            .insert_payload(payload)
            .ok_or(InsertError::NoSpace)?;
        let slot = CpeLeafLayout::make_slot(offset, payload.len() as u16);
        self.sp.insert_slot(pos, slot).ok_or(InsertError::NoSpace)?;
        Ok(())
    }

    pub fn split_into<'a, 'b>(left: &mut CpeLeafRW<'a>, right: &mut CpeLeafRW<'b>) -> Vec<u8> {
        let total = left.sp.slot_count() as usize;
        assert!(total > 1, "split requires at least 2 entries");
        let mid = total / 2;
        let old_lower = left.lower_fence();
        let old_upper = left.upper_fence();

        let mut entries: Vec<(Vec<u8>, Vec<u8>)> = Vec::with_capacity(total - mid);
        for i in mid..total {
            let key = left.key_bytes(i);
            let value = {
                let vv = left.value_view(i);
                let mut out = vec![0u8; vv.len()];
                vv.copy_entire_data(&mut out);
                out
            };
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
                    "compact cpe_leaf(split_left): reserved={} prefix_len={} slots={}",
                    reserved,
                    left.prefix_len(),
                    left.sp.slot_count()
                ));
            }
            compact_with_scratch(&left.sp, reserved);
        }

        right
            .set_fences(&sep_key, &old_upper)
            .expect("setting right CPE leaf fences failed");
        for (k, v) in entries.iter() {
            right.insert(k, v).expect("right CPE leaf insert failed");
        }
        left.set_fences(&old_lower, &sep_key)
            .expect("setting left CPE leaf fences failed");
        sep_key
    }
}

impl<'g> LeafROOps for CpeLeafRO<'g> {
    fn entry_count(&self) -> usize {
        self.sp.slot_count() as usize
    }

    fn contains_key(&self, key: &[u8]) -> bool {
        self.find_insert_pos(key).is_ok()
    }

    fn get_value(&self, key: &[u8], out: &mut [u8]) -> bool {
        let idx = match self.find_insert_pos(key) {
            Ok(i) => i,
            Err(_) => return false,
        };
        let vv = self.value_view(idx);
        if out.len() < vv.len() {
            return false;
        }
        vv.copy_entire_data(out);
        true
    }

    fn get_value_vec(&self, key: &[u8]) -> Option<Vec<u8>> {
        let idx = self.find_insert_pos(key).ok()?;
        let vv = self.value_view(idx);
        let mut out = vec![0u8; vv.len()];
        vv.copy_entire_data(&mut out);
        Some(out)
    }

    fn slot_key(&self, slot_index: usize) -> Vec<u8> {
        self.key_bytes(slot_index)
    }

    fn lower_fence(&self) -> Vec<u8> {
        CpeLeafRO::lower_fence(self)
    }

    fn upper_fence(&self) -> Vec<u8> {
        CpeLeafRO::upper_fence(self)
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
        for i in 0..self.entry_count().saturating_sub(1) {
            assert!(self.key_bytes(i) < self.key_bytes(i + 1), "keys not sorted");
        }
    }
}

impl<'g> LeafROOps for CpeLeafRW<'g> {
    fn entry_count(&self) -> usize {
        self.sp.slot_count() as usize
    }

    fn contains_key(&self, key: &[u8]) -> bool {
        self.find_insert_pos(key).is_ok()
    }

    fn get_value(&self, key: &[u8], out: &mut [u8]) -> bool {
        let idx = match self.find_insert_pos(key) {
            Ok(i) => i,
            Err(_) => return false,
        };
        let vv = self.value_view(idx);
        if out.len() < vv.len() {
            return false;
        }
        vv.copy_entire_data(out);
        true
    }

    fn get_value_vec(&self, key: &[u8]) -> Option<Vec<u8>> {
        CpeLeafRO {
            sp: self.sp.as_ro(),
        }
        .get_value_vec(key)
    }

    fn slot_key(&self, slot_index: usize) -> Vec<u8> {
        self.key_bytes(slot_index)
    }

    fn lower_fence(&self) -> Vec<u8> {
        CpeLeafRW::lower_fence(self)
    }

    fn upper_fence(&self) -> Vec<u8> {
        CpeLeafRW::upper_fence(self)
    }

    fn key_in_fence_range(&self, key: &[u8]) -> bool {
        CpeLeafRO {
            sp: self.sp.as_ro(),
        }
        .key_in_fence_range(key)
    }

    fn free_bytes(&self) -> usize {
        self.sp.total_free() as usize
    }

    fn validate(&self) {
        CpeLeafRO {
            sp: self.sp.as_ro(),
        }
        .validate();
    }
}

impl<'g> LeafRWOps for CpeLeafRW<'g> {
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

        let payload = self.encode_payload(key, value);
        if self.ensure_space(payload.len()).is_err() {
            if let Some(old) = old_payload {
                self.restore_payload(pos, &old);
            }
            return Err(InsertError::NoSpace);
        }
        if self.insert_payload_at(pos, &payload).is_err() {
            if let Some(old) = old_payload {
                self.restore_payload(pos, &old);
            }
            return Err(InsertError::NoSpace);
        }
        Ok(())
    }

    fn remove(&mut self, key: &[u8]) -> Result<(), RemoveError> {
        let idx = self
            .find_insert_pos(key)
            .map_err(|_| RemoveError::NotFound)?;
        self.remove_at(idx);
        Ok(())
    }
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
