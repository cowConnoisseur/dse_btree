//! Node views for B-Tree pages
//!
//! This module defines typed views over raw pages (MemoryViews) that interpret the underlying
//! memory according to a specific node format (leaf vs inner, different optimizations).
//!
//! NodeViews do not own memory; they provide safe(ish) access on top of
//! pinned pages managed by the buffer manager.

// It might make sense to force keys/values to be aligned to 4 bytes. MemoryView implements a fast path comparison for views if they share the same alignment.
// Forcing this alignment wastes some space (up tp 3 bytes per key in inner nodes, up to 3 bytes per key and value in leaf nodes) but it might be worth it for the performance gain.
// TODO: Measure and consider implementing this optimization
pub mod basic_inner;
pub mod basic_leaf;
mod common;
pub mod cpe_inner;
pub mod cpe_leaf;
pub mod ops;
