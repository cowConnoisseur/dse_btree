use std::cmp::Ordering;
use std::sync::atomic::Ordering as AtomicOrdering;

use super::MemoryView;

pub(super) fn compare_view_to_slice<M>(view: &MemoryView<'_, M>, other: &[u8]) -> Ordering {
    let min_length = std::cmp::min(view.len(), other.len());
    let mut cursor = 0usize;

    let align = view.offset() % 4;
    // If view is not word-aligned, compare the head bytes first.
    if align != 0 {
        let head = std::cmp::min(4 - align, min_length);
        let mut buf = [0u8; 4];
        view.read_chunk(0, &mut buf[..head]);
        let cmp = buf[..head].cmp(&other[..head]);
        if cmp != Ordering::Equal {
            return cmp;
        }
        cursor += head;
    }

    // After that, compare word-wise
    let remaining = min_length - cursor;
    let tail = remaining % 4;
    let mid_len = remaining - tail;
    if mid_len > 0 {
        let view_word_start = (view.offset() + cursor) / 4;
        let words = mid_len / 4;
        for i in 0..words {
            let view_word = view.buf[view_word_start + i].load(AtomicOrdering::Relaxed);
            let slice_start = cursor + i * 4;
            let slice_word = u32::from_be_bytes([
                other[slice_start],
                other[slice_start + 1],
                other[slice_start + 2],
                other[slice_start + 3],
            ]);
            let cmp = view_word.cmp(&slice_word);
            if cmp != Ordering::Equal {
                return cmp;
            }
        }
        cursor += mid_len;
    }

    // finally, compare the tail bytes
    if tail > 0 {
        let mut buf = [0u8; 4];
        view.read_chunk(cursor, &mut buf[..tail]);
        let cmp = buf[..tail].cmp(&other[cursor..cursor + tail]);
        if cmp != Ordering::Equal {
            return cmp;
        }
    }

    view.len().cmp(&other.len())
}

pub(super) fn compare_views<M1, M2>(a: &MemoryView<'_, M1>, b: &MemoryView<'_, M2>) -> Ordering {
    let min_length = std::cmp::min(a.len(), b.len());
    let mut offset = 0usize;

    // If views have same alignment, use word-wise comparison to avoid copies.
    if (a.offset() % 4) == (b.offset() % 4) {
        let align = a.offset() % 4;
        if align != 0 {
            let head = std::cmp::min(4 - align, min_length);
            let mut buf_a = [0u8; 4];
            let mut buf_b = [0u8; 4];
            a.read_chunk(0, &mut buf_a[..head]);
            b.read_chunk(0, &mut buf_b[..head]);
            let cmp = buf_a[..head].cmp(&buf_b[..head]);
            if cmp != Ordering::Equal {
                return cmp;
            }
            offset += head;
        }

        let remaining = min_length - offset;
        let tail = remaining % 4;
        let mid_len = remaining - tail;
        if mid_len > 0 {
            let a_word_start = (a.offset() + offset) / 4;
            let b_word_start = (b.offset() + offset) / 4;
            let words = mid_len / 4;
            for i in 0..words {
                let a_word = a.buf[a_word_start + i].load(AtomicOrdering::Relaxed);
                let b_word = b.buf[b_word_start + i].load(AtomicOrdering::Relaxed);
                let cmp = a_word.cmp(&b_word);
                if cmp != Ordering::Equal {
                    return cmp;
                }
            }
            offset += mid_len;
        }

        if tail > 0 {
            let mut buf_a = [0u8; 4];
            let mut buf_b = [0u8; 4];
            a.read_chunk(offset, &mut buf_a[..tail]);
            b.read_chunk(offset, &mut buf_b[..tail]);
            let cmp = buf_a[..tail].cmp(&buf_b[..tail]);
            if cmp != Ordering::Equal {
                return cmp;
            }
        }

        return a.len().cmp(&b.len());
    }

    // Otherwise, do byte-wise comparison in chunks to avoid large temporary buffers.
    const CHUNK: usize = 64;
    let mut buf_a = [0u8; CHUNK];
    let mut buf_b = [0u8; CHUNK];
    while offset < min_length {
        let n = std::cmp::min(CHUNK, min_length - offset);
        a.read_chunk(offset, &mut buf_a[..n]);
        b.read_chunk(offset, &mut buf_b[..n]);
        let cmp = buf_a[..n].cmp(&buf_b[..n]);
        if cmp != Ordering::Equal {
            return cmp;
        }
        offset += n;
    }

    a.len().cmp(&b.len())
}
