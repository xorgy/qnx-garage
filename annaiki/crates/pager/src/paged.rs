//! The pager: see the crate's documentation.
//!
//! Everything the fault handler touches is reached without allocating or
//! taking a lock that code outside the pager holds: the regions through a
//! fixed table, the pool's bookkeeping under a spin lock that's only held
//! around system calls on memory nobody else is reading (never across a
//! read of the file).

use std::cell::UnsafeCell;
use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicU64, AtomicUsize, Ordering::*};
use std::sync::{Mutex, OnceLock};

#[cfg(target_os = "qnx")]
#[path = "vblk.rs"]
mod vblk;

/// What's read at a time: a chunk of the file, at a multiple of this.
pub const CHUNK: usize = 64 << 10;
const MAX_REGIONS: usize = 32;

// A chunk's state: what it is in the low two bits, its slot (if it has one)
// above them.
const ABSENT: u32 = 0;
/// Being read, by the thread that took it from ABSENT.
const LOADING: u32 = 1;
/// Mapped readable.
const HOT: u32 = 2;
/// Mapped, but protected again: to be given up unless touched first.
const COLD: u32 = 3;

/// The "slot" of a chunk kept in memory of its own (see [`Region::keep`]).
const KEPT: u32 = u32::MAX >> 2;

fn state(kind: u32, slot: u32) -> u32 {
    slot << 2 | kind
}

#[cfg(target_os = "qnx")]
const MAP_RESERVE: libc::c_int = 0x80; // MAP_LAZY: no memory until touched
#[cfg(target_os = "linux")]
const MAP_RESERVE: libc::c_int = libc::MAP_NORESERVE;

/// The pager's work so far.
#[derive(Clone, Copy, Debug, Default)]
pub struct Stats {
    /// Chunks read from files.
    pub reads: u64,
    /// Touches of chunks protected again, which were still there.
    pub soft: u64,
    /// Chunks given up for others.
    pub evictions: u64,
    pub bytes_read: u64,
    /// Time spent reading, ns.
    pub read_ns: u64,
    /// Time spent mapping and protecting chunks (system calls), ns.
    pub map_ns: u64,
    /// Bytes kept in memory of their own (outside the pool).
    pub kept: u64,
    /// The pool, bytes.
    pub pool: u64,
}

pub fn stats() -> Stats {
    let Some(p) = PAGER.get() else { return Stats::default() };
    Stats {
        reads: p.reads.load(Relaxed),
        soft: p.soft.load(Relaxed),
        evictions: p.evictions.load(Relaxed),
        bytes_read: p.bytes_read.load(Relaxed),
        read_ns: p.read_ns.load(Relaxed),
        map_ns: p.map_ns.load(Relaxed),
        kept: p.kept.load(Relaxed),
        pool: (p.slot_count * CHUNK) as u64,
    }
}

struct RegionData {
    base: usize,
    len: usize,
    fd: libc::c_int,
    states: Box<[AtomicU32]>,
    /// Where the file is on the device the pager reads from directly.
    #[cfg(target_os = "qnx")]
    extents: Option<Box<[vblk::Extent]>>,
}

impl RegionData {
    /// Where chunk `c` is, and its length in whole pages.
    fn chunk(&self, c: usize, page: usize) -> (usize, usize, usize) {
        let off = c * CHUNK;
        let len = CHUNK.min(self.len - off);
        (self.base + off, len, len.div_ceil(page) * page)
    }
}

/// A file paged in.
pub struct Region {
    data: Box<RegionData>,
    index: usize,
}

const FREE: u64 = u64::MAX;
/// A slot's owner with this is pinned: the clock passes it by.
const PINNED: u64 = 1 << 62;

/// The pool's bookkeeping, under [`Pager::lock`].
struct Slots {
    /// Each slot's chunk: region index << 32 | chunk, or FREE.
    owner: Box<[u64]>,
    free: Vec<u32>,
    hand: usize,
    /// Slots pinned.
    pinned: usize,
}

struct Pager {
    lock: AtomicBool,
    shm: libc::c_int,
    /// All the slots, writable: where chunks are read to.
    pool: usize,
    slot_count: usize,
    page: usize,
    slots: UnsafeCell<Slots>,
    regions: [AtomicPtr<RegionData>; MAX_REGIONS],
    /// Threads looking an address up in `regions`.
    lookups: AtomicUsize,
    /// The last fault that found its chunk readable: where, and how many in
    /// a row were there.
    readable: AtomicUsize,
    readable_again: AtomicU32,
    reads: AtomicU64,
    soft: AtomicU64,
    evictions: AtomicU64,
    bytes_read: AtomicU64,
    read_ns: AtomicU64,
    map_ns: AtomicU64,
    kept: AtomicU64,
    /// ANNAIKI_VBLK: the device to read from directly.
    #[cfg(target_os = "qnx")]
    vblk: Option<vblk::Device>,
    #[cfg(target_os = "qnx")]
    direct_failures: AtomicU64,
}

/// [`Pager::slots`], while [`Pager::lock`] is held: until this is dropped.
struct Held<'a>(&'a Pager);

impl std::ops::Deref for Held<'_> {
    type Target = Slots;
    fn deref(&self) -> &Slots {
        // SAFETY: the lock is held, so nothing else has them.
        unsafe { &*self.0.slots.get() }
    }
}

impl std::ops::DerefMut for Held<'_> {
    fn deref_mut(&mut self) -> &mut Slots {
        // SAFETY: as for deref().
        unsafe { &mut *self.0.slots.get() }
    }
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        self.0.lock.store(false, Release);
    }
}

// SAFETY: `slots` is only touched under `lock`; the rest is atomic or fixed.
unsafe impl Sync for Pager {}
unsafe impl Send for Pager {}

static PAGER: OnceLock<Pager> = OnceLock::new();
static INIT: Mutex<()> = Mutex::new(());

struct OldActions(UnsafeCell<[libc::sigaction; 2]>);
// SAFETY: written once, before the handler is installed.
unsafe impl Sync for OldActions {}
static OLD_ACTIONS: OldActions = OldActions(UnsafeCell::new(unsafe { std::mem::zeroed() }));
const SIGNALS: [libc::c_int; 2] = [libc::SIGSEGV, libc::SIGBUS];

/// A message put together without allocating, as a fault handler must.
struct Message {
    text: [u8; 200],
    len: usize,
}

impl std::fmt::Write for Message {
    /// What doesn't fit is left out.
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let n = s.len().min(self.text.len() - self.len);
        self.text[self.len..self.len + n].copy_from_slice(&s.as_bytes()[..n]);
        self.len += n;
        Ok(())
    }
}

/// Says what went wrong, from a fault handler too.
fn say(what: std::fmt::Arguments) {
    let mut m = Message { text: [0; 200], len: 0 };
    let _ = std::fmt::write(&mut m, format_args!("pager: {what}\n"));
    unsafe { libc::write(2, m.text.as_ptr().cast(), m.len) };
}

/// Says what went wrong and aborts: for what the fault handler can't recover
/// from.
fn die(what: std::fmt::Arguments) -> ! {
    say(what);
    unsafe { libc::abort() }
}

fn set_errno(e: i32) {
    #[cfg(target_os = "linux")]
    unsafe {
        *libc::__errno_location() = e
    };
    #[cfg(target_os = "qnx")]
    unsafe {
        *libc::__get_errno_ptr() = e
    };
}

fn errno() -> i32 {
    io::Error::last_os_error().raw_os_error().unwrap_or(0)
}

/// Waits for another thread: briefly awake, then yielding, then asleep, so
/// that a thread of higher priority can't keep the one it waits for from
/// running.
#[derive(Default)]
struct Wait(u32);

impl Wait {
    fn pause(&mut self) {
        self.0 = self.0.saturating_add(1);
        match self.0 {
            0..64 => std::hint::spin_loop(),
            // (a millisecond or so: longer than most reads)
            64..4096 => unsafe {
                libc::sched_yield();
            },
            _ => sleep_us(100),
        }
    }
}

fn sleep_us(us: i64) {
    let t = libc::timespec { tv_sec: us / 1_000_000, tv_nsec: us % 1_000_000 * 1000 };
    unsafe { libc::nanosleep(&t, std::ptr::null_mut()) };
}

/// How often a failure that may pass (memory short, a device's error) is
/// tried again, over about two seconds in all.
const TRIES: u32 = 10;

/// Reads all of `dst` from `fd` at `at`, or gives the file's error (`0` for
/// a file that ends before it).
fn read_all(fd: libc::c_int, dst: *mut u8, len: usize, at: usize) -> Result<(), i32> {
    let (mut done, mut tries) = (0, 0);
    while done < len {
        let n = unsafe { libc::pread(fd, dst.add(done).cast(), (len - done).min(8 << 20), (at + done) as libc::off_t) };
        if n > 0 {
            done += n as usize;
            continue;
        }
        let e = if n == 0 { 0 } else { errno() };
        if e == libc::EINTR {
            continue;
        }
        tries += 1;
        if n == 0 || tries == TRIES {
            return Err(e);
        }
        say(format_args!("reading {} bytes at {} failed (errno {e}); trying again", len - done, at + done));
        sleep_us(2000 << tries);
    }
    Ok(())
}

fn die_reading(r: &RegionData, at: usize, e: i32) -> ! {
    if e == 0 {
        die(format_args!("a file of {} bytes when opened now ends before {at}", r.len))
    }
    die(format_args!("reading a file of {} bytes at {at} failed (errno {e})", r.len))
}

/// Maps `len` bytes of `shm` from `from` readable at `at`.
fn map_at(at: usize, len: usize, shm: libc::c_int, from: usize) {
    for tries in 1.. {
        let m = unsafe { libc::mmap(at as *mut _, len, libc::PROT_READ, libc::MAP_SHARED | libc::MAP_FIXED, shm, from as libc::off_t) };
        if m != libc::MAP_FAILED {
            return;
        }
        let e = errno();
        if tries == TRIES {
            die(format_args!("mapping {len} bytes read failed (errno {e})"));
        }
        say(format_args!("mapping {len} bytes read failed (errno {e}); trying again"));
        sleep_us(2000 << tries);
    }
}

fn protect(at: usize, len: usize, prot: libc::c_int) -> bool {
    unsafe { libc::mprotect(at as *mut _, len, prot) == 0 }
}

/// An anonymous shared memory object of `size` bytes.
fn anon_shm(size: usize) -> io::Result<libc::c_int> {
    unsafe {
        #[cfg(target_os = "linux")]
        let shm = libc::memfd_create(c"annaiki-pager".as_ptr(), libc::MFD_CLOEXEC);
        #[cfg(target_os = "qnx")]
        let shm = libc::shm_open(libc::SHM_ANON, libc::O_RDWR | libc::O_CREAT | libc::O_CLOEXEC, 0o600);
        if shm < 0 {
            return Err(io::Error::last_os_error());
        }
        if libc::ftruncate(shm, size as libc::off_t) != 0 {
            let e = io::Error::last_os_error();
            libc::close(shm);
            return Err(e);
        }
        Ok(shm)
    }
}

fn now_ns() -> u64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t) };
    t.tv_sec as u64 * 1_000_000_000 + t.tv_nsec as u64
}

impl Pager {
    fn new(pool: usize) -> io::Result<Self> {
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as usize;
        assert!(CHUNK.is_multiple_of(page));
        let slot_count = (pool / CHUNK).max(64);
        let size = slot_count * CHUNK;
        let shm = anon_shm(size)?;
        unsafe {
            let pool = libc::mmap(std::ptr::null_mut(), size, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, shm, 0);
            if pool == libc::MAP_FAILED {
                return Err(io::Error::last_os_error());
            }
            #[cfg(target_os = "qnx")]
            let vblk = std::env::var("ANNAIKI_VBLK").ok().and_then(|path| {
                vblk::Device::open(&path, shm, pool.cast(), size)
                    .map_err(|e| eprintln!("pager: {path}: {e}; reading files instead"))
                    .ok()
            });
            Ok(Pager {
                #[cfg(target_os = "qnx")]
                vblk,
                #[cfg(target_os = "qnx")]
                direct_failures: AtomicU64::new(0),
                lock: AtomicBool::new(false),
                shm,
                pool: pool as usize,
                slot_count,
                page,
                slots: UnsafeCell::new(Slots {
                    owner: vec![FREE; slot_count].into_boxed_slice(),
                    free: (0..slot_count as u32).rev().collect(),
                    hand: 0,
                    pinned: 0,
                }),
                regions: [const { AtomicPtr::new(std::ptr::null_mut()) }; MAX_REGIONS],
                lookups: AtomicUsize::new(0),
                readable: AtomicUsize::new(0),
                readable_again: AtomicU32::new(0),
                reads: AtomicU64::new(0),
                soft: AtomicU64::new(0),
                evictions: AtomicU64::new(0),
                bytes_read: AtomicU64::new(0),
                read_ns: AtomicU64::new(0),
                map_ns: AtomicU64::new(0),
                kept: AtomicU64::new(0),
            })
        }
    }

    fn get(pool: usize) -> io::Result<&'static Pager> {
        if let Some(p) = PAGER.get() {
            return Ok(p);
        }
        let _guard = INIT.lock().unwrap();
        if let Some(p) = PAGER.get() {
            return Ok(p);
        }
        let p = Pager::new(pool)?;
        let p = PAGER.get_or_init(|| p);
        unsafe { install_handler() };
        Ok(p)
    }

    fn lock(&self) -> Held<'_> {
        let mut wait = Wait::default();
        while self.lock.compare_exchange_weak(false, true, Acquire, Relaxed).is_err() {
            wait.pause();
        }
        Held(self)
    }

    fn region_at(&self, addr: usize) -> Option<(usize, &RegionData)> {
        // (counted, as another region may be dropped meanwhile; the one
        // `addr` is in can't be, with a thread reading it)
        self.lookups.fetch_add(1, SeqCst);
        let found = self.regions.iter().enumerate().find_map(|(i, r)| {
            let r = r.load(SeqCst);
            // SAFETY: a region taken from the table exists until no thread
            // is looking.
            let r = unsafe { r.as_ref()? };
            (addr >= r.base && addr < r.base + r.len).then_some((i, r))
        });
        self.lookups.fetch_sub(1, SeqCst);
        found
    }

    /// Whether a fault at `addr`, whose chunk is readable, is a read that
    /// another thread made so meanwhile. Again and again at one address, it's
    /// a write (or memory no longer mapped), which no reading helps.
    fn was_made_readable(&self, addr: usize) -> bool {
        if self.readable.swap(addr, Relaxed) != addr {
            self.readable_again.store(0, Relaxed);
            return true;
        }
        self.readable_again.fetch_add(1, Relaxed) < 10_000
    }

    /// Makes the memory at `addr` readable, if it's paged here.
    fn fault(&self, addr: usize) -> bool {
        let Some((ri, r)) = self.region_at(addr) else { return false };
        let c = (addr - r.base) / CHUNK;
        let mut wait = Wait::default();
        loop {
            let s = r.states[c].load(Acquire);
            match s & 3 {
                ABSENT => {
                    if r.states[c].compare_exchange(ABSENT, LOADING, AcqRel, Acquire).is_ok() {
                        self.load(ri, r, c);
                        return true;
                    }
                }
                LOADING => wait.pause(),
                HOT => return self.was_made_readable(addr),
                _ => {
                    // COLD: still there; it's used, so readable again.
                    let held = self.lock();
                    if r.states[c].load(Relaxed) == s {
                        let (at, _, len) = r.chunk(c, self.page);
                        let t = now_ns();
                        if !protect(at, len, libc::PROT_READ) {
                            // Mapped anew, it's readable too.
                            map_at(at, len, self.shm, (s >> 2) as usize * CHUNK);
                        }
                        self.map_ns.fetch_add(now_ns() - t, Relaxed);
                        r.states[c].store(state(HOT, s >> 2), Release);
                        self.soft.fetch_add(1, Relaxed);
                        self.readable_again.store(0, Relaxed);
                    }
                    drop(held);
                    if r.states[c].load(Acquire) & 3 == HOT {
                        return true;
                    }
                }
            }
        }
    }

    /// Reads chunk `c` of region `ri` (in LOADING) into a slot and maps it.
    fn load(&self, ri: usize, r: &RegionData, c: usize) {
        let mut wait = Wait::default();
        let began = now_ns();
        let (mut slots, slot) = loop {
            let mut slots = self.lock();
            if let Some(slot) = self.take_slot(&mut slots) {
                break (slots, slot);
            }
            // Every slot is being read into (more threads fault than there
            // are slots), or pinned: one read is soon done.
            let pinned = slots.pinned;
            drop(slots);
            if now_ns() - began > 10_000_000_000 {
                die(format_args!("none of {} slots came free to read into ({pinned} pinned)", self.slot_count));
            }
            wait.pause();
        };
        slots.owner[slot as usize] = (ri as u64) << 32 | c as u64;
        r.states[c].store(state(LOADING, slot), Release);
        drop(slots);

        let (at, want, len) = r.chunk(c, self.page);
        let dst = self.pool + slot as usize * CHUNK;
        let t0 = now_ns();
        #[cfg(target_os = "qnx")]
        let direct = self.read_direct(r, c, slot, want);
        #[cfg(not(target_os = "qnx"))]
        let direct = false;
        if !direct && let Err(e) = read_all(r.fd, dst as *mut u8, want, c * CHUNK) {
            die_reading(r, c * CHUNK, e);
        }
        // The rest of the last page, past the file's end.
        unsafe { std::ptr::write_bytes((dst + want) as *mut u8, 0, len - want) };
        self.readable_again.store(0, Relaxed);
        self.read_ns.fetch_add(now_ns() - t0, Relaxed);
        self.reads.fetch_add(1, Relaxed);
        self.bytes_read.fetch_add(want as u64, Relaxed);
        let t1 = now_ns();
        map_at(at, len, self.shm, slot as usize * CHUNK);
        self.map_ns.fetch_add(now_ns() - t1, Relaxed);
        r.states[c].store(state(HOT, slot), Release);
    }

    /// Reads chunk `c` (`want` bytes) into `slot` from the device, if the
    /// pager reads the region from one.
    #[cfg(target_os = "qnx")]
    fn read_direct(&self, r: &RegionData, c: usize, slot: u32, want: usize) -> bool {
        let (Some(dev), Some(extents)) = (&self.vblk, &r.extents) else { return false };
        let mut done = 0;
        while done < want {
            let at = (c * CHUNK + done) as u64;
            let Some(&(start, on_device, len)) = vblk::find(extents, at) else { return false };
            let piece = ((start + len - at) as usize).min(want - done);
            // A piece that isn't whole sectors ends the file (or the next
            // isn't at a sector, and the file is read instead).
            match dev.read(slot as usize * CHUNK + done, on_device + (at - start), piece) {
                Ok(true) => {}
                Ok(false) => return false,
                Err(e) => {
                    let n = self.direct_failures.fetch_add(1, Relaxed) + 1;
                    if n.is_power_of_two() {
                        say(format_args!("the disk failed to read {piece} bytes at {} (errno {e}, {n} times so far); reading the file", on_device + (at - start)));
                    }
                    return false;
                }
            }
            done += piece;
        }
        true
    }

    /// A slot to read into: a free one, else the clock's (under the lock).
    ///
    /// The clock protects the chunks it passes that are in use, to see if
    /// they're touched again before it comes round, and takes the first one
    /// that wasn't. Protecting is a system call (tens of microseconds on
    /// QNX), and the lock is held meanwhile: when all are in use a pass could
    /// take every slot's (a tenth of a second, for a 256 MiB pool), with
    /// every thread that faults waiting. So a pass protects `PASS_PROTECTS` at
    /// most, then takes the next chunk in use outright (an approximation of
    /// the least recently used, still).
    /// None if every slot is being read into or pinned.
    fn take_slot(&self, slots: &mut Slots) -> Option<u32> {
        const PASS_PROTECTS: u32 = 16;
        if let Some(s) = slots.free.pop() {
            return Some(s);
        }
        let mut protects = 0;
        for _ in 0..3 * self.slot_count {
            let s = slots.hand;
            slots.hand = (s + 1) % self.slot_count;
            let owner = slots.owner[s];
            if owner & PINNED != 0 {
                continue;
            }
            // SAFETY: a slot's owner region is in the table.
            let Some(r) = (unsafe { self.regions[(owner >> 32) as usize].load(Acquire).as_ref() }) else { continue };
            let c = (owner & !PINNED) as u32 as usize;
            let st = r.states[c].load(Acquire);
            match st & 3 {
                HOT => {
                    let (at, _, len) = r.chunk(c, self.page);
                    let evict = protects == PASS_PROTECTS;
                    // COLD before it's protected, for a thread that touches
                    // it then (it waits for the lock to make it HOT again,
                    // where HOT it would fault again and again); ABSENT only
                    // after, or one could map it anew before this protects
                    // it.
                    r.states[c].store(state(COLD, s as u32), Release);
                    let t = now_ns();
                    let protected = protect(at, len, libc::PROT_NONE);
                    self.map_ns.fetch_add(now_ns() - t, Relaxed);
                    if !protected {
                        // Still readable: given up, it would show what's read
                        // into the slot next.
                        r.states[c].store(state(HOT, s as u32), Release);
                        continue;
                    }
                    if evict {
                        r.states[c].store(ABSENT, Release);
                        self.evictions.fetch_add(1, Relaxed);
                        return Some(s as u32);
                    }
                    protects += 1;
                }
                COLD => {
                    // Its mapping stays, inaccessible: touched, it reads anew.
                    r.states[c].store(ABSENT, Release);
                    self.evictions.fetch_add(1, Relaxed);
                    return Some(s as u32);
                }
                _ => {}
            }
        }
        None
    }
}

unsafe fn install_handler() {
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = on_fault as *const () as libc::sighandler_t;
        sa.sa_flags = libc::SA_SIGINFO | libc::SA_ONSTACK;
        libc::sigemptyset(&mut sa.sa_mask);
        let old = &mut *OLD_ACTIONS.0.get();
        for (i, &sig) in SIGNALS.iter().enumerate() {
            libc::sigaction(sig, &sa, &mut old[i]);
        }
    }
}

extern "C" fn on_fault(sig: libc::c_int, info: *mut libc::siginfo_t, ctx: *mut libc::c_void) {
    let addr = unsafe { (*info).si_addr() } as usize;
    if let Some(p) = PAGER.get() {
        // The thread may have yet to look at a failed call's errno.
        let e = errno();
        if p.fault(addr) {
            set_errno(e);
            return;
        }
        set_errno(e);
    }
    // Not ours: whoever handled it before, or the default (the fault
    // happens again, and is fatal).
    unsafe {
        let old = &(*OLD_ACTIONS.0.get())[SIGNALS.iter().position(|&s| s == sig).unwrap_or(0)];
        match old.sa_sigaction {
            libc::SIG_DFL | libc::SIG_IGN => {
                libc::sigaction(sig, old, std::ptr::null_mut());
            }
            h if old.sa_flags & libc::SA_SIGINFO != 0 => {
                let h: extern "C" fn(libc::c_int, *mut libc::siginfo_t, *mut libc::c_void) = std::mem::transmute(h);
                h(sig, info, ctx);
            }
            h => {
                let h: extern "C" fn(libc::c_int) = std::mem::transmute(h);
                h(sig);
            }
        }
    }
}

impl Region {
    pub fn new(file: &File, pool: usize) -> io::Result<Self> {
        let p = Pager::get(pool)?;
        let len = file.metadata()?.len() as usize;
        let reserve = len.div_ceil(p.page).max(1) * p.page;
        unsafe {
            let base = libc::mmap(
                std::ptr::null_mut(),
                reserve,
                libc::PROT_NONE,
                libc::MAP_PRIVATE | libc::MAP_ANON | MAP_RESERVE,
                -1,
                0,
            );
            if base == libc::MAP_FAILED {
                return Err(io::Error::last_os_error());
            }
            let fd = libc::fcntl(file.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0);
            if fd < 0 {
                let e = io::Error::last_os_error();
                libc::munmap(base, reserve);
                return Err(e);
            }
            #[cfg(target_os = "qnx")]
            let extents = p.vblk.as_ref().and_then(|_| {
                vblk::extents(fd, len as u64).map_err(|e| eprintln!("pager: no extents ({e}); reading the file")).ok()
            });
            let data = Box::new(RegionData {
                base: base as usize,
                len,
                fd,
                states: (0..len.div_ceil(CHUNK)).map(|_| AtomicU32::new(ABSENT)).collect(),
                #[cfg(target_os = "qnx")]
                extents,
            });
            let ptr = &*data as *const RegionData as *mut RegionData;
            let Some(index) = p
                .regions
                .iter()
                .position(|r| r.compare_exchange(std::ptr::null_mut(), ptr, AcqRel, Relaxed).is_ok())
            else {
                libc::munmap(base, reserve);
                libc::close(fd);
                return Err(io::Error::other(format!("pager: more than {MAX_REGIONS} files open")));
            };
            Ok(Region { data, index })
        }
    }

    /// Keeps bytes `range` of the file in memory for good (the chunks it's
    /// in): those not yet read are read now, in large reads, into memory of
    /// their own; those in the pool stay there, pinned (half of it at most:
    /// past that they're not kept, and it's an error). For what a thread that
    /// mustn't wait on reads (a frame's) will touch.
    pub fn keep(&self, range: std::ops::Range<usize>) -> io::Result<()> {
        let p = PAGER.get().unwrap();
        let r = &*self.data;
        let end = range.end.min(r.len);
        if range.start >= end {
            return Ok(());
        }
        let (c0, c1) = (range.start / CHUNK, end.div_ceil(CHUNK));
        // Claim the chunks not read (others touching them wait), and pin
        // those in slots.
        let mut claimed = vec![false; c1 - c0];
        let mut unpinned = 0;
        let mut wait = Wait::default();
        for c in c0..c1 {
            loop {
                let st = r.states[c].load(Acquire);
                match st & 3 {
                    ABSENT => {
                        if r.states[c].compare_exchange(ABSENT, state(LOADING, KEPT), AcqRel, Acquire).is_ok() {
                            claimed[c - c0] = true;
                            break;
                        }
                    }
                    LOADING => wait.pause(),
                    _ if st >> 2 == KEPT => break,
                    _ => {
                        let mut slots = p.lock();
                        if r.states[c].load(Relaxed) == st {
                            let slot = (st >> 2) as usize;
                            if slots.owner[slot] & PINNED == 0 {
                                if slots.pinned >= p.slot_count / 2 {
                                    unpinned += 1;
                                    break;
                                }
                                slots.owner[slot] |= PINNED;
                                slots.pinned += 1;
                            }
                            if st & 3 == COLD {
                                let (at, _, len) = r.chunk(c, p.page);
                                if !protect(at, len, libc::PROT_READ) {
                                    map_at(at, len, p.shm, slot * CHUNK);
                                }
                                r.states[c].store(state(HOT, st >> 2), Release);
                            }
                            break;
                        }
                    }
                }
            }
        }
        // Read the claimed runs.
        let mut c = c0;
        while c < c1 {
            if !claimed[c - c0] {
                c += 1;
                continue;
            }
            let start = c;
            while c < c1 && claimed[c - c0] {
                c += 1;
            }
            let off = start * CHUNK;
            let want = (c * CHUNK).min(r.len) - off;
            let len = want.div_ceil(p.page) * p.page;
            let t0 = now_ns();
            // Read into memory of its own where nothing else looks, then
            // mapped in place: mapped there before it's read, it would be
            // readable half read, where a thread touching it must fault and
            // wait. (It replaces any mapping there, as of an evicted chunk's
            // slot, since reused.)
            let kept = anon_shm(len).and_then(|shm| unsafe {
                let buf = libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, shm, 0);
                if buf == libc::MAP_FAILED {
                    let e = io::Error::last_os_error();
                    libc::close(shm);
                    return Err(e);
                }
                if let Err(e) = read_all(r.fd, buf.cast(), want, off) {
                    die_reading(r, off, e);
                }
                libc::munmap(buf, len);
                map_at(r.base + off, len, shm, 0);
                libc::close(shm);
                Ok(())
            });
            if let Err(e) = kept {
                // No memory to keep them in: they're paged as others are.
                for k in (start..c1).filter(|k| claimed[k - c0]) {
                    r.states[k].store(ABSENT, Release);
                }
                return Err(e);
            }
            p.read_ns.fetch_add(now_ns() - t0, Relaxed);
            p.bytes_read.fetch_add(want as u64, Relaxed);
            p.kept.fetch_add(want as u64, Relaxed);
            for k in start..c {
                r.states[k].store(state(HOT, KEPT), Release);
            }
        }
        if unpinned > 0 {
            return Err(io::Error::other(format!("{unpinned} chunks not kept: half the pool ({} MiB) is", (p.slot_count * CHUNK / 2) >> 20)));
        }
        Ok(())
    }

    pub fn bytes(&self) -> &[u8] {
        // SAFETY: the region is reserved for the file's length, and reads
        // of it fault the file in.
        unsafe { std::slice::from_raw_parts(self.data.base as *const u8, self.data.len) }
    }
}

impl Drop for Region {
    fn drop(&mut self) {
        let p = PAGER.get().unwrap();
        let mut slots = p.lock();
        for s in 0..p.slot_count {
            if slots.owner[s] != FREE && ((slots.owner[s] & !PINNED) >> 32) as usize == self.index {
                if slots.owner[s] & PINNED != 0 {
                    slots.pinned -= 1;
                }
                slots.owner[s] = FREE;
                slots.free.push(s as u32);
            }
        }
        p.regions[self.index].store(std::ptr::null_mut(), SeqCst);
        drop(slots);
        // A thread that faulted in another region may be passing this one.
        let mut wait = Wait::default();
        while p.lookups.load(SeqCst) != 0 {
            wait.pause();
        }
        let reserve = self.data.len.div_ceil(p.page).max(1) * p.page;
        unsafe {
            libc::munmap(self.data.base as *mut _, reserve);
            libc::close(self.data.fd);
        }
    }
}
