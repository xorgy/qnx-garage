//! A thread cache in front of the system's allocator, for systems whose
//! malloc() is slow for small blocks (QNX's takes several times glibc's for
//! a malloc and free).
//!
//! Small blocks (up to 4 KiB, aligned to 16 at most) come in size classes;
//! a block freed goes on its class' list in the freeing thread's cache, and
//! the next allocation of the class in that thread takes it from there,
//! without the system's allocator. Each list holds a bounded number of
//! blocks; past that, and for everything else, the system's allocator is
//! used. A block is the whole of its class' size, so blocks of a class are
//! interchangeable and may be freed by any thread.
//!
//! A thread's cache is freed as the thread ends. What's freed after that (by
//! other thread-locals' destructors) goes to the system's allocator, or on
//! QNX to a new cache, freed in turn. Neither the cache nor its destructor's
//! registration is allocated through this allocator: not with QNX's std,
//! whose thread-locals are pthread keys' and their memory the system
//! allocator's, nor with glibc's.

use std::alloc::{GlobalAlloc, Layout};
use std::cell::UnsafeCell;
use std::ptr::null_mut;

/// The system's allocator, through a thread cache.
pub struct ThreadCache;

const MAX_SMALL: usize = 4096;
/// The alignment the system's malloc() guarantees (see [`system_aligns`]).
const ALIGN: usize = 16;
/// Bytes a list holds at most, and blocks.
const LIST_BYTES: usize = 128 << 10;
const LIST_BLOCKS: usize = 1024;

/// Class sizes: 16-byte steps to 128, then four steps a doubling to 4096.
const CLASSES: usize = 8 + 4 * 5;
const fn class_sizes() -> [usize; CLASSES] {
    let mut sizes = [0; CLASSES];
    let mut i = 0;
    while i < 8 {
        sizes[i] = 16 * (i + 1);
        i += 1;
    }
    let mut base = 128;
    while i < CLASSES {
        let step = base / 4;
        let mut k = 1;
        while k <= 4 {
            sizes[i] = base + step * k;
            i += 1;
            k += 1;
        }
        base *= 2;
    }
    sizes
}
const SIZES: [usize; CLASSES] = class_sizes();

#[inline]
fn class_of(size: usize) -> usize {
    if size <= 128 {
        return size.max(1).div_ceil(16) - 1;
    }
    // 129..=4096: the doubling it's in, then the quarter of it.
    let doubling = (usize::BITS - 1 - (size - 1).leading_zeros()) as usize; // floor(log2(size - 1))
    let base = 1usize << doubling;
    let quarter = (size - base).div_ceil(base / 4);
    8 + (doubling - 7) * 4 + quarter - 1
}

#[derive(Clone, Copy)]
struct List {
    head: *mut u8,
    len: u32,
}

struct Cache {
    lists: [List; CLASSES],
}

impl Drop for Cache {
    fn drop(&mut self) {
        for list in &mut self.lists {
            while !list.head.is_null() {
                let p = list.head;
                // SAFETY: a list's blocks are malloc()'s, each holding the
                // next's address.
                unsafe {
                    list.head = *(p as *mut *mut u8);
                    libc::free(p as *mut libc::c_void);
                }
            }
            list.len = 0;
        }
    }
}

thread_local! {
    static CACHE: UnsafeCell<Cache> = const {
        UnsafeCell::new(Cache { lists: [List { head: null_mut(), len: 0 }; CLASSES] })
    };
}

#[inline]
fn small(layout: &Layout) -> bool {
    layout.size() <= MAX_SMALL && layout.align() <= ALIGN
}

#[inline]
fn cap(class: usize) -> u32 {
    (LIST_BYTES / SIZES[class]).min(LIST_BLOCKS) as u32
}

unsafe fn system_alloc(layout: Layout) -> *mut u8 {
    unsafe {
        if layout.align() <= ALIGN {
            libc::malloc(layout.size()) as *mut u8
        } else {
            let mut p = null_mut();
            if libc::posix_memalign(&mut p, layout.align(), layout.size()) != 0 {
                return null_mut();
            }
            p as *mut u8
        }
    }
}

unsafe impl GlobalAlloc for ThreadCache {
    #[inline]
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if !small(&layout) {
            return unsafe { system_alloc(layout) };
        }
        let class = class_of(layout.size());
        let cached = CACHE
            .try_with(|c| unsafe {
                let list = &mut (*c.get()).lists[class];
                let p = list.head;
                if !p.is_null() {
                    list.head = *(p as *mut *mut u8);
                    list.len -= 1;
                }
                p
            })
            .unwrap_or(null_mut());
        if !cached.is_null() {
            return cached;
        }
        unsafe { libc::malloc(SIZES[class]) as *mut u8 }
    }

    #[inline]
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if small(&layout) {
            let class = class_of(layout.size());
            let kept = CACHE
                .try_with(|c| unsafe {
                    let list = &mut (*c.get()).lists[class];
                    if list.len >= cap(class) {
                        return false;
                    }
                    *(ptr as *mut *mut u8) = list.head;
                    list.head = ptr;
                    list.len += 1;
                    true
                })
                .unwrap_or(false);
            if kept {
                return;
            }
        }
        unsafe { libc::free(ptr as *mut libc::c_void) }
    }

    #[inline]
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if !small(&layout) && layout.align() <= ALIGN {
            return unsafe { libc::calloc(1, layout.size()) as *mut u8 };
        }
        let p = unsafe { self.alloc(layout) };
        if !p.is_null() {
            unsafe { std::ptr::write_bytes(p, 0, layout.size()) };
        }
        p
    }

    #[inline]
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let new = unsafe { Layout::from_size_align_unchecked(new_size, layout.align()) };
        // Both large: the system's realloc, which may grow in place.
        if !small(&layout) && !small(&new) && layout.align() <= ALIGN {
            return unsafe { libc::realloc(ptr as *mut libc::c_void, new_size) as *mut u8 };
        }
        // Within a class: nothing to do.
        if small(&layout) && small(&new) && class_of(layout.size()) == class_of(new_size) {
            return ptr;
        }
        let p = unsafe { self.alloc(new) };
        if !p.is_null() {
            unsafe {
                std::ptr::copy_nonoverlapping(ptr, p, layout.size().min(new_size));
                self.dealloc(ptr, layout);
            }
        }
        p
    }
}

/// Whether the system's malloc() aligns to `ALIGN`, as this assumes (a
/// test of a few allocations, for a check at start-up).
pub fn system_aligns() -> bool {
    (1..64).all(|n| unsafe {
        let p = libc::malloc(n * 8);
        let ok = (p as usize).is_multiple_of(ALIGN);
        libc::free(p);
        ok
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classes_hold_their_sizes() {
        for size in 1..=MAX_SMALL {
            let c = class_of(size);
            assert!(SIZES[c] >= size, "size {size} class {c} holds {}", SIZES[c]);
            assert!(c == 0 || SIZES[c - 1] < size, "size {size} could be in class {}", c - 1);
        }
        assert_eq!(SIZES[CLASSES - 1], MAX_SMALL);
    }

    /// Every size, grown and shrunk, keeps what it holds, and blocks are
    /// freed by threads that didn't allocate them.
    #[test]
    fn blocks_hold_across_threads() {
        std::thread::scope(|s| {
            for t in 0..8usize {
                s.spawn(move || {
                    let blocks: Vec<(usize, Layout)> = (1..=MAX_SMALL + 600)
                        .step_by(7)
                        .map(|size| unsafe {
                            let layout = Layout::from_size_align(size, 8).unwrap();
                            let p = ThreadCache.alloc_zeroed(layout);
                            assert!(std::slice::from_raw_parts(p, size).iter().all(|&b| b == 0));
                            p.write_bytes(t as u8 + 1, size);
                            let grown = size * 3 / 2;
                            let p = ThreadCache.realloc(p, layout, grown);
                            assert!(std::slice::from_raw_parts(p, size).iter().all(|&b| b == t as u8 + 1));
                            (p as usize, Layout::from_size_align(grown, 8).unwrap())
                        })
                        .collect();
                    std::thread::spawn(move || {
                        for (p, layout) in blocks {
                            unsafe { ThreadCache.dealloc(p as *mut u8, layout) };
                        }
                    })
                    .join()
                    .unwrap();
                });
            }
        });
    }

    /// Threads that end give back what they cached.
    #[test]
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    fn ended_threads_leave_nothing() {
        let layout = Layout::from_size_align(4096, 8).unwrap();
        let fill = move || {
            let blocks: Vec<usize> = (0..LIST_BYTES / 4096).map(|_| unsafe { ThreadCache.alloc(layout) as usize }).collect();
            for p in blocks {
                unsafe { ThreadCache.dealloc(p as *mut u8, layout) };
            }
        };
        let used = || unsafe { libc::mallinfo2() }.uordblks;
        std::thread::spawn(fill).join().unwrap();
        let before = used();
        for _ in 0..200 {
            std::thread::spawn(fill).join().unwrap();
        }
        // 25 MiB, kept.
        assert!(used() < before + (4 << 20), "{} then {}", before, used());
    }
}
