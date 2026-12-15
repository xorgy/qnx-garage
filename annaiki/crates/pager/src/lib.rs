//! Files in memory, read as they're touched.
//!
//! Where `mmap()` pages a file in lazily (Linux, macOS), a file is simply
//! mapped. Where it reads the whole file at once (QNX, which has no lazy
//! file mappings), it's paged here instead, in user space, with a working
//! set of its own size:
//!
//! - The file's length of address space is reserved, inaccessible.
//! - Touching it faults (SIGSEGV), and the handler reads the chunk touched
//!   into a slot of a pool of memory (one anonymous shared memory object),
//!   then maps that slot read-only over the chunk. Other threads touching
//!   the chunk meanwhile wait for it; they never see it half read.
//! - When the pool is full, a clock picks the slot to reuse: each pass
//!   protects a chunk again without unmapping it, so a touch soon after
//!   costs only an `mprotect()` (and marks it used); a chunk not touched
//!   since the last pass is given up.
//!
//! Only the program reads the memory: the kernel, given a pointer into it
//! that isn't resident (as a `write()` buffer, say), fails with `EFAULT`
//! rather than fault it in.
//!
//! `ANNAIKI_PAGER` chooses: `0` (or `off`) maps (whole files, on QNX), a
//! number pages with a pool of that many MiB, anywhere this pager runs
//! (Linux and QNX). The default is to page on QNX, with a pool of
//! [`DEFAULT_POOL_MIB`].
//!
//! On QNX, `ANNAIKI_VBLK` can name a qnx-garage devv-virtio-blk device
//! (`/dev/vblk0`) that the files' filesystem is on (mounted from it through
//! `devb-loopback`): chunks are then read by the device straight into the
//! pool, past io-blk and the filesystem, where the files' extents allow.

use std::fs::File;
use std::io;
use std::ops::Deref;

#[cfg(any(target_os = "linux", target_os = "qnx"))]
mod paged;

#[cfg(any(target_os = "linux", target_os = "qnx"))]
pub use paged::{CHUNK, Stats, stats};

/// The pool's size where paging is the default, MiB.
pub const DEFAULT_POOL_MIB: usize = 256;

/// A file's bytes in memory.
pub struct FileMap(Inner);

enum Inner {
    Mapped(memmap2::Mmap),
    #[cfg(any(target_os = "linux", target_os = "qnx"))]
    Paged(paged::Region),
}

/// The pool to page through, bytes, or None to map files.
pub fn pool_size() -> Option<usize> {
    match std::env::var("ANNAIKI_PAGER").ok().as_deref() {
        Some("0") | Some("off") => None,
        Some(v) => Some(v.parse::<usize>().ok()?.max(1) << 20),
        None if cfg!(target_os = "qnx") => Some(DEFAULT_POOL_MIB << 20),
        None => None,
    }
}

impl FileMap {
    /// The file's bytes, paged or mapped as this system needs.
    pub fn open(file: &File) -> io::Result<Self> {
        #[cfg(any(target_os = "linux", target_os = "qnx"))]
        if let Some(pool) = pool_size() {
            return Ok(Self(Inner::Paged(paged::Region::new(file, pool)?)));
        }
        // SAFETY: the files read are not changed while the program runs.
        Ok(Self(Inner::Mapped(unsafe { memmap2::Mmap::map(file)? })))
    }

    /// Keeps bytes `range` in memory: read now and never given up, where
    /// they're paged; where they're mapped, the system is told they'll be
    /// needed. For what a thread that mustn't wait on reads will touch.
    pub fn keep(&self, range: std::ops::Range<usize>) {
        match &self.0 {
            Inner::Mapped(m) => {
                let end = range.end.min(m.len());
                if range.start < end {
                    let _ = m.advise_range(memmap2::Advice::WillNeed, range.start, end - range.start);
                }
            }
            #[cfg(any(target_os = "linux", target_os = "qnx"))]
            Inner::Paged(r) => {
                if let Err(e) = r.keep(range) {
                    eprintln!("pager: keeping: {e}");
                }
            }
        }
    }

    /// Whether the bytes are paged here (rather than mapped).
    pub fn is_paged(&self) -> bool {
        !matches!(self.0, Inner::Mapped(_))
    }
}

impl Deref for FileMap {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        match &self.0 {
            Inner::Mapped(m) => m,
            #[cfg(any(target_os = "linux", target_os = "qnx"))]
            Inner::Paged(r) => r.bytes(),
        }
    }
}

impl AsRef<[u8]> for FileMap {
    fn as_ref(&self) -> &[u8] {
        self
    }
}
