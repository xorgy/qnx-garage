import unittest

from cip import osm, rules

BOX = (-85.0, 42.0, -84.0, 43.0)


def freeway() -> osm.Data:
    """A southbound carriageway 1–2–3–4 (ways 1, 2, 3) and northbound
    5–6 (way 4), I 96; a ramp 7–2 joins the southbound one at 2."""
    d = osm.Data()
    for i in range(1, 5):
        d.nodes[i] = osm.Node(i, 42.5 - i * 0.001, -84.5)
    d.nodes[5] = osm.Node(5, 42.495, -84.499)
    d.nodes[6] = osm.Node(6, 42.5, -84.499)
    d.nodes[7] = osm.Node(7, 42.499, -84.501)
    motorway = {"highway": "motorway", "ref": "I 96"}
    d.ways[1] = osm.Way(1, [1, 2], dict(motorway))
    d.ways[2] = osm.Way(2, [2, 3], dict(motorway))
    d.ways[3] = osm.Way(3, [3, 4], dict(motorway))
    d.ways[4] = osm.Way(4, [5, 6], dict(motorway))
    d.ways[5] = osm.Way(5, [7, 2], {"highway": "motorway_link"})
    return d


class Carriageways(unittest.TestCase):
    def test_two_way_piece_of_a_carriageway(self):
        d = freeway()
        d.ways[2].tags["oneway"] = "no"
        found = rules.check_carriageways(d, lambda lon, lat: True)
        self.assertEqual([f.details["way"] for f in found], [2])

    def test_a_two_way_end_is_not_one(self):
        # Where it meets a two-way road, it may be the freeway's end.
        d = freeway()
        d.ways[3].tags["oneway"] = "no"
        d.nodes[8] = osm.Node(8, 42.495, -84.5)
        d.ways[6] = osm.Way(6, [4, 8], {"highway": "primary"})
        self.assertEqual(rules.check_carriageways(d, lambda lon, lat: True), [])


class Relations(unittest.TestCase):
    def test_a_direction_each(self):
        # A route mapped as one relation a direction: each one's ways are
        # the route's, not missing from the other.
        d = freeway()
        net = {"type": "route", "route": "road", "network": "US:I", "ref": "96"}
        d.relations[10] = osm.Relation(10, [osm.Member("way", w, "") for w in (1, 2, 3)], dict(net, direction="south"))
        d.relations[11] = osm.Relation(11, [osm.Member("way", 4, "")], dict(net, direction="north"))
        self.assertEqual([f for f in rules.check_relations(d, BOX) if f.rule == "relation-missing"], [])

    def test_a_piece_left_out(self):
        d = freeway()
        d.relations[10] = osm.Relation(10, [osm.Member("way", w, "") for w in (1, 3, 4)], {"type": "route", "route": "road", "network": "US:I", "ref": "96"})
        missing = [f for f in rules.check_relations(d, BOX) if f.rule == "relation-missing"]
        self.assertEqual(missing[0].details["ways"], [2])

    def test_historic_routes_skipped(self):
        d = freeway()
        d.relations[12] = osm.Relation(12, [osm.Member("way", 1, ""), osm.Member("way", 3, "")], {"type": "route", "route": "road", "old_ref": "US 23"})
        self.assertEqual(rules.check_relations(d, BOX), [])


if __name__ == "__main__":
    unittest.main()
