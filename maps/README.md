# The demonstration map

St. Johns, Michigan, and the country south of it to Lansing's edge: tiles
(`.akt`), routing (`.akr`) and search (`.aks`), made by annaiki's `tilegen`
from OpenStreetMap data.

© OpenStreetMap contributors.  The data is available under the Open Database
License (https://opendatacommons.org/licenses/odbl/1-0/); see
https://www.openstreetmap.org/copyright.

The highway signs' lettering in it is from the Roadgeek 2014 fonts
(https://github.com/sammdot/roadgeek-fonts), copyright (c) 2015 Sammi De
Guzman, under the MIT license; the other labels' is from Noto Sans, under the
SIL Open Font License.

To make others, from any OpenStreetMap extract (`.osm.pbf`, as
https://download.geofabrik.de/ has them), in `annaiki/` on the host:

```sh
cargo run --release -p annaiki-tilegen -- ingest michigan-latest.osm.pbf area.rosm --bbox=-84.95,42.62,-84.25,43.20
cargo run --release -p annaiki-tilegen -- build area.rosm area.akt --signs SIGNS --fhwa FONTS
cargo run --release -p annaiki-tilegen -- route area.rosm area.akr
cargo run --release -p annaiki-tilegen -- search area.rosm area.akr area.aks
```

and give the `.akt` to `scripts/build-image.sh`.  `build` also needs what
isn't in this repository: the drawings of highway signs as SVG (SIGNS) and
the Roadgeek fonts' sources (FONTS), which `annaiki/README.md` (Route
shields) describes, and Noto Sans Medium (`--font FILE` where it isn't in
`/usr/share/fonts/noto/`).
