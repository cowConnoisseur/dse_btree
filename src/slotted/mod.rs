//! Slotted page implementation
//!
//! This module implements slotted pages, which are the page format used by btree nodes.
//! Note that while this module implements the generic mechanics of slotted pages (free space management, compaction, etc.), the actual memory layout of the page is defined in the `layout` module.
//!
//! This separation makes it possible to use the same slotted page mechanics, for example when implementing heads in slots.
pub mod page;
#[cfg(test)]
mod tests;

pub use page::{NodeType, SlottedPageRO, SlottedPageRW};
