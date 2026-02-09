//! Debug helpers for btree
use std::fmt::Write as _;

use super::{BTree, bytes_to_hex, read_node_type};
use crate::buffer_manager::{OptimisticBM, PageId};
use crate::format::NodeFormat;
use crate::node::ops::{InnerROOps, LeafROOps};
use crate::slotted::{NodeType, SlottedPageRO};

impl<F: NodeFormat> BTree<F> {
    pub fn debug_root_string(&self) -> String {
        let root = self.root();
        let guard = self.bm.fix_read(root);
        let node_type = read_node_type(&guard.view());

        if node_type == NodeType::Leaf as u8 {
            let sp = SlottedPageRO::<F::LeafLayout>::new(guard.view());
            return format!(
                "root_pid={} node_type=Leaf slot_count={} free_start={} free_end={} total_free={}",
                root,
                sp.slot_count(),
                sp.free_start(),
                sp.free_end(),
                sp.total_free()
            );
        }

        let sp = SlottedPageRO::<F::InnerLayout>::new(guard.view());
        let slot_count = sp.slot_count();
        let free_start = sp.free_start();
        let free_end = sp.free_end();
        let total_free = sp.total_free();
        let inner = F::inner_ro(sp);
        let mut out = format!(
            "root_pid={} node_type=Inner slot_count={} free_start={} free_end={} total_free={}",
            root, slot_count, free_start, free_end, total_free
        );
        for i in 0..inner.entry_count() {
            let (key, left_child) = inner.slot_key_left_child(i);
            let _ = write!(
                out,
                "\nslot[{i}] key=0x{} left_child={}",
                bytes_to_hex(&key),
                left_child
            );
        }
        out
    }

    pub fn debug_page_key_range_string(&self, page_id: PageId) -> String {
        let guard = self.bm.fix_read(page_id);
        let node_type = read_node_type(&guard.view());

        if node_type == NodeType::Leaf as u8 {
            let sp = SlottedPageRO::<F::LeafLayout>::new(guard.view());
            let leaf = F::leaf_ro(sp);
            let n = leaf.entry_count();
            if n == 0 {
                return format!(
                    "page={} node_type=Leaf entries=0 min_key=- max_key=-",
                    page_id
                );
            }
            let min = leaf.slot_key(0);
            let max = leaf.slot_key(n - 1);
            return format!(
                "page={} node_type=Leaf entries={} min_key=0x{} max_key=0x{}",
                page_id,
                n,
                bytes_to_hex(&min),
                bytes_to_hex(&max)
            );
        }

        let sp = SlottedPageRO::<F::InnerLayout>::new(guard.view());
        let inner = F::inner_ro(sp);
        let n = inner.entry_count();
        if n == 0 {
            return format!(
                "page={} node_type=Inner entries=0 min_key=- max_key=-",
                page_id
            );
        }
        let (min, _) = inner.slot_key_left_child(0);
        let (max, _) = inner.slot_key_left_child(n - 1);
        format!(
            "page={} node_type=Inner entries={} min_key=0x{} max_key=0x{}",
            page_id,
            n,
            bytes_to_hex(&min),
            bytes_to_hex(&max)
        )
    }

    pub fn debug_page_fences_string(&self, page_id: PageId) -> String {
        loop {
            let guard = self.bm.fix_read(page_id);
            let node_type = read_node_type(&guard.view());

            let out = if node_type == NodeType::Leaf as u8 {
                let sp = SlottedPageRO::<F::LeafLayout>::new(guard.view());
                let leaf = F::leaf_ro(sp);
                format!(
                    "page={} node_type=Leaf lower_fence=0x{} upper_fence=0x{}",
                    page_id,
                    bytes_to_hex(&leaf.lower_fence()),
                    bytes_to_hex(&leaf.upper_fence())
                )
            } else {
                let sp = SlottedPageRO::<F::InnerLayout>::new(guard.view());
                let inner = F::inner_ro(sp);
                format!(
                    "page={} node_type=Inner lower_fence=0x{} upper_fence=0x{}",
                    page_id,
                    bytes_to_hex(&inner.lower_fence()),
                    bytes_to_hex(&inner.upper_fence())
                )
            };

            if guard.is_valid() {
                return out;
            }
        }
    }
}
