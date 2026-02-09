use std::sync::atomic::Ordering;

use crate::memory_view::{MemoryView, ReadOnly, ReadWrite};

use super::{PAGE_SIZE, PageId, SimpleBufferManager};

pub struct FrameReadGuard<'a> {
    pub(super) bm: &'a SimpleBufferManager,
    pub(super) page_id: PageId,
    pub(super) version: u32,
}

pub struct FrameWriteGuard<'a> {
    pub(super) bm: &'a SimpleBufferManager,
    pub(super) page_id: PageId,
    pub(super) version: u32,
}

impl FrameReadGuard<'_> {
    pub fn page_id(&self) -> PageId {
        self.page_id
    }

    pub fn is_valid(&self) -> bool {
        std::sync::atomic::fence(Ordering::AcqRel);
        let version = self.bm.get_version(self.page_id).load(Ordering::Acquire);
        version == self.version && version.is_multiple_of(2)
    }

    pub fn view(&self) -> MemoryView<'_, ReadOnly> {
        let page = self.bm.get_frame(self.page_id);
        MemoryView::new(&page.0, PAGE_SIZE, 0)
    }
}

impl FrameWriteGuard<'_> {
    pub fn page_id(&self) -> PageId {
        self.page_id
    }

    pub fn view(&self) -> MemoryView<'_, ReadWrite> {
        let page = self.bm.get_frame(self.page_id);
        MemoryView::new(&page.0, PAGE_SIZE, 0)
    }
}

impl Drop for FrameWriteGuard<'_> {
    fn drop(&mut self) {
        // verify version correctness - Note that FramwWriteGuard should only be obtainable via bm::fix_write which should guarantee this
        let new_version = self.version + 1;
        let result = self.bm.get_version(self.page_id).compare_exchange(
            self.version,
            new_version,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
        assert!(
            result.is_ok(),
            "FrameWriteGuard dropped but frame version has changed!"
        );
    }
}
