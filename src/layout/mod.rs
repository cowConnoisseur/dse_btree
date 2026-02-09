//! Slotted page layouts: defines how entries are represented inside a slotted page.
//!
//! Generic slotted page mechanics (free space management, compaction, etc.) are implemented in the `slotted` module, agnostic of the actual layout in memory.
//! The SlottedLayout trait defined here is how the slotted page logic interacts with what's actually stored in memory.
//!
//! This is useful when implementing optimizations such as heads in slots, where the slot entry is different from before the optimization. Splitting it up like this makes it possible to reuse the same slotted page logic for both verions.
use crate::memory_view::{MemoryView, MemoryViewRW};

pub mod basic;
#[cfg(test)]
mod tests;

pub trait SlottedLayout {
    /// Concrete in-memory representation of a slot entry.
    type Slot: Copy + Eq;

    /// Bytes reserved for format-specific user header data (after the core header).
    const USER_HEADER_SIZE: usize;

    /// Size in bytes of a single slot entry in the slot directory.
    const SLOT_SIZE: usize;

    /// Read a slot entry by index from a view that starts at the slot directory.
    fn read_slot<M>(page: &MemoryView<'_, M>, slot_index: usize) -> Self::Slot;

    /// Write a slot entry by index into a view that starts at the slot directory.
    fn write_slot(page: &MemoryViewRW<'_>, slot_index: usize, slot: &Self::Slot);

    /// Construct a slot entry from an offset/length pair.
    fn make_slot(offset: u16, length: u16) -> Self::Slot;

    /// Extract the payload offset from a slot entry.
    fn slot_offset(slot: &Self::Slot) -> u16;

    /// Extract the payload length from a slot entry.
    fn slot_length(slot: &Self::Slot) -> u16;
}
