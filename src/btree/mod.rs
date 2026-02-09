//! Main btree logic, insert, descent are extracted as separated modules
//!
//! Btree module uses the buffer manager, slotted pages and nodes defined in the other modules to implement the actual btree logic.
//!
//! Btree is generic over the node format, which makes it possible to experiment with different node formats (e.g. basic vs common prefix extraction).
//! This also helps separate the logic used for pages from the btree operations, which should make the project easier to manage.
use std::fmt::Write as _;
use std::marker::PhantomData;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::buffer_manager::{
    FrameWriteGuard, OptimisticBM, OutOfMemoryError, PageId, SimpleBufferManager,
};
use crate::format::NodeFormat;
use crate::layout::SlottedLayout;
use crate::memory_view::MemoryView;
use crate::node::ops::LeafROOps;
use crate::slotted::SlottedPageRO;

mod debug;
mod descent;
mod insert;
#[cfg(test)]
mod tests;

pub struct BTree<F: NodeFormat> {
    bm: SimpleBufferManager,
    root: AtomicU64,
    _format: PhantomData<F>,
}

const MIN_FREE_BYTES: usize = 128;

struct WriteDescend<'a> {
    current: (PageId, FrameWriteGuard<'a>),
}

enum FastInsertResult {
    Inserted(PageId),
    Retry,
    NeedSplit,
}

impl<F: NodeFormat> BTree<F> {
    pub fn new(bm: SimpleBufferManager) -> Result<Self, OutOfMemoryError> {
        let root = bm.allocate_page()?;
        {
            let guard = bm.fix_write(root);
            F::init_leaf(guard.view());
        }
        Ok(Self {
            bm,
            root: AtomicU64::new(root),
            _format: PhantomData,
        })
    }

    pub fn root(&self) -> PageId {
        self.root.load(Ordering::Acquire)
    }

    /// Looks up `key` and writes the value into `out` if found, retrying on concurrent changes.
    pub fn get(&self, key: &[u8], out: &mut Vec<u8>) -> (bool, PageId) {
        let mut retries = 0usize;
        loop {
            let guard = match self.descend_to_leaf_ro(key) {
                Some(g) => g,
                None => {
                    self.handle_get_retry(&mut retries);
                    continue;
                }
            };
            let checked_pid = guard.page_id();

            let sp = SlottedPageRO::<F::LeafLayout>::new(guard.view());
            let leaf = F::leaf_ro(sp);
            let value = leaf.get_value_vec(key);

            if !guard.is_valid() {
                self.handle_get_retry(&mut retries);
                continue;
            }

            match value {
                Some(v) => {
                    out.clear();
                    out.extend_from_slice(&v);
                    return (true, checked_pid);
                }
                None => {
                    if !leaf.key_in_fence_range(key) {
                        // We likely raced with a split; restart from root.
                        self.handle_get_retry(&mut retries);
                        continue;
                    }
                    out.clear();
                    return (false, checked_pid);
                }
            }
        }
    }

    /// This could be unified with insert retry handling. Separate for debug purposes
    fn handle_get_retry(&self, retries: &mut usize) {
        check_backoff(retries);
        #[cfg(debug_assertions)]
        if *retries > 100_000 {
            panic!(
                "get exceeded retry limit; root={} debug_root=\n{}",
                self.root(),
                self.debug_root_string()
            );
        }
    }
}

/// Records one retry attempt and occasionally yields to reduce busy spinning.
fn check_backoff(retries: &mut usize) {
    *retries += 1;
    if (*retries).is_multiple_of(8) {
        std::thread::yield_now();
    }
}

/// Reads the node type tag from the first byte of a page.
fn read_node_type<M>(view: &MemoryView<'_, M>) -> u8 {
    let mut nt = [0u8; 1];
    view.read_chunk(0, &mut nt);
    nt[0]
}

/// Formats bytes as lowercase hex for diagnostics.
fn bytes_to_hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(s, "{:02x}", b);
    }
    s
}

/// Computes a conservative minimum free-byte requirement for one leaf insert.
fn required_leaf_free_bytes<F: NodeFormat>(key: &[u8], value: &[u8]) -> usize {
    // Basic payload is 2 + key + value.
    // CPE payload is 2 + suffix + value and suffix <= key, so this is a safe upper bound.
    2usize + key.len() + value.len() + <F::LeafLayout as SlottedLayout>::SLOT_SIZE
}

#[cfg(debug_assertions)]
/// Debug-only check that an inserted key is immediately visible in the leaf.
fn debug_assert_inserted_in_leaf<F: NodeFormat>(
    view: crate::memory_view::MemoryViewRO<'_>,
    key: &[u8],
) {
    let sp = SlottedPageRO::<F::LeafLayout>::new(view);
    let leaf = F::leaf_ro(sp);
    assert!(
        leaf.contains_key(key),
        "tree: inserted key {} missing in target leaf immediately after insert",
        bytes_to_hex(key)
    );
}

#[cfg(not(debug_assertions))]
/// No-op in non-debug builds for inserted-key verification.
fn debug_assert_inserted_in_leaf<F: NodeFormat>(
    _view: crate::memory_view::MemoryViewRO<'_>,
    _key: &[u8],
) {
}

#[cfg(debug_assertions)]
/// Debug-only structural validation for leaf nodes.
fn debug_validate_leaf<F: NodeFormat>(view: crate::memory_view::MemoryViewRO<'_>) {
    let sp = SlottedPageRO::<F::LeafLayout>::new(view);
    let leaf = F::leaf_ro(sp);
    leaf.validate();
}

#[cfg(not(debug_assertions))]
/// No-op in non-debug builds for leaf validation.
fn debug_validate_leaf<F: NodeFormat>(_view: crate::memory_view::MemoryViewRO<'_>) {}

#[cfg(debug_assertions)]
/// Debug-only structural validation for inner nodes.
fn debug_validate_inner<F: NodeFormat>(view: crate::memory_view::MemoryViewRO<'_>) {
    use crate::node::ops::InnerROOps;

    let sp = SlottedPageRO::<F::InnerLayout>::new(view);
    let inner = F::inner_ro(sp);
    inner.validate();
}

#[cfg(not(debug_assertions))]
/// No-op in non-debug builds for inner validation.
fn debug_validate_inner<F: NodeFormat>(_view: crate::memory_view::MemoryViewRO<'_>) {}
