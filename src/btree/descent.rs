//! Descent logic for btree
use std::sync::atomic::Ordering;

use super::{
    BTree, MIN_FREE_BYTES, WriteDescend, debug_validate_inner, debug_validate_leaf, read_node_type,
};
use crate::buffer_manager::{FrameReadGuard, FrameWriteGuard, OptimisticBM, PageId};
use crate::format::NodeFormat;
use crate::node::ops::{InnerROOps, InnerRWOps, LeafROOps};
use crate::slotted::{NodeType, SlottedPageRO, SlottedPageRW};
use crate::trace;

/// helps reduce the amount of parameters passed around during descend with splitting
#[derive(Clone, Copy)]
struct ChildSplitContext<'a> {
    parent_pid: PageId,
    child_pid: PageId,
    child_slot: Option<usize>,
    key: &'a [u8],
    depth: usize,
}

impl<F: NodeFormat> BTree<F> {
    fn allocate_initialized_leaf(&self) -> (PageId, FrameWriteGuard<'_>) {
        let pid = self.bm.allocate_page().expect("allocate leaf page");
        let guard = self.bm.fix_write(pid);
        F::init_leaf(guard.view());
        (pid, guard)
    }

    fn allocate_initialized_inner(&self) -> (PageId, FrameWriteGuard<'_>) {
        let pid = self.bm.allocate_page().expect("allocate inner page");
        let guard = self.bm.fix_write(pid);
        F::init_inner(guard.view());
        (pid, guard)
    }

    /// Acquires a write guard for the current root. Beware of root chainging while acquiring the guard.
    fn lock_root_for_write(&self) -> (PageId, FrameWriteGuard<'_>) {
        loop {
            let root = self.root();
            let guard = self.bm.fix_write(root);
            if self.root.load(Ordering::Acquire) == root {
                return (root, guard);
            }
            // current root id is outdated, retry
            drop(guard);
        }
    }

    /// Ensures the root has enough free space, splitting and replacing it when required.
    fn ensure_root_not_full(&self, required_leaf_free: usize) {
        let (root, guard) = self.lock_root_for_write();
        let node_type = read_node_type(&guard.view());

        match node_type {
            t if t == NodeType::Leaf as u8 => self.split_root_leaf(root, guard, required_leaf_free),
            t if t == NodeType::Inner as u8 => self.split_root_inner(root, guard),
            other => panic!("invalid root node type while ensuring space: {}", other),
        }
    }

    /// Splits a full root leaf and installs a new inner root over both halves.
    /// Distinction between leaf and inner to make it easy to tell what node type right needs to be. Could be unified but I'll leave it as it is for now.
    fn split_root_leaf(&self, root: PageId, guard: FrameWriteGuard<'_>, required_leaf_free: usize) {
        let sp = SlottedPageRW::<F::LeafLayout>::new(guard.view());
        let mut leaf = F::leaf_rw(sp);
        let threshold = MIN_FREE_BYTES.max(required_leaf_free);
        if leaf.free_bytes() >= threshold {
            return;
        }
        assert!(leaf.entry_count() > 1, "cannot split tiny root leaf");

        let (right_pid, right_guard) = self.allocate_initialized_leaf();
        let sp_right = SlottedPageRW::<F::LeafLayout>::new(right_guard.view());
        let mut right_leaf = F::leaf_rw(sp_right);

        let sep_key = F::leaf_split(&mut leaf, &mut right_leaf);
        if trace::enabled() {
            trace::log(&format!(
                "root leaf split: old_root={} new_right={} sep_key_len={}",
                root,
                right_pid,
                sep_key.len()
            ));
        }
        debug_validate_leaf::<F>(guard.view().as_ro());
        debug_validate_leaf::<F>(right_guard.view().as_ro());

        self.install_new_root_with_separator(root, right_pid, &sep_key, "leaf");
    }

    /// Splits a full root inner node and installs a new inner root over both halves.
    fn split_root_inner(&self, root: PageId, guard: FrameWriteGuard<'_>) {
        let sp = SlottedPageRW::<F::InnerLayout>::new(guard.view());
        let mut inner = F::inner_rw(sp);
        if inner.free_bytes() >= MIN_FREE_BYTES {
            return;
        }
        assert!(inner.entry_count() > 1, "cannot split tiny root inner");

        let (right_pid, right_guard) = self.allocate_initialized_inner();
        let sp_right = SlottedPageRW::<F::InnerLayout>::new(right_guard.view());
        let mut right_inner = F::inner_rw(sp_right);

        let sep_key = F::inner_split(&mut inner, &mut right_inner);
        if trace::enabled() {
            trace::log(&format!(
                "root inner split: old_root={} new_right={} sep_key_len={}",
                root,
                right_pid,
                sep_key.len()
            ));
        }
        debug_validate_inner::<F>(guard.view().as_ro());
        debug_validate_inner::<F>(right_guard.view().as_ro());

        self.install_new_root_with_separator(root, right_pid, &sep_key, "inner");
    }

    /// Creates and publishes a new root that separates the old root from its new right sibling.
    fn install_new_root_with_separator(
        &self,
        old_root: PageId,
        right_pid: PageId,
        sep_key: &[u8],
        split_kind: &str,
    ) {
        let (new_root_pid, new_root_guard) = self.allocate_initialized_inner();
        let sp_root = SlottedPageRW::<F::InnerLayout>::new(new_root_guard.view());
        let mut new_root = F::inner_rw(sp_root);
        new_root.set_rightmost_child(right_pid);
        new_root
            .insert_separator(sep_key, old_root)
            .expect("insert separator into new root failed");
        debug_validate_inner::<F>(new_root_guard.view().as_ro());

        self.root.store(new_root_pid, Ordering::Release);
        if trace::enabled() {
            trace::log(&format!(
                "root replaced after {} split: old_root={} new_root={}",
                split_kind, old_root, new_root_pid
            ));
        }
    }

    /// Descends optimistically with read guards and returns a read guard for the leaf.
    pub(super) fn descend_to_leaf_ro(&self, key: &[u8]) -> Option<FrameReadGuard<'_>> {
        let mut guard = self.bm.fix_read(self.root());
        loop {
            let node_type = read_node_type(&guard.view());
            if node_type == NodeType::Leaf as u8 {
                return if guard.is_valid() { Some(guard) } else { None };
            }

            let next = {
                let sp = SlottedPageRO::<F::InnerLayout>::new(guard.view());
                let inner = F::inner_ro(sp);
                inner.child_for_key(key)?
            };

            let child = self.bm.fix_read(next);
            if !guard.is_valid() {
                return None;
            }
            guard = child;
        }
    }

    /// Reads the parent inner node to choose the child page and corresponding child slot.
    fn child_for_key_from_parent(
        &self,
        parent_guard: &FrameWriteGuard<'_>,
        key: &[u8],
    ) -> (PageId, Option<usize>) {
        let view_rw = parent_guard.view();
        let sp = SlottedPageRO::<F::InnerLayout>::new(view_rw.as_ro());
        let inner = F::inner_ro(sp);
        let child_pid = inner
            .child_for_key(key)
            .expect("inner child missing during descend");
        let child_slot = inner.child_slot_for_key(key);
        (child_pid, child_slot)
    }

    /// Descends one level and eagerly splits an unsafe child if necessary before returning the next child pid.
    fn descend_next_pid_with_splitting(
        &self,
        parent_pid: PageId,
        parent_guard: &FrameWriteGuard<'_>,
        key: &[u8],
        required_leaf_free: usize,
        depth: usize,
    ) -> PageId {
        let (child_pid, child_slot) = self.child_for_key_from_parent(parent_guard, key);
        let child_guard = self.bm.fix_write(child_pid);
        let child_type = read_node_type(&child_guard.view());
        let split_ctx = ChildSplitContext {
            parent_pid,
            child_pid,
            child_slot,
            key,
            depth,
        };

        match child_type {
            t if t == NodeType::Leaf as u8 => self.maybe_split_leaf_child(
                parent_guard,
                child_guard,
                split_ctx,
                required_leaf_free,
            ),
            t if t == NodeType::Inner as u8 => {
                self.maybe_split_inner_child(parent_guard, child_guard, split_ctx)
            }
            other => panic!("invalid child node type while descending: {}", other),
        }
    }

    /// Splits a leaf child if needed, updates the parent separator, and chooses the next child pid.
    /// Again, distinction between leaf and inner to make it easy to tell what node type right needs to be. Not really necessary but fine for now.
    fn maybe_split_leaf_child(
        &self,
        parent_guard: &FrameWriteGuard<'_>,
        child_guard: FrameWriteGuard<'_>,
        split_ctx: ChildSplitContext<'_>,
        required_leaf_free: usize,
    ) -> PageId {
        let sp_child = SlottedPageRW::<F::LeafLayout>::new(child_guard.view());
        let mut child_leaf = F::leaf_rw(sp_child);

        let threshold = MIN_FREE_BYTES.max(required_leaf_free);
        if child_leaf.free_bytes() >= threshold {
            return split_ctx.child_pid;
        }

        let (right_pid, right_guard) = self.allocate_initialized_leaf();
        let sp_right = SlottedPageRW::<F::LeafLayout>::new(right_guard.view());
        let mut right_leaf = F::leaf_rw(sp_right);

        let sep_key = F::leaf_split(&mut child_leaf, &mut right_leaf);
        if trace::enabled() {
            trace::log(&format!(
                "leaf split while descending: parent={} left={} right={} sep_key_len={} depth={}",
                split_ctx.parent_pid,
                split_ctx.child_pid,
                right_pid,
                sep_key.len(),
                split_ctx.depth
            ));
        }
        debug_validate_leaf::<F>(child_guard.view().as_ro());
        debug_validate_leaf::<F>(right_guard.view().as_ro());

        self.install_child_split_in_parent(
            parent_guard,
            split_ctx.child_slot,
            split_ctx.child_pid,
            right_pid,
            &sep_key,
            "leaf",
        );
        Self::next_pid_after_split(split_ctx.key, &sep_key, split_ctx.child_pid, right_pid)
    }

    /// Splits an inner child if needed, updates the parent separator, and chooses the next child pid.
    fn maybe_split_inner_child(
        &self,
        parent_guard: &FrameWriteGuard<'_>,
        child_guard: FrameWriteGuard<'_>,
        split_ctx: ChildSplitContext<'_>,
    ) -> PageId {
        let sp_child = SlottedPageRW::<F::InnerLayout>::new(child_guard.view());
        let mut child_inner = F::inner_rw(sp_child);

        if child_inner.free_bytes() >= MIN_FREE_BYTES {
            return split_ctx.child_pid;
        }

        let (right_pid, right_guard) = self.allocate_initialized_inner();
        let sp_right = SlottedPageRW::<F::InnerLayout>::new(right_guard.view());
        let mut right_inner = F::inner_rw(sp_right);

        let sep_key = F::inner_split(&mut child_inner, &mut right_inner);
        if trace::enabled() {
            trace::log(&format!(
                "inner split while descending: parent={} left={} right={} sep_key_len={} depth={}",
                split_ctx.parent_pid,
                split_ctx.child_pid,
                right_pid,
                sep_key.len(),
                split_ctx.depth
            ));
        }
        debug_validate_inner::<F>(child_guard.view().as_ro());
        debug_validate_inner::<F>(right_guard.view().as_ro());

        self.install_child_split_in_parent(
            parent_guard,
            split_ctx.child_slot,
            split_ctx.child_pid,
            right_pid,
            &sep_key,
            "inner",
        );
        Self::next_pid_after_split(split_ctx.key, &sep_key, split_ctx.child_pid, right_pid)
    }

    /// Inserts the split separator into the parent and rewires the parent child pointer to the right half.
    fn install_child_split_in_parent(
        &self,
        parent_guard: &FrameWriteGuard<'_>,
        child_slot: Option<usize>,
        child_pid: PageId,
        right_pid: PageId,
        sep_key: &[u8],
        split_kind: &str,
    ) {
        let mut parent_inner =
            F::inner_rw(SlottedPageRW::<F::InnerLayout>::new(parent_guard.view()));
        match child_slot {
            Some(slot_idx) => parent_inner.set_left_child(slot_idx, right_pid),
            None => parent_inner.set_rightmost_child(right_pid),
        }
        parent_inner
            .insert_separator(sep_key, child_pid)
            .unwrap_or_else(|_| panic!("parent insert failed during {} split", split_kind));
        debug_validate_inner::<F>(parent_guard.view().as_ro());
    }

    /// Picks the post-split child to continue descending into based on the separator key.
    fn next_pid_after_split(
        key: &[u8],
        sep_key: &[u8],
        left_pid: PageId,
        right_pid: PageId,
    ) -> PageId {
        if key < sep_key { left_pid } else { right_pid }
    }

    /// Descends with write guards and performs eager child splitting to avoid full-node insert stalls.
    pub(super) fn descend_with_splitting(
        &self,
        key: &[u8],
        required_leaf_free: usize,
    ) -> WriteDescend<'_> {
        'restart: loop {
            self.ensure_root_not_full(required_leaf_free);
            let mut pid = self.root();
            let mut depth = 0usize;

            loop {
                depth += 1;
                if trace::enabled() && depth.is_multiple_of(8) {
                    trace::log(&format!(
                        "deep descend: depth={} current_pid={} key_len={} root={}",
                        depth,
                        pid,
                        key.len(),
                        self.root()
                    ));
                }
                let guard = self.bm.fix_write(pid);
                if depth == 1 && self.root.load(Ordering::Acquire) != pid {
                    // Root changed while we were acquiring the guard; restart from the new root.
                    continue 'restart;
                }
                let node_type = read_node_type(&guard.view());

                if node_type == NodeType::Leaf as u8 {
                    return WriteDescend {
                        current: (pid, guard),
                    };
                }

                pid = self.descend_next_pid_with_splitting(
                    pid,
                    &guard,
                    key,
                    required_leaf_free,
                    depth,
                );
            }
        }
    }
}
