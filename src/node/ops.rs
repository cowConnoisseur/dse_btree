//! Defines the trait interfaces for node operations, both read-only and read-write. These traits are implemented by the various node view types defined in this module and used by btree to perform operations on nodes without needing to know the specific node format.
use crate::{
    buffer_manager::PageId,
    node::basic_leaf::{InsertError, RemoveError},
};

pub trait LeafROOps {
    fn entry_count(&self) -> usize;

    fn contains_key(&self, key: &[u8]) -> bool;

    fn get_value(&self, key: &[u8], out: &mut [u8]) -> bool;

    fn get_value_vec(&self, key: &[u8]) -> Option<Vec<u8>>;
    fn slot_key(&self, slot_index: usize) -> Vec<u8>;
    fn lower_fence(&self) -> Vec<u8>;
    fn upper_fence(&self) -> Vec<u8>;

    fn free_bytes(&self) -> usize;

    fn validate(&self);

    fn key_in_fence_range(&self, key: &[u8]) -> bool {
        let lower = self.lower_fence();
        if !lower.is_empty() && key < lower.as_slice() {
            return false;
        }
        let upper = self.upper_fence();
        if !upper.is_empty() && key >= upper.as_slice() {
            return false;
        }
        true
    }
}

pub trait LeafRWOps: LeafROOps {
    fn insert(&mut self, key: &[u8], value: &[u8]) -> Result<(), InsertError>;

    fn remove(&mut self, key: &[u8]) -> Result<(), RemoveError>;
}

pub trait InnerROOps {
    fn entry_count(&self) -> usize;

    fn rightmost_child(&self) -> PageId;

    fn child_for_key(&self, key: &[u8]) -> Option<PageId>;
    fn child_slot_for_key(&self, key: &[u8]) -> Option<usize>;
    fn slot_key_left_child(&self, slot_index: usize) -> (Vec<u8>, PageId);
    fn lower_fence(&self) -> Vec<u8>;
    fn upper_fence(&self) -> Vec<u8>;

    fn free_bytes(&self) -> usize;

    fn validate(&self);
}

pub trait InnerRWOps: InnerROOps {
    fn insert_separator(&mut self, key: &[u8], left_child: PageId) -> Result<(), InsertError>;

    fn set_rightmost_child(&mut self, child: PageId);
    fn set_left_child(&mut self, slot_index: usize, child: PageId);

    // This would make sense in conjunction with nodes merging, but that doesn't happen here
    // fn remove_child(&mut self, key: &[u8]) -> Result<(), RemoveError>;
}
