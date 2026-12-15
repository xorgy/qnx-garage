"""Populations from Wikidata, for ranking place names where OpenStreetMap
gives none: each item's best-ranked population (P1082), its latest by
point in time (P585), written to

    ~/.local/share/annaiki/places/population.tsv

one `Q<id>\t<population>\t<date>` line per item, in id order, the date
empty where Wikidata gives none. `tilegen build` reads the file (or the
one `--populations` names); run `python -I populations.py` to fetch it
again. The query goes to QLever's Wikidata endpoint, which answers it in
about a minute; Wikidata is CC0."""

from __future__ import annotations

import argparse
import os
import sys
import tempfile
import urllib.parse
import urllib.request
from datetime import date
from pathlib import Path

OUT = Path.home() / ".local" / "share" / "annaiki" / "places" / "population.tsv"
ENDPOINT = "https://qlever.dev/api/wikidata"
AGENT = "annaiki-places/0.1"

QUERY = """PREFIX wdt: <http://www.wikidata.org/prop/direct/>
PREFIX p: <http://www.wikidata.org/prop/>
PREFIX ps: <http://www.wikidata.org/prop/statement/>
PREFIX pq: <http://www.wikidata.org/prop/qualifier/>
SELECT ?item ?pop ?date WHERE {
  ?item wdt:P1082 ?pop .
  OPTIONAL { ?item p:P1082 ?st . ?st ps:P1082 ?pop ; pq:P585 ?date }
}"""

ENTITY = "<http://www.wikidata.org/entity/Q"


def fetch(endpoint: str) -> list[str]:
    body = urllib.parse.urlencode({"query": QUERY}).encode()
    req = urllib.request.Request(endpoint, data=body, headers={"User-Agent": AGENT, "Accept": "text/tab-separated-values"})
    with urllib.request.urlopen(req, timeout=900) as r:
        return r.read().decode().splitlines()


def literal(v: str) -> str:
    """A TSV cell's value: "2023-01-01T00:00:00Z", "902.0", or a typed
    literal's lexical form."""
    v = v.strip()
    if v.startswith('"'):
        v = v[1 : v.index('"', 1)]
    return v


def latest(rows: list[str]) -> dict[int, tuple[str, int]]:
    """Each item's population: of its best-ranked values, the latest
    dated, the largest of those; undated values only where none is."""
    best: dict[int, tuple[str, int]] = {}
    for row in rows[1:]:
        cells = row.split("\t")
        if len(cells) < 2 or not cells[0].startswith(ENTITY):
            continue
        try:
            item = int(cells[0][len(ENTITY) : -1])
            pop = int(float(literal(cells[1])))
        except ValueError:
            continue
        if pop <= 0:
            continue
        when = literal(cells[2])[:10] if len(cells) > 2 and cells[2] else ""
        if item not in best or (when, pop) > best[item]:
            best[item] = (when, pop)
    return best


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--out", type=Path, default=OUT)
    ap.add_argument("--endpoint", default=ENDPOINT)
    args = ap.parse_args()
    rows = fetch(args.endpoint)
    best = latest(rows)
    if len(best) < 100_000:
        sys.exit(f"only {len(best)} populations came back; keeping {args.out}")
    args.out.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile("w", dir=args.out.parent, delete=False) as f:
        f.write(f"# Wikidata P1082, fetched {date.today().isoformat()} from {args.endpoint}\n")
        for item in sorted(best):
            when, pop = best[item]
            f.write(f"Q{item}\t{pop}\t{when}\n")
    os.chmod(f.name, 0o644)
    os.replace(f.name, args.out)
    print(f"{len(best)} populations to {args.out}")


if __name__ == "__main__":
    main()
