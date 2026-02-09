//! Buffer Manager with Optimistic Concurrency Control.
//!
//! The BM treats the available memory as a fixed number of pages. Version metadata is
//! stored separately from page data to keep pages exactly page-sized and aligned.
//!
//! Readers and writers access these pages via MemoryViews handed to them in the form of
//! FrameGuards. FrameGuards also help with optimistic concurrency control: they are only
//! handed out if the frame is not currently "locked" (`version % 2 == 1`).
//!
//! Readers need to ensure that the data they read is valid by checking whether the
//! version of the frame is unchanged and even after reading. A wrapper function to do
//! this with retries is provided.
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use crate::memory_view::{MemoryView, ReadOnly};
use crate::trace;

mod guard;
#[cfg(test)]
mod tests;

pub use guard::{FrameReadGuard, FrameWriteGuard};

pub type PageId = u64;

pub trait OptimisticBM {
    fn fix_read(&self, page_id: PageId) -> FrameReadGuard<'_>;
    fn fix_write(&self, page_id: PageId) -> FrameWriteGuard<'_>;

    fn allocate_page(&self) -> Result<PageId, OutOfMemoryError>;
}

pub const PAGE_SIZE: usize = 4096;
// allow up to 1 GiB of managed memory for now
const NUM_PAGES: usize = (1 << 30) / PAGE_SIZE;
const ACTIVE_SPIN_ITERS: usize = 64;
const YIELD_EVERY_ITERS: usize = 256;

#[repr(align(4096))]
struct Page([AtomicU32; PAGE_SIZE / 4]);

pub struct SimpleBufferManager {
    frames: Box<[Page]>,
    versions: Box<[AtomicU32]>,
    next_page: AtomicUsize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutOfMemoryError;

impl SimpleBufferManager {
    pub fn new() -> Self {
        // All available pages are pre-allocated. This would likely not make sense in a real system but should be fine for the scope of this project.
        let frames: Vec<Page> = (0..NUM_PAGES)
            .map(|_| Page(std::array::from_fn(|_| AtomicU32::new(0))))
            .collect();
        let versions: Vec<AtomicU32> = (0..NUM_PAGES).map(|_| AtomicU32::new(0)).collect();
        Self {
            frames: frames.into_boxed_slice(),
            versions: versions.into_boxed_slice(),
            next_page: AtomicUsize::new(0),
        }
    }

    fn get_frame(&self, page_id: PageId) -> &Page {
        // as this is only called internally, page id should always be valid unless there is a bug somewhere else
        self.frames.get(page_id as usize).expect("invalid page id")
    }

    fn get_version(&self, page_id: PageId) -> &AtomicU32 {
        self.versions
            .get(page_id as usize)
            .expect("invalid page id")
    }

    pub fn read_with_retry_count_attempts<R, F>(&self, page_id: PageId, mut f: F) -> (R, usize)
    where
        F: FnMut(MemoryView<'_, ReadOnly>) -> R,
    {
        let mut i = 0;
        loop {
            let guard = self.fix_read(page_id);
            let result = f(guard.view());
            if guard.is_valid() {
                return (result, i);
            }
            i += 1;
        }
    }

    pub fn read_with_retry<R, F>(&self, page_id: PageId, f: F) -> R
    where
        F: FnMut(MemoryView<'_, ReadOnly>) -> R,
    {
        self.read_with_retry_count_attempts(page_id, f).0
    }
}

impl Default for SimpleBufferManager {
    fn default() -> Self {
        Self::new()
    }
}

fn contention_backoff(spins: usize) {
    if spins <= ACTIVE_SPIN_ITERS {
        std::hint::spin_loop();
        return;
    }
    if spins.is_multiple_of(YIELD_EVERY_ITERS) {
        std::thread::yield_now();
    } else {
        std::hint::spin_loop();
    }
}

impl OptimisticBM for SimpleBufferManager {
    fn fix_read(&self, page_id: PageId) -> FrameReadGuard<'_> {
        let version_cell = self.get_version(page_id);
        let mut spins = 0usize;
        loop {
            let version = version_cell.load(Ordering::Acquire);
            if version % 2 == 1 {
                spins += 1;
                contention_backoff(spins);
                if trace::enabled() && spins.is_multiple_of(1_000_000) {
                    trace::log(&format!(
                        "fix_read spinning: page_id={} spins={} version={}",
                        page_id, spins, version
                    ));
                }
                continue;
            }
            return FrameReadGuard {
                bm: self,
                page_id,
                version,
            };
        }
    }

    fn fix_write(&self, page_id: PageId) -> FrameWriteGuard<'_> {
        let version_cell = self.get_version(page_id);
        let mut spins = 0usize;
        loop {
            let version = version_cell.load(Ordering::Acquire);
            if version % 2 == 1 {
                spins += 1;
                contention_backoff(spins);
                if trace::enabled() && spins.is_multiple_of(1_000_000) {
                    trace::log(&format!(
                        "fix_write spinning on locked page: page_id={} spins={} version={}",
                        page_id, spins, version
                    ));
                }
                continue;
            }
            if version_cell
                .compare_exchange(version, version + 1, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                return FrameWriteGuard {
                    bm: self,
                    page_id,
                    version: version + 1,
                };
            }
            spins += 1;
            contention_backoff(spins);
            if trace::enabled() && spins.is_multiple_of(1_000_000) {
                trace::log(&format!(
                    "fix_write CAS retry: page_id={} spins={} observed_version={}",
                    page_id, spins, version
                ));
            }
        }
    }

    fn allocate_page(&self) -> Result<PageId, OutOfMemoryError> {
        // as all pages are pre-allocated, no actual allocation happens here
        let page_id = self.next_page.fetch_add(1, Ordering::AcqRel);
        if page_id >= NUM_PAGES {
            return Err(OutOfMemoryError);
        }
        Ok(page_id as PageId)
    }
}
