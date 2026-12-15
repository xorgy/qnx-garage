//! The pager against files it can't hold: what's read is the file's, whoever
//! reads it and whatever else is opened, kept and dropped meanwhile; and what
//! it can't read ends the program with a message, not a hang.
#![cfg(any(target_os = "linux", target_os = "qnx"))]

use annaiki_pager::{CHUNK, FileMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

/// A pool of 4 MiB, the least.
fn small_pool() {
    static SET: std::sync::Once = std::sync::Once::new();
    SET.call_once(|| unsafe { std::env::set_var("ANNAIKI_PAGER", "4") });
}

fn byte(seed: u64, at: usize) -> u8 {
    ((at as u64 / 8).wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ seed).to_le_bytes()[at % 8]
}

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str, seed: u64, len: usize) -> Self {
        let path = std::env::temp_dir().join(format!("annaiki-pager-{}-{name}", std::process::id()));
        std::fs::write(&path, (0..len).map(|i| byte(seed, i)).collect::<Vec<_>>()).unwrap();
        Temp(path)
    }

    fn map(&self) -> FileMap {
        FileMap::open(&std::fs::File::open(&self.0).unwrap()).unwrap()
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn read_at_random(map: &FileMap, seed: u64, thread: u64, reads: usize) {
    let mut x = 0x9e37_79b9_7f4a_7c15 ^ thread;
    for _ in 0..reads {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        let at = x as usize % map.len();
        for at in [at, (at + 300).min(map.len() - 1)] {
            assert_eq!(map[at], byte(seed, at), "at {at}");
        }
    }
}

/// More threads than fit comfortably, over four times the pool, as chunks are
/// kept and other files opened and dropped.
#[test]
fn reads_are_the_files() {
    small_pool();
    let big = Temp::new("big", 1, (16 << 20) + 1234);
    let small = Temp::new("small", 2, 3 * CHUNK + 7);
    let map = big.map();
    let done = AtomicBool::new(false);
    std::thread::scope(|s| {
        let readers: Vec<_> = (0..16)
            .map(|t| {
                let map = &map;
                s.spawn(move || read_at_random(map, 1, t, 20_000))
            })
            .collect();
        s.spawn(|| {
            while !done.load(Ordering::Relaxed) {
                let m = small.map();
                read_at_random(&m, 2, 99, 20);
            }
        });
        // Past half the pool what's there already isn't pinned: an error
        // said, and no reader starved.
        map.keep(0..8 << 20);
        for r in readers {
            r.join().unwrap();
        }
        done.store(true, Ordering::Relaxed);
    });
    assert_eq!(map[map.len() - 1], byte(1, map.len() - 1));
}

#[test]
fn an_empty_file() {
    small_pool();
    let file = Temp::new("empty", 0, 0);
    let map = file.map();
    map.keep(0..10);
    assert!(map.is_empty());
}

/// Runs a test of this program that's to die; its signal and what it said.
fn dies(test: &str) -> (i32, String) {
    use std::os::unix::process::ExitStatusExt;
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture", "--ignored"])
        .output()
        .unwrap();
    (out.status.signal().unwrap_or(0), String::from_utf8_lossy(&out.stderr).into_owned())
}

#[test]
fn a_file_cut_short_is_said() {
    let (signal, said) = dies("dies_reading_a_file_cut_short");
    assert_eq!(signal, libc::SIGABRT, "{said}");
    assert!(said.contains("now ends before"), "{said}");
}

#[test]
#[ignore = "dies, as a_file_cut_short_is_said() checks"]
fn dies_reading_a_file_cut_short() {
    small_pool();
    let file = Temp::new("cut", 3, 4 * CHUNK);
    let map = file.map();
    std::fs::File::options().write(true).open(&file.0).unwrap().set_len(CHUNK as u64).unwrap();
    let _ = std::fs::remove_file(&file.0);
    std::hint::black_box(map[3 * CHUNK]);
}

#[test]
fn a_write_is_a_crash_not_a_hang() {
    assert_eq!(dies("dies_writing").0, libc::SIGSEGV);
}

#[test]
#[ignore = "dies, as a_write_is_a_crash_not_a_hang() checks"]
fn dies_writing() {
    small_pool();
    let file = Temp::new("write", 4, CHUNK);
    let map = file.map();
    let _ = std::fs::remove_file(&file.0);
    // SAFETY: none: it's to fault.
    unsafe { map.as_ptr().cast_mut().write_volatile(1) };
}
