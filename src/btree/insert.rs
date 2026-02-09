//! Insertion logic for btree
#[cfg(debug_assertions)]
use super::bytes_to_hex;
use super::{
    BTree, FastInsertResult, WriteDescend, check_backoff, debug_assert_inserted_in_leaf,
    debug_validate_leaf, read_node_type, required_leaf_free_bytes,
};
use crate::buffer_manager::{FrameWriteGuard, OptimisticBM, PageId};
use crate::format::NodeFormat;
use crate::node::basic_leaf::InsertError;
use crate::node::ops::{LeafROOps, LeafRWOps};
use crate::slotted::{NodeType, SlottedPageRW};
use crate::trace;

#[cfg(debug_assertions)]
const INSERT_RETRY_LIMIT: usize = 100_000;

enum LeafInsertAttempt {
    Inserted,
    Retry,
    NoSpace,
}

/// When insert goes wrong, InserRetry describes the reason
enum InsertRetry {
    FastPath,
    FenceMismatch {
        leaf_pid: PageId,
    },
    LeafFull {
        leaf_pid: PageId,
        key_len: usize,
        value_len: usize,
    },
}

impl InsertRetry {
    /// Returns a short label for retry context used in diagnostics.
    fn context(&self) -> &'static str {
        match self {
            Self::FastPath => "fast path",
            Self::FenceMismatch { .. } => "fence mismatch",
            Self::LeafFull { .. } => "leaf full",
        }
    }

    /// Returns the involved leaf page when a retry is tied to a concrete leaf.
    fn leaf_pid(&self) -> Option<PageId> {
        match self {
            Self::FastPath => None,
            Self::FenceMismatch { leaf_pid } => Some(*leaf_pid),
            Self::LeafFull { leaf_pid, .. } => Some(*leaf_pid),
        }
    }
}

impl<F: NodeFormat> BTree<F> {
    /// Inserts a key/value pair. If possible, uses fast optimistic insertion (no write locks except on leaf). Otherwise retry, splitting while descending.
    pub fn insert(&self, key: &[u8], value: &[u8]) -> Result<PageId, InsertError> {
        let mut retries = 0usize;
        let required_leaf_free = required_leaf_free_bytes::<F>(key, value);
        loop {
            match self.try_insert_fast(key, value) {
                FastInsertResult::Inserted(pid) => return Ok(pid),
                FastInsertResult::Retry => {
                    self.handle_backoff_policy(&mut retries, key, InsertRetry::FastPath);
                }
                FastInsertResult::NeedSplit => {
                    match self.splitdescend_retry_insert(key, value, required_leaf_free) {
                        Ok(pid) => return Ok(pid),
                        Err(reason) => self.handle_backoff_policy(&mut retries, key, reason),
                    }
                }
            }
        }
    }

    /// Applies retry backoff/logging policy and enforces the debug retry limit.
    fn handle_backoff_policy(&self, retries: &mut usize, key: &[u8], reason: InsertRetry) {
        let context = reason.context();
        let leaf_pid = reason.leaf_pid();
        // This distinction only exists for debug purposes
        match reason {
            InsertRetry::LeafFull {
                leaf_pid,
                key_len,
                value_len,
            } => backoff_trace(self, retries, leaf_pid, key_len, value_len),
            InsertRetry::FastPath | InsertRetry::FenceMismatch { .. } => check_backoff(retries),
        }
        // avoid infinite loops while testing, debugging
        assert_insert_retry_within_limit(self, *retries, key, leaf_pid, context);
    }

    /// Descends with eager splitting and attempts the final leaf insert.
    fn splitdescend_retry_insert(
        &self,
        key: &[u8],
        value: &[u8],
        required_leaf_free: usize,
    ) -> Result<PageId, InsertRetry> {
        let WriteDescend {
            current: (leaf_pid, guard),
        } = self.descend_with_splitting(key, required_leaf_free);

        match self.try_insert_into_leaf(&guard, key, value) {
            LeafInsertAttempt::Inserted => Ok(leaf_pid),
            LeafInsertAttempt::Retry => Err(InsertRetry::FenceMismatch { leaf_pid }),
            LeafInsertAttempt::NoSpace => Err(InsertRetry::LeafFull {
                leaf_pid,
                key_len: key.len(),
                value_len: value.len(),
            }),
        }
    }

    /// Find the leaf to insert into, try adding the value. If the leaf is no longer correct/doesn't have space, lets caller know how to proceed
    fn try_insert_fast(&self, key: &[u8], value: &[u8]) -> FastInsertResult {
        let leaf_pid = match self.descend_to_leaf_ro(key) {
            Some(g) => g.page_id(),
            None => return FastInsertResult::Retry,
        };

        let guard = self.bm.fix_write(leaf_pid);
        match self.try_insert_into_leaf(&guard, key, value) {
            LeafInsertAttempt::Inserted => FastInsertResult::Inserted(leaf_pid),
            LeafInsertAttempt::Retry => FastInsertResult::Retry,
            LeafInsertAttempt::NoSpace => FastInsertResult::NeedSplit,
        }
    }

    /// Insert given k/v into leaf. Checks that the assumption of this being the correct leaf is stil correct.
    fn try_insert_into_leaf(
        &self,
        guard: &FrameWriteGuard<'_>,
        key: &[u8],
        value: &[u8],
    ) -> LeafInsertAttempt {
        if read_node_type(&guard.view()) != NodeType::Leaf as u8 {
            return LeafInsertAttempt::Retry;
        }

        let sp = SlottedPageRW::<F::LeafLayout>::new(guard.view());
        let mut leaf = F::leaf_rw(sp);
        if !leaf.key_in_fence_range(key) {
            return LeafInsertAttempt::Retry;
        }

        match leaf.insert(key, value) {
            Ok(()) => {
                debug_assert_inserted_in_leaf::<F>(guard.view().as_ro(), key);
                debug_validate_leaf::<F>(guard.view().as_ro());
                LeafInsertAttempt::Inserted
            }
            Err(InsertError::NoSpace) => LeafInsertAttempt::NoSpace,
        }
    }
}

/// Prints extra information for debugging
fn backoff_trace<F: NodeFormat>(
    tree: &BTree<F>,
    retries: &mut usize,
    leaf_pid: PageId,
    key_len: usize,
    value_len: usize,
) {
    // Logging after 100k retries should probably only appear in infinite retry loops
    if trace::enabled() && (*retries + 1).is_multiple_of(100_000) {
        trace::log(&format!(
            "insert retry loop: retries={} leaf_pid={} root={} key_len={} value_len={}",
            *retries + 1,
            leaf_pid,
            tree.root(),
            key_len,
            value_len
        ));
    }

    check_backoff(retries);
}

#[cfg(debug_assertions)]
/// Panics with detailed tree context when insert retries exceed the debug limit.
fn panic_insert_retry_limit<F: NodeFormat>(
    tree: &BTree<F>,
    key: &[u8],
    leaf_pid: Option<PageId>,
    context: &str,
) -> ! {
    match leaf_pid {
        Some(pid) => panic!(
            "insert exceeded retry limit ({}); key=0x{} leaf_pid={} root={} debug_root=\n{}",
            context,
            bytes_to_hex(key),
            pid,
            tree.root(),
            tree.debug_root_string()
        ),
        None => panic!(
            "insert exceeded retry limit ({}); key=0x{} root={} debug_root=\n{}",
            context,
            bytes_to_hex(key),
            tree.root(),
            tree.debug_root_string()
        ),
    }
}

/// Checks whether retry attempts exceeded the configured debug guardrail.
#[cfg(debug_assertions)]
fn assert_insert_retry_within_limit<F: NodeFormat>(
    tree: &BTree<F>,
    retries: usize,
    key: &[u8],
    leaf_pid: Option<PageId>,
    context: &str,
) {
    if retries > INSERT_RETRY_LIMIT {
        panic_insert_retry_limit(tree, key, leaf_pid, context);
    }
}

#[cfg(not(debug_assertions))]
/// No-op in non-debug builds for retry-limit checks.
fn assert_insert_retry_within_limit<F: NodeFormat>(
    _tree: &BTree<F>,
    _retries: usize,
    _key: &[u8],
    _leaf_pid: Option<PageId>,
    _context: &str,
) {
}
