# Patched crates

Released crates, each changed only to build and run on QNX 8
(`target_os = "qnx"`), until upstream releases the change. The root
`Cargo.toml` puts them in place of the crates.io releases with
`[patch.crates-io]`. Each is the published package, without its CI
workflows (and libloading's Windows test DLLs).

| crate | release (upstream commit) | change |
|---|---|---|
| `libloading` | 0.8.9 (`f4ec9e702de2`) | `src/os/unix/consts.rs`: QNX 8's `dlopen()` flags (`RTLD_LAZY`, `RTLD_NOW`, `RTLD_GLOBAL`, `RTLD_LOCAL`) are QNX 7's, which libloading has for `target_os = "nto"` alone |
| `memmap2` | 0.9.11 (`7d76ad315738`) | `src/advice.rs`, `src/unix.rs`: QNX has no `madvise()`, only `posix_madvise()` and its `POSIX_MADV_*` advice (which returns its error rather than setting `errno`) |

A patch drops out once a release has the change: remove its line from
`[patch.crates-io]` and the directory.
