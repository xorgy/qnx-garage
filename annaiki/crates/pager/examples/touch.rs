//! Reads a file through the pager at random, from several threads, checking
//! each read against `pread()`, and says how long it took.
//!
//! touch <file> [reads per thread] [threads]   (ANNAIKI_PAGER=MiB: the pool)

use std::os::unix::fs::FileExt;
use std::time::Instant;

fn main() {
    let mut args = std::env::args().skip(1);
    let path = args.next().expect("usage: touch <file> [reads] [threads]");
    let reads: usize = args.next().map_or(20000, |v| v.parse().unwrap());
    let threads: usize = args.next().map_or(4, |v| v.parse().unwrap());
    let file = std::fs::File::open(&path).unwrap();
    let t0 = Instant::now();
    let map = annaiki_pager::FileMap::open(&file).unwrap();
    eprintln!("opened {} MiB in {:.1} ms, paged: {}", map.len() >> 20, t0.elapsed().as_secs_f64() * 1e3, map.is_paged());
    // A quarter of the file kept, to check keeping too.
    let t0 = Instant::now();
    map.keep(map.len() / 4..map.len() / 2);
    eprintln!("kept a quarter in {:.1} ms", t0.elapsed().as_secs_f64() * 1e3);
    let t0 = Instant::now();
    std::thread::scope(|s| {
        for t in 0..threads {
            let (map, file) = (&map, &file);
            s.spawn(move || {
                let mut x = 0x9e3779b97f4a7c15u64 ^ t as u64;
                let mut buf = vec![0u8; 4096];
                for i in 0..reads {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    // Half nearby (locality), half anywhere.
                    let at = if i % 2 == 0 { (x as usize) % map.len() } else { (x as usize % (8 << 20)).min(map.len() - 1) };
                    let n = buf.len().min(map.len() - at);
                    file.read_exact_at(&mut buf[..n], at as u64).unwrap();
                    assert!(map[at..at + n] == buf[..n], "mismatch at {at}");
                }
            });
        }
    });
    let secs = t0.elapsed().as_secs_f64();
    eprintln!("{} reads in {:.1} ms ({:.1} us each)", reads * threads, secs * 1e3, secs * 1e6 / (reads * threads) as f64);
    #[cfg(any(target_os = "linux", target_os = "qnx"))]
    {
        let s = annaiki_pager::stats();
        eprintln!(
            "pager: {} chunks read ({} MiB, {:.1} us each), {} soft, {} evicted, pool {} MiB",
            s.reads,
            s.bytes_read >> 20,
            s.read_ns as f64 / 1e3 / s.reads.max(1) as f64,
            s.soft,
            s.evictions,
            s.pool >> 20
        );
    }
}
