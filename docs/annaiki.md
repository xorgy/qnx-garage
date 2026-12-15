# Building and running annaiki

[annaiki](../annaiki/) is the map renderer and navigator that the image shows.
Its whole source is here, in `annaiki/`, and nothing needs to be fetched
beside it but the Rust crates that its `Cargo.lock` names, which cargo gets
from crates.io.  It builds for QNX 8 (x86_64), and for Linux.

The map in [`maps/`](../maps/) is enough to run it.

## For QNX 8

It's one part of `scripts/build-guest.sh`, so the [README](../README.md)'s
quick start has built it already.  By itself:

```sh
rustup toolchain install nightly-2026-10-30 --component rust-src   # once
source ~/qnx800/qnxsdp-env.sh                                      # your SDP
scripts/build-guest.sh annaiki
```

It takes a minute or so, and leaves the program and its fonts in
`work/annaiki/qnx/stage/`.  Then either make an image with it, which starts it
at boot (the README's other builds must be done, too: QEMU, the drivers, Mesa and the
loader):

```sh
scripts/build-image.sh && scripts/run.sh
```

or, with such an image running, replace the one there and start it again:

```sh
export QNX_SSH_KEY=$PWD/work/id_ed25519
vm/deploy-annaiki.sh                                 # as the image runs it
vm/deploy-annaiki.sh --scale 2 --theme night         # or with other options
scripts/run.sh ssh cat /data/garage/log/annaiki.log  # what it says
```

What it needs:

- the SDP's `qcc`, for the C in one of its crates (zstd), and to link;
- the Rust nightly above: QNX 8 (`x86_64-pc-qnx`) has no prebuilt standard
  library, so it's built along, from `rust-src`.  `ANNAIKI_QNX_TOOLCHAIN`
  names another;
- `glslc` (shaderc), for its shaders;
- git, Meson, Ninja, make and Python 3, which `scripts/build-guest.sh` checks
  for whatever it builds;
- Noto Sans on the build machine, found with `fc-list`: QNX has no font
  service, so the fonts go with the program.  `ANNAIKI_QNX_FONTS` lists other
  files, the interface's first.

`scripts/build-guest.sh` runs `annaiki/qnx/build.sh`, which works alone too, with
`ANNAIKI_QNX_TOOLCHAIN=nightly-2026-10-30` set (else it takes rustup's
`nightly`); what it builds then goes to `annaiki/target/qnx/stage/`.

### Options

On the image, `ANNAIKI_ARGS` sets them (default `--scale 1.5`), and a
different map can take the place of `maps/`'s:

```sh
ANNAIKI_ARGS="--scale 1.5 --theme night" scripts/build-image.sh ~/maps/area.akt
```

The map's files (`.akt`, `.akr`, `.aks`) must fit, uncompressed, in the
image's data partition of 512 MB, with the rest.  Larger ones go on a data
disk (`annaiki/qnx/mkdata.sh`, `annaiki/qnx/run.sh`).

A simulated drive with guidance, on the map here:

```sh
vm/deploy-annaiki.sh --scale 1.5 --route-from -84.5592,43.0011 \
  --route-to -84.569,42.842 --drive-route --follow --drive-at 14
```

For a real position, have it ask a `gpsd` on the build machine, which the
guest sees at 10.0.2.2: `--gpsd 10.0.2.2:2947`.

[`annaiki/README.md`](../annaiki/README.md) has the options, the controls,
and how it all works; run without arguments, annaiki lists every option.

### Where the port is

| | |
|---|---|
| `annaiki/qnx/` | building, and running from a data disk (for maps too large for the image) |
| `annaiki/crates/viewer/src/qnx*.rs` | the QNX Screen window and its input; the display and input devices without Screen |
| `annaiki/crates/pager/` | files paged in user space: QNX's `mmap()` reads a whole file |
| `annaiki/crates/tcache/` | a thread cache in front of QNX's `malloc()` |
| `annaiki/patches/` | libloading and memmap2, with QNX 8 support |

## For Linux

Useful for working on the application itself.  It wants a Wayland compositor
and Vulkan 1.3.  Besides a stable Rust (1.99 is tested; `rustup` has it) and a
C compiler:

- Arch: `clang fontconfig libpipewire libxkbcommon pkgconf shaderc wayland zstd`
- Debian, Ubuntu: `clang libfontconfig-dev libpipewire-0.3-dev
  libwayland-dev libxkbcommon-dev pkg-config glslc zstd`

```sh
zstd -d maps/stjohns.ak?.zst        # (they're compressed in the repository)
cd annaiki
cargo run --release -p annaiki -- ../maps/stjohns.akt
```

or a picture, with no window:

```sh
cargo run --release -p annaiki -- ../maps/stjohns.akt --size 1280x800 --screenshot map.png
```

The tests draw small maps of their own, and skip those that need a whole
state's data.  They take some ten minutes, with the build:

```sh
cargo test --release --workspace
```

Spoken directions and voice search (Linux only) need models that aren't here;
without them, annaiki says so and goes on.

## Other maps

[`maps/README.md`](../maps/README.md) says how to make them from OpenStreetMap
data.
