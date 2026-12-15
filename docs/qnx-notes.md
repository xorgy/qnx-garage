# Notes on QNX 8

For whoever writes drivers like these:

- `MAP_PHYS | MAP_ANON` (physically contiguous memory for DMA) needs
  `MAP_SHARED`.
- libpci needs `ThreadCtl(_NTO_TCTL_IO)` on x86, and
  `PCI_CAP_MODULE_DIR=/proc/boot` on mkqnximage images (its capability
  modules, for MSI-X, are there).  MSI-X table entries start masked, the
  function mask notwithstanding (`cap_msix_unmask_irq_entry()`), and the
  PCI server gives all of a device's vectors or none.
- QEMU's legacy INTx interrupts lose edges: poll as well.
- `rcvid_t` is 64 bits wide: an `int` loses replies and unblocks.
- A running executable can't be replaced (copy it after it exits).
- The root of an IFS boot is read only, but filesystems mount at any path
  without a directory there.
- qnx6 gives back a deleted file's blocks at its next snapshot (`sync`).
- `mmap()` of a file reads all of it first: there are no lazy file
  mappings.  `mmap(MAP_FIXED)` costs some 60 us, `mprotect()` 24 (Linux:
  3 and 0.4); reserving address space (`PROT_NONE`, `MAP_LAZY`) is free.
- libc's `malloc()` takes some 50 ns more than glibc's for small blocks
  (a thread cache in front of it brings that to 6); `memcpy()` is as fast
  as glibc's for large copies, some three times as slow for a few KiB.
- OpenSSH 10's `sshd` runs `/usr/libexec/sshd-auth` for each connection,
  which the SDP has but mkqnximage (as of October 2026's SDP) leaves off
  the image: every connection is then reset.  `scripts/build-image.sh`
  adds it.
- toybox's `dd` fills a whole block before it ends: from a device that
  gives records, read with `bs=` one record.
- QNX's own `libvulkan.so.1` corrupts its heap when it's unloaded: keep it
  loaded, even when it can't make an instance.
