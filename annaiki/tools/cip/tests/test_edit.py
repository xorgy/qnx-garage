import unittest

from cip import edit, osm


def grid() -> osm.Data:
    """A road west to east (way 1, nodes 1–5, 100 m apart), carrying on as
    way 2 (5–6); a road north from node 3 (way 3); a route over 1 then 2;
    a no-left-turn from 1 onto 3 at node 3."""
    d = osm.Data()
    for i in range(1, 7):
        d.nodes[i] = osm.Node(i, 43.0, -84.5 + (i - 1) * 0.00123, version=1)
    d.nodes[7] = osm.Node(7, 43.001, -84.5 + 2 * 0.00123, version=1)
    d.ways[1] = osm.Way(1, [1, 2, 3, 4, 5], {"highway": "primary", "ref": "M 21", "lanes": "2"}, 3)
    d.ways[2] = osm.Way(2, [5, 6], {"highway": "primary", "ref": "M 21"}, 1)
    d.ways[3] = osm.Way(3, [3, 7], {"highway": "residential", "name": "North St"}, 1)
    d.relations[10] = osm.Relation(10, [osm.Member("way", 1, ""), osm.Member("way", 2, "")], {"type": "route", "route": "road", "ref": "21"}, 2)
    d.relations[11] = osm.Relation(11, [osm.Member("way", 1, "from"), osm.Member("node", 3, "via"), osm.Member("way", 3, "to")], {"type": "restriction", "restriction": "no_left_turn"}, 1)
    return d


class Split(unittest.TestCase):
    def test_route_order_and_restriction(self):
        e = edit.Edit(grid())
        a, b = e.split(1, 3)
        self.assertEqual(e.d.ways[a].nodes, [1, 2, 3])
        self.assertEqual(e.d.ways[b].nodes, [3, 4, 5])
        route = [m.ref for m in e.d.relations[10].members]
        self.assertEqual(route, [a, b, 2])
        # The restriction's from is the piece at the via.
        self.assertEqual(e.d.relations[11].members[0].ref, a)
        self.assertEqual(e.check(), [])

    def test_route_backward(self):
        d = grid()
        d.relations[10].members = [osm.Member("way", 2, ""), osm.Member("way", 1, "")]
        e = edit.Edit(d)
        a, b = e.split(1, 3)
        self.assertEqual([m.ref for m in e.d.relations[10].members], [2, b, a])
        self.assertEqual(e.check(), [])

    def test_couplet(self):
        # Way 1 one way and way 4 back alongside, both forward members of the
        # route; the member after way 1 meets both its ends.
        d = grid()
        d.ways[4] = osm.Way(4, [5, 7, 1], {"highway": "primary", "oneway": "yes"}, 1)
        d.ways[0] = osm.Way(0, [8, 1], {"highway": "primary"}, 1)
        d.nodes[8] = osm.Node(8, 43.0, -84.501, version=1)
        d.relations[10].members = [osm.Member("way", 0, ""), osm.Member("way", 1, "forward"), osm.Member("way", 4, "forward")]
        e = edit.Edit(d)
        a, b = e.split(1, 3)
        self.assertEqual([m.ref for m in e.d.relations[10].members], [0, a, b, 4])
        self.assertEqual(e.check(), [])

    def test_longer_piece_keeps_id(self):
        e = edit.Edit(grid())
        a, b = e.split(1, 2)
        self.assertEqual(b, 1)
        self.assertLess(a, 0)


class Nodes(unittest.TestCase):
    def test_node_on_shared_stretch(self):
        d = grid()
        d.ways[4] = osm.Way(4, [4, 5], {"highway": "primary"}, 1)
        e = edit.Edit(d)
        n = e.node_on(1, (-84.5 + 3.5 * 0.00123, 43.0002))
        self.assertEqual(e.d.ways[1].nodes, [1, 2, 3, 4, n, 5])
        self.assertEqual(e.d.ways[4].nodes, [4, n, 5])
        self.assertAlmostEqual(e.d.nodes[n].lat, 43.0, places=6)

    def test_snaps_to_existing(self):
        e = edit.Edit(grid())
        self.assertEqual(e.node_on(1, (-84.5 + 2 * 0.00123 + 0.00003, 43.0), snap=5), 3)


class Lanes(unittest.TestCase):
    def test_two_way_approach(self):
        e = edit.Edit(grid())
        # Eastbound into node 3, the left-turn lane 60 m back.
        e.lanes({"way": 1, "node": 3, "forward": True, "from_m": 60, "lanes": 2, "turn:lanes": "left|through"})
        tagged = [w for w in e.d.ways.values() if "turn:lanes:forward" in w.tags]
        self.assertEqual(len(tagged), 1)
        w = tagged[0]
        self.assertEqual(w.nodes[-1], 3)
        self.assertEqual(w.tags["lanes"], "3")
        self.assertEqual(w.tags["lanes:forward"], "2")
        self.assertEqual(w.tags["lanes:backward"], "1")
        self.assertEqual(len(w.nodes), 2)
        self.assertAlmostEqual(edit.geo.length(e.d.coords(w)), 60, delta=1)
        # The rest of the road keeps its tags.
        others = [x for x in e.d.ways.values() if x.tags.get("ref") == "M 21" and "turn:lanes:forward" not in x.tags]
        self.assertTrue(all(x.id == 2 or x.tags["lanes"] == "2" for x in others))
        self.assertEqual(e.check(), [])
        # The route still runs end to end.
        self.assertEqual(edit._gaps(e.d, e.d.relations[10]), 0)

    def test_unmarked_lanes_count_only(self):
        # An added lane with no arrow painted on any lane: the count alone.
        d = grid()
        d.ways[1].tags.update({"oneway": "yes", "turn:lanes": "|"})
        e = edit.Edit(d)
        e.lanes({"way": 1, "node": 3, "forward": True, "from_m": 60, "lanes": 3, "turn:lanes": "||"})
        w = next(w for w in e.d.ways.values() if w.tags.get("lanes") == "3")
        self.assertNotIn("turn:lanes", w.tags)

    def test_two_ops_one_way(self):
        # Lanes arriving at node 3 from each side: the second finds its piece.
        e = edit.Edit(grid())
        e.lanes({"way": 1, "node": 3, "forward": True, "from_m": 60, "lanes": 2, "turn:lanes": "left|through", "other_lanes": 1})
        e.lanes({"way": 1, "node": 3, "forward": False, "from_m": 60, "lanes": 2, "turn:lanes": "left|through", "other_lanes": 1})
        self.assertEqual(len([w for w in e.d.ways.values() if "turn:lanes:forward" in w.tags]), 1)
        self.assertEqual(len([w for w in e.d.ways.values() if "turn:lanes:backward" in w.tags]), 1)
        self.assertEqual(e.check(), [])

    def test_bay_from_centre_lane(self):
        d = grid()
        d.ways[1].tags.update({"lanes": "3", "lanes:forward": "1", "lanes:backward": "1", "lanes:both_ways": "1", "turn:lanes:both_ways": "left"})
        e = edit.Edit(d)
        e.lanes({"way": 1, "node": 3, "forward": True, "from_m": 60, "lanes": 2, "turn:lanes": "left|through"})
        w = next(w for w in e.d.ways.values() if "turn:lanes:forward" in w.tags)
        self.assertEqual((w.tags["lanes"], w.tags["lanes:forward"], w.tags["lanes:backward"]), ("3", "2", "1"))
        self.assertNotIn("lanes:both_ways", w.tags)
        self.assertNotIn("turn:lanes:both_ways", w.tags)
        self.assertEqual(e.check(), [])

    def test_unknown_other_direction(self):
        d = grid()
        d.ways[1].tags["lanes"] = "3"
        e = edit.Edit(d)
        with self.assertRaises(edit.EditError):
            e.lanes({"way": 1, "node": 3, "forward": True, "from_m": None, "lanes": 2, "turn:lanes": "left|through"})


if __name__ == "__main__":
    unittest.main()
