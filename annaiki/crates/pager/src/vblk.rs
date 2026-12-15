//! Reading chunks straight from the disk into the pool, with qnx-garage's
//! devv-virtio-blk (its include/vblk_qnx.h), past io-blk and the
//! filesystem: a file's extents (DCMD_FSYS_MAP_OFFSET) say where its bytes
//! are on the disk, and DCMD_VBLK_READ has the device write them into the
//! pool, without copies. For a filesystem on devb-loopback on the device
//! (`devb-loopback loopback ro,denyno,fd=/dev/vblk0`: `denyno` lets the
//! pager open the device too), whose offsets are the device's.

use std::ffi::{CString, c_int, c_void};
use std::io;

unsafe extern "C" {
    fn devctl(fd: c_int, dcmd: c_int, data: *mut c_void, nbytes: usize, info: *mut c_int) -> c_int;
    fn shm_create_handle(fd: c_int, pid: libc::pid_t, flags: c_int, handle: *mut u64, options: u32) -> c_int;
}

const DEVDIR_TO: u32 = 0x8000_0000;
const DEVDIR_FROM: u32 = 0x4000_0000;
const fn dcmd(dir: u32, class: u32, cmd: u32, size: usize) -> c_int {
    ((size as u32) << 16).wrapping_add(class << 8).wrapping_add(cmd).wrapping_add(dir) as c_int
}
const DCMD_MISC: u32 = 0x05;
const DCMD_FSYS: u32 = 0x02;

#[repr(C)]
#[derive(Default)]
struct Info {
    sectors: u64,
    block_size: u32,
    queues: u32,
    queue_depth: u32,
    read_only: u32,
    pid: i32,
    pad: u32,
}
#[repr(C)]
struct Attach {
    handle: u64,
    size: u64,
    id: u32,
    pad: u32,
}
#[repr(C)]
struct Read {
    id: u32,
    count: u32,
    offset: u64,
    sector: u64,
}
/// `union fs_blkmap`: in, the file's offset and FS_BMAP_DEVICE; out, the
/// device's offset and how many bytes from there are contiguous.
#[repr(C)]
struct BlkMap {
    offset: i64,
    n: u32,
    pad: u32,
}
const FS_BMAP_DEVICE: u32 = 1;

const DCMD_VBLK_INFO: c_int = dcmd(DEVDIR_FROM, DCMD_MISC, 0x790, size_of::<Info>());
const DCMD_VBLK_ATTACH: c_int = dcmd(DEVDIR_TO | DEVDIR_FROM, DCMD_MISC, 0x791, size_of::<Attach>());
const DCMD_VBLK_READ: c_int = dcmd(DEVDIR_TO, DCMD_MISC, 0x792, size_of::<Read>());
const DCMD_FSYS_MAP_OFFSET: c_int = dcmd(DEVDIR_TO | DEVDIR_FROM, DCMD_FSYS, 21, size_of::<BlkMap>());

const SECTOR: u64 = 512;

/// The device, with the pool attached.
pub struct Device {
    fd: c_int,
    id: u32,
}

/// A run of a file on the device: file offset, device offset, length.
pub type Extent = (u64, u64, u64);

impl Device {
    /// Opens the device and attaches `size` bytes of shared memory `shm`
    /// (mapped at `pool`) to it.
    pub fn open(path: &str, shm: c_int, pool: *mut u8, size: usize) -> io::Result<Self> {
        let path = CString::new(path).map_err(io::Error::other)?;
        let fd = unsafe { libc::open(path.as_ptr(), libc::O_RDONLY | libc::O_CLOEXEC) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let fail = |e: c_int| {
            unsafe { libc::close(fd) };
            Err(io::Error::from_raw_os_error(e))
        };
        let mut info = Info::default();
        let r = unsafe { devctl(fd, DCMD_VBLK_INFO, (&mut info as *mut Info).cast(), size_of::<Info>(), std::ptr::null_mut()) };
        if r != 0 {
            return fail(r);
        }
        // The driver finds the memory's physical pages: they must be there.
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as usize;
        for at in (0..size).step_by(page) {
            unsafe { std::ptr::write_volatile(pool.add(at), 0) };
        }
        let mut handle = 0u64;
        if unsafe { shm_create_handle(shm, info.pid, libc::O_RDWR, &mut handle, 0) } != 0 {
            return fail(io::Error::last_os_error().raw_os_error().unwrap_or(libc::EIO));
        }
        let mut attach = Attach { handle, size: size as u64, id: 0, pad: 0 };
        let r = unsafe { devctl(fd, DCMD_VBLK_ATTACH, (&mut attach as *mut Attach).cast(), size_of::<Attach>(), std::ptr::null_mut()) };
        if r != 0 {
            return fail(r);
        }
        eprintln!(
            "pager: reading through {} ({} queues of {}), straight into the pool",
            path.to_string_lossy(),
            info.queues,
            info.queue_depth
        );
        Ok(Device { fd, id: attach.id })
    }

    /// Reads `len` bytes (rounded up to whole sectors) from `at` on the
    /// device into the pool at `offset`: false if either isn't at a sector,
    /// the device's error if it fails.
    pub fn read(&self, offset: usize, at: u64, len: usize) -> Result<bool, i32> {
        if !at.is_multiple_of(SECTOR) || !(offset as u64).is_multiple_of(SECTOR) {
            return Ok(false);
        }
        let mut args = Read { id: self.id, count: (len as u64).div_ceil(SECTOR) as u32, offset: offset as u64, sector: at / SECTOR };
        match unsafe { devctl(self.fd, DCMD_VBLK_READ, (&mut args as *mut Read).cast(), size_of::<Read>(), std::ptr::null_mut()) } {
            0 => Ok(true),
            e => Err(e),
        }
    }
}

/// Where a file of `len` bytes is on its device, run by run.
pub fn extents(fd: c_int, len: u64) -> io::Result<Box<[Extent]>> {
    let mut out: Vec<Extent> = Vec::new();
    let mut at = 0u64;
    while at < len {
        let mut map = BlkMap { offset: at as i64, n: FS_BMAP_DEVICE, pad: 0 };
        let r = unsafe { devctl(fd, DCMD_FSYS_MAP_OFFSET, (&mut map as *mut BlkMap).cast(), size_of::<BlkMap>(), std::ptr::null_mut()) };
        if r != 0 {
            return Err(io::Error::from_raw_os_error(r));
        }
        if map.n == 0 {
            return Err(io::Error::other("an empty extent"));
        }
        let run = (map.n as u64).min(len - at);
        match out.last_mut() {
            Some(last) if last.0 + last.2 == at && last.1 + last.2 == map.offset as u64 => last.2 += run,
            _ => out.push((at, map.offset as u64, run)),
        }
        at += run;
    }
    Ok(out.into_boxed_slice())
}

/// The extent `at` is in.
pub fn find(extents: &[Extent], at: u64) -> Option<&Extent> {
    let i = extents.partition_point(|e| e.0 + e.2 <= at);
    extents.get(i).filter(|e| e.0 <= at)
}
