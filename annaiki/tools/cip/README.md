# The Annaiki continuous improvement pipeline

`cip` looks for places where Annaiki's turn-by-turn guidance falls short:
exits without numbers or signed destinations, approaches without lane
guidance, and routes said wrongly. It gathers evidence for each place
(Mapillary street-level photos and their sign detections, and Bing aerial
imagery) and has models read it, cheapest first. It turns what the evidence
agrees on into OSM edits, ready for a mapper to review and upload. What
Annaiki itself reads wrongly goes on a list for Annaiki.

It never uploads. Each proposal is a change file and a JOSM file, with its
evidence and Annaiki's guidance before and after.

## Running it

```
cd tools/cip
python -m cip run stjohns --focus      # everything, for the area's focus roads
python -m cip report stjohns           # what's there, and the spend
python -m cip show stjohns <finding>   # one finding, with its evidence
```

An area is a TOML file in `areas/`: its box, a margin of data fetched
beyond it, and the roads to look at first. Or it's a trip (`[trip]`):
two ends, planned both ways on a routing file once and kept as
`trip.json`. Its sites are those within `corridor` metres of the trip,
its roads are fetched within `reach`, and the ways the trip drives are
its focus. `areas/annarbor.toml` is one.

The stages, which `run` does in order:

| stage | what it does |
|---|---|
| `scan [--fetch]` | Fetches the area's roads (Overpass) and builds a routing file from them with tilegen. `akr sites` lists every way through every decision point with Annaiki's step, and the checks run over them. |
| `observe` | Gathers evidence for findings that need it, a subject at a time (the signs along one approach, the lanes of one approach), and has the triage model read it. |
| `reconcile` | Votes on readings. A finding is closed (the data matches the evidence), proposed (the evidence agrees on an edit), or promoted. |
| `review` | The review tier makes a blind second reading of lanes. It then reviews each drafted edit against its evidence, compiled into the exact tags it would write. |
| `deep` | The strongest model takes what's still promoted, with every piece of evidence and every reading. It fixes, closes or hands each to Annaiki, or says what evidence would settle it. |
| `propose` | Makes the ready edits against the area's data and checks them against the OSM API's current versions. It writes one proposal a site. |

The bars a value must clear rise with the tiers:
- **Triage** (Haiku) reads everything.
- **Review** (Sonnet) rereads what triage can't settle, without seeing triage's answer, and reviews each drafted edit.
- **Deep** (Opus) spends only on findings of severity 3 and up, within a budget a run.

Every answer is cached by what went into it (model, prompt, images,
schema), and so is every download. A rerun costs nothing until data,
evidence or prompts change.

## Findings

A finding has a rule, a category and a status.

Categories:
- **data:** OSM lacks guidance tags, or seems to have them wrong;
- **interpretation:** the data looks right and Annaiki says it wrong. These are grouped by pattern, with examples;
- **geometry:** where roads meet or join looks wrong;
- **relation:** a route relation looks broken or incomplete.

A finding's status goes:
- `open` → `observed` → `ok`, `proposed` or `promoted`;
- `proposed` → `ready`, after review;
- `promoted` → `ready`, `ok`, or stays promoted with what would settle it;
- `ready` → in a proposal;
- `gone`, when a scan no longer finds it.

The checks are in `cip/rules.py`:
- **Exits:**
  - `junction-node`, `exit-number`: an exit off a motorway without a `highway=motorway_junction` node, or without its number (and no `noref=yes`).
  - `exit-destination`: the ramp says nowhere it leads.
  - `exit-signs-verify`: it does, but the signs haven't been compared.
  - `exit-lanes`: the freeway has no lane tags before the exit.
  - `exit-at-grade` (interpretation): Annaiki says "take exit" at an at-grade crossing.
- **Ramps:**
  - `entrance-destination`: an entrance ramp from a road says nowhere it leads. Its guide signs and trailblazers before it, arrowed its way, settle it.
  - `ramp-fork-destination`: an unsigned split.
  - `terminal-lanes`, `terminal-destination`: the ramp's end at the crossroad has no lanes or destination.
- **Approaches:**
  - `approach-lanes`: an approach to a junction of major roads, with signals, more than one lane or a secondary road or above, and no `turn:lanes`.
  - `lanes-count`: `*:lanes` values that don't match `lanes`.
- **Guidance:**
  - `step-unsigned`: a step that says nowhere it leads.
  - `turn-unnamed`: a turn onto a road with no name or ref.
- **How routes are said** (interpretation): `route-name`, `route-modifier`.
- **Tags:** `destination-ref-case`, `name-is-ref`.
- **Geometry:** `carriageway-oneway`: a motorway tagged `oneway=no` between one-way carriageways.
- **Route relations:** `relation-gaps`, `relation-missing`. A route mapped as a relation a direction counts both, and only ends inside the area (a trip's corridor) count as loose.

## Evidence

Signs: Mapillary's vector tiles give the guide and lane-control signs near
an approach. For each sign facing the traffic, its detections pick the
photos that saw it from 8–160 m and heading its way. The sign is cropped
from each of up to three, at a size a model reads well. Each crop of one
sign goes to the model in a single ask, with where the sign stands.

Lanes: two aerial images of the approach, straightened along its
centerline so traffic drives up the page:
- a strip, 30 m across and up to 180 m back, with the road of interest marked further back and every 20 m marked;
- a close-up of the last 70 m, for painted arrows.

Up to two street-level photos taken 20–100 m before the junction, facing
it, are also read.

Reconciling:
- **Exit numbers and destinations:**
  - Readings are weighted by sign kind and confidence, and a value needs 75% of at least two votes.
  - A direction sign counts only if its arrow points the exit's way, and distance signs don't count.
  - A route network left blank on a reading is the one the road the ramp reaches has with that number.
  - Places are compared, and written, with the street type and a leading direction spelled out as OSM writes names ("N Territorial Rd" is North Territorial Road). `destination:street` counts as a destination.
  - Exits to rest areas, weigh stations and the like aren't numbered, and aren't asked for one.
- **Lanes:**
  - Lanes need a confident aerial reading, any street reading of the same count agreeing, and a blind second reading agreeing: on the count, on each arrow it can see, and on where the count drops (within one 20 m tick).
  - `turn:lanes` records what's painted. A lane without an arrow beside marked ones is left empty (`left||`), as OSM writes no indication, never filled in from the turns the junction allows. Where no lane has an arrow (a freeway's added lane before an exit), only the count is written.

## Edits

`cip/edit.py` makes edits the way an editor does:
- **Tags:**
  - Tags are set, and lane tags take `:forward`/`:backward` on two-way ways.
  - A left-turn bay that takes over a center turn lane drops that lane's `lanes:both_ways` tags.
- **Nodes:** a new node lies on the way's line, and on every way sharing that stretch.
- **Splits:**
  - The longer piece keeps the way's id.
  - Route members are replaced by the pieces in the order that joins their neighbors, with couplets handled.
  - A restriction's `from`/`to` becomes the piece at its `via`; a split of a `via` way is refused.

The result is checked before it's written, and refused if:
- a way is degenerate;
- a split way's nodes are lost;
- a `*:lanes` count disagrees with `lanes`, or `lanes` with its `:forward` and `:backward` parts;
- a two-way way has directional tags without `:forward`/`:backward`;
- a route relation's ways come apart into more pieces;
- a restriction no longer meets its via.

Each proposal directory, under `<data>/<area>/proposals/<area>-<site>/`,
holds:
- `change.osc`: the osmChange;
- `josm.osm`: the same, with the elements it needs, for JOSM. Open it, check it against the imagery, and upload from there;
- `changeset.json`: the changeset tags (comment, sources, the Mapillary images used);
- `README.md`: what changes and why, with the evidence;
- `guidance.txt`: Annaiki's steps through the site before and after, built from the area's data with every proposal applied.

Before writing, every modified element's version is checked against the
API. A proposal against a changed element is marked stale, for the next
scan. A site's directory goes once it has nothing ready.

A finding is the same finding in every area it's in (its id is its rule,
site and approach). It's kept once, with the area that found it first, and
every area whose scan finds it works on it and proposes it; where areas
overlap, upload a proposal from one of them.

## Improving the pipeline

The catalog keeps what's needed to improve the pipeline itself:
- **Process notes:** reviewers and the deep tier note what misled earlier readings and what evidence settled a finding. `report` lists the latest.
- **Agreement:** each model's lane readings are compared with what was finally decided. That shows which tier to trust with what.
- **Promotions:** a promoted finding says why it was promoted.
- **Annaiki fixes:** interpretation findings are a worklist for Annaiki, each with examples.

## Data and credentials

- Everything is under `CIP_DATA` (default `~/Downloads/osm-proc/cip`): the catalog (`catalog.db`), the caches, and each area's data, evidence and proposals.
- The Mapillary token is read from `CIP_MAPILLARY_TOKEN` (default `~/rnd/mapillary_token.toml`), or `MAPILLARY_TOKEN`.
- Models are reached through the `claude` command, or the Messages API when `ANTHROPIC_API_KEY` is set (`CIP_BACKEND=cli` or `api` chooses).
- The pipeline needs the release `annaiki-tilegen` and `akr`, and Python with `requests`, `Pillow`, `lxml`, `osmium` and `httpx`.

Imagery is used as OSM editors use it, for deriving map data. It's cached
locally and never redistributed.
