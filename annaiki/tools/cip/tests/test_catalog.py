import tempfile
import unittest
from pathlib import Path

from cip.catalog import Catalog
from cip.rules import Finding


class Overlap(unittest.TestCase):
    def test_a_site_two_areas_share(self):
        # A finding at a site both areas cover: kept once, worked on by each.
        with tempfile.TemporaryDirectory() as d:
            c = Catalog(Path(d) / "catalog.db")
            f = Finding("terminal-destination", "data", 2, "n1", "1:2+>3+", "ramp way 2 has no destination for its end")
            c.upsert_findings("stjohns", [f])
            c.upsert_findings("annarbor", [f])
            self.assertEqual([r["id"] for r in c.findings("annarbor")], [f.id])
            self.assertEqual([r["area"] for r in c.findings("stjohns")], ["stjohns"])
            # Not found again by one, it's that one's no more; the other keeps it.
            c.upsert_findings("annarbor", [])
            self.assertEqual(c.findings("annarbor"), [])
            self.assertEqual([r["status"] for r in c.findings("stjohns")], ["open"])


if __name__ == "__main__":
    unittest.main()
