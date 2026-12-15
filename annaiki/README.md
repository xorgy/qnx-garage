# annaiki

A map renderer for in-vehicle displays: Vulkan on Wayland (and on macOS
through MoltenVK, and QNX 8), shaped around unified-memory GPUs, paced just
in time so frames are never late.

## Running

```sh
# 1. PBF → resolved OSM (ways carry their coordinates; mmap-able POD tables)
cargo run --release -p annaiki-tilegen -- ingest ~/Downloads/osm-proc/us-midwest-261007.osm.pbf \
    ~/Downloads/osm-proc/stjohns.rosm --bbox=-84.95,42.62,-84.25,43.20
#    or a region of the planet, cut to its polygon (Geofabrik's .poly files):
aws s3 cp --no-sign-request s3://osm-planet-us-west-2/planet/pbf/2026/planet-261012.osm.pbf ~/Downloads/osm-proc/
#    brought up to the hour by replication (python-osmium; later runs need only the file,
#    whose header records the server; exit status 1 means more remains)
pyosmium-up-to-date -v -s 4096 --server https://osm-planet-us-west-2.s3.amazonaws.com/planet/replication/hour \
    -o ~/Downloads/osm-proc/planet.osm.pbf ~/Downloads/osm-proc/planet-261012.osm.pbf
pyosmium-up-to-date -v -s 4096 ~/Downloads/osm-proc/planet.osm.pbf
#    Japan, the same way, to Geofabrik's japan.poly:
#      ingest ~/Downloads/osm-proc/planet.osm.pbf ~/Downloads/osm-proc/japan.rosm --poly japan.poly
cargo run --release -p annaiki-tilegen -- ingest ~/Downloads/osm-proc/planet.osm.pbf \
    ~/Downloads/osm-proc/north-america.rosm --poly ~/Downloads/osm-proc/north-america.poly

# 2. Resolved OSM → tile archive (geometry, labels, glyph atlas in one file)
cargo run --release -p annaiki-tilegen -- build ~/Downloads/osm-proc/stjohns.rosm ~/Downloads/osm-proc/stjohns.akt

# 3. Resolved OSM → routing file, beside the archive (the viewer finds it there)
cargo run --release -p annaiki-tilegen -- route ~/Downloads/osm-proc/stjohns.rosm ~/Downloads/osm-proc/stjohns.akr
cargo run --release -p annaiki-route --bin akr -- route ~/Downloads/osm-proc/stjohns.akr -84.56,43.00 -84.55,42.73
cargo run --release -p annaiki-route --bin akr -- check ~/Downloads/osm-proc/stjohns.akr 500  # overlay vs plain search

# 3b. Resolved OSM and routing file → search file, beside the routing file
cargo run --release -p annaiki-tilegen -- search ~/Downloads/osm-proc/stjohns.rosm ~/Downloads/osm-proc/stjohns.akr ~/Downloads/osm-proc/stjohns.aks
cargo run --release -p annaiki-search --bin aks -- find ~/Downloads/osm-proc/stjohns.aks "gas" --near=-84.5592,43.0011
cargo run --release -p annaiki-search --bin aks -- find ~/Downloads/osm-proc/stjohns.aks "coffee" --route -84.56,43.00 -84.55,42.73
cargo run --release -p annaiki-search --bin aks -- eval ~/Downloads/osm-proc/stjohns.aks 200  # finds its own addresses and places

# 4. View (defaults to St Johns, MI)
cargo run --release -p annaiki -- ~/Downloads/osm-proc/stjohns.akt
cargo run --release -p annaiki -- ~/Downloads/osm-proc/porthuron.akt --zoom 16 --center=-82.426,42.978  # Blue Water Transit
cargo run --release -p annaiki -- ~/Downloads/osm-proc/detroit.akt --zoom 16 --center=-83.047,42.3315   # Campus Martius
#    --demo              scripted flight, prints pacing stats every 2 s
#    --trace f.csv       per-frame presentation trace
#    --screenshot o.png  headless render (also --size, --zoom, --pitch, --bearing, --center)
#    --scale s           content scale: map, labels and the exit panel s× larger (in a window,
#                        on top of the compositor's scale; headless, the buffer grows to match)
#    --route-to lon,lat  plan from the view's centre (or --route-from lon,lat); --avoid
#                        highways,tolls,ferries,unpaved; --shortest or --eco. Or words:
#                        --route-to "500 E Michigan Ave, Lansing" goes to what a search finds
#    --vehicle kind      the car, as its energy goes: combustion (the default), electric,
#                        or a file describing it (see Energy); --level 0.4 or 40% how
#                        full it starts (80% unless the file says); --outside °C the air
#                        outside, as the car would read it (else the climate's)
#    --find words        open the search with these words in it
#    --ui steps          interface steps before a screenshot, ';'-separated: open, type=...,
#                        context=route|nearby|map, select=N, pick=N, go, voice=listening,
#                        pan=dx,dy (the map moved by hand)
#    --drive-route       drive the route as a driver would (see Driving) from --drive-at km
#    --gpsd host:port    where gpsd is (default 127.0.0.1:2947; "off" for none)
#    --nmea-listen addr  serve the driven car's NMEA over TCP (10110 is NMEA's port);
#                        gpsd reads it with `gpsd -N tcp://127.0.0.1:10110`
#    --nmea-out path     write the driven car's NMEA to a file, FIFO or pseudo-terminal
#    --drive-fix gpsd    take the driven car's position back from gpsd, fed by those,
#                        rather than reading its sentences in the viewer (internal)
#    --follow            start following the vehicle; with --route-to and no --route-from,
#                        the route is planned from its first fix
#    --theme mode        auto (the default: the system's light or dark mode), day or night
#    --brightness k      the map and interface lit k (0..1) times as brightly, for a dark cabin
```

Controls:
- Mouse: drag to pan, wheel to zoom, right-drag to rotate and tilt (Control-click
  is a right click on a Mac).
- Touchpad (macOS, and Wayland compositors with pointer gestures): two fingers
  pan, pinch zooms and twist turns, both about the pointer. With Option or Alt
  held, two fingers tilt (up and down) and turn (across). On a Mac, a
  two-finger double tap zooms in.
- Touch screen: one finger pans. Two fingers moving up or down together tilt;
  otherwise they pan, pinch and turn at once, about the point between them.
  The kind is told within the first 10 px, and the map stays under the
  fingers.
- Search: `/`, Ctrl+F or Ctrl+K opens it; arrows and Enter choose, Tab
  switches where to look, Escape goes back. Ctrl+M, or a steering wheel's
  voice key, searches by voice.
- Keys: arrows, `+`/`-`, `Q`/`E` (rotate), `W`/`S` (tilt), `R` (north up), `G`
  (route from the vehicle, or the view's center, to the pointer), `D` (drive
  the route from its start; again to stop), `F` (follow the vehicle, by GPS
  or the drive; again to stop), `N` (theme: day, night, then the system's again), `Esc`
  (Command-Q or Command-W on a Mac).

**Position.** The viewer watches gpsd, reconnecting as needed, and takes each
fix's position, track and speed. Between fixes the vehicle is carried on at its
last speed along its track, for up to two seconds. A new fix's difference
from what was shown eases out over 0.3 s, so the view doesn't jolt and the
shown car never falls behind the fixes. The view following it moves every
frame rather than once a second. It keeps the car a third of the way up the circle the view
inscribes, so more of the way ahead shows than behind. It turns to the car's
heading over half a second, and only slowly through a degree or two, so a
heading's wavers don't rock the map. Showing somewhere else, as a route
planned without a fix is shown whole, gives way to following once it starts.

The car is a chevron lying on the map along its heading, white-rimmed over a
soft shadow. It's projected through the camera like the roads, so a tilted
view lays it down with them. It's rasterized as drawn into the interface's
atlas and kept by how it looks, so a car followed draws it once. A real position keeps the route's progress, and once the vehicle has
been off the route for three seconds it's replanned from there.

**Driving.** `D` drives the route as a driver would, standing in for the
GPS. The car pulls away from a standstill, gathering speed more slowly as it
goes, and holds each road's posted limit (the advisory speed, where lower).
Where none is posted it takes Michigan's: 70 mph on freeways, 25 mph in
residential streets, 55 mph elsewhere. It slows ahead of curves, corners and
lower limits, braking evenly, and stops for a second and a half at stop
signs and at the end of each leg.
- A curve's speed is the widest circle through points either side that keeps
  within 2 m of the road as drawn, so a kink in the drawing isn't a corner,
  while a junction's corner is; and the curve of the way the car plans to
  take (below). Sideways pull is taken at near 4 m/s² round a corner in town
  and under 2 at freeway speeds (as gently as a planned corner's on freeways
  and ramps). Off them, it's also slowed for how fast the pull builds (1.5
  m/s³), and on a road both ways for what it can see round a bend: as far
  as a line of sight keeps within 4 m of its way (2 m on a single-track
  lane, for hedges), it stops within what it sees after 1.2 s at 3.5 m/s²,
  and on a single-track lane within half, as an oncoming car must stop too
  (Britain's Highway Code, rule 126).
  So blind bends on a lane are taken at a crawl, and the straights at the
  limit. Each curve's slowest is held across it and 15 m either side, so a
  curve drawn unevenly is taken at one speed. The car eases into a cruise
  and off a small excess rather than braking and pulling away by turns.
- Its acceleration changes at up to 2.5 m/s³, as a driver presses and eases
  off the pedals (10 when braking hard). It slows for curves, lower limits
  (from where each begins) and stops from as far ahead as its pedals take to
  change over, and eases off the accelerator in time to meet what's allowed
  with its pedal up, sooner where that falls as it goes. To stop, its speed
  falls as the 0.7th power of the way left, its brake let off in the last
  half metre a second but never so far that it can't stop by the line, so
  the braking tapers off at the line. At the leg's end it stays parked until
  the trip's ended or continued.
- The car is a current Toyota Camry (XV80), as normally fitted. Its motion
  is worked out at its rear axle's middle, which it turns about (4.4 m at
  full lock, from its 5.7 m kerb-to-kerb circle on a 2.825 m wheelbase). Its
  fixes are its roof-fin antenna's, 0.3 m ahead of that, and its
  acceleration is the dash's dead-reckoning module's, 2 m ahead
  (`Drive::acceleration`, `lateral_acceleration`). It's steered, not set on
  the line, along a way it plans ahead (`Plan`): a point every metre from
  10 m behind it to as far as it looks ahead, down the middle of the lane it
  means to be in (its lane logic run on ahead of it, so it knows where it'll
  move over), round each junction's corner as planned. The drawing's kinks
  and jogs are smoothed out over about a second of travel at the speed
  it'll be going there (8 to 40 m), within its lane's room and 0.2 m more,
  and freely across a jump in the drawing. The way's planned again every
  25 m, or as the lane it's moving to changes, eased onto from the way
  before. The car is steered by the way's curve 0.3 s ahead, its drift off
  it taken out over 0.8 s (and over no less than 6 m at a crawl), so it
  settles onto the line rather than swinging about it. Well off it (over
  2 m, or turned 50° from it), it makes for a point on it ahead. Its
  curvature changes no faster than 0.15/m a second (the wheel turned
  briskly), and its sideways pull stays within its tyres' 7 m/s².
- Its lane follows from the road: its lanes each way, one-way or not, a
  centre turn lane, the side traffic keeps to, and the country's lane widths
  by class (AASHTO's 3.66 m on freeways to 3.0 in residential streets in
  North America; 3.75 to 2.75 in Germany and Italy, Japan's 3.5 to 2.75,
  China's 3.75, and so on). Where traffic keeps to the slow lane but to
  overtake (Europe, Britain, Australia, New Zealand, South Africa, Japan) it
  cruises there; elsewhere on a freeway of three lanes or more one in from
  it. Under way, it keeps its lane where lanes are added off a freeway
  (a turn bay, a lane drawn on), as a driver does. Lanes too narrow for two
  (a lesser road's, its lanes unknown; in Britain and Ireland a rural
  unclassified lane's, most of them single track, and in Japan a
  residential street's, most with no line down the middle) are driven near
  the middle. Ahead of a turn, exit or fork it moves over a lane at a time, each
  change taking 4 s (up to 5.6 s at freeway speeds), at least 3 s apart, to
  a lane `turn:lanes` marks for the way, else to that side, from 80 m (300
  on a freeway) and 7 s a lane to cross before it; for 20 s before that it
  doesn't move away from those lanes. Short of room (just off a ramp, a turn soon after), its changes
  are made briskly (2.6 s, 0.8 s apart), and in town it slows, never braking
  hard, to make them; none starts on the way round a corner. Across traffic
  it waits in a centre turn lane. Out of a turn it's in the lane the turn
  brings it to (as many lanes in from the turn's inside as the lane it
  turned from: the leftmost turning left from the leftmost) for 20 m and
  3 s on before moving to its cruising lane.
- Corners (turns at junctions, and corners drawn as such, sharper than 35°
  within 20 m; a bend away from a junction is driven down its lane) are
  planned: from
  the car's lane in to its lane out, the steering wound on along a
  transition as fast as a driver turns the wheel (0.09/m a second), held
  round an arc and wound off; the arc's radius what the corner's speed takes
  at a driver's sideways pull (3.3 m/s² less 0.06 a m/s), the speed the
  fastest whose curve fits the roads either side and keeps the car's inner
  side clear of the corner's kerb (its paved edges rounded by a 6 m kerb
  return). The car slows for it in
  time, takes it at that speed, picks up as it unwinds, and is steered round
  it by the curvature planned a moment ahead with its drift taken out, so
  it neither cuts the corner nor swings wide. A corner reached in another
  lane than planned (a turn lane opening late) is planned again from there.
- At a shallow split (an exit, a fork) the car keeps its lane until the road
  it takes has come out to meet it. At a merge it keeps to its ramp until
  the ramp has brought it into the lane it joins. Both are measured from
  the road that goes on through (a carriageway over a ramp, a greater road
  over a lesser, else the straighter). The change from one to the other is
  smoothed with the rest of the way planned, so the car eases off toward an
  exit a little short of the gore, as drivers do.
- Where the same road is only drawn otherwise (one line for both
  carriageways, as over some bridges, or a road parting into carriageways),
  the car keeps its place across the line, as nothing says its lanes moved.
- A stop added, another destination or Continue plans the new leg from the
  car's very position and heading on the route. The car drives on along it at
  the speed it was going.

The car carries a positioning receiver (`receiver.rs`): satellites fused with
dead reckoning from wheel speed and a gyro, as automotive dead-reckoning
receivers do, solving ten times a second, each solution sent 50 ms later.
- Its position is off by about a metre on each axis, wandering over 40 s and
  smoothed over 2 s, so it drifts rather than steps. Its heading is off by
  about 0.3°, its wheel-speed scale by 0.3%.
- In a tunnel it dead reckons alone. Its error grows with the way driven
  (5 m over a kilometre at 55 mph), then is drawn back in over a few seconds.
- Standing still, its solution holds.
- Each solution goes out as NMEA 0183: `$GNRMC`, `$GNGGA` and `$GNGST`.
  - Positions are to 1/100,000 of a minute (2 cm), speed to 0.001 knot,
    course to 0.01°.
  - Dead-reckoned fixes are marked as such: RMC mode E, GGA quality 6.
  - With no height known, GGA's altitude is empty, so gpsd reports a 2D fix.
- The viewer reads the car back from those sentences, as from a receiver, and
  follows the route by them, so the drive tests the whole path a real fix
  takes. The same sentences go to any feeds asked for (`--nmea-listen`,
  `--nmea-out`). With `--drive-fix gpsd`, the car shown is the one gpsd
  reports from them.

On the Michigan extract, a trip from St Johns to Ann Arbor is driven in
74.3 min; the route's estimate is 85 min. The car
turns onto State Street slowly and holds 75 mph on US 127 and 70 on I-96.
Over the whole drive, at 60 frames a second, its sideways pull peaks at
3.1 m/s², acceleration at 2.2 m/s², braking at 2.2 m/s² and jerk at
2.5 m/s³; the fixes read back stay within 3.5 m of the car. On the North
America data, off the Gardiner Expressway at Spadina Avenue and left onto
Front Street West (`toronto` in `tests/real_data.rs`), it's in the turn's
lane 60 m before it, and out of the turn within 0.8 m of the lane it turns
into.

### macOS

```sh
brew install molten-vk shaderc          # MoltenVK, and glslc for the shaders
./scripts/macos-app.sh                  # target/release/Annaiki.app, MoltenVK inside
open target/release/Annaiki.app --args ~/maps/michigan.akt --zoom 14
```

`cargo run --release -p annaiki` works too, finding Homebrew's Vulkan loader
or MoltenVK where dyld doesn't look. The bundle carries its own MoltenVK, so
it runs on a Mac without Homebrew.

On macOS the window is AppKit's, driven directly. The frame loop drains the
event queue without blocking, as SDL does, so input is still sampled as late
as on Wayland, and a poll costs microseconds. (winit's pump mode runs the
whole application loop and takes about a frame a call.)

Pacing uses `VK_GOOGLE_display_timing`, which reports when each frame was
shown. The viewer adds when each was ready: GPU timestamps calibrated to the
pacer's clock (`VK_KHR_calibrated_timestamps`). The compositor shows a ready
frame a refresh later, so that refresh is presentation lead, and the latch
learns the rest.

On an M1 at 60 Hz this gives 60 fps with no misses in steady state. CPU is
about 2.5 ms a frame, GPU 1.2–2.5 ms, and light comes about 22 ms after a
frame's start.

Line segments are drawn from an index buffer of quads over plain vertex
ranges, not as small instances: Apple GPUs leave most of a 32-wide vertex
group idle on an instance of a few vertices. That alone halved GPU time there,
and on the Radeon it makes no difference.

`ANNAIKI_VALIDATION=1` enables the Khronos validation layer.

### QNX 8

```sh
source ~/qnx800/qnxsdp-env.sh                     # the QNX SDP 8.0
qnx/build.sh                                      # target/qnx/stage: annaiki and its fonts
qnx/mkdata.sh data.img 4G ~/maps/michigan.ak?     # a qnx6 disk image of map files
QNX_SSH_KEY=key qnx/run.sh michigan.akt --demo    # in a running guest, on that disk
```

The viewer runs in a QNX 8 guest of QEMU, on the host's GPU through
Mesa's Venus, with qnx-garage's drivers for virtio-gpu (devg-virtgpu) and
virtio-input (devi-virtio-input); the scripts say what each needs. The
build is a nightly Rust's, std built for `x86_64-pc-qnx`.

With QNX Screen running, the viewer is a Screen window
(`VK_QNX_screen_surface`) with Screen's input. Without it, it shows on the
whole of the first display (`VK_KHR_display`), a new mode of which is a
resize, and reads the virtio-input devices' evdev events itself: keyboard,
tablet, touch screen and touchpad, whose two fingers pan and pinch.
`ANNAIKI_QNX_DISPLAY=direct` takes the display even with Screen running.

QNX's `mmap()` reads a whole file before it returns, so the archive and
the routing and search files are paged in user space instead (`pager`):
their address space is reserved inaccessible, and a fault reads the
64 KiB chunk touched into a pool and maps it there. `ANNAIKI_PAGER=<MiB>`
sizes the pool (256 by default), and pages on Linux too; `0` maps. With
qnx-garage's devv-virtio-blk under the files' filesystem,
`ANNAIKI_VBLK=/dev/vblk0` has the disk read chunks straight into the pool
(`QNX_RUN_VBLK=1` in `qnx/run.sh`). The archive's sections frames read
(glyphs, icons, exits) are read in for good at start. QNX's `malloc()` is
slow for small blocks, so the viewer allocates through a thread cache
(`tcache`). There's no font service: fonts come from `fonts` beside the
program (or `ANNAIKI_FONTS`), in name order, the first the interface's
face. Speech and voice search need Linux's PipeWire and aren't in the QNX
build.

libloading and memmap2 are patched for `target_os = "qnx"` until upstream
releases support for it (`patches/`).

## Layout

| crate | role |
|---|---|
| `format` | Shared on-disk formats: POD section files, tile payload, archive, glyph atlas, storage codec, feature classes |
| `tilegen` | Data toolchain: PBF ingest, classification, generalisation, clipping, triangulation, text shaping, SDF atlas |
| `route` | Routing: the routing file, partitioning, overlay customization, queries, guidance |
| `search` | Search: the search file, query reading and matching, ranking by drive time, detour or distance |
| `kokoro` | Speech: Kokoro-82M by ONNX Runtime, its phonemes as misaki gives them, in Rust (Linux) |
| `whisper` | Speech to text: Whisper by candle, all in Rust, the microphone through PipeWire (a prototype) |
| `pacer` | Just-in-time frame pacer and Vulkan present-timing integration (from Allegiance) |
| `pager` | Files in memory, paged in user space where `mmap()` reads them whole (QNX) |
| `tcache` | A thread cache in front of a slow `malloc()` (QNX's) |
| `viewer` | The renderer: Wayland, Vulkan, tile residency, label placement; the interface: search, trip, text and input methods, voice |
| `itest` | Integration tests: maps drawn as text and built by the toolchain, the viewer run a frame at a time without a window |

`tools/cip` is the continuous improvement pipeline. It finds where guidance
falls short, gathers street-level and aerial evidence, and has models
read it, cheapest first. What the evidence agrees on becomes OSM edits
for review; what Annaiki reads wrongly goes on a list for Annaiki. See
its README.

## Design

**Data pipeline.** Ingest streams the PBF in two ordered passes. One thread
reads ahead while the pool decodes each blob as its own task, and results
are handed on in file order, so no blob waits on another's batch. The first
pass indexes node locations compactly, in memory (in 2 MiB pages): ids as
16-bit offsets in groups of 128, about ten bytes a node. The second resolves
each way's coordinates and writes it straight out. The result is *resolved
OSM*: ways carry their coordinates inline and relations index ways, so tile
building never looks up a node. Each table is a POD array cast in place from
a mapping. Only the tag keys the map reads (and a few navigation is likely
to) are kept.

An index over budget (half the memory the process may use) is split by id
range. The planet's is 110 GB. Its first part is built in the first pass, and
the second pass writes each way with places for the nodes it doesn't hold.
Each other part is then built from its own node blobs, and a pass over the
ways fills in what it holds, in place: the planet (13 billion coordinates, a
188 GB ROSM) takes 26 min under a 60 GB cap. An index on disk, mapped and
cached, doesn't do: ways reach nodes all over the id range (a way blob
reaches 2,000 node blobs), and the planet's way pass faulted 190,000 pages a
second on course for two hours. Decoding the PBF's node blobs on demand would
decode each about 80 times.

Ingest ends by putting the ways and nodes in the order tiles are built in:
by the Morton code of the z14 tile each way's first point (or the node) is
in, so a z8 block's are together, and so are nearby blocks'. Their
coordinates, tags and node ids go with them. The file is read once in order,
each way copied to the next place in its block's run (written a buffer at a
time), then each block is sorted within its run.
A block's ways are then read from one stretch of the file, and the next
block's from the stretch after: in id order, a file larger than memory is
read from all over for every block (the planet's tile build read 1 TB in its
first 17 minutes). Tiles and search files don't depend on the order: where
it matters they take ways and nodes by id, but read them as stored. The routing file's
numbering does (its routes don't): its roads are read in the file's order.
`tilegen sort` sorts an older ROSM.

The tile build first indexes every feature, 16 bytes each: what it is,
the zoom it first shows at, and its bounds. It joins named lines into label
chains by their ways' endpoints, measured end to end. Tiles are then built a
block at a time, a z8 tile's worth at each deeper zoom (shallower zooms one
tile at a time). A block projects only the features reaching it, simplifies
them per zoom, splits them over its tiles and writes them out. A feature
reaching several blocks, such as a Great Lake, is assembled and simplified
once and shared until its last block. Blocks are built in Morton order, as
the ways are stored, in windows of up to two million items, so stragglers
don't idle cores. Memory follows the densest
block, not the area:

| | ingest | build |
|---|---|---|
| Midwest (2.5 GB PBF) | 17 s, 5.4 GB peak | 43 s, about 5 GB allocated; 2.36 GB archive |
| North America (19.5 GB PBF) | 109 s, 28.7 GB peak (25 GB of it the node index); 34 GB ROSM | 7 min, about 14 GB allocated; 20.1 GB archive, 20.4M tiles (half of them land-only, sharing one payload) |
| Planet (95 GB PBF), under a 60 GB cap | 26 min, then 13 min sorting; 188 GB ROSM | 57 min, at most 54 GB allocated; 83.7 GB archive, 118.7M tiles |

Mapped input pages count towards resident memory as well, but the kernel can
drop them. The St Johns subset builds in under half a second.
`tilegen compare a.akt b.akt` diffs two archives tile by tile.

**Subsets stay whole.** A region ingest (`--bbox`, or `--poly` for a
polygon file as Osmosis and Geofabrik write them) keeps nodes within the
region plus a margin, and the ways touching the region. Nodes are tested by
the cell of a 0.1° grid over the region: a cell wholly inside, or outside
beyond the margin, answers at once, and only cells near an edge test the
polygon itself, so the planet's ten billion nodes cost little more than
reading them.

Ways are written as they come. A multipolygon's members cut short at the
margin are held back. Two more passes then fetch them whole, with every
other member of each multipolygon reaching the region, so lakes and river
channels close into rings even when they span hundreds of kilometers.
Every country's outline (and Hong Kong's and Macau's, level 3 with their own
codes) comes whole too, wherever it is: about 42,000 ways and 3.6 million
nodes from the planet. Where a label or road is then decides its place's
conventions as it would in the whole planet. Those outlines are drawn only
about the region. The first two passes note each blob's range of node and way ids, so these read
only the blobs that might hold what they want.
Memory is the region's node index, as for an extract.

A box is a subset: its tiles are clipped to it, and no land is made of a
coastline it cuts open. A polygon is a region's extract, as Geofabrik's are,
with its rings recorded, so the build can tell the extract's edge from a
break in the data. North America cut from the planet to Geofabrik's
polygon has 108 fewer nodes and 25 fewer ways than Geofabrik's own
extract, of 46 million and 217 million: the ends of long ways beyond the
polygon's margin, which their extract keeps whole. It's ingested in 3 min
56 s at 30.5 GB. `tilegen find` and `tilegen rel` inspect a ROSM by name,
tag or relation.

**Day and night.** The map is drawn in a day or night theme, whichever the
system's light or dark mode calls for, until `N` or `--theme` fixes one. On
a Mac that's AppKit's appearance. Elsewhere it's the desktop portal's
`org.freedesktop.appearance` `color-scheme`, read over the session bus by a
small client of its own, which hears it change; with no bus or portal, it's
day. The themes share widths and differ in color; `style.rs` holds each
color as a day and night pair. A change of theme fades through over a
second, the colors mixed in Oklab. Text, and what sets it off, holds to one
theme's colors rather than mixing, since mixed dark on light and light on
dark meet half way: labels and their halos, and the search and trip sheets
whole. These flip in a quarter second once the fade is past its middle, at
0.6 of the way toward night and 0.4 back toward day, so a fade turned back
short of that never flips them. While halos and sheets flip through, text
jumps across where the other theme's stands further from them, so it's never
lost against them. The sheets' colors are a palette of their own pairs
(`ui::Palette`), dark surfaces with light text at night. Shields, the exit
list and roundabout signs keep their signs' colors but are dimmed at night,
so they don't glare.

**What's mapped.**
- Land use and water. Great Lakes and river channels are `natural=water`
  multipolygons in OSM, not coastline.
- Buildings, faded in by color from z13.5 to z15 so they stay in the opaque
  pass.
- Parking: surface lots, multi-storey garages as their own fill, aisles and
  driveways as minor service lines, P badges and garage entrances. An area
  too small for its label at the last level's zoom carries the display zoom
  it's big enough from, so a two-car lot is signed from about z17.
- Plazas, beaches, piers, trams.
- Labels:
  - streets, and route refs on motorways;
  - places, which retire as you zoom in;
  - water bodies and parks, one per tile piece, shown once on screen;
  - transit stations with badges;
  - landmark POIs, then every named business, however it's mapped (a point,
    a building, a bare outline or a multipolygon), and named buildings;
  - intersections by name (`highway=traffic_signals` or `junction=yes` with
    a `name`: Japan's 交差点名, as the blue plates over its signals give
    them) from z16;
  - house numbers from z17.5.

**Labels while navigating.** While a route is driven and the view follows
the car, a city's shops give way to what a driver finds their way by. Japan's
car navigation (Toyota, Pioneer, Panasonic, Honda) points out a convenience
store, a filling station or a fast food chain at the turn (「○○が目印です」)
and gives the intersection's name. Studies of landmarks in route guidance
(Burnett 2000; May & Ross 2006) find the useful ones permanent, visible,
unique and at the decision point. So:

- along the route, within 40–80 m of its line: intersections' names, and
  cues, marked in the tiles: filling stations, police, fire stations, post
  offices, hospitals, schools, town halls, places of worship, supermarkets
  and stadiums, and the outlets of chains (`brand` or `brand:wikidata`):
  convenience stores, fast food and restaurants, banks, pharmacies and
  drugstores, home centers, car dealers and shops;
- within 300 m of a stop or the destination, everything, for finding the
  place and parking at it;
- elsewhere, no shops, named buildings, lots or house numbers. Places,
  streets, shields, stations, parks and water are unaffected.

Panning away from the car brings the full map back.

**Sparse zoom levels.** Tiles exist only at the data zooms the archive lists
(`--zooms`, default `2,4,6,8,10,12,14`). Each serves display zooms up to the
next, and is generalised for the deepest of them. It carries every class shown
anywhere in its range, and the renderer skips classes not yet shown at the
current zoom. Against tiles at every zoom, this makes the full Midwest 21%
smaller (3.24 → 2.56 GB). The bottom of each range draws about 2× the tile
memory, at little GPU cost: +0.03 to +0.14 ms at 1280×800. `tilegen stats
<archive> [--zoom z]` breaks an archive down by zoom, section and label class.

**Road stacking.** Each line is drawn at a level from OSM's `layer` (bridges
1 and tunnels −1 where untagged, −3 to 3). Levels are drawn lowest first,
each one's casings under its strokes, so roads meeting on a level join
cleanly and a road passing over another keeps its own edges, however an
interchange's ramps stack. Tunnels are drawn faded but opaque, under the
buildings above them, so their overlaps don't build up. The tile builder
joins each class's pieces end to end and marks every polyline end in the
stream:
- A dead end or a same-level junction keeps a round cap.
- Where the road goes on drawn underneath (a bridge's abutment, a road at a
  tunnel's portal), the upper end's casing is cut square, and the stroke is
  too against a tunnel. The lower road keeps its round cap and runs on
  under the cut, so the edges stay unbroken.
- At a tile's edge both pieces are cut sharp on the same line, each pixel
  drawn once.

Within a polyline each pixel belongs to the segment it's nearest, so round
joins are drawn once, not blended twice where caps overlap.

**Ramps from their lanes.** Where a motorway or one-way trunk road has
more lanes before an exit than after it, the lanes it gains open up on the
exit's side. Roads keep their class's width everywhere; at the deepest data
zoom the ramp is drawn back along the road from where its lanes begin, from
the road's middle there out to its edge at the junction, and on from there
along its own line, held to the edge until it's clear of it. An entrance is
drawn the same way round, to where the lanes close. An entrance whose lane
carries on to the next exit leaves the edge to that exit, drawn at the edge
all the way. The road's width depends on the zoom, so the tiles give these
points as a share of the way to the edge, and the ramp's own as their
distance from the road, and the line shader places them.

**Zoomed out.** The map keeps its shape from a continent down: nothing that
shows at one zoom is gone at the next one out until it's too small to see.
- Land is drawn from the coastline. The coastline is joined into rings, and
  the chain an extract cuts off is closed across its edge, so an archive
  with coastline has a sea background. One without it (an inland subset)
  keeps a land background. A break in the coastline within the extract's
  region (a stretch of it retagged) is bridged to the nearest loose end
  there, so it costs a straight shore, not the land behind it.
- Lakes show from zoom 0, kept or dropped by size at each level.
- Country lines (without their offshore segments) show from 0, state lines
  from 2, motorways and city names from 4.
- Each shield shows once both its kind and its road do: interstates from 4,
  with their roads.
- Ramps wait for zoom 10, where they read as ramps rather than specks.
- Every class fades in over a zoom instead of popping: fills by color, so
  they stay in the opaque pass, and lines by alpha.
- A feature reaching many blocks, a continent most of all, is cut into its
  blocks once per level.

**Route shields.** Shields are built from the FHWA Standard Highway Signs
vectors (2024 SHS) and the Roadgeek 2014 FHWA alphabets, read directly from
their SVG and UFO sources (`--signs`, `--fhwa`). Each template's sample
legend is removed. The remaining paths become paint layers, one distance
field per run of a color, so a shield is drawn as a stack of atlas glyphs in
the vector's own colors. The legend's box, size and series are calibrated
from the sample legend's paths (all Series D, matching the sheets). The
templates are Interstate, Business Loop and Spur, US, generic state route
(circle, or ellipse for three digits) and county route, with the county name
from the route's network. A US route's business route (`US:US:Business`, a
`Business` modifier, or a ref "US 127 BUS" or "BUS US 127") takes the US
marker under the BUSINESS plaque (M4-3P), as wide as it, drawn the plaque
taller so its marker matches its neighbors'; where the plaque's too small
to read whole it's lettered BUS, the MUTCD's abbreviation, larger. It's
said "Business US 127", and only the US signs it. Numbers too long for a template fall back to
narrower series, then a smaller size. Routes come from `route=road`
relations (network, ref), falling back to a way's `ref`. A shield's kind
carries its country's sign rules, so each comes only from where that
country signs it (`signs::signed_in`): Japan's routes in Japan alone, and no
other country's there. Where a road is comes from the admin boundaries (its
state or country's ISO 3166 code), else, outside every outline, a rough
outline of Japan's islands. Every ref is read as its place reads it: E16 is
an expressway number in Japan, a county road in Iowa (whose county roads
are lettered by band of the state), and nothing elsewhere. A relation
mistagged with another country's network gives no shield, and the way's own
ref stands instead. Shields are placed along roads at map-fixed anchors, like street
names, and appear by kind as you zoom in.

**States' own markers.** A state's route carries its state, from its
network (`US:TX`) or, for a way's ref, from where it is: the region part of
its ISO 3166-2 code (`signs::region_of`, "US-TX" → "TX", and Puerto Rico's
"PR"). A system with a marker of its own is named with it, as its network
gives it ("TX:FM", Texas's farm to market roads, from `US:TX:FM`). A state
route is drawn on its system's marker, else its state's, else the MUTCD's
generic one; Mexico's state routes the same way. Each marker is from its
DOT's drawing, cited beside it. A ref's prefix is read as the place reads
it: "PR 22" is Puerto Rico's route 22 there, and Manitoba's provincial
road 22 in Manitoba.

**Michigan's trunklines** are on Michigan's own marker, the white diamond,
from MDOT's Standard Highway Signs (route markers, 2020), M1-6a, the marker
as guide signs carry it. Its page is converted with `pdftocairo` into
`signvecs/US/MI/`, and the diamond is cut out by area. The drawing gives
the diamond's border alone among its dimension lines, so those hairlines
are left out and the diamond is put back on its white blank. It's Series D
for two digits and Series C for three, as MDOT specifies. A diamond's
numerals sit between its corners, so it's drawn 1.3 times a shield's height
for them to be as large as the other markers'. The marker comes from the
`US:MI` network, or an "M 21" ref within Michigan. Where a road is known to
be in another state, the same network or ref takes the generic state
marker (`signs::kind_in`).

**States' own markers.** A state route carries its state (`US:TX`, or a
ref's place: "TX"), or a system of the state's (`US:VA:secondary`:
"VA:secondary"), and is drawn on that region's marker where there is one,
else its state's, else the MUTCD's. Each is drawn from the state's own
sheet of its guide sign marker, by `tools/signs/` from the sheet's
dimensions (or outline), into `signvecs/US/<ST>/`, its legend a box the
number is set in:
- Northeast and Mid-Atlantic (`tools/signs/us_northeast.py`):
  - Massachusetts: MassDOT M1-6A, the bordered rectangle; Connecticut's catalog shows the same, drawn to its proportions.
  - Maryland: MDOT SHA M1-5(1), the rectangle with its bar.
  - Pennsylvania: PennDOT Pub. 236 M1-5, its keystone.
  - Vermont: VTrans E-136B, the green marker lettered VERMONT; its town-maintained stretches (`US:VT:Town`) are on the MUTCD's circle.
  - New Hampshire: NHDOT SG-1, the white cut out along the Old Man's profile, its numerals set right of it.
  - New York: NYSDOT SD-G11, NYM3-1 and NYM3-2, traced from the sheet.
  - Virginia: VDOT's Standard Highway Signs, M1-V1b and M1-V1d, and the secondary routes' circle, M1-V2b.
  - New Jersey, Delaware and the District sign the MUTCD's circle. Maine, Rhode Island and West Virginia publish no sheet found, so they're on it too.

**The Southeast's and Puerto Rico's markers** come from each DOT's own
drawing, in `signvecs/US/<state>/`: Tennessee's primary and secondary
(TDOT T-S-8), Alabama's outline on black (SHS 2004, sheet 3-6), Florida's
(FDOT Index 17355), North Carolina's diamond (NCDOT RSD 901.50) and South
Carolina's (SCDOT Supplement to the MUTCD, M1-5-45). Puerto Rico's are traced
from the ACT's figures of M1-6A (primary), M1-6B (urban primary) and M1-6C
(secondary), each from its `US:PR:<class>` network; a route of no class, and
the tertiary's M1-6D, take the generic M1-5 it is. Georgia, Kentucky,
Mississippi, Louisiana and Arkansas publish only the MUTCD's M1-5. Puerto
Rico's distances are in kilometers.

**Midwestern state markers.** Each is its DOT's own drawing of the marker
for guide signs, in `signvecs/US/<ST>/`, picked by the route's region ("NE",
"NE:Spur"). Iowa's is the MUTCD's M1-5, a circle (Iowa DOT Traffic and Safety Manual 2D-1), and Kansas
publishes none, so both take the generic marker.

| State | Source | Systems |
|---|---|---|
| North Dakota | NDDOT D-754-11 | |
| Minnesota | MnDOT Standard Signs Manual M1-5M (M-1, M-3) | `US:MN:legislative` unsigned |
| Ohio | ODOT SDMM M1-H5 | |
| Nebraska | NDOT Guide Signs - Route Markers | spur M1-9S, link M1-9L, recreation road M1-8 |
| South Dakota | SDDOT plate 632.20 (M1-5, STG) | |
| Wisconsin | WisDOT plate M1-56.10, outlined from its line drawing | `US:WI:Rustic` unsigned as a route |
| Indiana | INDOT E 802-SNGS-02, at its table's sizes | |
| Illinois | IDOT Illinois Standard M1-I100a, border from its table | |
| Missouri | MoDOT EPG 903.4.11 figures, traced | supplemental routes (M1-5a): `US:MO:Supplemental`, or "MO D" within Missouri |

**Western states' markers.** Each state's route marker comes from its DOT's
own drawing of the marker for guide sign use, as an SVG in
`signvecs/US/<ST>/` made by `tools/shields`: `trace.py` traces a scanned or
plotted drawing (each pixel to its nearest color of the sign's, dimension
lines and arrowheads left out, the sample numerals replaced by their box),
and `construct.py` builds a dimensioned one from its table, lettered from the
FHWA alphabets, or takes a vector drawing's own outline. Each is the state's
`SHIELD_STATE` template for its region; a state's systems have their own
(`TX:FM`, `AZ:Loop`), else the state's. A template is chosen for the fewest
digits it's drawn for that the number has.

| State | Source | Legend |
|---|---|---|
| Alaska | DOT&PF Alaska Sign Design Specifications (2026) p. 145, M1-5 | Series E |
| Arizona | ADOT Manual of Approved Signs, M1-5c, M1-5d; M1-5e (LOOP) | Series D, C |
| California | Caltrans sign specification G28-1 (1971), its 12 in numerals' column | Series D |
| Colorado | CDOT sign library, M1-5a for guide signs | Series D |
| Idaho | ITD Supplement to the Standard Highway Signs (2026), M1-5 guide sign assembly | Series C |
| Montana | MDT sign design calculations, M1-5.2 (2015) | Series D |
| Nevada | NDOT Standard Sign Supplement (2006), GNV1-1 | Series D |
| New Mexico | NMDOT Sign Code Listing (2005), appendix D, M1-NM-5 (the independent marker; the Zia as the vector drawing measures) | Series D |
| Oklahoma | ODOT traffic standards T-121, with T-120's state outline table | Series D, B |
| Oregon | ODOT Standard Drawings TM212 (2024), shields for guide signs | Series C |
| Texas (and LOOP, SPUR, FM, RM, PARK, BELTWAY) | TxDOT Standard Highway Sign Designs (2026) §3 p. 3-22, M1-5T[A] | Series D |
| Washington | WSDOT Sign Fabrication Manual, Series M (10/25), M1-5A | Series C |

Texas's systems come from their networks (`US:TX:FM`) or, within Texas, its
refs' prefixes ("FM 1960", "Loop 12", "SL 12", "PR 100"); elsewhere those
prefixes are the place's own. Utah, Wyoming and Hawaii have no
drawing found yet, nor Montana's secondary routes' arrowhead (M1-12), so
they take the generic marker.

**Canadian shields.** Each comes from its jurisdiction's own published
drawing of the marker as it appears on guide signs, converted from the PDF
to SVG with `pdftocairo` into `signvecs/CA/`:

| Marker | Source | Legend |
|---|---|---|
| Trans-Canada (maple leaf, on its green panel) | Alberta Traffic Sign Catalogue IB-1(B2) | matched: Series D |
| Alberta primary, secondary | Alberta Traffic Sign Catalogue IB-2(B), IB-100(B) | Clearview on the sheet; matched: Series D/C |
| Ontario King's Highway and QEW (white crown), secondary, tertiary, municipal | OTM Book 8 (2010) figures, its vector copies of MTO's sign library: 2-digit crown, MC-2 crown, M107, M109, M110 | matched: Series D/C |
| Ontario toll highways: 407 East's crown over its TOLL tab, 407 ETR's marker | Regulation 615's toll device signs (O. Reg. 335/15, 396/19): the tab, 30.5 cm under an 89 cm crown; 407 ETR's box around its number and its wordmark, traced from the figure | Series D |
| Québec autoroute and route | MTQ, *Guide de conception des panneaux de supersignalisation de destination* (2014), Tableau 3.1-1: AUT-G2, AUT-G3, RTE-G3 | Highway Gothic E(M), as specified |
| British Columbia | BC Sign Pattern Manual (2003), G-011 | Series D (Highway Gothic in guide sign shields) |
| Manitoba PTH and PR | Manitoba Traffic Sign Pamphlet (2026), M-2A and M-2C | stand-in face on the sheet; matched |
| Winnipeg city routes ("Route 90") | Manitoba Traffic Sign Pamphlet (2026), M-2P, without the square it's shown on | matched |
| Saskatchewan provincial (blue, under wheat sheaves) and 900 series (white) | Saskatchewan TCDM, IB-1, IB-2 & Thematic Travel Corridors (2026), IB-2A and IB-2B, traced from its raster figures | matched: Series C, as specified |
| New Brunswick arterial (1–99, green), collector (100–199, blue), local (200+, black) | NBDTI Sign Catalogue (2018), 5022, 5032, 5042, traced from its raster figures | drawn blank: Series D, black, on the outline below "NB" |

A drawing may show the marker on a panel standing for the guide sign
(dropped, or kept trimmed for the white maple leaf), or be one figure on a
manual's page (cut out by area). Borders drawn even-odd or as strokes are
taken as they're drawn. Where the numerals are a path per glyph, the series
is matched to them; where they're one path, the series the standard names is
used, in the sample's box. Where a jurisdiction publishes its markers only
as raster figures, they're traced into SVG color by color
(`signvecs/trace.py`, potrace): each panel whole under what's painted on it,
so the sample's numerals come away clean. A marker whose numerals take less
of its height than most (Saskatchewan's, under its sheaves; British
Columbia's, under its crest) is drawn up to 1.4 times as tall, for them to
read as large. Nova Scotia, Newfoundland and Labrador, PEI, Yukon, the NWT
and Nunavut publish no drawings of their markers, so they take the generic
marker for now, as does Mexico.

Routes come from `CA:*` networks (`CA:transcanada`, `CA:ON:primary`,
`CA:QC:A`, `CA:MB:Winnipeg`…), or a way's ref by its province's prefix
where the way is in that province ("NB 126", "AB 646", "NS 101", "R-132"
in Québec, "Route 90" in Manitoba; not elsewhere, where "PE 22" may be
Peru's). Saskatchewan's and New Brunswick's systems are told apart by
number, as their signs are: Saskatchewan's 900s on their own marker, the
rest on the provincial one; New Brunswick's by the hundreds. Canada's
markers are signed only in Canada (or where the country isn't known).
Exit distances on Canadian and Mexican corridors are in kilometers.

**Ontario's markers** follow the Ontario Traffic Manual (Book 8, §4.1 and
Figure 4.1), by network:

| Network | Marker | Said |
|---|---|---|
| `CA:ON:primary` | the King's Highway crown; QEW's letters in it; 407 (407 East, a provincial toll highway) over its TOLL tab | "Highway 401", "QEW" |
| `CA:ON:private_toll` | 407 ETR's own (toll highways take no crown) | "407 ETR" |
| `CA:ON:secondary` | the trapezoid (M107) | "Highway 537" |
| `CA:ON:tertiary` | the rectangle (M109) | "Highway 802" |
| `CA:ON:<county, region or city>`, and its `:Highway` | the inverted trapezoid (M110), its jurisdiction's name over the number and status under it: COUNTY, REGION (Durham, Halton, Niagara, Peel, Waterloo, York), DISTRICT (Muskoka), UNITED COUNTIES, CITY (single-tier cities), HIGHWAY | "County Road 7", "Regional Road 7", "Ottawa Road 174" |

The 7000 series (`quaternary`) is signed by its roads' names, emergency
detour routes (`primary:EDR`) on their own trailblazers, and townships'
lines, expressways and commemorative names by their names, so they take no
marker. 412 and 418 are toll-free, on the crown. Refs and `destination:ref`
read as Ontario writes them: "QEW", "407 ETR", "407 Toll East", "RR 7", "RH
12", "CR 21", "Highway 537", and a freeway's bare number ("401 East"); other
bare numbers could be any road's and are none. A municipal marker's name and
status are lettered only where they're large enough to read, and it's drawn
1.3 times a shield's height, its numerals being 0.34 of it. Ontario's
markers are signed only in Canada.

**Japanese shields.** From MLIT's chart of road signs (道路標識一覧, in
`signvecs/JP/`, converted with `pdftocairo`): the national route marker
(118-B, the inverted shield as guide signs carry it, without its plate), the
prefectural road hexagon (118の2-B), the expressway number (118の3, E1,
C2, E56) and the crest of 119-D for urban expressways' route numbers (without
the chart's sample name),
lettered in the series matched to the chart (Series B for the narrow route
numerals). Routes come from `JP:national`, `JP:prefectural:*`
(misspelt ones too) and `JP:E` networks, Shuto's and Nagoya's; expressway
numbers from ways' `ref`s, which few relations carry; a bare number on a
Japanese trunk is a national route, on a lesser road a prefectural one, and
on an urban expressway (a way named for Shuto, Hanshin, Nagoya, Fukuoka,
Kitakyushu or Hiroshima's, as Hanshin's relations carry no network) its
own route on the crest; not on another expressway. Japan's routes aren't
signed with a cardinal direction. A freeway with no number at all (Shuto's
lettered routes but C1 and C2, many lesser expressways) is a
corridor by its name, and the exit list heads it with that name.

**Freeway exit listings.** The tile builder follows each limited-access
route's carriageways into one directed corridor per direction, bridging gaps
along adjacent freeway. Exits are where a ramp leaves the corridor or a
`motorway_junction` sits on it. Each ramp is followed over links and service
roads to whatever it reaches: public roads (their routes become the row's
shields, their names its destination), another freeway (a junction, with the
direction joined), or a rest area. Destination tags (`destination`,
`destination:ref`, `exit_to`) take precedence where present, with the
direction a ref gives ("M 14 West"). An exit whose junction has no number
takes its ramps' `junction:ref`. An exit whose only ramps are closed to cars
(`access=no`) is kept, signed as its ramps are, and listed with a CLOSED
plaque, black on orange, as a work zone's EXIT CLOSED panel has it.
A number stands centred in its box unless a word ("EXIT", or what the
series doesn't letter at its head, 高架 of Taiwan's 高架59) or a pictogram
stands over it. A junction with nothing to sign but the road's own route
(where a freeway meets its own elevated lanes) is left out. Destinations in
a script the sign faces lack (Thai, Arabic, Devanagari, Khmer…) are set from
the system's fonts by the interface, shaped by harfrust a script's stretch at
a time in one face, on the lettering's baseline at its capitals' size.

Rest areas are found three ways:
- `highway=rest_area`/`services` areas or nodes along the ramp;
- destination text naming one;
- a ramp that rejoins its own freeway without touching a public road.

An exit that reaches a public road and also serves an area keeps its
interchange row (I-25 exit 92, US 26 to Guernsey / Torrington), taller, with
the area on a service-blue chip below (Dwyer Junction Rest Area). Past the
first public road the ramp is followed 500 m more for areas mapped as such.

Each area row, and each area chip, has a stop: the point on the roads
through the area nearest its largest car lot (`amenity=parking` inside it;
a lot named or tagged for trucks doesn't count), else nearest its middle. At
a parking area found by its ramps alone, it's the middle of where they run
farthest from the freeway. Touching an area row or chip in the list puts up
its card, as a search result's: on a trip, Add stop routes off by the
area's ramp to the stop and on (DeWitt Rest Area, US 127 south, stops at
its car lot, not the truck lot beside it). `--ui "stop=0"` presses the
first such row for a screenshot.

On a trip, the column on the right lists the route's exits from where the
car is, nearest at the bottom. The list runs on through the junctions and
ramps the route takes from one freeway to the next, and the exits it leaves
by are outlined. Its header is the freeway the route is on, or on a ramp, the
one it's joining. Off the freeways there's no list, wherever the view is.
Without a route, the viewer matches its position and heading to a corridor,
keeping the current one sticky, and lists the exits ahead along it. Rows use MUTCD guide green and road-user service blue
(as rendered in the Manual's figures) with FHWA Series E(M) lettering. The
header names the route and direction, with concurrent routes alongside.

Try it with `--drive "I96 E" --drive-at 140`, which follows a corridor at
70 mph, heading up. `tilegen exits <rosm> [filter]` prints the extracted
lists. Measured: the full Midwest yields 1,525 corridors and 18,948 exits in
12 s, and the panel costs well under a millisecond of CPU per frame.

**Tiles are GPU-ready.** A tile's payload is the buffer the GPU reads. Nothing
is tessellated or parsed at runtime.
- Polylines are *point streams*: 4 bytes per point (i16 x, y; 8192 units per
  tile), with a sentinel between lines. Each segment is a quad of four
  vertices, shaded with an analytic capsule SDF. Widths follow zoom
  continuously, joins are round, and edges are antialiased without MSAA.
- A class's ways are joined into polylines in each tile: where two ends meet,
  and where more do, those carrying on most nearly straight, pair by pair, so
  the two carriageways of a divided road meeting at a point no longer split
  it there. Each way is simplified within half the level's tolerance, and the
  joined polyline within the other half, keeping every point another
  polyline ends at (which its end is judged by). At low zooms this takes a
  third to a half of the points away; the last level keeps its detail for
  overzooming.
- Polygons are pre-triangulated (earcut) with u16 indices into the same kind
  of point stream. Drawn as a line, that stream is also the polygon's
  antialiased outline. Breaks sit where the tile edge cut it, so tile seams are
  never outlined. A ring drawn whole is closed by its first point again and
  has a guard point either end (copies of its last and its second point,
  flagged in the breaks either side), which give the closing joint its
  neighbors without being drawn.
- Labels are pre-shaped by HarfRust, so the renderer only lays
  out positioned glyphs. Label tables sit after the GPU section of the payload
  and stay on the CPU. Once read, a tile keeps only its labels, their glyph
  runs, and their paths thinned with what placing them measures: about half
  of what the tables take (Tokyo's tiles in view, 33 MB of them, keep 18 MB).

**Low-copy loading on UMA.** Loader threads decompress into a scratch buffer
that stays in cache, undo the storage transform, then make one copy into a
persistently mapped device-local, host-visible arena. Decompressing directly
into write-combined memory would turn zstd's back-references into uncached
reads. Per tile, DRAM sees the compressed bytes once and the final bytes once.
Shaders pull vertices by buffer device address; draws bind nothing but push
constants.

**Stand-ins while tiles load.** Each frame wants the tiles in view and,
after them, their ancestors two data zooms coarser: one to a few tiles. A
tile still loading, when the view zooms out or moves on to new ground, is
drawn from its nearest resident ancestor, clipped in the shaders to the
missing tile's square, with that ancestor's labels anchored there. The
tiles around it stay as they are, and the background (the sea, in an
archive with land) never shows through.

**Storage transform.** Point streams and indices are delta coded (wrapping, so
exactly reversible) and split into byte planes before zstd. This shrinks the
archive by about a third versus compressing the GPU layout directly.

**Rendering.** Fill interiors draw front to back, opaque, writing depth, so
each pixel is shaded once whatever the overlap. Outlines, casings, strokes and
then text draw back to front, depth-tested against the fills. Layer order is
carried in depth, not geometry. Depth is a transient D16 attachment that is
never stored. A pitched camera chooses tiles by quadtree descent against the
zoom each spot needs, so distant ground uses coarser tiles.

Most of the GPU's time goes on line segments, a million or more in a view of a
continent's roads or lakes, most of them a pixel or two long, so their quads
are kept to what's drawn:
- A road's quad reaches half a pixel past its stroke, plus slack, as the
  fragment shader measures a pixel: by how fast the distance from the stroke
  grows across the screen, from the projection's Jacobian. That covers every
  pixel the shader would draw (the old fixed margin missed some in pitched
  views) at a third to half the area.
- A line a width in screen pixels (fill edges, the route) is laid out on the
  screen itself, so a pitched view doesn't stretch it.
- Fill edges in tiles wholly in front of the camera are strips: each point's
  two vertices sit at the miter between the segments it joins, so
  consecutive quads meet without overlapping and each point is shaded twice
  rather than four times. Coverage is still measured against the round-capped
  segments either side, so it matches the line shader's round joins; against
  a 4× supersampled render it is closer than that was.

**Labels.** Placement is greedy by priority into a screen-space collision grid.
Each street name is laid out glyph by glyph along its projected path, so it
follows curves and reads left to right. Anchors are fixed on the map, not the
screen. The tile builder joins each named street into whole chains before
tiling, and every tile path carries its distance along the chain, measured on
the full geometry. Anchors then sit at multiples of a power-of-two spacing
along the chain, at the finest spacing that fits where they are on screen.
Zooming in adds anchors between existing ones, and zooming out removes them,
coarsest last. Panning, rotating, tilting or switching data zoom never slides a
label. Measured: within a data level, anchors stay within 0.5 m across zoom,
rotation and tilt; across the z12→z14 switch they move about 1 m.
A frame's candidates, in order, are kept for the next while the same tiles
are drawn and no label starts or stops showing at its zoom. Each is turned
away by the cheapest test that can: a glyph's box already taken ends its
layout before the rest is laid, a shield's box is tested before it's
lettered, and a shield's template is looked up once per route.

**Places by their people.** A settlement's name is ranked, sized and first
shown by how many live there: its `population` tag, else its Wikidata item's
(`wikidata`, kept on places at ingest), else none, which ranks it below every
place that's counted, its `place=` class ordering those. A thousand people's
name is 12 px and shown from zoom 10.5; each tenfold is 3 px larger and two
zooms sooner. A seat (a country's, state's or county's `admin_centre`, or
its level's `capital` tag) counts for at least a city of a million, a
city of 200,000 or a town of 20,000, but fewer than the most populous other
place of its class or larger inside that boundary. Shields stand against
names by zoom: a freeway's over places of fewer than 100,000 at zoom 7, a
quarter tenfold fewer each zoom in, lesser routes' a half tenfold below each
other, since a shield has other places along its road and a name only its
own. Wikidata's populations are fetched apart from any build,
`python -I tools/places/populations.py` (about a minute, from QLever's
endpoint; Wikidata is CC0), into
`~/.local/share/annaiki/places/population.tsv`, which `tilegen build` reads
(`--populations` names another). Measured on the planet: cities 85% counted
by their tags and 95% with Wikidata, towns 42% and 57%, villages 20% and
27%.

**Markers by their numerals.** A marker family (a kind in a region: two- and
three-digit interstates, the UK's A roads) is drawn at one height, the one
that makes its numerals for the fewest digits the norm's, each marker as its
drawing proportions it. On the map the norm goes by the route's class in its
road hierarchy, so the order reads at a glance: the freeway systems'
(Interstates, motorways) half a shield's height (10.5 px at 1x); the national
routes' (US routes with the Interstates' business loops, Japan's national
routes) 0.45; the state and provincial routes' 0.415; county and local
routes' 0.38. A lesser class's marker stands no taller than the class
above's allows (as a plain marker, a diamond's or banded shield's own extra
height apart), its numerals smaller in a roomy design (Colorado's, a county's
pentagon), but never under 7 px at 1x. Brazil's federal shield, lettered a
sixth of its height, is the exception: it keeps within the tallest any
marker stands (1.6 shields' heights), its legend smaller. In the exit list
and on the guidance card, the norm is the lettering's capitals beside it. A
tall marker (Mexico's, a plaqued one) keeps within the room its line has.
`ANNAIKI_SHIELD_TEST=map` draws every template at its map size, a row a
country. Legends are centred to the eye, as the
MUTCD centres figures: each glyph's optical edges are where its ink first
amounts to a twentieth of it from either side (from the atlas's distance
fields), so a "1" stands right of its flag. A Han character a series lacks
(a branch route's 甲 in 113甲, a township's 竹 in 竹22) is lettered from the
CJK face, as tall as the numerals. The plates sized by their legends
(France's, Spain's, Poland's, Turkey's) letter in Series C, standing in for
their national alphabets, which are narrower than Series D.

**Scripts and their places.** Labels are set in Noto Sans, falling back to
Noto's face for each other script (Thai and Lao looped, Khmer, Arabic in
Naskh, the Indic scripts, Ethiopic, Georgian and the rest), then Noto Sans
CJK (`--font label.ttf,fallback.otf,...`). Han characters take the forms of
the place a label is in, by the country outline holding it: Japanese,
Korean, mainland (Singapore's and Malaysia's too), Taiwan's, or Hong Kong's
and Macau's, all from Noto Sans CJK's one face by its `locl` forms, so a
glyph shared by several places is one atlas glyph; elsewhere Han text is
Japanese with kana, Korean with Hangul, else mainland. Urdu in Pakistan and
India is set in Nastaliq, Persian with its own figures, Serbian and
Macedonian Cyrillic in their forms, Romanian's ş and ţ with commas. A text is
marked with its language as it's labelled, so the same name either side of a
border is shaped twice. Glyphs take atlas ids in the order they're first
used, under the sign lettering's (the planet's names hold 17,027 characters,
10,122 of them Han; about 25,000 glyphs in all their places' forms, of
32,768 ids). The atlas widens (to 8192) to keep square as glyphs add up.
Noto Sans CJK is looked for in `~/.local/share/annaiki/fonts` and
`/usr/share/fonts/noto-cjk`, else Noto Sans JP is used for all of it. CJK
down a road steeper than 30° on screen is set upright, as
vertical text sets it: each character in its vertical form (the font's
`vert` alternates, so ー runs down and small kana sit right), unturned, in an
em square of its own along the line, the squares spread so they don't
overlap where the line runs diagonally; Latin and figures among it stay
turned with the line, tops to the right. Steeper than diagonal it reads top
to bottom, else left to right, so the two meet seamlessly.

Placing is lazy about the path. Label paths keep detail for the deepest zoom,
so when a tile loads, each is thinned to what its rounding allows (distances
along it and all) and its points ranked by Douglas–Peucker importance, made
monotone so the points over any tolerance are exactly that simplification.
Per frame, a path is passed over whole where its bounds are out of the
camera's range or off screen; its densest screen scale, which sets the anchor
spacing, comes from a bound on the projection over its bounds; each anchor
projects only its own segment; and a label is laid along the path simplified
to a quarter pixel there, projecting only as far as its text reaches. This
gives the same labels in the same places at a fraction of the cost.

**Pacing.** The pacer schedules each frame's start so it completes just before
the vblank it targets, learning budgets from `VK_EXT_present_timing` feedback.
Input and animation are sampled for the predicted display time. When nothing
changes, the loop sleeps on the Wayland fd and the loaders' eventfd. A frame that follows an idle wait is *on demand*. The pacer doesn't count
the wait as frame cost, which would otherwise inflate the budget and the step
whenever input arrives at an arbitrary moment. Such a frame also aims at the
first vblank it can make with the whole budget, rather than gambling on a
nearer one. Measure this path with `--input-hz N`, which injects a pointer
drag at N Hz through the same idle/wake loop.

A display may show every frame a whole refresh after the vblank that latched
it, however early the frame was ready: diffay composing at a fixed refresh on
the Intel laptop below does. The pacer takes frames shown whole refreshes late,
though ready earlier than any latch requirement asks, as the display's delay.
It keeps aiming at the latching vblank and predicts the display time that much
later, so the full rate holds; a frame shown sooner shortens the delay.

## Routing

**Graph.** Roads keep their node ids through ingest, so junctions are real
shared nodes, and turn restrictions find their via nodes. Vertices are
junctions, dead ends and closed barriers. An edge is the road between two,
with what the car profile makes of its tags: speed each way (a posted limit
discounted, or a class default; capped by surface), the posted limit
itself, class, and flags (ramp,
roundabout, toll, unpaved, destination-only, private, limited access).
Signals, stop signs and gates along it, or at its ends, are counted too.

**Turns are exact.** The search runs on segments, an edge driven one way,
and moves by turns, so turn costs and restrictions hold everywhere. Turns
aren't stored. They follow from each vertex's roads: everything allowed
except through a closed barrier, and U-turns only at dead ends or across an
ordinary road's junction. A small table removes what restrictions forbid.
Via-way restrictions copy the via segments, so the forbidden or forced
sequence is exact while each road on its own stays drivable. A turn costs
its time (a logistic of its angle, more across oncoming traffic, which knows
which side traffic keeps to) plus what the junction adds.

**Cut-off roads.** A driveway mapped one way out of a garage whose ramp isn't
mapped, or a stub of road its junction misses, can't be driven to, or away
from. The main network is every set of segments at least 1000 large that
turns connect each to each (a continent, or an island's roads). Edges no drive
from it arrives on are flagged unreachable, and edges from which no drive gets
back to it trapped. A destination goes on the nearest road not unreachable,
and a start on the nearest not trapped, unless those are all that's near; so
a place behind a building's exit ramp is reached by its street. A network
with no set that large flags nothing.

**Overlay (CRP, as OSRM's MLD).** Junctions are bisected recursively by
inertial flow: project onto a line in eight directions, take the outer
quarters as source and sink, cut by max flow with each road costing its
directions. The directions' flows run at once, and each gives up once it
exceeds a cut another has found. A part of over a million junctions is cut
where it's thin on a coarser graph first: clusters of 16 junctions (never
joined across a ferry or a border), bisected the same way, the cut then
refined by one flow through the clusters within six steps of it, everything
beyond held to its side. A continent's top cuts take seconds, not minutes,
and the overlay is as good: North America's levels have the same boundary
segments to within 1% but for the top two, and queries are as fast.
Vertices are renumbered so every cell, at every level, is a range. Levels are cells of at most 256, 4096, 65536 and so on. For each
cell and metric, a matrix holds the cost from each segment entering it to
each leaving it. Customizing a metric computes the matrices bottom up, a
level's cells in parallel. A query is a bidirectional search that goes turn
by turn near its ends and crosses other cells a matrix at a time. It then
unpacks the matrix hops by searching each cell again below.

Every entry and exit in the overlay carries the vertex it reaches (or leaves)
and its boundary level. A search crossing cells, and the in-cell searches of
customization and unpacking, then read only the overlay's compact per-cell
lists. Away from a query's ends, the network itself (edges at 32 bytes, spread
over 4 KB pages) is never touched. That cut a continental plan's resident
pages to a third.

This was chosen over CCH by measurement. On the edge-based graph, CCH made
7 to 12 arcs per segment (2.8 GB for Michigan, about 25 GB for North
America, plus 8 bytes an arc for every metric). The overlay is 3.2M weights
per metric for Michigan, about 13 MB.

**Metrics.** Fastest (time), shortest (distance with a little time) and
economical. Economical is time plus energy at a fixed rate (four minutes a
litre of petrol, two a kilowatt-hour of charge), by the typical car of the
powertrain (below). Avoiding highways, tolls, ferries
or unpaved roads multiplies their cost and charges for getting on, so a
route that needs one still finds it. Fastest, and fastest avoiding highways,
are precomputed in the file. Others are customized when chosen.

**Energy** (`route::energy`). What driving takes from the battery or tank,
by a physical model of the car:
- **The wheels' work:** rolling resistance, air drag, and the kinetic energy
  of gathering speed. Slowing gives that to the brakes, or, with a motor,
  partly back to the battery.
- **Drawn besides:** an electric car's electronics and climate, or an engine
  turning over with no load (Willans' line), stopped too.
- **Along a route,** each road at its posted limit (else its expected speed
  undiscounted), unpaved roads rolling 1.8 times harder. Traffic slows the
  car between junctions by kind of road: 0.2 times a kilometre to 90% on a
  freeway, 2 to half speed on a town street. On top of that, stops at signs,
  half the signals, the waits there, and slowing for turns.
- **The air outside** (`--outside`, or by default a climatology from latitude,
  day of the year and hour) thickens with cold and stiffens tires. It sets
  the cabin's load: a heat pump (COP 1.3–3.5 by temperature) or a heater
  against 110 W a degree below 18 °C, plus the battery kept warm below
  freezing. An engine heats the cabin for nothing, but cold oil drags. Air
  conditioning runs on an electric compressor, or a belt one.
- **The road is taken as level:** there's no elevation to climb.

The default cars are well documented ones:

| car | mass | CdA | stored | steady 70 mph |
|---|---|---|---|---|
| Tesla Model 3 Long Range AWD (electric) | 1925 kg | 0.51 m² | 75 kWh | 157 Wh/km (tests 150–160) |
| Toyota Camry 2.5 L (combustion) | 1600 kg | 0.62 m² | 60 L | 5.5 L/100 km (65 mph: 5.1; tests 46–47 mpg) |

The Model 3 fast charges at 250 kW tapering as it fills, so 10–80% takes
about 29 minutes; filling up takes 6. St Johns to Ann Arbor (137 km, mostly
75 mph freeway) is estimated at 166 Wh/km and 6.0 L/100 km (39 mpg, the
Camry's EPA highway figure). Driven by the simulated car (`D`), metered as it
goes, it drew within 1% of that for both. Freezing weather takes the
Model 3 some 25% more at 55 mph.

A file (`--vehicle car.conf`) describes another car in `key = value` lines:
- `base` (`electric` or `combustion`);
- `mass_kg`, `rolling_resistance`, and `drag_area_m2` or `drag_coefficient`
  with `frontal_area_m2`;
- `efficiency`, `regeneration`, `auxiliary_w` or `idle_l_per_h`;
- `battery_kwh`, or `fuel` with `tank_l`;
- `reserve`, `charge_kw`, `charge_to`, `heat_pump`, and `level`.

A real car would fit these to itself and its driver (and know its outside
temperature, tire pressure, and whether the heat is on). These are the
fast models it would tune.

The car's level is how full it is now. Driving the route (`D`), the
simulated car meters it from its speed and acceleration each frame. With a
real fix, it's metered from the fix's movement. It isn't shown (no gauge)
but feeds every estimate. Leaving a stop to charge or fill up, the car is
taken to have done so.

**Guidance.** A step is a decision point where the route's way isn't the
obvious one. Staying on a freeway past its ramps is one only where a lane
that went on before leaves by the ramp (an exit only lane, told from one
added for the exit by the lane count before). Steps are:
- turns, by angle;
- keeping left or right at forks;
- freeway exits, to the side they leave, with the exit's number (a split
  ramp's own `junction:ref`, 12B of 12), destinations and the routes it
  reaches;
- roundabouts, with the exit number;
- U-turns, at a vertex or by way of a crossover: the turns into a
  turnaround and round it (a divided road's median crossover, Michigan's
  "Michigan left", or one between frontage roads) back onto the road it
  left, going the other way, are one U-turn.

The card keeps a step until it's been made: a roundabout's until its exit,
a turnaround's until the car's back on its road, a fork's until the forks
folded into it are passed (those in quick succession onto the same road, as
across a toll plaza's booths), at no distance while it's being made. A road
straight on past a slip lane leaving it is no fork.

What the road taken is signed to comes from `destination`, the street it's
signed as from `destination:street`, its routes from `destination:ref`, and
"TO" routes from `destination:ref:to`; on a two-way road only their
`:forward` and `:backward` forms count, as the wiki has it. Each kind of
legend is kept apart, as guide signs set each apart: a signed street names
the road taken ("Turn left onto Sterling Highway"), except off a ramp,
whose street is where it leads. Where the road taken says nothing, as off a
ramp's end, it's what the lanes taken are signed for (`destination:lanes`,
`destination:street:lanes`, `destination:ref:lanes`...), kind by kind
where they agree: "Turn left onto M-21 toward St Johns". A destination
that only restates the routes ("US 127 South", or a lane's "AK 1 South")
isn't said again after them; its direction goes on the route's marker.

Lanes come from `turn:lanes` at the junction its way ends at, not the side
streets it passes; or from the road before, if the last stretch is short or
reached across splits where no other road joins and the lane count holds;
or, where a one-way road forks off as a slip lane, from the road it leaves
when the turn is from its outside lane. On a two-way road, `turn:lanes`
with no direction applies both ways, as OSRM reads it; `turn` alone applies
to every lane; a center turn lane (`turn:lanes:both_ways`) is turned from
anywhere along its road, and left out at a junction with no turn to its
side (a ramp's on the right). Lanes closed to cars (`access`, `vehicle`,
`motor_vehicle`, `motorcar:lanes`, and bike lanes the lane count leaves out)
aren't shown; those reserved for buses, taxis or carpools (and their
`:conditional` forms) are shown but lit only where no other lane leads the
route's way. Each indication is matched to the junction's options by angle,
in order, and the lanes leading the route's way are marked, one arrow a
lane; marks pointing more than 75° from the way they'd lead are taken to be
for another junction, and dropped. A turn to the outermost road on a side
that no lane is marked for is taken from the outside lane on that side.
Where lanes are signed (`destination:lanes`, `destination:ref:lanes`...),
each leads the options it shares the most signs with, narrowing the marked
lanes or standing in for missing marks; a lane signed for none of them
(`none`) is as its marks say. A lane merging into its neighbor
(`merge_to_left`) leads where that one does, and is shown straight on. Where another step follows close
behind, only the lanes on its side are marked. Before a freeway exit with
no lanes marked, a lane added before it (the road before has fewer) that
the freeway loses past it, as many as the ramp has, is the ramp's: three
lanes on, two past and a one-lane ramp, the outside one. At a roundabout, the
indications are matched to its exits instead, by the turn each makes from
the way in.

A step is announced as the MUTCD places the signs for it:
- from 2 miles out for a freeway exit or split (§2E.23);
- elsewhere, at Table 2C-3's Condition A distance for the road's speed, or
  where the turn lanes begin if that's further back (§2B.30), or that far
  before lane changes are barred (`change:lanes`).

Distances are given as those signs give them (§2E.23 ¶07–08). The exits
along the route are each found on the corridor of the route it keeps to.
Where US 23 and M-14 run together, the split is US 23's exit 42 (M-14 east,
not taken), not M-14's. An exit whose numbered node is short of where the
route leaves the freeway is still the one taken.

**Presentation.** The next step is a green guide sign, top left:
- for a freeway exit or split, an advance guide sign with the exit tab on
  the exit's side, each route with its direction ("96 EAST"), the
  destinations and the distance; a ramp's routes are those it's signed for
  (`destination:ref`). A route's direction is its corridor's: the one whose
  exits the route passes there, so I-496 on its stretch north with US 127
  is West, not a guess from the heading. Keeping to a freeway while the
  keeping is still well ahead, the sign is a pull-through: the route and
  direction, straight on;
- at a roundabout, a sign in the form of the MUTCD's curved-stem lane-use
  arrows for roundabouts (Figure 2B-5 B, to its proportions): the stem
  bends out and round anticlockwise, an exit left of straight on leaving
  the bend where it heads that way, straight on bending back to the
  middle, a right turn curving off the stem's foot. Each exit's arrow peels
  off outward and points where its road goes, its head clear of the
  roundabout. The way taken is opaque, the rest of the sign translucent;
- elsewhere, the turn's arrow, the distance, the road with its routes and
  their directions, by the street its signs name, and under them the places
  it's toward ("1 SOUTH Sterling Hwy"; "Lake St" over "Business
  District"); onto a ramp, as its trailblazer: the freeway's routes, each
  with the direction it's joined in ("23 NORTH Flint"); arriving, a
  destination's mark, a ring about a dot.

**Local conventions.** How a place presents its roads (`format::conventions`,
by the ISO 3166 code of its jurisdiction) is chosen for each sign by the
place the sign is about: the guidance card by its step's junction, each exit
list row by its exit, wherever the car is. The routing file records each
vertex's jurisdiction, its state, province or prefecture (`US-MI`, `CA-QC`,
`JP-13`) or country, from the admin boundaries the ROSM holds; a subset with
none goes by the routes its roads carry, then by which side traffic keeps.
A jurisdiction's conventions give:
- its distances: miles and feet with quarter miles on signs (US); kilometers
  to a tenth (Canada, Mexico); or, as Japan's signs, never a decimal: whole
  kilometers, and meters in round steps under one (150 m, 300 m, 1 km);
- which side traffic keeps to, and the clock (twelve-hour in the US and
  Canada);
- its sign system: the MUTCD's, Mexico's, Japan's, or one of the other
  markets' below.

Mexico's (NOM-034-SCT2/SEDATU-2022, and SCT's Manual de señalización vial
y dispositivos de seguridad, 2014, chapter II.4): destination signs are
green with white legends, as the MUTCD's, and route shields on them white
with black (§6.4.2.4); signs give destinations, never a compass direction,
so routes there carry none; an exit's number is on a white panel under its
destination sign, black "SALIDA 12" (§6.4.1.3.4, §6.4.1.4.4), and the exit
list letters SALIDA in a white block; distances under a kilometre are in
hundreds of meters, and past one in kilometers to a tenth at most
(§6.4.2.3.6). Its shields are the manual's (SII-7 to SII-9): the federal
highway's, with MEXICO across its band; a direct toll road's (cuota),
the same with a "D" under the number; and a state's, the state's
abbreviation (its Table II.4-5: NL, QRO, Q ROO) across its band. The
manual has them only as small images, so `tools/signs/mx_shields.py` traces
their outlines and letters them in the FHWA series nearest the manual's
(its Serie 4 and 5 for two and three digits, C and B; Serie 3, D); drawn
taller than a plain marker (1.6×), as their numerals stand under a band.
Federal highways come from `MX:MX` or `MX:MEX` relations (as most have it)
or refs "MEX 15", a toll road's "MEX 15D"; a state's from `MX:QRO` (the
State of Mexico's `MX:EM`, its shield's MEX) or "QRO 40"; they're said as
the refs are written, MEX 57D, QRO 40. Mexico's shields come only from
Mexico, and only they there. Real signs often fall short: worn, missing,
or a state's own design; the map and cards show the norm's.

Japan's (道路標識令, after MLIT's chart): guide signs are blue on ordinary
roads and green on expressways, lettered white; Japanese in a rounded gothic
on blue (Kosugi Maru, at its own weight) and a square one
on green (Noto Sans JP Bold), its romaji under it in a condensed gothic
(Noto Sans Condensed); exit numbers boxed in white in the sign's color (Shuto's
too: C22, 301), junctions and service areas in boxes of their own (JCT, SA,
PA); distances with the unit set small after the figure; and lane-use panels
with their lanes lined off, dashed between and solid at the edges, as
進行方向別通行区分 signs have them. The archive letters only the characters
Japan's signs there would use (3,194 for the whole country). Romaji comes
from each name's `name:en` (or `name:ja-Latn`, `name:ja_rm`), else from
the places and roads a destination names, as those are tagged: 横浜 is
"Yokohama", matched with 市, 区 and 駅 taken off both sides; 北陸道 and 名神
are the expressways' short names, with the English most of their ways and
route relations agree on; 播磨新宮 is the place 播磨新宮IC is named for; and
方面, 出口 and notes in brackets are passed over. A list of names is set as
the best signs set it, each name's romaji centered under it, 中黒 between the
Japanese over a slash between the romaji. The romaji are gathered off the
frame the first time a sign asks for them, and what was drawn without them
is drawn again once they're there. A junction signed for nowhere is
listed by its own name (つくばJCT, "Tsukuba"). Shields on a sign keep their
proportions, their numbers no taller than an exit number's; those in the
sign's green, expressway numbers and crests, are set off from it by a white
hairline, dimmed with the sign at night. Where a road's known only by name
(首都高速湾岸線), the list takes its conventions from where the road is.

The other markets (Toyota's largest by sales: Britain, France, Germany,
Italy, Spain, the Netherlands, Belgium, Poland, Czechia, Turkey, China, Hong
Kong, Taiwan, Korea, Australia, New Zealand, South Africa, Malaysia, the
Philippines, Indonesia, India, Pakistan, Thailand, Vietnam, Brazil,
Argentina, Saudi Arabia and the Emirates), and Russia, Ukraine and their
neighbors (Belarus, Moldova, Kazakhstan, Georgia, Azerbaijan, Mongolia,
North Korea, Norway, Finland, Estonia, Latvia, Lithuania, Slovakia, Hungary
and Romania) each have their own, from their
national standards (TSRGD and the Traffic Signs Manual, the IISR, StVO and
RWB, DPR 495/1992, Norma 8.1-IC, GB 5768.2-2022, TPDM, the Freeway Bureau's
drawings, 도로표지규칙, AS 1742.15, MOTSAM, SARTSM, JKR's Arahan Teknik, PM
13/2014, IRC:67, the DOH manual, QCVN 41, CONTRAN's manual, the DNV's,
SHC 602, TR-511, GOST R 52289 and 52290, STB 1140, DSTU 4100:2021, ST RK
1125, MNS 4597, N300, Traficom's annexes, VL 6.1 and others; the sources and
their gaps are in each
country's `signs-<cc>/SPEC.md` beside its PDFs). A route there is a
`SHIELD_COUNTRY` whose class names its marker (`format::countries`: "GB:M",
"ZA:R3", "CN:S:JS"), read from refs and networks by the country's own rules
and nowhere else ("M1" is a British motorway, an Australian one and
Johannesburg's metro route, each in its own country; "A 1" in Bavaria may be
Augsburg's county road, so an Autobahn's needs an Autobahn), refined by the
way (a British A road that's a trunk is a primary route, on green; a Spanish
road's box takes its `ref:colour`, and any motorway's is blue), with
Europe's E routes from `int_ref` where the country signs them. Each class's
marker is built from its standard's dimensions by `tools/shields/countries.py`
(paint as SVG, the legend's box in `signvecs/countries/markers.tsv`), the
legend as signed ("A 6", "N-340", "SS 16", "G4001", "QL.1A"); a marker's
own letters and words are drawn into it (South Africa's N over its number,
China's 国家高速 band and each province's 苏高速, India's NH). The cards
take each country's colours by the class of road the sign is for (Britain's
motorways blue, primary routes green with yellow numbers, other roads white;
Germany's Autobahn blue and every other road yellow; Italy's autostrade
green and other roads blue; China's expressways green, ordinary roads blue;
South Africa's dual freeways blue), its exit mark (Britain's junction
number white on black; France's capsule and Germany's frame after the exit
pictogram; China's 出口 tab with its number on a white oval; Taiwan's yellow
tab; Victoria's white EXIT panel; Mexico's SALIDA), Australia's and South
Africa's route numbers lettered yellow instead of shields, brackets for
routes reached by way of the road (Britain, New Zealand, South Africa, the
Emirates), compass words in the country's script (东, 東 EAST, 동E), its words
for areas and closures, its distances (Britain's yards and "1¼ m";
continental Europe's "1500 m" and decimal comma), and road names abbreviated
only where English is the signs' language. Chinese, Taiwanese and Korean
text is lettered in bold gothics of each (Source Han Sans CN, TW and KR), the
characters its roads use collected per script; letters the FHWA series lack
(Ł, Đ, ş, and Cyrillic) come from a condensed sans, Georgian from a
condensed Georgian. Cyrillic refs are read with their Latin lookalikes
("М-11" or "M-11"), the way OSM mixes them, and markers letter those
("M11", Ukraine's "M-06", Belarus's "M-1"); Russia's, Belarus's, Ukraine's,
Kazakhstan's and Mongolia's signs give their distances in Cyrillic ("800
м", "12 км"). North Korea signs its roads by name alone, so has no markers. `ANNAIKI_SHIELD_TEST=all` draws every
marker with one to four characters; `tests/abroad.rs` drives an exit in
each market, rendering each to `ANNAIKI_SHOTS` for review.

Below it, within its advance distance, is an arrow-per-lane panel: white
arrows for the lanes to use, faded for the rest. Lane-use arrows are built
into the atlas as exact distance fields, so arrows sharing a lane join
without seams. At a roundabout whose lanes in are tagged for every exit
(but the way back), the panel is a sign a lane in the same form, with the
exits its lane is for, and the central island on the inside lane's, lit
with it when that lane leads the route's way.
Elsewhere at roundabouts there's none, the one sign not telling lanes
apart, so it has no island. Roundabout signs are drawn with the
interface, each layer one shape, so where arrows overlap the translucent
part stays even.

## Spoken guidance

`route::speech` says a route's steps. What's said is first put without
words (`Say`), then worded in the voice's language. Units, and idioms that
follow a place's signs, come from the place a step is at.

By default each place is spoken of in its own language
(`speech::local`), so its names are read as they're meant to be:
- Quebec's prompts are in French ("Dans 2 kilomètres, serrez à gauche sur
  l'autoroute 40"), and a drive from Ottawa changes voice at the border.
- So are Puerto Rico's in Spanish, Flanders' in Dutch, and Ticino's in
  Italian.
- A place whose language isn't spoken gets English.

A configured locale keeps one voice throughout (`Voices::Fixed`).

**Languages.** English (American, and British for the Commonwealth),
Japanese, Mandarin (simplified, and traditional for Taiwan, Hong Kong and
Macau), German, French, Spanish (Spain's, Mexico's, and the rest of the
Americas'), Italian, Portuguese (Brazil's and Portugal's), Dutch, Russian
and Korean. Some of what differs:

| | |
|---|---|
| Britain | "In 300 yards", "towards", "at the second set of traffic lights", "the M40", motorway exits by junction ("At junction 4, take the exit") |
| US | "In 1000 feet", "at the light", routes as said ("I 96", "U.S. 127", "M 21") |
| Japan | "およそ300メートル先、二つ目の信号を右方向です", "まもなく", "その先", destinations' 方面 rather than roads, "しばらく道なり", toll booths, "目的地周辺です。音声案内を終了します", the opening caution |
| China, Taiwan | "前方300米，右转，进入中山路", 公尺 in Taiwan, "随后", the trip's length and time at the start, "已到达目的地附近，本次导航结束" |
| Korea | "300미터 앞에서 우회전입니다", "잠시 후", "이어서", 방면, toll booths |
| Germany | infinitives ("In 300 Metern rechts auf die Hauptstraße abbiegen"), "Jetzt", "Bitte wenden", roads' articles by their type word |
| France | "Dans 200 mètres, tournez à droite sur la rue de Rivoli", "au feu", "serrez à gauche", "direction Lyon" |
| Spain, Mexico | usted; Spain's "rotonda" and "cambie de sentido", Mexico's "glorieta", "dé vuelta" and "carretera federal" |
| Netherlands | the distance after the verb ("Sla over 300 meter rechtsaf"), "daarna" |
| Russia | numbers' plural forms ("2 километра", "5 километров"), names in the accusative ("на Тверскую улицу") |

Names a voice can't read are said in the Latin alphabet where the routing
file has it (Japan's romaji), else left out. Destinations that only
restate the road's route, as bilingual signs do ("417 East / 417 Est"),
are left out. Numbers on German autobahns'
and Bundesstraßen' signs are said with their letter ("A 100").

**When.** Most voices speak twice ahead of a step: once far enough out to
get in lane (20 s at the road's speed, at least its advance sign's
distance), and once as it's made (4 s out). On fast roads there's a third,
earlier prompt (45 s out). Freeways get prompts from 2 miles or 2 km
(1 mile in Britain) and from ½ mile or 500 m. Japan's, China's and Korea's
voices count down further: 2 km, 1 km, 500 m on expressways, and 700 m
and 300 m on fast roads. Distances are said at round values ("In half a
mile", "およそ700メートル先"), so a prompt is spoken where its distance is
true.

What's said is kept short:
- A step close behind another is said with it ("…, then turn left").
- After a step, a long way to the next one is said once ("Continue on I 96
  for 38 miles", "この先、およそ31キロ道なりです").
- Keeping to the road at a split is said once ("Keep left to stay on I 96").
- Lanes are said only in the last prompt before the step.

Traffic lights are counted from where a step is said: "at the second
light". `akr route … --speak <locale|local>` prints what's said over a drive,
where, and in which voice.

**Out loud** (`viewer::speak`). Each prompt carries its voice. Each place
gets its own language unless `ANNAIKI_SPEECH` names a locale to keep to
(`off` for none).
- On Linux, Kokoro speaks English, Japanese, Mandarin, Spanish, French,
  Italian and Portuguese. Every two seconds the announcer forecasts what it
  will say next: it copies its own state and drives ahead at the roads'
  speeds, so the forecast matches what's later said, word for word. That
  speech is made ahead of time and kept, and what's due plays at once.
- Languages Kokoro lacks (German, Dutch, Russian, Korean) are made by eSpeak
  NG's library, ahead of time the same way.
- It's played natively through PipeWire, on a thread of its own: a playback
  stream for each prompt (role Notification, named for Annaiki), fed as
  PipeWire asks, drained, then closed. `ANNAIKI_SPEECH_SINK` names the sink
  it goes to (a car's guidance channel, say). Without PipeWire it goes to
  `pw-play`, `paplay` or `aplay` as a WAV; without eSpeak NG, or on other
  systems, Speech Dispatcher, eSpeak NG's command or macOS's `say` speak
  the text as it comes.
- `ANNAIKI_SPEECH_VOICE` picks a Kokoro voice.

**Kokoro** (`crates/kokoro`). Kokoro-82M v1.0 runs through ONNX Runtime,
loaded from the system. A sentence takes about a tenth of its length to
make on four threads. Its phonemes are what misaki gives the model, ported
to Rust:
- English: misaki's gold and silver lexicons, its -s, -ed and -ing rules
  and stress, "the" and "to" by what follows, and eSpeak NG for other
  words. Route and exit numbers are said in pairs ("one twenty-seven").
- Japanese: readings from IPADIC by vibrato, misaki's word grouping, then
  its kana table, with ん and っ by what follows.
- Mandarin: jieba's words, pinyin, misaki's pinyin-to-IPA with tones as
  arrows, and cn2an's numerals.
- Spanish, French, Italian and Portuguese: eSpeak NG, mapped as misaki
  maps it. Latin America's Spanish uses eSpeak's es-419. French "Est" is
  written "Èst" first, as eSpeak otherwise reads it as the verb.

`tools/kokoro/fetch.sh` downloads the model, two voices for each language,
the lexicons and the dictionary to `~/.local/share/annaiki/kokoro`
(`ANNAIKI_KOKORO`). A prompt in each language transcribes back word for
word with whisper large-v3.

## Search

Addresses, streets, places (POIs, brands, kinds of place) and localities,
found by what's typed, and ranked by where the search is: near the car, along
the route, or near a point on the map. Every result carries the road position
to drive to, so choosing one plans straight to it.

**Shards are the routing file's cells.** The search file (`.aks`, beside the
`.akr`) keeps everything in shards, one per cell of the routing partition at
level 2 (cells of at most 4,096 junctions; 1,702 for Michigan). Streets,
addresses and places go in the shard of the road they're on. A search near the
car or along its route reads the shards around the roads it searches; the
partition is spatially compact, and so is the file. A shard is three zstd
frames, unpacked only when a query needs them and cached (96 at most):
- streets: name, localities, postcodes, point, road position, and how many
  addresses it has between which numbers;
- addresses, street by street, read only for a street matched with a number
  in its range;
- places.

Resident beside them:
- a word dictionary, binary searched by its blocks' first words, with each
  word's shards and the localities it names;
- localities and postcodes, with their shards.

**Building it** (`tilegen search`):
- Localities:
  - admin boundaries: states, counties, townships, cities and villages;
  - place nodes, each merged into the boundary of its name around it;
  - the towns addresses name (`addr:city`), as postal towns where they're
    neither. A street's localities include the postal town its addresses
    give, so an address in a township finds by the town on its envelope.
- Streets: the routing file's named roads, grouped by name within a
  locality and shard.
- Addresses: each goes on the nearest stretch of the street it's addressed
  on (by name), not just the nearest road. Interpolation lines are kept as
  lines.
- Places: each goes on the nearest road a car can stop on (not a freeway or
  its ramps) and a drive arrives on. A building known by its name (an office's) is a place too,
  unless a place of the same name is within 250 m. Kinds come from a table of categories with what people call
  them ("gas", "coffee", "ev charging", "party store"), in the plural too
  ("rest areas", "pharmacies"); brands and other names
  are searchable words too.
- Fast chargers are a kind of their own, found by "ev charging" as any
  charger is, and on their own by "fast charging" or "supercharger". A charger
  is fast if it's a Tesla Supercharger, or if a socket gives 50 kW or more,
  or, where no output is given, if it has a DC socket (CCS, CHAdeMO, Tesla's
  Supercharger, GB/T DC). A NACS socket alone may be a destination charger.
- A filling or charging station keeps its identifiers, for operator
  preferences and for apps that coordinate with operators (prices, a free
  charger, a discount): operator, network and brand with their Wikidata
  items, `ref` and every `ref:*` (`ref:afdc`, the US DOE's station id;
  `ref:EU:EVSE`; `ref:ocm`, Open Charge Map's; `ref:tesla`...), capacity, and
  each socket and what it gives. `aks find` prints them. A station's card
  says its network and the most it gives ("Blink · up to 120 kW"). Files
  built before these (version 1) still read, without them.
- Each address and place keeps its side of the road.

**Text** is folded (case, accents, apostrophes), and each word takes one
canonical form: street types and directions abbreviated as USPS does, French
types and directions, ordinals as numbers. "St" is Street and Saint alike;
both sides fold the same way, so it never needs deciding. Japanese folds as
Japanese search does: katakana as hiragana, full-width letters and figures
as ASCII, a word breaking where Latin or figures meet it ("東京IC"); its
words are never taken as misspelt. A Japanese place is found by its name, its
readings (`name:ja-Hira`) and its romaji, which a query in Latin letters is
held to instead of the Japanese: "Tokyo Tower" is 東京タワー, ahead of a hotel
called IT tower TOKYO. Kinds of place are asked for in Japanese too (駐車場,
コンビニ, ガソリンスタンド).

**Japanese addresses** name no street: 東京都中央区京橋一丁目7番2号, or 京橋1-7-2. The
district (its 丁目, numbered in figures, or its quarter) stands for the
street and the block and building numbers ("7-2") for the house number, in
the index and in a query read as one (a prefecture and municipality off its
front, the prefecture narrowing the municipalities of that name, two bare numbers read both as 丁目 and 番 and as 番 and 号). Results
are written as Japan writes them, the numbers after the district. Japan:
300,662 addresses and 1.9M places.

**Point codes in Japan.** A point in Japan has a code (crate `chigou`): its zone, a 30×30
block and a 30×30 unit within it, and a 10×10 core of about 3 m, written as
the zone (from 1), block and unit, grouped in threes from the right, then
`*` and the core: `1 554 652*22` is Tokyo Tower. A search that's a code
(spaced or not, in full-width figures too, its core optional) is the point
it names, on its nearest road; a place's card in Japan gives its code.

**Plus codes.** Anywhere, a point has an Open Location Code (crate
`pluscode`): pairs of base-20 digits for latitude and longitude to the
tenth, then a 5×4 grid a digit, `86MQ2C2X+53`. A search that's a full code
is the point it names, on its nearest road; a short one (`2C2X+53`) is the
nearest such point to the town after it (`2C2X+53 St. Johns`), else to
where the search is. Along a route a code is kept however far off it lies.
Outside Japan, a place's card gives its plus code. The crate passes the
specification's encoding, decoding, shortening and validity tests.

**Codes as they're typed.** While nothing but a code matches what's
typed, the map moves to the cell typed so far, narrowing with each
character: a plus code's from its first pair with a letter (`86MQ` is a
degree square, `86MQ2C` a twentieth of it), a code in Japan's from its
zone, then its block, unit and core as each group is whole. Digits alone
aren't read as a plus code, nor as Japan's outside it; not while
navigating.

**Queries aren't parsed once.** Each word gets the roles it could have:
- a house number first (`12B`, `71-21`, `N123W4567`, `123 1/2`);
- a unit after "Apt" or "#";
- a ZIP code or Canadian postcode, or a state or province, at the end;
- a locality after a comma, or as the last one to four words;
- a kind of place.

Each reading is looked up, and the index decides between them. "NE" may be
Nebraska or northeast; "Maine" may end "Village of Maine". A house number
that finds no address is tried as part of the name: "7 Mile Rd",
"1 Under Bar & Grill". Matching:
- a word being typed matches the start of a word, or of the word an
  abbreviation stands for ("aven" finds Ave);
- a long word may be misspelt by a letter or two ("Steret" for Street);
- a street type or direction may be left out, at a small cost, but a
  different one costs more: East isn't West;
- a locality matches only whole: "Lansing" isn't East Lansing, though
  "Bath" is Bath Charter Township.

**Ranking by where the search is.** The words pick the shards to read: those
holding every word, within the locality or postcode named. They're read
nearest first, stopping once enough good matches are in hand and the next
shard is well beyond them. Then:
- **Near the car:** by driving time, from a search over the overlay out of
  the car's road (its heading counted: what's behind costs a U-turn). It
  stops at the nearest few results. Results are goals in the search's own
  queue, so the nearest are exactly the nearest. Arriving across a busy road
  costs 30 s more, which the route planner charges too, so a place on the
  near side wins a close call. Arriving at a place on a private road or a
  parking aisle doesn't pay the planner's charge for using one: it's what
  they're for.
- **Along the route:** by the time a stop adds, leaving the route and
  rejoining wherever is best. Two searches over the roads (each within the
  detour allowed) give it: one out from every segment of the route ahead at
  once (each starting at the cost of reaching it), one back to them (each at
  minus that). A stop's added time is the sum. The best per stretch of road
  is listed, in the order they're passed. Shards are read in the order the
  route passes them.
- **Near a point:** by distance from it, with drive times from the car too.

The route planner arrives on the side a result is on. Guidance says which
side the destination is on.

**Measured on Michigan** (OSM: 1.6M addresses, 426k streets, 334k places, 10k
localities): built in 14 s at 1.6 GB allocated; a 37.5 MB file.
`aks eval` asked for 500 of the file's own addresses and places, picked at
random, as people write them:

| asked as | found first | in the top 5 | median | 95th percentile |
|---|---|---|---|---|
| "1234 Main Street, Town" | 99.4% | 99.4% | 0.5 ms | 2.1 ms |
| abbreviated ("Main St") | 99.6% | 99.6% | 0.4 ms | 1.5 ms |
| no town, the car nearby | 99.0% | 99.4% | 1.2 ms | 6.0 ms |
| a word misspelt | 97.2% | 97.6% | 2.7 ms | 16.3 ms |
| lowercase, no commas | 99.0% | 99.0% | 1.7 ms | 14.7 ms |
| a place, with its town | 95.1% | 99.0% | 0.3 ms | 1.9 ms |
| a place, the car nearby | 98.6% | 99.2% | 5.9 ms | 26.9 ms |

Places missed are mostly another of the same name close by (a Meijer's gas
station for the Meijer).

Read cold with `aks find --memory` (from downtown Detroit):

| search | resident: search file | routing file | peak heap | cold | warm |
|---|---|---|---|---|---|
| "coffee" near the car | 0.8 MB | 1.8 MB | 1.9 MB | 22 ms | 3.6 ms |
| "Trader Joes" near the car | 1.7 MB | 4.7 MB | 8.6 MB | 69 ms | 15 ms |
| "gas" along a 146 km route | 2.0 MB | 15.7 MB | 9.4 MB | 122 ms | 56 ms |

**Measured on North America** (OSM: 44.1M addresses and 1.08M interpolation
lines, 8.97M streets, 5.27M places, 286k localities, 129k postcodes; 28,335
shards). Built in 2 min 53 s against the existing routing file, at 4.1 GB
allocated: an 864 MB file, about 20 bytes an address with everything else
included. The planet (161M addresses, 26.7M streets, 34M places; 111,033
shards): 20 min at 23 GB allocated, a 3.6 GB file.
- Accuracy (`aks eval`, 500 of each), found first:
  - an address with its town: 98.8%; abbreviated: 99.0%;
  - with the car nearby and no town: 98.2%; in lowercase: 97.6%;
  - misspelt: 84.2%. Most misses are a town name that repeats across states
    ("Independence"), given without the state;
  - a place with its town: 90.6% (95.4% in the top 5); near the car: 95.2%.
- Median query 0.5–8 ms; 95th percentile 10–48 ms (places near the car the
  slowest).
- Cold, from Detroit:
  - "coffee": 8.4 MB of the search file, 2.3 MB of the routing file, 8.7 MB
    peak heap;
  - "350 5th Ave, New York": 13.5 MB, 4.7 MB and 7.8 MB; 220 ms cold,
    14 ms warm;
  - "gas" along the 385 km route to Toronto: 10.4 MB, 17.1 MB and 9.4 MB;
    270 ms cold, 62 ms warm.

## Interface

Over the map, drawn by its own pipeline after the labels. Its two modes look
different, because what a driver needs from them differs.

**Browsing.**
- A search field floats at the top left. Opened, it becomes a sheet down the
  left, and the map frames what's found in the part the sheet leaves open.
- Before anything's typed, the sheet shows kinds of place (gas, charging,
  food, coffee, groceries, parking, hotels, pharmacy) and recent places.
- As text is typed, results come back with it. Each row has a badge for its
  kind, the name with the typed words in bold, where it is, and how far: the
  drive time by default ("Near me"), or the distance by "Map area".
- "Map area" holds the area it first searched while the sheet is out, so
  framing the results doesn't move it. Moving the map by hand brings up
  "Search this area" rather than searching again at every nudge.
- Choosing a result shows its card: kind and town, address, drive time and
  distance, and its opening hours read for now ("Open · until 5:00 PM",
  "Closed · opens Tue 6:00 AM").
- The card's Go plans the route. Without a GPS fix the map shows the whole
  route; with one, it follows the car.

**Navigating.**
- The sign-style guidance card keeps the top left, and the exit list keeps
  the right.
- A trip bar at the bottom left gives the arrival time, what's left, the next
  stop or the destination, a search and an end.
- Search there opens below the guidance and looks along the route first. Rows
  lead with the time a stop adds, colored by how much, and how far ahead it
  is. Kinds of place are the road's: rest areas and restrooms in place of
  groceries and pharmacies.
- A card's main action is "Add stop", which splits the trip into legs, with
  "Go here instead" below it. While the card shows, the map lays the way
  there out from the car, flat and framed in what the sheet and the exit
  list leave open. The route is planned off the main thread, kept from the
  car as it drives on, and drawn in the route's blue over the trip under way,
  which is grayed. Arriving at a stop offers Continue. Driving on from a stop
  continues by itself once the car is 150 m from it.
- Showing a stop on the map pauses following. It resumes when the search is
  put away, easing back to the zoom and tilt it had.
- The trip bar ends with how full the car will be at the end: in amber under
  the car's reserve, "Out of range" in red short of getting there.
- **Stops:** pressing the trip bar's summary opens the trip's stops and its
  end. Each one shows when it's reached, how far it is, and how full the car
  will be. A stop to charge at shows how long charging takes. Each can be
  moved up or down or taken off, and the legs are planned again in the new
  order. "Add a stop" searches along the route. A stop at a filling station
  (or a charger, electric) is for filling up: its time counts in the
  arrival, and the legs after it start full (charged to 80%).
- **Energy in results:** each place found shows how full the car would get
  there. The search thread plans a route to each from the car, 3–14 ms for
  twelve on the continent. Along the route, a place's card also says what
  a stop there adds: the way there and back to the route 5 km on, less the
  route itself.
- **Advice** comes up over the trip bar, worked out off the main thread. It
  can be taken, put away, or pressed to open its place's card:
  - **A greener way**, on each new leg: planned by the economical metric
    from where the car is. It's offered if it draws at least 5% less (and
    at least 0.3 kWh or 0.1 L), for at most 10% more time, at least a
    minute, never over ten. It's drawn in green under the route, and lapses
    once the car passes where the two part. Traverse City to Cheboygan
    electric: the lakeshore by Petoskey uses 24% less than I-75 for ten
    minutes more.
  - **A stop to charge or fill up**, where the trip would run under the
    car's reserve (10%, or 12% of a tank), looked into anew every 20 km and
    past each stop to charge. It's the station along that leg, at most a
    15-minute detour and 2 km short of running low, that's least out of the
    way, with arriving with more than the reserve counting against it (10
    minutes a full charge). Fast chargers come first; any charger if there
    are none. The card says why, how full the car arrives, and what the stop
    adds, charging included. St Johns to Marquette (600 km) at 40% charge
    takes two such stops.
  - **On a leg over three hours**, a break between 1.5 and 2.5 hours in at
    the station least out of the way.

**Text.**
- Fonts are the system's, found by fontique: SF on a Mac, the configured
  sans (fontconfig) on Linux. Characters the interface face lacks come from
  the system's fallback for their script, Japanese preferred for Han.
- harfrust shapes the text and skrifa draws the outlines. Each glyph is
  rasterized at the size it's shown into a coverage atlas, so text is crisp at
  any scale.
- Icons are shapes in code, drawn the same way.
- The field edits by grapheme, with selection, word moves and deletes, and
  paste.

**Input methods.**
- On Wayland, keys go through the keymap (xkbcommon), with compose sequences
  and the compositor's repeat rate.
- Input methods go through `zwp_text_input_v3`. The field enables it while
  focused and tells the method its text and caret rectangle, so candidates sit
  by the caret. What the method is composing shows underlined in place;
  commits and deletes apply as the protocol orders them.
- Text input works with no keyboard on the seat, as with a touch screen's
  on-screen keyboard. Keyboards that come and go are taken up again.
- On a Mac, the view is an `NSTextInputClient`: marked text, candidates by
  the caret, layouts and dead keys work as in any Mac app.
- Paste reads the Wayland clipboard, or the pasteboard on a Mac.

**Voice.**
- On Linux, with a Whisper model for `crates/whisper` (below), it's all in
  the viewer: the microphone is heard through PipeWire natively, a capture
  stream of its own at 16 kHz mono on a thread of its own, and Whisper runs
  in-process on the CPU. The model loads while the user is still speaking
  and stays loaded. `ANNAIKI_WHISPER_MODEL` names the model (turbo, small,
  base, large-v3, or a directory), else the first found of turbo, small,
  large-v3 and base; `ANNAIKI_WHISPER_WEIGHTS` how its weights are kept
  (`q4k` by default, `q8_0`, `released`, `q4k:run`). `ANNAIKI_MIC_SOURCE`
  names the source; `monitor:<sink>` hears a sink, for tests.
- It's steered toward what's around: while the user speaks, the search file
  gives the 2000 names nearest the car (and every 5 km of the next 60 of the
  route): places, their brands, streets, and localities counted nearer the
  more people live in them. Whisper leans toward them as it hears, and tries
  those near what it heard in its place (below).
- Otherwise the microphone is recorded through `pw-record`, `parecord` or
  `arecord` on Linux, and SoX or ffmpeg on a Mac, and whisper.cpp's
  `whisper-server` transcribes it. The server starts on first use, loads its
  model while the user is still speaking, stays warm, and ends with the
  viewer. What it says goes to `~/.local/state/annaiki/whisper-server.log`.
  `ANNAIKI_WHISPER_MODEL` picks its model, else the first found of turbo,
  small.en, medium.en, base.en and large-v3.
- The end of speech is told by its level: 0.8 s of quiet after speaking.
- A short phrase takes about 2.5 s with turbo in Rust on the Ryzen AI Max+
  395's CPU, and 0.7 s with whisper.cpp's large-v3 on its Radeon 8060S.
- What's said is read for intent:
  - "navigate to the nearest gas station" goes to the first result that isn't
    closed, after four seconds on its card, unless tapped;
  - "coffee along the way" searches along the route;
  - "find a pharmacy near me" searches nearby.
- `ANNAIKI_VOICE_FILE` (raw 16 kHz mono s16le) stands in for the microphone,
  for testing.

**Whisper in Rust** (`crates/whisper`). OpenAI's Whisper runs by candle
0.9.1 on the CPU, its kernels Rust too (candle 0.10 and 0.11 pull in
Oniguruma, in C, through `tokenizers`). The log-mel input (librosa's Slaney
filters) and the tokens' text (GPT-2's byte spelling undone from
`tokenizer.json`) are worked out here, so nothing else is needed; the
language is the one it sounds like.
- `tools/whisper/fetch.sh [turbo|large-v3|small|base]` fetches a model
  (config, safetensors, tokenizer, at pinned revisions) to
  `~/.local/share/annaiki/whisper/<name>`.
- A prompt in each of nine languages (Kokoro's, and eSpeak's German), on
  the Ryzen AI Max+ 395's CPU:

  | model | window | right | each |
  |---|---|---|---|
  | turbo | 30 s | 9 of 9 | 6.0–6.8 s |
  | turbo | 10 s | 8 of 9 (米 as 你) | 2.1–2.6 s |
  | small | 30 s | 5 of 9 | 2.1–3.4 s |
  | base | 30 s | 3 of 9 | 0.7–1.2 s |

  The viewer gives the encoder a 10 s window, or the speech and a second if
  longer. A window cut to the speech alone has the model say it over and
  over. With turbo, the encoder takes 1.9 s of a 10 s window and each token
  40 ms, the CPU's cores about 10 busy. candle has no GPU backend for the
  Radeon (CUDA and Metal only).
- Weights quantized are made from the released ones the first time they're
  asked for, and kept beside them (`model-q4k.gguf`); the safetensors may
  then go. Stored quantized, they're made floats again as they load, so
  they're as quick as released: q8_0 half the file and as sure, q4k about a
  quarter and nearly as sure. Run quantized (`:run`), they're smaller in memory too, but
  candle multiplies them a row at a time: 26.8 s a phrase at q8_0 built for
  plain x86-64, whose SIMD kernels candle builds only for AVX at compile
  time, 9.8 s at q8_0 and 4.9 s at q4k built for x86-64-v3.
- Steering. Each name is spelled in tokens three ways (starting a sentence,
  after a word, lowercased after a word) in a trie. As it decodes, a token
  that starts a name has 1 added to its log-probability and one going on
  with a name 3; just after a name, ending and the stop before it ("。",
  ".") have 2, as a place's name is where an ask for it stops. Names can't
  keep it from ending where it would. Then each name within a letter in
  three of a stretch of whole words heard is tried in its place (as written
  and lowercased, eight at most): the decoder scores each, with the end
  after it, against what it heard, and one within 6 of that is taken. A
  third repeat of the same tokens, or a sentence said twice, is cut.
- Measured by `cargo test -p annaiki-itest --test hearing -- --ignored`:
  in eight markets (Lansing, Montréal, Tokyo, Mexico City, Rome, São Paulo,
  Shanghai, Berlin), twelve names from the 600 nearest and four from 300 km
  off (not among those steered toward) asked for in the language, by Kokoro
  (eSpeak NG for German), and two asks with no name. A name's heard if its
  words, as search reads them, are in what's heard; an ask with none if
  it's heard exactly.

  | model | weights | file | near, as heard | near, steered | far | none | each |
  |---|---|---|---|---|---|---|---|
  | turbo | released | 1.6 GB | 55/96 | 66/96 | 19/32 | 14/16 | 2.3 s |
  | turbo | q8_0 | 885 MB | 56/96 | 67/96 | 19/32 | 14/16 | 2.5 s |
  | turbo | q4k | 470 MB | 54/96 | 63/96 | 20/32 | 14/16 | 2.3 s |
  | small | released | 923 MB | 44/96 | 59/96 | 15/32 | 11/16 | 1.1 s |
  | base | released | 277 MB | 34/96 | 49/96 | 10/32 | 8/16 | 0.4 s |

  Steering alone (no names tried in place) gave turbo 58; trying them,
  within 2, 59, within 4, 63, within 6, 66. Far names and asks without one
  are as they were. Many misses are the synthesized speech's: Kokoro's
  Mandarin says 导航 so that it's heard as 刀行, and eSpeak's "Navigiere" as
  "David".

**Tested** by screenshots of each state (`--ui`). The live paths were checked
in a headless sway, driven by a virtual keyboard and an input method:
- typing, arrow keys and Enter;
- composing Japanese (とうきょうえき underlined, then 東京駅 committed, and read
  back by the method as the field's text);
- a spoken "navigate to" through to the route.

## Tests

`cargo test` runs the integration suite in `crates/itest/tests`, a file per
area: the pipeline and tiles, routing, guidance and exits, lane assist (the
wiki's Lane assist examples and common lower-quality taggings), search, trips,
the interface, text input, map controls, voice, GPS, robustness, rendering,
real data and timing. Each test's doc comment says what it covers and what
must happen.

Most tests draw a small map as text, OSRM-style, and run it through ingest
and the routing, search and (where needed) tile builds:

```rust
let mut m = Map::grid(100.0, "
    a---b---c
        |
        d
");
m.way("abc", &[("highway", "primary"), ("name", "Main Street")]);
```

Trips run in `Sim`: the viewer's `App` a frame at a time on a simulated
clock, with keys, clicks, touches, GPS fixes and speech fed in and the
interface's text read back. Some tests need more, and skip without it:
- tile tests need the label font, `signvecs` and the FHWA alphabets;
- render tests need a Vulkan device;
- the live voice test needs a Whisper model (Rust's, or whisper-server's)
  and espeak-ng;
- real-data tests need `stjohns` and `michigan` in `ANNAIKI_DATA` (default
  `~/Downloads/osm-proc`).

Timing budgets are enforced with `--release`. Tests that show known bugs are
`#[ignore = "bug: …"]`, so `cargo test -- --ignored` lists what's broken.

**Test drives.** `drives <file.akr> <CC>[,<CC>…] [--trips n] [--seed s]
[--out file.tsv] [--only n]` (in `itest`) drives trips between random
junctions of each market, in town, across a city, out on the highways and
between interchanges, as `D` drives a route, at 60 frames a second, and
checks each as it goes:
- guidance: the card shows the maneuver the car's coming to until it's made,
  never the next while the car's still short of it; each maneuver the route
  makes (off the straightest way on, or at a fork, by the graph's own turns)
  has a step, and none ends before the turns it's for are made;
- the navigator keeps up with the car (where it doesn't because the fix is
  off, as dead reckoning out of a tunnel, that's the receiver's), and
  doesn't replan without cause;
- the car keeps its lane, pulls, brakes and changes its acceleration as
  drivers do, gets there, and stays parked there.

Each finding is written with where it is and the trip's ends, to replay with
`--route-from`/`--route-to`; `--only n` drives one trip of a run again,
printing each finding's steps, the ways at their junctions, and the moments
either side.

**Traced drives.** `trace <file.akr> <trips.tsv> [--out dir] [--images]
[--only name]` (in `itest`) drives chosen routes (each line a name and two
`lon,lat` ends) as `D` does and judges the car's motion as a driver's is
judged: its sideways pull against what drivers take at its speed, how fast
that builds (lateral jerk), weaving about the way it means to take, its body
past the paved edges its lanes give, over a near-side kerb (a 4 m return
assumed) or into the oncoming lanes turning. It writes `summary.tsv` and
`findings.tsv`; with `--images`, a picture of each finding and each turn
over Bing's aerial imagery (cached where `tools/cip` keeps it): the route's
line white, the lane meant cyan, the way planned magenta, the car's outline
every quarter second coloured by its pull, the kerb assumed orange. With
`--only`, every moment goes to `<name>-ticks.tsv` too. The paved edges come
from lane counts, so on hairpins and roads whose lanes aren't mapped they're
a guess.

`drives` and `trace` set the drive's clock (`ANNAIKI_DRIVE_UTC`, seconds
since 1970, which `D` reads too) unless it's given, so the receiver solves at
the same moments and a run repeats exactly.

## Measured on an Intel iGPU (UHD, Raptor Lake i5-1334U, 1920×1200, diffay)

North America archive, demo flight (zoom ±1.5 around the start, pitch up to
57°), 60 Hz. diffay drives the panel at a variable refresh while one window
has it to itself, and composes at a fixed one otherwise, where each frame is
shown a refresh after the vblank that latched it. Archives built before the joined lines and
ring guards still draw, with more points to draw and a square cut where each
ring closes; rebuild them for all of this.

| start | before | now |
| --- | --- | --- |
| z5, Detroit | 19 fps, 18 ms CPU, 24–30 ms GPU | 60 fps, 6.5 ms CPU, 11 ms GPU |
| z7 | 29 fps | 60 fps, 8.5 ms CPU, 9–13 ms GPU |
| z9 | 29 fps | 60 fps, 5 ms CPU, 10–11 ms GPU |
| z11–z15 | 60 fps | 60 fps, 1.5–4 ms CPU |
| z6–z10, Canadian Shield lakes | | 60 fps, 1–5 ms CPU, 5–11 ms GPU |

Headless, 1920×1200, GPU at its sustained clock (`ANNAIKI_SUSTAIN=n` with
`--screenshot` draws n more frames back to back and reports their median),
labels on a P-core (which idles between frames here, so these vary run to
run by up to 2×):

| view | GPU before → now | labels before → now |
| --- | --- | --- |
| z5 | 11.9 → 3.7 ms | 12.0 → 2.7 ms |
| z7 | 15.1 → 5.1 ms | 15.9 → 2.8 ms |
| z9 | 8.8 → 3.5–4.2 ms | 12.4 → 1.7–2.9 ms |
| z11, pitched 60° | 15.1 → 7.4 ms | 8.7 → 1.1–2.8 ms |
| z8 over the Canadian Shield | 36 → 12 ms | 20 → 4 ms |
| z8, pitched 57° | 39 → 13.5 ms | 33 → 11 ms |
| z6, pitched 57° | 66 → 17 ms | 20 → 4.6 ms |

On the M1 the same changes take z9 from 3.9 to 1.7 ms of GPU and z11 at 60°
from 8.7 to 5.6 ms; on the Radeon, z5 to z9 from 0.5–1 ms to 0.35–0.4 ms and
label placement there from 5–7 ms to under 0.7 ms.

## Measured (Radeon 8060S / Strix Halo, 2560×1440 at 165 Hz, diffay)

- Demo flight: 0 missed frames. All 2,562 intervals in a trace are exactly one
  refresh, and every paced frame was shown within ±4 µs of its target vblank.
- Frame start to first pixel out: p50 2.4 ms, p99 2.8 ms.
- CPU per frame in dense places, headless sway (p50 / p99.9 / worst after the
  first frame): Tokyo flown through z11–z14, 0.87 / 2.66 / 2.84 ms; panned and
  zoomed at z15, 0.40 / 2.16 / 2.40 ms; driven on the Shuto zoomed out to
  z13.5, 0.77 / 2.08 / 2.26 ms; Detroit's freeways driven at z16, 0.30 / 1.19 /
  2.05 ms. Label placement is three quarters of it.
- CPU about 0.3 ms per frame including label placement; GPU about 0.3 ms.
- St Johns + Lansing archive, z4–z14: 32 MB raw, 16 MB stored.
- Routing, North America (74.5M vertices, 93.7M edges):
  - build: 7.4 min at 14.5 GB allocated, 3.5 min of it partitioning; 7.6 GB `.akr`;
  - overlay: 46M weights per metric (185 MB), customized in 17 s on 32 cores;
  - Seattle to Miami (5,297 km): planned in 43 ms from a cold map, 5,569 segments settled.
  - St Johns, MI to Hamilton, ON (439 km), from a cold page cache: the plan reads 13.7 MB of
    the file, 16.2 MB with its guidance and exits, and peaks at 0.5 MB of heap (25.5 MB
    for the whole process). `akr route ... --memory` measures this.
- Routing, the planet (293.6M vertices, 366.9M edges, 3,161 jurisdictions,
  6 levels): built in 35 min under a 60 GB cap, a 30.3 GB `.akr`; Paris to
  Berlin (1,053 km) planned in 209 ms from a cold map.
- Routing, Michigan: queries average 4 ms, identical in cost to plain search
  (which takes about 2.5 s).

## Next

- Search: search along the route through the overlay
  rather than turn by turn; freeway exits' services precomputed (each exit's
  nearest places by kind, with what a stop there adds); house number ranges
  where there are no points (TIGER, Canada's National Road Network) and
  denser address points (the National Address Database, Statistics Canada's
  Open Database of Addresses).
- Energy: elevation (a DEM's climbs and descents on each edge, for the
  estimate and the economical metric), and live inputs the car has: its
  battery or tank level and outside temperature over the vehicle bus in
  place of the metered estimate and the climatology. Chargers' speed from
  the US DOE's station data (`ref:afdc` joins them) where OSM doesn't say.
  North America, Japan and the planet re-ingested for fast chargers and
  stations' identifiers (Michigan is).
- 2.5D buildings (heights are in the data) for landmark recognition, and
  real icons in place of letter badges (Maki is CC0; rasterise SVG at build
  time).
- Route shields, one-way arrows, dashed boundaries and tracks.
- Bound label placement for slower CPUs: it's lazy about paths now, but a
  pitched view at mid zooms still has thousands of candidates, about 4 ms
  on the Intel laptop. Placement could be incremental across frames, with a
  hard per-frame budget.
- Cull polygons too small to see on the GPU. A low-zoom tile is detailed for
  up to 4× magnification, so seen at 1× (or farther off in a pitched view)
  the Canadian Shield's lakes are a couple of million edge segments, most of
  them specks under two square pixels. A compute pass over a per-polygon
  table could draw those as dots, or not at all as the archive's own size
  rule says.
- Label fade with hysteresis and cross-zoom identity (`text_hash` is in place).
- Online tiles over HTTP into a local cache archive (same payload format).
- A tighter render loop for constrained parts: multi-draw indirect, a TLSF
  arena, a bounded label budget per frame.
- AArch64/NEON: the codec and SDF loops are written to vectorise; add explicit
  `std::arch` paths where profiles show they matter.
