//! Btree node formats and related traits
//! Btree should be agnostic of the way its nodes are laid out in memory. This module defines the generic API the btree can use to interact with its nodes.
//!
//! The module also provides two concrete implementations of the node formats: A basic version and one with common prefix extraction.
use crate::layout::SlottedLayout;
use crate::layout::basic::{BasicInnerLayout, BasicLeafLayout, CpeInnerLayout, CpeLeafLayout};
use crate::memory_view::MemoryViewRW;
use crate::node::basic_inner::{BasicInnerRO, BasicInnerRW};
use crate::node::basic_leaf::{BasicLeafRO, BasicLeafRW};
use crate::node::cpe_inner::{CpeInnerRO, CpeInnerRW};
use crate::node::cpe_leaf::{CpeLeafRO, CpeLeafRW};
use crate::node::ops::{InnerROOps, InnerRWOps, LeafROOps, LeafRWOps};
use crate::slotted::{NodeType, SlottedPageRO, SlottedPageRW};

pub trait NodeFormat {
    type LeafLayout: SlottedLayout;
    type InnerLayout: SlottedLayout;

    type LeafRO<'g>: LeafROOps;
    type LeafRW<'g>: LeafRWOps;
    type InnerRO<'g>: InnerROOps;
    type InnerRW<'g>: InnerRWOps;

    fn init_leaf(page: MemoryViewRW<'_>);
    fn init_inner(page: MemoryViewRW<'_>);

    fn leaf_ro<'g>(sp: SlottedPageRO<'g, Self::LeafLayout>) -> Self::LeafRO<'g>;
    fn leaf_rw<'g>(sp: SlottedPageRW<'g, Self::LeafLayout>) -> Self::LeafRW<'g>;
    fn inner_ro<'g>(sp: SlottedPageRO<'g, Self::InnerLayout>) -> Self::InnerRO<'g>;
    fn inner_rw<'g>(sp: SlottedPageRW<'g, Self::InnerLayout>) -> Self::InnerRW<'g>;

    fn leaf_split<'a, 'b>(left: &mut Self::LeafRW<'a>, right: &mut Self::LeafRW<'b>) -> Vec<u8>;
    fn inner_split<'a, 'b>(left: &mut Self::InnerRW<'a>, right: &mut Self::InnerRW<'b>) -> Vec<u8>;
}

pub struct BasicFormat;
pub struct CpeFormat;

/// BasicFormat is the simplest node format that works, with no additional optimizations.
impl NodeFormat for BasicFormat {
    type LeafLayout = BasicLeafLayout;
    type InnerLayout = BasicInnerLayout;
    type LeafRO<'g> = BasicLeafRO<'g>;
    type LeafRW<'g> = BasicLeafRW<'g>;
    type InnerRO<'g> = BasicInnerRO<'g>;
    type InnerRW<'g> = BasicInnerRW<'g>;

    fn init_leaf(page: MemoryViewRW<'_>) {
        let sp = SlottedPageRW::<Self::LeafLayout>::new(page);
        sp.init(NodeType::Leaf);
    }

    fn init_inner(page: MemoryViewRW<'_>) {
        let sp = SlottedPageRW::<Self::InnerLayout>::new(page);
        sp.init(NodeType::Inner);
    }

    fn leaf_ro<'g>(sp: SlottedPageRO<'g, Self::LeafLayout>) -> Self::LeafRO<'g> {
        BasicLeafRO::new(sp)
    }

    fn leaf_rw<'g>(sp: SlottedPageRW<'g, Self::LeafLayout>) -> Self::LeafRW<'g> {
        BasicLeafRW::new(sp)
    }

    fn inner_ro<'g>(sp: SlottedPageRO<'g, Self::InnerLayout>) -> Self::InnerRO<'g> {
        BasicInnerRO::new(sp)
    }

    fn inner_rw<'g>(sp: SlottedPageRW<'g, Self::InnerLayout>) -> Self::InnerRW<'g> {
        BasicInnerRW::new(sp)
    }

    fn leaf_split<'a, 'b>(left: &mut Self::LeafRW<'a>, right: &mut Self::LeafRW<'b>) -> Vec<u8> {
        BasicLeafRW::split_into(left, right)
    }

    fn inner_split<'a, 'b>(left: &mut Self::InnerRW<'a>, right: &mut Self::InnerRW<'b>) -> Vec<u8> {
        BasicInnerRW::split_into(left, right)
    }
}

/// CpeFormat is a node format that implements common prefix extraction for keys to avoid storing the same prefix for each key.
impl NodeFormat for CpeFormat {
    type LeafLayout = CpeLeafLayout;
    type InnerLayout = CpeInnerLayout;
    type LeafRO<'g> = CpeLeafRO<'g>;
    type LeafRW<'g> = CpeLeafRW<'g>;
    type InnerRO<'g> = CpeInnerRO<'g>;
    type InnerRW<'g> = CpeInnerRW<'g>;

    fn init_leaf(page: MemoryViewRW<'_>) {
        let sp = SlottedPageRW::<Self::LeafLayout>::new(page);
        sp.init(NodeType::Leaf);
    }

    fn init_inner(page: MemoryViewRW<'_>) {
        let sp = SlottedPageRW::<Self::InnerLayout>::new(page);
        sp.init(NodeType::Inner);
    }

    fn leaf_ro<'g>(sp: SlottedPageRO<'g, Self::LeafLayout>) -> Self::LeafRO<'g> {
        CpeLeafRO::new(sp)
    }

    fn leaf_rw<'g>(sp: SlottedPageRW<'g, Self::LeafLayout>) -> Self::LeafRW<'g> {
        CpeLeafRW::new(sp)
    }

    fn inner_ro<'g>(sp: SlottedPageRO<'g, Self::InnerLayout>) -> Self::InnerRO<'g> {
        CpeInnerRO::new(sp)
    }

    fn inner_rw<'g>(sp: SlottedPageRW<'g, Self::InnerLayout>) -> Self::InnerRW<'g> {
        CpeInnerRW::new(sp)
    }

    fn leaf_split<'a, 'b>(left: &mut Self::LeafRW<'a>, right: &mut Self::LeafRW<'b>) -> Vec<u8> {
        CpeLeafRW::split_into(left, right)
    }

    fn inner_split<'a, 'b>(left: &mut Self::InnerRW<'a>, right: &mut Self::InnerRW<'b>) -> Vec<u8> {
        CpeInnerRW::split_into(left, right)
    }
}
