//! MemoryView: A view into a memory buffer with read-only and read-write modes.
//! Because the underlying buffer consists of AtomicU32, it's not possible to directly return &[u8] or &mut [u8] for readers/writers to work with.
//!
//! To mimic this behavior, the module provides read-only and read-write MemoryView types. These views allow reading and writing byte data from/to the underlying AtomicU32 buffer, handling the necessary conversions and alignment issues internally. The MemoryView also provides comparison functions to compare its contents with byte slices or other MemoryViews, which is useful for operations like key comparisons in B-Tree nodes.
//!
//! Data is stored in big-endian format in the AtomicU32 buffer. This makes it so that two integers can be compared directly, instead of needing to convert them into byte slices first.

// TODO: measure performance gain of "fast path" (comparing ints directly) vs "slow path" (copying to byte slices and comparing) to see if it's even useful.

use std::sync::atomic::AtomicU32;
use std::sync::atomic::Ordering;

mod compare;
#[cfg(test)]
mod tests;

use compare::{compare_view_to_slice, compare_views};

pub struct ReadOnly;
pub struct ReadWrite;

pub type MemoryViewRO<'a> = MemoryView<'a, ReadOnly>;
pub type MemoryViewRW<'a> = MemoryView<'a, ReadWrite>;

pub struct MemoryView<'a, Mode> {
    buf: &'a [AtomicU32],
    length: usize,
    offset: usize,
    mode: std::marker::PhantomData<Mode>,
}

impl<'a, Mode> MemoryView<'a, Mode> {
    pub fn new(data: &'a [AtomicU32], length: usize, offset: usize) -> Self {
        assert!(offset + length <= data.len() * 4);
        Self {
            buf: data,
            length,
            offset,
            mode: std::marker::PhantomData,
        }
    }

    pub fn len(&self) -> usize {
        self.length
    }

    pub fn offset(&self) -> usize {
        self.offset
    }

    pub fn data(&self) -> &'a [AtomicU32] {
        self.buf
    }

    /// Reads part of this view into `out`, starting at byte offset `start`.
    pub fn read_chunk(&self, start: usize, out: &mut [u8]) {
        assert!(
            start + out.len() <= self.length,
            "Requested chunk out of bounds"
        );

        let offset_in_first_word = (self.offset + start) % 4;
        let mut i = 0;

        while i < out.len() {
            let word = self.buf[(self.offset + start + i) / 4].load(Ordering::Relaxed);

            let bytes = word.to_be_bytes();

            let byte_index = (offset_in_first_word + i) % 4;
            let bytes_to_copy = std::cmp::min(4 - byte_index, out.len() - i);
            out[i..i + bytes_to_copy]
                .copy_from_slice(&bytes[byte_index..byte_index + bytes_to_copy]);
            i += bytes_to_copy;
        }
    }

    /// Reads the full view contents into `out`.
    pub fn copy_entire_data(&self, out: &mut [u8]) {
        assert!(
            out.len() >= self.length,
            "Output buffer length does not match MemoryView length: {} < {}",
            out.len(),
            self.length
        );
        self.read_chunk(0, out[..self.length].as_mut());
    }

    /// Compares this view's bytes with a byte slice.
    pub fn compare_to_slice(&self, other: &[u8]) -> std::cmp::Ordering {
        compare_view_to_slice(self, other)
    }

    /// Compares this view's bytes with another memory view.
    pub fn compare_to<M2>(&self, other: &MemoryView<'_, M2>) -> std::cmp::Ordering {
        compare_views(self, other)
    }
}

impl MemoryView<'_, ReadWrite> {
    pub fn as_ro(&self) -> MemoryView<'_, ReadOnly> {
        MemoryView::new(self.buf, self.length, self.offset)
    }

    /// Writes `data` into this view, starting at byte offset `start` in the memory view.
    pub fn write_from(&self, data: &[u8], start: usize) {
        assert!(start + data.len() <= self.length);
        let offset_in_first_word = (self.offset + start) % 4;
        let mut i = 0;

        while i < data.len() {
            let word_idx = (self.offset + start + i) / 4;
            let mut word = self.buf[word_idx].load(Ordering::Relaxed);
            let mut word_bytes = word.to_be_bytes();

            let byte_index = (offset_in_first_word + i) % 4;
            let bytes_to_copy = std::cmp::min(4 - byte_index, data.len() - i);
            word_bytes[byte_index..byte_index + bytes_to_copy]
                .copy_from_slice(&data[i..i + bytes_to_copy]);

            word = u32::from_be_bytes(word_bytes);
            self.buf[word_idx].store(word, Ordering::Relaxed);
            i += bytes_to_copy;
        }
    }

    /// Copies bytes from `other` into this view.
    ///
    /// **Note:** Both views must have the same length.
    pub fn copy_from<M>(&self, other: &MemoryView<'_, M>) {
        assert!(
            self.length == other.length,
            "MemoryView lengths do not match: {} != {}",
            self.length,
            other.length
        );

        // Fast path: copy whole words when both views are aligned the same way.
        if (self.offset % 4) == (other.offset % 4) {
            let mut cursor = 0usize;
            let align = self.offset % 4;
            if align != 0 {
                let head = std::cmp::min(4 - align, self.length);
                let mut tmp = [0u8; 4];
                other.read_chunk(0, &mut tmp[..head]);
                self.write_from(&tmp[..head], 0);
                cursor += head;
            }

            if cursor < self.length {
                let remaining = self.length - cursor;
                let tail = remaining % 4;
                let mid_len = remaining - tail;

                if mid_len > 0 {
                    let self_word_start = (self.offset + cursor) / 4;
                    let other_word_start = (other.offset + cursor) / 4;
                    let words = mid_len / 4;
                    for i in 0..words {
                        let word = other.buf[other_word_start + i].load(Ordering::Relaxed);
                        self.buf[self_word_start + i].store(word, Ordering::Relaxed);
                    }
                    cursor += mid_len;
                }

                if tail > 0 {
                    let mut tmp = [0u8; 4];
                    other.read_chunk(cursor, &mut tmp[..tail]);
                    self.write_from(&tmp[..tail], cursor);
                }
            }
            return;
        }

        // Fallback: chunked byte copy.
        const CHUNK: usize = 256;
        let mut tmp = [0u8; CHUNK];
        let mut offset = 0;
        while offset < self.length {
            let n = std::cmp::min(CHUNK, self.length - offset);
            other.read_chunk(offset, &mut tmp[..n]);
            self.write_from(&tmp[..n], offset);
            offset += n;
        }
    }
}
