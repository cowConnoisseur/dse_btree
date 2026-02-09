use crate::layout::SlottedLayout;
use crate::memory_view::{MemoryView, MemoryViewRW};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BasicSlot {
    pub offset: u16,
    pub length: u16,
}

pub struct BasicLayout<const USER_HEADER_SIZE: usize>;

pub type BasicLeafLayout = BasicLayout<4>;
pub type BasicInnerLayout = BasicLayout<12>;
/// CpeLayout only changes how keys/values are stored in the payload. Slotted page mechanics don't care about what the payload looks like, so it's the same slot layout.
pub type CpeLeafLayout = BasicLayout<6>;
pub type CpeInnerLayout = BasicLayout<14>;

impl<const USER_HEADER_SIZE: usize> SlottedLayout for BasicLayout<USER_HEADER_SIZE> {
    type Slot = BasicSlot;

    const USER_HEADER_SIZE: usize = USER_HEADER_SIZE;
    const SLOT_SIZE: usize = 4;

    fn read_slot<M>(page: &MemoryView<'_, M>, slot_index: usize) -> Self::Slot {
        let mut buf = [0u8; 4];
        let start = slot_index * Self::SLOT_SIZE;
        page.read_chunk(start, &mut buf);
        let offset = u16::from_be_bytes([buf[0], buf[1]]);
        let length = u16::from_be_bytes([buf[2], buf[3]]);
        BasicSlot { offset, length }
    }

    fn write_slot(page: &MemoryViewRW<'_>, slot_index: usize, slot: &Self::Slot) {
        let start = slot_index * Self::SLOT_SIZE;
        let mut buf = [0u8; 4];
        buf[0..2].copy_from_slice(&slot.offset.to_be_bytes());
        buf[2..4].copy_from_slice(&slot.length.to_be_bytes());
        page.write_from(&buf, start);
    }

    fn make_slot(offset: u16, length: u16) -> Self::Slot {
        BasicSlot { offset, length }
    }

    fn slot_offset(slot: &Self::Slot) -> u16 {
        slot.offset
    }

    fn slot_length(slot: &Self::Slot) -> u16 {
        slot.length
    }
}
